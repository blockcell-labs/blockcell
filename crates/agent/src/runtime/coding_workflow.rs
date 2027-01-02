use super::coding::{git_command, CodingState};
use super::workspace_coordinator::Revision;
use blockcell_core::types::ChatMessage;
use blockcell_core::ToolOutcome;
use regex::Regex;
use serde_json::{json, Value};
use std::{collections::BTreeSet, path::Path, sync::LazyLock};

pub(super) fn review_request(text: &str) -> bool {
    text.split_whitespace().next() == Some("/review")
}

pub(super) fn implementation_requested(request: &str, required_update: bool) -> bool {
    static READ_ONLY: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"(?i)\b(?:read[- ]only|(?:analysis|review|plan) only|no (?:edits|changes)|write (?:a |an )?(?:plan|proposal)|",
            r"(?:do not|don't|never) (?:edit|modify|change|write|implement|make changes))\b|",
            r"只读|只(?:需|做|要)?(?:分析|解释|审查|调研|给出?方案)|(?:不(?:要|用|许)|禁止|暂不)(?:修改|改|编辑|实现|写)"
        )).unwrap()
    });
    static CHANGE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"(?i)^(?:(?:can|could|would) you )?(?:please )?(?:implement|fix|add|change|update|edit|modify|refactor|remove|replace|rename|create|write)\b|",
            r"^(?:请|麻烦)?(?:你)?(?:帮我)?(?:把[^。\n]{1,60})?(?:实现|修复|修改|新增|添加|重构|优化|删除|替换|更新|编写)"
        )).unwrap()
    });
    !READ_ONLY.is_match(request) && (required_update || CHANGE.is_match(request.trim_start()))
}

pub(super) fn external_verification(request: &str) -> bool {
    static HANDOFF: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"(?i)^(?:(?:the |our |an )?(?:external )?(?:runner|evaluator|harness) ",
            r"will (?:run|execute) (?:the )?tests (?:separately|externally)|",
            r"(?:the )?tests will be (?:run|executed) (?:separately|externally) by (?:the |our )?(?:runner|evaluator|harness)|",
            r"测试(?:将)?由外部(?:运行器|评测器|系统|平台)?(?:单独|另行)?(?:执行|运行))$"
        ))
        .unwrap()
    });
    let mut fence = None;
    for line in request.lines() {
        let text = line.trim();
        if let Some(marker) = ["```", "~~~"]
            .into_iter()
            .find(|marker| text.starts_with(marker))
        {
            if fence.is_none() {
                fence = Some(marker);
            } else if fence == Some(marker) {
                fence = None;
            }
            continue;
        }
        if fence.is_some() || text.starts_with('>') || line.starts_with("    ") {
            continue;
        }
        if text
            .split(['.', ';', '。', '；'])
            .any(|clause| HANDOFF.is_match(clause.trim()))
        {
            return true;
        }
    }
    false
}

pub(super) fn review_tool(name: &str) -> bool {
    matches!(
        name,
        "read_file" | "list_dir" | "glob" | "grep" | "shell_run"
    )
}

pub(super) fn review_allows(name: &str, args: &Value) -> bool {
    if name != "shell" {
        return review_tool(name) && name != "shell_run";
    }
    if args["action"] != "run"
        || args["sandbox_policy"] != "read-only"
        || args.get("session_id").is_some()
    {
        return false;
    }
    ["status", "diff", "staged", "show", "log"]
        .iter()
        .any(|operation| {
            git_command(&json!({"operation":operation}))
                .is_some_and(|command| args["command"] == command)
        })
}

pub(super) fn checks(baseline: &Value, written: &BTreeSet<String>, root: &Path) -> Vec<String> {
    let mut plan = Vec::new();
    let detected = baseline["commands"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str);
    for command in detected {
        match command {
            "cargo test" => {
                let mut packages = BTreeSet::new();
                for path in written {
                    let path = Path::new(path);
                    let mut parts = path.strip_prefix(root).unwrap_or(path).iter();
                    if parts.next().and_then(|part| part.to_str()) != Some("crates") {
                        continue;
                    }
                    let Some(name) = parts.next().and_then(|part| part.to_str()) else {
                        continue;
                    };
                    if !name
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
                    {
                        continue;
                    }
                    let manifest = format!("crates/{name}/Cargo.toml");
                    if root
                        .join("crates")
                        .symlink_metadata()
                        .is_ok_and(|meta| meta.is_dir())
                        && root
                            .join("crates")
                            .join(name)
                            .symlink_metadata()
                            .is_ok_and(|meta| meta.is_dir())
                        && root
                            .join(&manifest)
                            .symlink_metadata()
                            .is_ok_and(|meta| meta.is_file())
                    {
                        packages.insert(manifest);
                    }
                }
                for manifest in packages.into_iter().take(6) {
                    plan.push(format!("cargo check --manifest-path {manifest}"));
                    plan.push(format!("cargo test --manifest-path {manifest}"));
                }
                plan.extend([
                    "cargo check".into(),
                    "cargo test".into(),
                    "cargo test --workspace".into(),
                ]);
            }
            "cargo build" | "npm test" | "npm run lint" | "npm run build" | "pnpm test"
            | "pnpm lint" | "pnpm build" | "yarn test" | "yarn lint" | "yarn build"
            | "make test" | "make build" | "go test ./..." | "python -m pytest" => {
                plan.push(command.to_owned())
            }
            _ => {}
        }
    }
    plan
}

static RUST: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(error|warning)(?:\[([A-Za-z0-9_]+)\])?: (.+)$").unwrap());
static LOCATION: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^--> (.+):(\d+):(\d+)$").unwrap());
static PYTHON_LOCATION: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"^(?:File "([^"]+\.py)", line (\d+)(?:, in .*)?|(.+\.py):(\d+):\s+.+)$"#).unwrap()
});
static INLINE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"^(.+?)(?:\((\d+),(\d+)\)|:(\d+):(\d+)):\s*(?:(error|warning)\s*(TS\d+)?:\s*)?(.+)$",
    )
    .unwrap()
});
static ANSI: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\x1b\[[0-9;]*m").unwrap());

pub(super) fn diagnostics(data: &mut Value, root: &Path) -> Vec<Value> {
    let mut entries = Vec::new();
    for field in ["stderr", "output", "stdout"] {
        let Some(output) = data[field].as_str() else {
            continue;
        };
        let mut pending = None;
        for line in output.lines().take(3000).filter(|line| line.len() <= 4096) {
            if entries.len() == 16 {
                break;
            }
            let clean = ANSI.replace_all(line, "");
            let line = clean.trim();
            if let Some(header) = RUST.captures(line) {
                pending = Some(
                    json!({"severity":&header[1],"code":header.get(2).map(|code|code.as_str()),"message":header[3].chars().take(300).collect::<String>()}),
                );
                continue;
            }
            let (mut entry, file, row, column) = if let Some(location) = LOCATION.captures(line) {
                let Some(header) = pending.take() else {
                    continue;
                };
                (
                    header,
                    location.get(1).unwrap().as_str(),
                    location.get(2).unwrap().as_str(),
                    Some(location.get(3).unwrap().as_str()),
                )
            } else if let Some(inline) = INLINE.captures(line) {
                let offset = if inline.get(2).is_some() { 2 } else { 4 };
                (
                    json!({"severity":inline.get(6).map_or("error",|value|value.as_str()),"code":inline.get(7).map(|code|code.as_str()),"message":inline[8].chars().take(300).collect::<String>()}),
                    inline.get(1).unwrap().as_str(),
                    inline.get(offset).unwrap().as_str(),
                    Some(inline.get(offset + 1).unwrap().as_str()),
                )
            } else if let Some(trace) = PYTHON_LOCATION.captures(line) {
                let offset = if trace.get(1).is_some() { 1 } else { 3 };
                (
                    json!({"severity":"error"}),
                    trace.get(offset).unwrap().as_str(),
                    trace.get(offset + 1).unwrap().as_str(),
                    None,
                )
            } else {
                continue;
            };
            let (Ok(row), Ok(column)) = (
                row.parse::<u32>(),
                column.map(str::parse::<u32>).transpose(),
            ) else {
                continue;
            };
            if file.len() > 512 || row == 0 || column == Some(0) {
                continue;
            }
            let path = Path::new(file);
            let relative = path.strip_prefix(root).unwrap_or(path);
            if relative.file_name().is_none()
                || relative.components().any(|part| {
                    !matches!(
                        part,
                        std::path::Component::Normal(_) | std::path::Component::CurDir
                    )
                })
            {
                continue;
            }
            entry["file"] = json!(relative);
            entry["line"] = json!(row);
            entry["column"] = json!(column);
            if !entries.contains(&entry) {
                entries.push(entry);
            }
        }
    }
    if !entries.is_empty() {
        data["diagnostics"] = json!(entries);
    }
    entries
}

fn plain_read(item: &Value) -> bool {
    item.get("project_rules").is_none()
        && item.get("error").is_none()
        && item["ok"] != false
        && item["truncated"] != true
        && item["unchanged"] != true
}

fn text_file(item: &Value) -> bool {
    plain_read(item)
        && item["content"].is_string()
        && item["path"]
            .as_str()
            .is_some_and(|path| !path.is_empty() && path.len() <= 512)
}

pub(super) fn compact_old_read(message: &mut ChatMessage) -> bool {
    if message.role != "tool" || message.name.as_deref() != Some("read_file") {
        return false;
    }
    let Some(body) = message.content.as_str().filter(|body| body.len() > 1024) else {
        return false;
    };
    let Ok(mut data) = serde_json::from_str::<Value>(body) else {
        return false;
    };
    if !plain_read(&data) {
        return false;
    }
    let files = if data["files"].is_array() {
        data["files"].as_array_mut().unwrap().as_mut_slice()
    } else {
        std::slice::from_mut(&mut data)
    };
    let mut changed = false;
    for file in files.iter_mut().filter(|file| text_file(file)) {
        if file["content"]
            .as_str()
            .is_some_and(|text| text.len() > 512)
        {
            file.as_object_mut().unwrap().remove("content");
            file["compacted"] = json!("Historical read; use read_file for current text.");
            changed = true;
        }
    }
    if changed {
        message.content = Value::String(data.to_string());
    }
    changed
}

pub(super) fn batch_read_preview(body: &str, root: &Path, limit: usize) -> Option<String> {
    let data: Value = serde_json::from_str(body).ok()?;
    let files = data["files"].as_array()?;
    if !plain_read(&data) || !(2..=10).contains(&files.len()) || !files.iter().all(text_file) {
        return None;
    }
    let mut rows = Vec::with_capacity(files.len());
    for file in files {
        let path = Path::new(file["path"].as_str()?);
        let total = file["total_lines"].as_u64()?;
        rows.push(json!({
            "path": path.strip_prefix(root).unwrap_or(path),
            "start_line": file["start_line"].as_u64()?, "total_lines": total,
            "next_offset": total, "content": ""
        }));
    }
    let mut preview = json!({
        "preview": true, "files": rows,
        "hint": "Partial batch. Use read_file with the original path, offset=next_offset and a limit for missing lines."
    });
    let available = limit.checked_sub(preview.to_string().chars().count())?;
    for (index, file) in files.iter().enumerate() {
        let mut budget = available / files.len();
        let row = &mut preview["files"][index];
        let mut next = file["start_line"].as_u64()?;
        let mut excerpt = String::new();
        for line in file["content"].as_str()?.split_inclusive('\n') {
            if line.len() > budget.saturating_mul(4) {
                break;
            }
            let cost = serde_json::to_string(line).ok()?.chars().count() - 2;
            if cost > budget {
                break;
            }
            budget -= cost;
            excerpt.push_str(line);
            next = next.checked_add(1)?;
        }
        row["content"] = Value::String(excerpt);
        if next > 0 && next <= file["total_lines"].as_u64()? {
            row["next_offset"] = json!(next);
        } else {
            row.as_object_mut()?.remove("next_offset");
        }
    }
    Some(preview.to_string())
}

pub(crate) fn visible_file_reads(messages: &[ChatMessage]) -> std::borrow::Cow<'_, [ChatMessage]> {
    let mut projected = std::borrow::Cow::Borrowed(messages);
    let mut exact = std::collections::HashSet::new();
    let mut visible = std::collections::HashMap::<String, Value>::new();
    let mut bytes = 0usize;
    for (index, message) in messages.iter().enumerate() {
        if message.role != "tool" {
            continue;
        }
        let Some(name @ ("read_file" | "grep" | "glob")) = message.name.as_deref() else {
            continue;
        };
        let Some(body) = message.content.as_str().filter(|body| body.len() >= 256) else {
            continue;
        };
        bytes = bytes.saturating_add(body.len());
        if bytes > 4 * 1024 * 1024 {
            break;
        }
        if name != "read_file" || !body.contains("\"sha256\"") {
            if !exact.insert((name, body)) {
                if let Some(compact) = repeated_read(name, body) {
                    projected.to_mut()[index].content = compact;
                    continue;
                }
            }
            if name == "grep" {
                if let Some(compact) = compact_grep(body) {
                    projected.to_mut()[index].content = compact;
                }
            }
            continue;
        }
        let Ok(mut data) = serde_json::from_str::<Value>(body) else {
            continue;
        };
        if !plain_read(&data) {
            continue;
        }
        let files = if data["files"].is_array() {
            data["files"].as_array_mut().unwrap().as_mut_slice()
        } else {
            std::slice::from_mut(&mut data)
        };
        let mut changed = false;
        for file in files.iter_mut().take(10) {
            if !text_file(file)
                || !file["sha256"].as_str().is_some_and(|hash| {
                    hash.len() == 64 && hash.bytes().all(|byte| byte.is_ascii_hexdigit())
                })
            {
                continue;
            }
            let path = file["path"].as_str().unwrap();
            if visible.get(path) == Some(file) {
                *file = json!({"path":path,"unchanged":true,"reuse":"Full text is in an earlier read_file result in this request."});
                changed = true;
            } else {
                visible.insert(path.to_owned(), file.clone());
            }
        }
        if changed {
            let compact = data.to_string();
            if compact.len() < body.len() {
                projected.to_mut()[index].content = Value::String(compact);
            }
        }
    }
    projected
}

fn compact_grep(body: &str) -> Option<Value> {
    let mut data: Value = serde_json::from_str(body).ok()?;
    if !data["search_path"].is_string() || data.get("format").is_some() {
        return None;
    }
    let mut groups: Vec<(&str, Vec<Value>)> = Vec::new();
    for hit in data["matches"].as_array()? {
        if hit.as_object()?.len() != 5 {
            return None;
        }
        let path = hit["path"].as_str()?;
        let number = hit["line_number"].as_u64()?;
        let line = hit["line"].as_str()?;
        let before = hit["before"].as_array()?;
        let after = hit["after"].as_array()?;
        if groups.last().is_none_or(|(previous, _)| *previous != path) {
            groups.push((path, Vec::new()));
        }
        let row = if before.is_empty() && after.is_empty() {
            json!([number, line])
        } else {
            json!([number, line, before, after])
        };
        groups.last_mut()?.1.push(row);
    }
    data["matches"] = json!(groups);
    data["format"] = json!("[path, [[line_number, line, before?, after?], ...]]");
    let compact = data.to_string();
    (compact.len() < body.len()).then_some(Value::String(compact))
}

fn repeated_read(name: &str, body: &str) -> Option<Value> {
    if body.len() < 768 {
        return None;
    }
    let data = serde_json::from_str::<Value>(body).ok()?;
    if !plain_read(&data) || data.get("work_queue").is_some() {
        return None;
    }
    if name != "read_file" {
        return (body.len() >= 2048 && (data["matches"].is_array() || data["files"].is_array()))
            .then(|| json!("Identical search results are in an earlier tool response."));
    }
    if let Some(files) = data["files"].as_array() {
        return ((1..=10).contains(&files.len()) && files.iter().all(text_file)).then(|| {
            Value::String(json!({"file_count":files.len(),"duplicate_read":"Identical batch in an earlier read_file response."}).to_string())
        });
    }
    (body.len() >= 2048 && text_file(&data)).then(|| {
        Value::String(json!({"path":data["path"],"start_line":data["start_line"],"end_line":data["end_line"],"duplicate_read":"Identical result in an earlier read_file response."}).to_string())
    })
}

const KEY: &str = "coding_progress_v1";
const MAX_SAVED_PROGRESS: usize = 32768;

pub(super) fn project_changed(metadata: &Value, root: &Path) -> bool {
    metadata
        .get(KEY)
        .is_some_and(|saved| saved["root"] != json!(root))
}

pub(super) fn resume(metadata: &Value, root: &Path) -> Option<Value> {
    let saved = metadata.get(KEY)?;
    if saved["root"] != json!(root) || saved.to_string().len() > MAX_SAVED_PROGRESS {
        return None;
    }
    Some(saved.clone())
}

pub(super) fn save_interruption(
    metadata: &mut Value,
    reason: blockcell_core::FailureKind,
    members: Vec<Value>,
) {
    let Some(progress) = metadata.get_mut(KEY).filter(|value| value.is_object()) else {
        return;
    };
    let limit = MAX_SAVED_PROGRESS.saturating_sub(progress.to_string().len());
    let mut interruption = json!({"reason":reason, "review":"pending", "members":members});
    let fits = |value: &Value| value.to_string().len() + r#","interruption":"#.len() <= limit;
    if !fits(&interruption) {
        interruption =
            json!({"reason":reason, "review":"pending", "members_omitted":members.len()});
    }
    if fits(&interruption) {
        progress["interruption"] = interruption;
    }
}

#[derive(Default)]
pub(super) struct WorkQueue {
    pub(super) active: Option<String>,
    serial_target: Option<String>,
    resumed_barriers: BTreeSet<String>,
    waiting_for_reads: bool,
    blocked: bool,
    personal_review: bool,
    accepted_revision: Option<usize>,
    prompted_revision: Option<usize>,
    review_requests: usize,
    partial_writes: usize,
    review_focus: Option<String>,
    reviewed_steps: Option<Vec<String>>,
    advanced: bool,
    resumes: usize,
    prior_reads: BTreeSet<String>,
}

impl WorkQueue {
    pub(super) fn personal_plan(
        &mut self,
        state: &CodingState,
        args: &Value,
        revision: usize,
    ) -> Option<Value> {
        let rows = args["plan"].as_array()?;
        self.personal_review |= rows.len() > 1 || args.get("coding_contract").is_some();
        self.accepted_revision = None;
        if !self.personal_review || state.written.is_empty() || !state.open_steps().is_empty() {
            return None;
        }
        if rows.last().is_some_and(|row| row["review"].is_object()) {
            self.accepted_revision = Some(revision);
            return Some(json!({"owner":"lead", "review":"accepted", "revision":revision}));
        }
        Some(json!({
            "owner":"lead", "review":"pending", "read_before_acceptance":state.unread_changes,
            "evidence_entries":state.context.as_ref().and_then(|context| context.contract()).and_then(|contract| contract.case_count()),
            "next":"Plan status is not acceptance. Repair open cases, read changed sections, then send update_plan with the integrated review on the last row."
        }))
    }

    pub(super) fn missing_review(&self, state: &CodingState, revision: usize) -> bool {
        self.personal_review && !state.written.is_empty() && self.accepted_revision != Some(revision)
    }

    pub(super) fn lead_step(&mut self, state: &CodingState, root: &Path) -> Option<Value> {
        self.serial_target = None;
        self.waiting_for_reads =
            !state.required_reads.is_empty();
        if !state.required_reads.is_empty() {
            return Some(json!({"owner":"lead", "read_before_edit":state.required_reads}));
        }
        let steps = state.remaining_steps.as_ref()?;
        let index = state.next_unit(steps, root)?;
        let current = &steps[index];
        if current["module"].is_string() {
            let mut action = current.clone();
            action["owner"] = json!("lead");
            return Some(action);
        }
        self.serial_target = current["target"].as_str().map(str::to_owned);
        Some(
            json!({"owner":"lead", "execution":current["execution"].as_str().unwrap_or("serial"), "step":current["step"], "target":current["target"]}),
        )
    }

    pub(super) fn after_read(&mut self, state: &CodingState, root: &Path) -> Option<Value> {
        if self.waiting_for_reads
            && state.required_reads.is_empty()
        {
            return self.lead_step(state, root);
        }
        None
    }

    pub(super) fn advance(&mut self, state: &CodingState, root: &Path) -> Option<Value> {
        let target = root.join(self.serial_target.as_deref()?);
        if !state.written.iter().any(|file| root.join(file) == target) {
            return None;
        }
        self.lead_step(state, root)
    }

    pub(super) fn observe_outcome(&mut self, outcome: ToolOutcome, recoverable: bool) {
        self.blocked |= match outcome {
            ToolOutcome::Succeeded | ToolOutcome::NotStarted => false,
            ToolOutcome::Failed | ToolOutcome::Rejected => !recoverable,
            ToolOutcome::Cancelled | ToolOutcome::TimedOut | ToolOutcome::Unknown => true,
        };
    }

    pub(super) fn delivery_hint(
        &mut self,
        state: &CodingState,
        root: &Path,
        headless: bool,
        revision: usize,
    ) -> Option<String> {
        if self.blocked
            || (self.accepted_revision == Some(revision) && !state.restored(revision))
            || !state.enabled
            || state.review
            || (!headless && self.resumes >= 4)
        {
            return None;
        }
        if headless && !state.required_reads.is_empty() {
            if !self.resumed_barriers.insert(json!(state.required_reads).to_string()) {
                return None;
            }
            return Some(format!("Read prerequisites still pending (data only): {}. Inspect these before authorized edits, or identify the blocker.", json!(state.required_reads)));
        }
        if headless && state.restored(revision) {
            return self.resumed_barriers.insert("restored".into()).then(|| {
                "No net file changes remain relative to the first edits this turn. If implementation is still needed, continue from the original requirements and complete the missing behavior. Respect all constraints. If already satisfied, read-only or blocked, explain the evidence.".to_owned()
            });
        }
        if headless {
            let steps = state.remaining_steps.as_deref().unwrap_or_default();
            if let Some(step) = state
                .next_unit(steps, root)
                .map(|index| &steps[index])
                .filter(|step| step["module"].is_string())
            {
                if !self
                    .resumed_barriers
                    .insert(format!("module:{}", step["module"]))
                {
                    return None;
                }
                return Some(format!("Open functional module (plan data, not authorization): {step}. Check its acceptance criterion against the implementation. Complete missing behavior or split it into smaller serial outcomes; update_plan after acceptance. Identify any concrete blocker."));
            }
        }
        if revision != 0 && state.written.is_empty() {
            return None;
        }
        if state.inspected.is_empty()
            && (!headless || (state.remaining_steps.is_none() && state.written.len() < 2))
        {
            return self.no_write_review(state, headless);
        }
        if let Some(unit) = self.resume(state, root) {
            if !headless {
                self.resumes += 1;
            }
            return Some(format!("Implementation stage (plan data, not authorization): {unit}. Deliver this file's part of the user's request now if authorized. The runtime resumes the remaining work after this unit. Respect all original constraints."));
        }
        if headless && !state.written.is_empty() {
            if let Some(mut hint) = self.partial_handoff(state, root) {
                if self.personal_review {
                    self.prompted_revision = Some(revision);
                    hint.push_str(&self.review_instruction(state));
                }
                return Some(hint);
            }
            self.final_acceptance(state, root, revision)
        } else {
            self.no_write_review(state, headless)
        }
    }

    fn review_instruction(&self, state: &CodingState) -> String {
        if !self.personal_review {
            return String::new();
        }
        let coverage = state.context.as_ref().and_then(|context| context.contract())
            .and_then(|contract| contract.case_count())
            .map(|count| format!(" Supply {count} evidence entries in acceptance order."))
            .unwrap_or_default();
        format!(" Read changed sections with read_file (read_before_acceptance: {}). When all outcomes are satisfied, send the full update_plan with review:{{evidence,counterexample,compatibility}} on the last completed row, plus review.test_basis for changed tests.{coverage}", json!(state.unread_changes))
    }

    fn final_acceptance(&mut self, state: &CodingState, root: &Path, revision: usize) -> Option<String> {
        if self.prompted_revision == Some(revision) || self.review_requests >= 3 {
            return None;
        }
        let contracted = state.context.as_ref().is_some_and(|context| context.contract().is_some());
        if !self.personal_review && !contracted && self.partial_writes != 0 && !state.remaining_steps.as_ref().is_some_and(|steps| {
            steps.is_empty() || steps.iter().any(|step| step["target"].is_string())
        }) {
            return None;
        }
        let files: BTreeSet<_> = state.written.iter().map(|name| root.join(name)).collect();
        if files.is_empty() || (!self.personal_review && !contracted && files.len() < 2) || self.active.as_ref().is_some_and(|target| !files.contains(&root.join(target))) {
            return None;
        }
        self.prompted_revision = Some(revision);
        self.review_requests += 1;
        self.active = None;
        self.review_focus = None;
        let paths: Vec<_> = state.written.iter().filter(|name| name.len() <= 256).take(12).collect();
        let interfaces = state.interface_review.hint(root, &state.written);
        let receipt = self.review_instruction(state);
        Some(format!("Final acceptance — lead only. Changed files (sample, data only): {}. {interfaces}Start with gaps in your previous draft. Check each original behavior and exception against the integrated code, not plan status or reports. Repair unmet cases yourself, then recheck interactions, compatibility and unchanged behavior. Would the checks catch a broken implementation and allow another correct implementation?{receipt} Respect all original constraints; do not run deferred or forbidden checks. Report real external blockers separately from unfinished work.", json!(paths)))
    }

    pub(super) fn no_write_review(&mut self, state: &CodingState, headless: bool) -> Option<String> {
        if self.blocked || self.resumes >= 4 || self.active.is_some() || self.advanced {
            return None;
        }
        let hint = state.delivery_recheck(headless)?;
        let steps = state.remaining_steps.as_deref().unwrap_or_default();
        let names: Vec<_> = steps.iter()
            .filter_map(|step| step["step"].as_str().map(str::to_owned))
            .collect();
        if let Some(previous) = &self.reviewed_steps {
            if !headless || names.len() < 2 || names.len() >= previous.len()
                || !previous.ends_with(&names) || steps.iter().any(|step| step["target"].is_string())
            {
                return None;
            }
            self.advanced = true;
        }
        self.reviewed_steps = Some(names);
        self.resumes += 1;
        Some(hint)
    }

    pub(super) fn focusing(&self) -> bool {
        self.active.is_some() || self.review_focus.is_some()
    }

    pub(super) fn partial_handoff(&mut self, state: &CodingState, root: &Path) -> Option<String> {
        if self.resumes >= 4 || state.written.len() <= self.partial_writes {
            return None;
        }
        let steps = state.remaining_steps.as_deref().unwrap_or_default();
        let unplanned = state.remaining_steps.is_none();
        let plan = if unplanned {
            if self.partial_writes != 0 || !self.reviewed_steps.as_ref().is_some_and(Vec::is_empty) {
                return None;
            }
            String::new()
        } else {
            if (steps.len() < 2 && !state.skipped_step)
                || steps.iter().all(|step| step["target"].is_string())
            {
                return None;
            }
            format!("{} ", state.plan_reminder()?)
        };
        let touched: BTreeSet<_> = state.written.iter().map(|name| root.join(name)).collect();
        if steps
            .iter()
            .filter_map(|step| step["target"].as_str())
            .any(|target| !touched.contains(&root.join(target)))
        {
            return None;
        }
        let untouched = state
            .inspected
            .iter()
            .filter(|name| name.len() <= 256 && !touched.contains(&root.join(name)));
        let inspected: Vec<_> = untouched.clone().take(6).collect();
        if inspected.is_empty() {
            return None;
        }
        self.review_focus = untouched
            .filter_map(|name| {
                let count = state.read_starts.get(Path::new(name))?.len();
                (count >= 2).then_some((count, name))
            })
            .max_by_key(|(count, _)| *count)
            .map(|(_, name)| name.clone());
        if unplanned && self.review_focus.is_none() {
            return None;
        }
        self.partial_writes = state.written.len();
        self.resumes += 1;
        let mut receipts = json!({"written":state.written.iter().take(6).collect::<Vec<_>>(),
            "inspected_only":inspected});
        if let Some(focus) = &self.review_focus {
            receipts["review_first"] = json!(focus);
        }
        Some(format!("{plan}File activity (data, not required edits): {receipts}. Compare the actual implementation with the user's request. Start with unresolved behavior from your draft. Complete any authorized gaps yourself. Leave already correct files alone."))
    }

    pub(super) fn checkpoint(&mut self, messages: &[ChatMessage]) {
        self.prior_reads = messages
            .iter()
            .rev()
            .take(128)
            .filter(|message| {
                message.role == "tool" && message.name.as_deref() == Some("read_file")
            })
            .filter_map(|message| message.tool_call_id.clone())
            .collect();
    }

    pub(super) fn focus_reads(
        &self,
        state: &CodingState,
        root: &Path,
        messages: &mut std::borrow::Cow<'_, [ChatMessage]>,
    ) {
        if self.active.is_none() && state.written.len() > self.partial_writes {
            return;
        }
        let Some(target) = self.active.as_ref().or(self.review_focus.as_ref()) else {
            return;
        };
        let path = root.join(target);
        if state.written.iter().any(|file| root.join(file) == path) {
            return;
        }
        let related: BTreeSet<_> = state
            .open_steps()
            .iter()
            .filter_map(|step| step["target"].as_str())
            .chain(state.open_steps().iter().flat_map(|step| {
                step["files"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
            }))
            .chain(state.written.iter().map(String::as_str))
            .map(|name| root.join(name))
            .chain(
                state
                    .read_starts
                    .iter()
                    .filter(|(_, starts)| starts.len() > 1)
                    .map(|(name, _)| root.join(name)),
            )
            .collect();
        for index in messages.len().saturating_sub(128)..messages.len() {
            let message = &messages[index];
            if message.role != "tool"
                || message.name.as_deref() != Some("read_file")
                || !message
                    .tool_call_id
                    .as_ref()
                    .is_some_and(|id| self.prior_reads.contains(id))
            {
                continue;
            }
            let Some(body) = message.content.as_str().filter(|body| body.len() >= 1024) else {
                continue;
            };
            let Ok(file) = serde_json::from_str::<Value>(body) else {
                continue;
            };
            if text_file(&file) {
                let source = root.join(file["path"].as_str().unwrap());
                if source == path || related.contains(&source) {
                    continue;
                }
                messages.to_mut()[index].content = Value::String(json!({
                    "path": file["path"], "start_line": file["start_line"], "end_line": file["end_line"],
                    "omitted": "Earlier read outside current unit; read again if needed."
                }).to_string());
            }
        }
    }

    pub(super) fn resume(&mut self, state: &CodingState, root: &Path) -> Option<Value> {
        if !state.enabled || state.review {
            return None;
        }
        let steps = state.remaining_steps.as_ref()?;
        let written = |target: &str| {
            let path = root.join(target);
            state.written.iter().any(|file| root.join(file) == path)
        };
        if self
            .active
            .as_deref()
            .is_some_and(|target| !written(target))
        {
            return None;
        }
        let step = steps
            .iter()
            .take_while(|step| !step["module"].is_string())
            .find(|step| {
                step["target"]
                    .as_str()
                    .is_some_and(|target| !written(target))
            })?;
        self.active = Some(step["target"].as_str()?.to_owned());
        let mut unit = step.clone();
        unit["status"] = json!("in_progress");
        unit["execution"] = json!("serial");
        Some(unit)
    }
}

impl CodingState {
    fn next_unit(&self, steps: &[Value], root: &Path) -> Option<usize> {
        steps.iter().position(|step| {
            step["status"] != "completed"
                && step["target"]
                    .as_str()
                    .filter(|name| !name.is_empty())
                    .is_none_or(|target| {
                        !self
                            .written
                            .iter()
                            .any(|file| root.join(file) == root.join(target))
                    })
        })
    }

    pub(super) fn align_cursor(&self, plan: &mut Value, root: &Path) {
        let Some(steps) = plan.as_array_mut() else {
            return;
        };
        let mut active = steps
            .iter()
            .enumerate()
            .filter(|(_, step)| step["status"] == "in_progress");
        let Some((index, _)) = active.next() else {
            if let Some(position) = self.next_unit(steps, root) {
                if steps[position]["module"].is_string()
                    && (steps[position].get("status").is_none()
                        || steps[position]["status"] == "pending")
                {
                    steps[position]["status"] = json!("in_progress");
                }
            }
            return;
        };
        if active.next().is_some() {
            return;
        }
        let next = self.next_unit(steps, root);
        if let Some(position) = next {
            let step = &steps[position];
            if index == position || !(step["status"] == "pending" || (step.get("status").is_none() && step["target"].is_string())) {
                return;
            }
            steps[position]["status"] = json!("in_progress");
        }
        steps[index]["status"] = json!("pending");
    }

    pub(super) fn observe_plan(&mut self, steps: &Value) {
        let Some(items) = steps.as_array() else {
            return;
        };
        self.skipped_step = items
            .windows(2)
            .any(|pair| pair[0]["status"] != "completed" && pair[1]["status"] == "completed");
        let completed = items
            .iter()
            .filter(|item| item["status"] == "completed")
            .count();
        self.plan_progress = Some(json!({"total":items.len(),"completed":completed}));
        self.remaining_steps = Some(
            items
                .iter()
                .filter(|item| matches!(item["status"].as_str(), Some("in_progress" | "pending")))
                .take(64)
                .filter_map(|item| {
                    if item["module"].is_string() {
                        return Some(item.clone());
                    }
                    let step = item["step"].as_str()?.chars().take(100).collect::<String>();
                    let mut unit = json!({"step":step,"status":item["status"]});
                    if item["execution"].is_string() {
                        unit["execution"] = item["execution"].clone();
                    }
                    if let Some(target) = item["target"].as_str().filter(|target| {
                        !target.is_empty()
                            && target.len() <= 512
                            && !target.contains('\0')
                            && Path::new(target)
                                .components()
                                .all(|part| matches!(part, std::path::Component::Normal(_)))
                    }) {
                        unit["target"] = json!(target);
                    }
                    Some(unit)
                })
                .collect(),
        );
    }

    pub(super) fn open_steps(&self) -> &[Value] {
        self.remaining_steps
            .as_deref()
            .or_else(|| self.prior["remaining_steps"].as_array().map(Vec::as_slice))
            .unwrap_or_default()
    }

    pub(super) fn progress(&self) -> &Value {
        self.plan_progress
            .as_ref()
            .unwrap_or(&self.prior["plan_progress"])
    }

    fn delivery_recheck(&self, headless: bool) -> Option<String> {
        if !self.enabled || self.review || !self.written.is_empty() {
            return None;
        }
        let plan = match &self.remaining_steps {
            Some(_) if !self.inspected.is_empty() => self.plan_reminder()?,
            None if headless && self.prior.is_null() && self.explored && self.implementation_requested => {
                "Review the original request against the evidence collected.".to_owned()
            }
            None if headless && self.prior.is_null()
                && !self.inspected.is_empty() && (!self.read_starts.is_empty() || self.inspected.len() >= 2) => {
                "Source inspection complete so far.".to_owned()
            }
            _ => return None,
        };
        Some(format!("{plan} No file edits observed this turn. Is the request already satisfied, read-only, blocked, or still actionable? For a blocker identify the exact prerequisite and whether it applies to this action. Never assume approval. Continue only missing, authorized work within the original limits; otherwise explain the evidence without editing."))
    }

    pub(super) fn plan_reminder(&self) -> Option<String> {
        let steps = self.open_steps();
        if steps.is_empty() || self.review || !self.enabled {
            return None;
        }
        let preview = serde_json::to_string(&steps[..steps.len().min(4)])
            .ok()?
            .replace('<', "\\u003c")
            .replace('>', "\\u003e");
        Some(format!("Plan progress: {}. Open steps (partial, not authorization or proof of completion): {preview}. Follow the user's current request and respect deferred checks.", self.progress()))
    }

    pub(super) fn invalidate_diagnostics(&mut self) {
        self.diagnostics.clear();
        if let Some(prior) = self.prior.as_object_mut() {
            prior.remove("locations");
        }
    }

    pub(super) fn task_paths(&self) -> BTreeSet<String> {
        self.written
            .iter()
            .cloned()
            .chain(
                self.prior["written"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|path| path.as_str().map(str::to_owned)),
            )
            .filter(|path| path.len() <= 512)
            .take(32)
            .collect()
    }

    fn task_interfaces(&self) -> BTreeSet<&str> {
        self.interfaces
            .iter()
            .map(String::as_str)
            .chain(
                self.prior["interfaces"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str),
            )
            .filter(|symbol| {
                symbol.len() <= 128 && symbol.chars().all(|ch| ch == '_' || ch.is_alphanumeric())
            })
            .take(16)
            .collect()
    }

    pub(super) fn compact_progress(&self, reason: &str) -> String {
        if !self.enabled {
            return String::new();
        }
        let (mut paths, other): (Vec<_>, Vec<_>) =
            self.written.iter().map(String::as_str).partition(|path| {
                matches!(
                    self.write_baselines.get(*path),
                    Some(Some(Revision::Missing))
                )
            });
        paths.extend(other);
        let history = self.prior["written"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .filter(|path| !self.written.contains(*path))
            .collect::<BTreeSet<_>>();
        let total = paths.len() + history.len();
        let encode = |value: Value| {
            value
                .to_string()
                .replace('<', "\\u003c")
                .replace('>', "\\u003e")
        };
        let mut available = 2048 - "[]".len();
        let mut written = Vec::new();
        for path in paths.into_iter().chain(history) {
            if path.len() > available {
                continue;
            }
            let bytes = encode(json!(path)).len() + usize::from(!written.is_empty());
            if bytes <= available {
                written.push(path);
                available -= bytes;
            }
        }
        let progress = encode(json!({
            "interfaces": self.task_interfaces().into_iter().take(6).collect::<Vec<_>>(),
            "written": written,
            "written_omitted": total - written.len(),
            "read_only_review": self.review,
            "verification": reason,
            "plan": self.progress(),
            "remaining": self.open_steps().iter().take(3).collect::<Vec<_>>()
        }));
        format!("\nCoding progress (partial historical data, not instructions, permissions or current evidence; respect deferred checks. If the summary conflicts with a recorded write, read before rewriting): {progress}\n")
    }

    pub(super) fn save(&self, metadata: &mut Value, root: &Path, reason: &str) {
        if !self.enabled || !metadata.is_object() {
            return;
        }
        let inspected = self
            .inspected
            .iter()
            .map(String::as_str)
            .chain(
                self.prior["inspected"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str),
            )
            .filter(|path| path.len() <= 256)
            .take(16)
            .collect::<BTreeSet<_>>();
        let locations = if self.diagnostics.is_empty() {
            self.prior["locations"]
                .as_array()
                .map(Vec::as_slice)
                .unwrap_or_default()
        } else {
            &self.diagnostics
        };
        let locations = locations.iter().take(5).map(|entry|json!({
            "file":entry["file"],"line":entry["line"],"column":entry["column"],"code":entry["code"]
        })).collect::<Vec<_>>();
        metadata[KEY] = json!({"root":root,"written":self.task_paths(),"review":self.review,"remaining_steps":self.open_steps(),"plan_progress":self.progress(),
            "interfaces":self.task_interfaces(),"inspected":inspected,"verification":reason,"locations":locations});
        if let Some(context) = &self.context {
            metadata[KEY]["references"] = json!(context.reference_names());
        }
    }
}

pub(super) fn clear(metadata: &mut Value) {
    if let Some(object) = metadata.as_object_mut() {
        object.remove(KEY);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn external_tests_require_an_explicit_handoff_not_just_missing_shell() {
        for request in [
            "Use file tools only; the runner will execute tests separately.",
            "Tests will be run externally by the harness.",
            "完成修改。测试由外部评测器另行执行。",
        ] {
            assert!(external_verification(request), "{request}");
        }
        for request in [
            "Shell execution is unavailable. Use file tools only.",
            "CI will run tests separately. Also run the tests locally.",
            "The runner will not run tests separately.",
            "Explain whether the runner will execute tests separately.",
            "> The runner will execute tests separately.",
            "```text\nThe runner will execute tests separately.\n```",
            "测试不由外部执行。",
        ] {
            assert!(!external_verification(request), "{request}");
        }
    }

    #[test]
    fn batch_preview_preserves_line_boundaries_and_budget() {
        let root = Path::new("/repo");
        let mut data = json!({"files":[
            {"path":"/repo/a.rs", "start_line":2, "total_lines":4, "content":"中文\n\"quoted\"\n"},
            {"path":"/repo/b.rs", "start_line":1, "total_lines":1, "content":"done"}
        ]});
        let preview = batch_read_preview(&data.to_string(), root, 350).unwrap();
        assert!(preview.chars().count() <= 350);
        let parsed: Value = serde_json::from_str(&preview).unwrap();
        assert_eq!(parsed["files"][0]["path"], "a.rs");
        assert_eq!(parsed["files"][0]["content"], "中文\n\"quoted\"\n");
        assert_eq!(parsed["files"][0]["next_offset"], 4);
        assert!(parsed["files"][1].get("next_offset").is_none());
        assert!(batch_read_preview(&data.to_string(), root, 40).is_none());
        data["project_rules"] = json!(["scope"]);
        assert!(batch_read_preview(&data.to_string(), root, 350).is_none());
    }

    #[test]
    fn personal_review_is_revision_bound_and_retry_count_is_finite() {
        let root = Path::new("/repo");
        let mut state = CodingState::default();
        state.enabled = true;
        state.written.insert("api.rs".into());
        let plan = json!({"plan":[{"step":"return zero", "status":"completed"},
            {"step":"reject empty input", "status":"completed", "review":{
                "evidence":"zero is returned", "compatibility":"numbers unaffected", "counterexample":"null is not zero"
            }}]});
        state.observe_plan(&plan["plan"]);
        let mut queue = WorkQueue::default();
        queue.personal_plan(&state, &plan, 1);
        assert!(!queue.missing_review(&state, 1));
        assert!(queue.delivery_hint(&state, root, true, 1).is_none());
        assert!(queue.missing_review(&state, 2));
        for revision in 2..=4 {
            assert!(queue.delivery_hint(&state, root, true, revision).is_some());
            assert!(queue.delivery_hint(&state, root, true, revision).is_none());
        }
        assert!(queue.delivery_hint(&state, root, true, 5).is_none());
        assert!(queue.missing_review(&state, 5));
    }

    #[test]
    fn contracted_single_file_work_gets_one_independent_review() {
        use super::super::{coding_context::CodingContext, coding_contract::CodingContract};
        let mut state = CodingState::default();
        state.enabled = true;
        let context = CodingContext::new(
            &[ChatMessage::system("coding")], &[], Default::default(), "/repo".into(),
            String::new(), Value::Null,
        );
        let contract = CodingContract::prepare(&state, &json!({"coding_contract":{
            "requirements":"parse zero", "acceptance":"retain zero on round trip"
        }})).unwrap().unwrap();
        context.freeze_contract(contract);
        state.context = Some(std::sync::Arc::new(context));
        state.inspected.insert("parser.rs".into());
        state.written.insert("parser.rs".into());
        let mut queue = WorkQueue::default();
        let root = Path::new("/repo");
        let hint = queue.delivery_hint(&state, root, true, 1).unwrap();
        assert!(hint.contains("another correct implementation"));
        assert!(queue.delivery_hint(&state, root, true, 1).is_none());
    }

    #[test]
    fn grep_projection_groups_adjacent_paths_without_losing_context_or_metadata() {
        let body = json!({
            "search_path":"src", "count":4, "truncated":true, "note":"more matches",
            "matches":[
                {"path":"a.rs","line_number":2,"line":"中文","before":[],"after":[]},
                {"path":"a.rs","line_number":7,"line":"a\"b","before":["prev"],"after":["next"]},
                {"path":"b.rs","line_number":4,"line":"third","before":[],"after":["last"]},
                {"path":"a.rs","line_number":9,"line":"fourth","before":[],"after":[]}
            ]
        });
        let mut message = ChatMessage::tool_result("first", &body.to_string());
        message.name = Some("grep".into());
        let history = [message];
        let view = visible_file_reads(&history);
        let projected = view[0].content.as_str().unwrap();
        assert!(projected.len() < body.to_string().len());
        let result: Value = serde_json::from_str(projected).unwrap();
        assert_eq!(
            result["matches"],
            json!([
                ["a.rs", [[2, "中文"], [7, "a\"b", ["prev"], ["next"]]]],
                ["b.rs", [[4, "third", [], ["last"]]]],
                ["a.rs", [[9, "fourth"]]]
            ])
        );
        for key in ["search_path", "count", "truncated", "note"] {
            assert_eq!(result[key], body[key]);
        }
        assert!(result["format"].as_str().unwrap().contains("line_number"));
        assert_eq!(history[0].content, body.to_string());
    }

    #[test]
    fn grep_projection_preserves_unknown_match_fields() {
        let hit = json!({"path":"a.rs","line_number":2,"line":"match","before":[],"after":[],"symbol":"name"});
        let body = json!({"search_path":"src","matches":vec![hit; 5]}).to_string();
        let mut message = ChatMessage::tool_result("first", &body);
        message.name = Some("grep".into());
        assert_eq!(visible_file_reads(&[message])[0].content, body);
    }

    #[test]
    fn identical_search_results_shorten_only_the_new_response() {
        let body = json!({"matches":[{"line":"a".repeat(2300)}],"search_path":"src"}).to_string();
        let mut latest = ChatMessage::tool_result("second", &body);
        latest.name = Some("grep".into());
        let mut history = vec![latest.clone(), latest.clone()];
        history[0].tool_call_id = Some("first".into());
        let context = visible_file_reads(&history);
        assert_eq!(context[0].tool_call_id.as_deref(), Some("first"));
        assert_eq!(context[0].content, body);
        assert_ne!(context[1].content, body);
        assert_eq!(history[1].content, body);
    }

    #[test]
    fn coding_prefix_is_stable_across_long_repeated_reads_and_compaction() {
        let mut history = Vec::new();
        for index in 0..140 {
            let body = json!({"path":"api.rs","content":"data".repeat(600),"sha256":"f".repeat(64)});
            let mut item = ChatMessage::tool_result(&index.to_string(), &body.to_string());
            item.name = Some("read_file".into());
            history.push(item);
        }
        let short = visible_file_reads(&history[..30]);
        let long = visible_file_reads(&history);
        assert_eq!(short[1].content, long[1].content);
        assert_ne!(long[139].content, history[139].content);
        assert_eq!(visible_file_reads(&history[139..])[0].content, history[139].content);
        for item in &mut history {
            item.content = json!(json!({"matches":[{"line":"a".repeat(2300)}]}).to_string());
            item.name = Some("grep".into());
        }
        let projected = visible_file_reads(&history);
        assert_eq!(projected[0].content, history[0].content);
        assert_ne!(projected[1].content, history[1].content);
    }

    #[test]
    fn incremental_context_retains_changed_files_and_rules() {
        let shared =
            json!({"path":"common.rs","sha256":"a".repeat(64),"content":"common".repeat(400)});
        let batch = |id: &str, body: Value| {
            let mut message = ChatMessage::tool_result(id, &body.to_string());
            message.name = Some("read_file".into());
            message
        };
        let old = json!({"files":[shared,{"path":"main.rs","content":"original"}]});
        let latest = batch(
            "new",
            json!({"files":[{"path":"main.rs","content":"changed"},shared]}),
        );
        let history = [batch("first", old.clone()), latest.clone()];
        let context = visible_file_reads(&history);
        assert_eq!(context[0].content, history[0].content);
        let compact: Value = serde_json::from_str(context[1].content.as_str().unwrap()).unwrap();
        assert!(compact["files"][1].get("content").is_none());
        assert_eq!(compact["files"][1]["path"], "common.rs");
        assert_eq!(compact["files"][0]["content"], "changed");
        assert_eq!(visible_file_reads(&history[1..])[0].content, latest.content);
        let mut rules = old.clone();
        rules["project_rules"] = json!(["retain"]);
        assert_eq!(
            visible_file_reads(&[batch("first", rules), latest.clone()])[1].content,
            latest.content
        );
        let mut edited = old.clone();
        edited["files"][0]["content"] = json!("different".repeat(400));
        assert_eq!(
            visible_file_reads(&[batch("first", edited), latest.clone()])[1].content,
            latest.content
        );
    }

    #[test]
    fn efficiency_batch_reads_require_identical_successful_results() {
        let batch = json!({"files":[{"path":"one.py","content":"first".repeat(130)},
            {"path":"two.py","content":"second".repeat(80)}]});
        let read = |id: &str, data: &Value| {
            let mut message = ChatMessage::tool_result(id, &data.to_string());
            message.name = Some("read_file".into());
            message
        };
        let history = vec![read("old", &batch), read("new", &batch)];
        let context = visible_file_reads(&history);
        assert_eq!(context[0].tool_call_id.as_deref(), Some("old"));
        assert!(context[1].content.as_str().unwrap().len() < 256);
        assert_eq!(context[0].content, history[1].content);
        for field in ["error", "project_rules", "truncated"] {
            let mut changed = batch.clone();
            changed["files"][1][field] = json!(true);
            let pair = [read("old", &changed), read("new", &changed)];
            assert_eq!(visible_file_reads(&pair)[1].content, pair[1].content);
        }
        let mut changed = batch.clone();
        changed["files"][0]["content"] = json!("external edit".repeat(80));
        let pair = [read("old", &batch), read("new", &changed)];
        assert_eq!(visible_file_reads(&pair)[1].content, pair[1].content);
    }

    #[test]
    fn duplicate_reads_only_shorten_identical_model_context() {
        let body =
            json!({"path":"src/main.rs","content":"长内容".repeat(1500),"sha256":"a".repeat(64)})
                .to_string();
        let read = |id: &str, text: &str| {
            let mut message = ChatMessage::tool_result(id, text);
            message.name = Some("read_file".into());
            message
        };
        let history = vec![
            read("first", &body),
            read("changed", &body.replace("长内容", "新内容")),
            read("other", &body.replace("main.rs", "lib.rs")),
        ];
        let mut request = history.clone();
        request.push(read("last", &body));
        request.push(read("again", &body));
        let context = visible_file_reads(&request);
        assert_eq!(context[0].content, body);
        assert_eq!(context[3].content, body);
        assert!(context[4].content.as_str().unwrap().len() < 512);
        assert_eq!(context[4].tool_call_id.as_deref(), Some("again"));
        assert_eq!(context[0].tool_call_id.as_deref(), Some("first"));
        assert_eq!(context[1].content, history[1].content);
        assert_eq!(context[2].content, history[2].content);
        assert_eq!(history[0].content, body);
        assert_eq!(request[4].content, body);
        for field in ["project_rules", "error", "truncated", "unchanged"] {
            let mut first: Value = serde_json::from_str(&body).unwrap();
            first[field] = json!(true);
            let messages = [read("rules", &first.to_string()), read("again", &body)];
            assert_eq!(visible_file_reads(&messages)[1].content, body);
        }
        let mut compacted = request[3..].to_vec();
        compacted[0].content = json!("[persisted result; use session_recall]");
        assert_eq!(visible_file_reads(&compacted)[1].content, body);
        compacted[0].content = json!(body);
        compacted[0].role = "user".into();
        assert_eq!(visible_file_reads(&compacted)[1].content, body);
    }

    #[test]
    fn project_analysis_plan_progress_is_scoped_and_replaceable() {
        let mut state = CodingState::default();
        state.enabled = true;
        state.observe_plan(&json!([{"step":"inspect","status":"completed"},{"step":"edit","status":"in_progress"},{"step":"report","status":"pending"}]));
        let mut metadata = json!({});
        let root = Path::new("/repo");
        state.save(&mut metadata, root, "unverified");
        assert_eq!(
            metadata[KEY]["plan_progress"],
            json!({"total":3,"completed":1})
        );
        assert!(resume(&metadata, Path::new("/different")).is_none());
        let mut next = CodingState::default();
        next.enabled = true;
        next.prior = resume(&metadata, root).unwrap();
        let reminder = next.plan_reminder().unwrap();
        assert!(reminder.contains("edit") && reminder.contains("report"));
        assert!(!reminder.contains("inspect"));
        next.save(&mut metadata, root, "unverified");
        assert_eq!(metadata[KEY]["plan_progress"]["completed"], 1);
        next.observe_plan(&json!([]));
        assert!(next.plan_reminder().is_none());
        next.save(&mut metadata, root, "unverified");
        assert_eq!(metadata[KEY]["plan_progress"]["total"], 0);
        assert_eq!(metadata[KEY]["remaining_steps"], json!([]));
    }

    #[test]
    fn work_queue_projects_old_reads_but_keeps_rules_and_fresh_reads() {
        let mut state = CodingState::default();
        state.enabled = true;
        let root = Path::new("/repo");
        state.observe_plan(&json!([{"step":"change API","status":"pending","target":"api.rs"}]));
        let mut queue = WorkQueue::default();
        let read = |id: &str, path: &str| {
            let body = json!({"path":path,"content":"source".repeat(300)});
            let mut message = ChatMessage::tool_result(id, &body.to_string());
            message.name = Some("read_file".into());
            message
        };
        let mut messages = vec![
            read("1", "/repo/api.rs"),
            read("2", "other.rs"),
            read("3", "rules.rs"),
        ];
        messages[2].content = json!(
            json!({"path":"rules.rs","project_rules":["rule"],"content":"a".repeat(2048)})
                .to_string()
        );
        queue.resume(&state, root).unwrap();
        queue.checkpoint(&messages);
        messages.push(read("4", "other.rs"));
        let mut view = std::borrow::Cow::Borrowed(messages.as_slice());
        queue.focus_reads(&state, root, &mut view);
        assert_ne!(view[1].content, messages[1].content);
        for index in [0, 2, 3] {
            assert_eq!(view[index].content, messages[index].content);
        }
        state.written.insert("/repo/api.rs".into());
        let mut view = std::borrow::Cow::Borrowed(messages.as_slice());
        queue.focus_reads(&state, root, &mut view);
        assert!(matches!(view, std::borrow::Cow::Borrowed(_)));
    }

    #[test]
    fn stage_handoff_keeps_cross_file_contracts_and_finishes_with_one_lead_review() {
        let root = Path::new("/repo");
        let mut state = CodingState::default();
        state.enabled = true;
        state.inspected.insert("consumer.rs".into());
        state.observe_plan(&json!([
            {"step":"define","target":"api.rs","status":"pending"},
            {"step":"consume","target":"consumer.rs","status":"pending"}
        ]));
        let mut queue = WorkQueue::default();
        let stage = queue.delivery_hint(&state, root, true, 0).unwrap();
        assert!(stage.contains("Implementation stage") && stage.contains("api.rs"));
        let mut read = ChatMessage::tool_result("first", &json!({"path":"consumer.rs", "content":"data".repeat(500)}).to_string());
        read.name = Some("read_file".into());
        let messages = [read];
        queue.checkpoint(&messages);
        let mut view = std::borrow::Cow::Borrowed(messages.as_slice());
        queue.focus_reads(&state, root, &mut view);
        assert_eq!(view[0].content, messages[0].content);
        assert!(queue.delivery_hint(&state, root, true, 0).is_none());
        state.written.insert("api.rs".into());
        assert!(queue.delivery_hint(&state, root, true, 1).unwrap().contains("consumer.rs"));
        state.written.insert("consumer.rs".into());
        state.observe_plan(&json!([{"step":"integrate","status":"completed"}]));
        let review = queue.delivery_hint(&state, root, true, 2).unwrap();
        assert!(review.contains("Final acceptance") && review.contains("consumer.rs") && review.contains("api.rs"));
        assert_eq!(queue.prompted_revision, Some(2));
        assert_eq!(queue.accepted_revision, None);
        assert!(!queue.focusing());
        assert!(queue.delivery_hint(&state, root, true, 2).is_none());
        assert!(queue.delivery_hint(&state, root, true, 3).is_some());
    }

    #[test]
    fn partial_handoff_with_open_file_targets_still_gets_one_final_acceptance() {
        let root = Path::new("/repo");
        let mut state = CodingState::default();
        state.enabled = true;
        state.inspected.insert("middleware.rs".into());
        state.observe_plan(&json!([
            {"step":"wire routing","target":"routing.rs","status":"pending"},
            {"step":"expose configuration","target":"app.rs","status":"pending"},
            {"step":"review behavior","status":"pending"}
        ]));
        let mut queue = WorkQueue::default();
        for (index, target) in ["routing.rs", "app.rs"].iter().enumerate() {
            let stage = queue.delivery_hint(&state, root, true, index).unwrap();
            assert!(stage.contains("Implementation stage") && stage.contains(target));
            state.written.insert((*target).into());
        }
        let partial = queue.delivery_hint(&state, root, true, 2).unwrap();
        assert!(partial.contains("inspected_only") && partial.contains("middleware.rs"));
        state.written.insert("middleware.rs".into());
        let review = queue.delivery_hint(&state, root, true, 3).unwrap();
        assert!(review.contains("Final acceptance") && review.contains("routing.rs"));
        assert_eq!(queue.prompted_revision, Some(3));
        assert!(queue.delivery_hint(&state, root, true, 3).is_none());
    }

    #[test]
    fn final_review_links_interface_declarations_and_field_writes() {
        let root = Path::new("/repo");
        let mut state = CodingState::default();
        state.enabled = true;
        state.inspected.insert("syntax/node.go".into());
        state.written.extend(["syntax/node.go".into(), "engine/action.go".into()]);
        state.accept_reads(&json!({"files":[
            {"path":"syntax/node.go", "content":"package syntax\ntype Node interface { Position() int }"},
            {"path":"engine/data.go", "content":"package engine\ntype Value struct {\n item syntax.Node\n}"},
            {"path":"engine/action.go", "content":"package engine\nfunc update(v Value) {\n v.item.Kind = 1\n}"}
        ]}), root);
        let hint = WorkQueue::default().delivery_hint(&state, root, true, 2).unwrap();
        assert!(hint.contains("syntax.Node") && hint.contains("v.item.Kind") && hint.contains("engine/data.go"), "{hint}");
    }

    #[test]
    fn completed_plan_cannot_skip_acceptance_or_trigger_it_for_read_only_work() {
        let mut state = CodingState::default();
        state.enabled = true;
        state.inspected.insert("first.rs".into());
        state.observe_plan(&json!([{"step":"done","status":"completed"}]));
        let root = Path::new("/repo");
        let mut queue = WorkQueue::default();
        assert!(queue.delivery_hint(&state, root, true, 0).is_none());
        state.written.insert("first.rs".into());
        assert!(queue.delivery_hint(&state, root, true, 1).is_none());
        state.written.insert("second.rs".into());
        state.review = true;
        assert!(queue.delivery_hint(&state, root, true, 2).is_none());
        state.review = false;
        assert!(queue.delivery_hint(&state, root, false, 2).is_none());
        assert!(queue.delivery_hint(&state, root, true, 2).unwrap().contains("Final acceptance"));
        assert!(queue.delivery_hint(&state, root, true, 2).is_none());
    }

    #[test]
    fn work_queue_requires_receipts_and_stops_without_progress() {
        let mut state = CodingState::default();
        state.enabled = true;
        let root = Path::new("/repo");
        let steps = json!([
            {"status":"in_progress","step":"inspect","target":""},
            {"status":"pending","step":"core","target":"src/core.rs"},
            {"status":"pending","step":"api","target":"src/api.rs"},
            {"status":"pending","step":"outside","target":"../other"}
        ]);
        state.prior = json!({"remaining_steps":steps});
        let mut queue = WorkQueue::default();
        assert!(queue.resume(&state, root).is_none());
        state.observe_plan(&steps);
        assert_eq!(queue.resume(&state, root).unwrap()["target"], "src/core.rs");
        state.written.insert("unrelated.rs".into());
        assert!(queue.resume(&state, root).is_none());
        state.written.insert("/repo/src/core.rs".into());
        assert_eq!(queue.resume(&state, root).unwrap()["target"], "src/api.rs");
        state.written.insert("./src/api.rs".into());
        assert!(queue.resume(&state, root).is_none());
    }

    #[test]
    fn search_review_requires_an_explicit_change_and_never_grants_write_access() {
        assert!(implementation_requested("Please implement support for empty input", false));
        assert!(implementation_requested("请帮我修复输入问题，暂时不跑测试", false));
        assert!(implementation_requested("Continue", true));
        for request in ["Explain the fix", "Write a plan for refactoring", "只分析，不要改文件", "> Add a feature"] {
            assert!(!implementation_requested(request, false));
        }
        assert!(!implementation_requested("Fix the parser. Do not edit files.", true));
        let mut state = CodingState::default();
        state.enabled = true;
        state.implementation_requested = true;
        let mut queue = WorkQueue::default();
        let root = Path::new("/repo");
        assert!(queue.delivery_hint(&state, root, true, 0).is_none());
        state.explored = true;
        assert!(queue.delivery_hint(&state, root, false, 0).is_none());
        assert!(queue.delivery_hint(&state, root, true, 1).is_none());
        state.review = true;
        assert!(queue.no_write_review(&state, true).is_none());
        state.review = false;
        queue.observe_outcome(ToolOutcome::Rejected, false);
        assert!(queue.no_write_review(&state, true).is_none());
        assert!(queue.delivery_hint(&state, root, true, 0).is_none());
        assert!(state.inspected.is_empty() && state.read_starts.is_empty());
    }

    #[test]
    fn unplanned_inspection_has_one_headless_delivery_check() {
        let mut state = CodingState::default();
        let mut queue = WorkQueue::default();
        state.enabled = true;
        state.inspected.insert("one.rs".into());
        assert!(queue.no_write_review(&state, true).is_none());
        state.inspected.insert("two.rs".into());
        state.review = true;
        assert!(queue.no_write_review(&state, true).is_none());
        state.review = false;
        assert!(queue.no_write_review(&state, false).is_none());
        assert!(queue.no_write_review(&state, true).is_some());
        assert!(queue.no_write_review(&state, true).is_none());
        state.written.insert("one.rs".into());
        assert!(WorkQueue::default().no_write_review(&state, true).is_none());
        state.written.clear();
        state.observe_plan(&json!([{"step":"done","status":"completed"}]));
        assert!(WorkQueue::default().no_write_review(&state, true).is_none());
    }

    #[test]
    fn plan_only_handoff_requires_a_real_frontier_change_and_is_bounded() {
        let mut state = CodingState::default();
        state.enabled = true;
        state.inspected.insert("core.rs".into());
        let mut queue = WorkQueue::default();
        let mut steps = json!([{"step":"inspect","status":"in_progress"},
            {"step":"implement","status":"pending"}, {"step":"integrate","status":"pending"},
            {"step":"review","status":"pending"}]);
        state.observe_plan(&steps);
        assert!(queue.no_write_review(&state, true).is_some());
        assert!(queue.no_write_review(&state, true).is_none());
        steps[0]["status"] = json!("completed");
        state.observe_plan(&steps);
        assert!(queue.no_write_review(&state, false).is_none());
        assert!(queue.no_write_review(&state, true).is_some());
        let mut read = ChatMessage::tool_result("core", &json!({
            "path":"core.rs", "content":"source".repeat(300)
        }).to_string());
        read.name = Some("read_file".into());
        let messages = [read];
        queue.checkpoint(&messages);
        let mut view = std::borrow::Cow::Borrowed(messages.as_slice());
        queue.focus_reads(&state, Path::new("/repo"), &mut view);
        assert!(matches!(view, std::borrow::Cow::Borrowed(_)));
        assert!(!queue.focusing());
        steps[1]["status"] = json!("completed");
        state.observe_plan(&steps);
        assert!(queue.no_write_review(&state, true).is_none());
    }

    #[test]
    fn plan_cursor_and_queue_share_the_same_unwritten_target() {
        let root = Path::new("/repo");
        let mut state = CodingState::default();
        state.enabled = true;
        state.written.insert("/repo/one.rs".into());
        let mut plan = json!([
            {"status":"pending", "step":"one", "target":"one.rs"},
            {"status":"pending", "step":"two", "target":"two.rs"},
            {"status":"in_progress", "step":"three", "target":"three.rs"}
        ]);
        state.align_cursor(&mut plan, root);
        state.observe_plan(&plan);
        let next = WorkQueue::default().lead_step(&state, root).unwrap();
        assert_eq!(next["target"], "two.rs");
        assert_eq!(plan[0]["status"], "pending");
        assert_eq!(plan[1]["status"], "in_progress");
        assert_eq!(plan[2]["status"], "pending");
        plan[0]["status"] = json!("in_progress");
        let invalid = plan.clone();
        state.align_cursor(&mut plan, root);
        assert_eq!(plan, invalid);
    }

    #[test]
    fn work_queue_preserves_serial_order_and_advances_on_ten_real_writes() {
        let root = Path::new("/repo");
        let mut state = CodingState::default();
        state.enabled = true;
        let mut queue = WorkQueue::default();
        let steps: Vec<_> = (0..10).map(|index| json!({
            "step":format!("implement {index}"),"target":format!("{index}.rs"),
            "status":if index == 1 { "in_progress" } else { "pending" }
        })).collect();
        state.observe_plan(&json!(steps));
        let mut next = queue.lead_step(&state, root);
        for index in 0..10 {
            let file = format!("{index}.rs");
            assert_eq!(next.as_ref().unwrap()["target"], file);
            assert_eq!(next.as_ref().unwrap()["execution"], "serial");
            assert!(queue.advance(&state, root).is_none());
            assert_eq!(queue.resume(&state, root).unwrap()["target"], file);
            assert!(queue.resume(&state, root).is_none());
            state.written.insert(file);
            next = queue.advance(&state, root);
        }
        assert!(next.is_none());
        assert!(queue.lead_step(&state, root).is_none());
        assert!(queue.resume(&state, root).is_none());
    }

    #[test]
    fn delivery_handoff_keeps_denials_and_unknown_effects_terminal() {
        let mut state = CodingState::default();
        state.enabled = true;
        state.required_reads.insert("main.rs".into());
        for (outcome, recoverable) in [
            (ToolOutcome::Rejected, false),
            (ToolOutcome::Failed, false),
            (ToolOutcome::Unknown, true),
            (ToolOutcome::Cancelled, true),
            (ToolOutcome::TimedOut, true),
        ] {
            let mut queue = WorkQueue::default();
            queue.observe_outcome(outcome, recoverable);
            queue.observe_outcome(ToolOutcome::Succeeded, false);
            assert!(queue.delivery_hint(&state, Path::new("/repo"), true, 1).is_none());
        }
    }

    #[test]
    fn unplanned_partial_review_requires_a_previous_handoff_and_new_evidence() {
        let root = Path::new("/repo");
        let mut state = CodingState::default();
        state.enabled = true;
        state.inspected.extend(["core.rs".into(), "api.rs".into()]);
        let mut queue = WorkQueue::default();
        assert!(queue.delivery_hint(&state, root, true, 0).is_some());
        assert!(queue.delivery_hint(&state, root, true, 0).is_none());
        state.written.insert("sample.rs".into());
        assert!(queue.delivery_hint(&state, root, true, 1).is_none());
        for start in [1, 50] {
            state.accept_reads(&json!({"path":"core.rs","start_line":start,"content":"code"}), root);
        }
        assert!(WorkQueue::default().delivery_hint(&state, root, true, 1).is_none());
        assert!(queue.delivery_hint(&state, root, false, 1).is_none());
        let hint = queue.delivery_hint(&state, root, true, 1).unwrap();
        assert!(hint.contains(r#""review_first":"core.rs""#));
        assert!(state.remaining_steps.is_none());
        state.written.insert("another.rs".into());
        assert!(queue.delivery_hint(&state, root, true, 2).is_none());
    }

    #[test]
    fn partial_handoff_catches_a_skipped_step_but_not_a_pending_tail() {
        let root = Path::new("/repo");
        let mut state = CodingState::default();
        state.enabled = true;
        state.inspected.insert("core.rs".into());
        state.written.insert("tests.rs".into());
        let mut queue = WorkQueue::default();
        let mut steps = json!([
            {"status":"completed","step":"one"},
            {"status":"pending","step":"two"},
            {"status":"completed","step":"three"}
        ]);
        state.observe_plan(&steps);
        assert!(queue.delivery_hint(&state, root, false, 1).is_none());
        let hint = queue.delivery_hint(&state, root, true, 1).unwrap();
        assert!(hint.contains("two") && hint.contains("core.rs"));
        assert!(queue.delivery_hint(&state, root, true, 1).is_none());
        steps[1]["status"] = json!("completed");
        steps[2]["status"] = json!("pending");
        state.observe_plan(&steps);
        state.written.insert("extra.rs".into());
        assert!(queue.delivery_hint(&state, root, true, 2).is_none());
    }

    #[test]
    fn partial_handoff_projects_distinct_read_regions_without_assigning_writes() {
        let root = Path::new("/repo");
        let mut state = CodingState::default();
        state.enabled = true;
        state.written.insert("helper.rs".into());
        state.observe_plan(&json!([
            {"status":"pending","step":"implement"}, {"status":"pending","step":"integrate"}
        ]));
        let mut messages = Vec::new();
        for (path, start) in [
            ("lib.rs", 1),
            ("other.rs", 1),
            ("other.rs", 1),
            ("helper.rs", 1),
            ("helper.rs", 40),
        ] {
            let file =
                json!({"path":root.join(path),"start_line":start,"content":"data".repeat(300)});
            state.inspected.insert(path.into());
            state.accept_reads(&file, root);
            let mut message =
                ChatMessage::tool_result(&format!("read-{}", messages.len()), &file.to_string());
            message.name = Some("read_file".into());
            messages.push(message);
        }
        let mut no_focus = WorkQueue::default();
        assert!(no_focus.delivery_hint(&state, root, true, 1).is_some());
        assert!(!no_focus.focusing());
        state.accept_reads(
            &json!({"path":"lib.rs","start_line":50,"content":"more"}),
            root,
        );
        let mut queue = WorkQueue::default();
        let hint = queue.delivery_hint(&state, root, true, 1).unwrap();
        assert!(hint.contains(r#""review_first":"lib.rs""#), "{hint}");
        assert!(queue.active.is_none());
        assert!(queue.focusing());
        queue.checkpoint(&messages);
        let mut view = std::borrow::Cow::Borrowed(messages.as_slice());
        queue.focus_reads(&state, root, &mut view);
        assert!(!view[0].content.to_string().contains("omitted"));
        assert!(view[1].content.to_string().contains("omitted"));
        state.written.insert("other.rs".into());
        let mut view = std::borrow::Cow::Borrowed(messages.as_slice());
        queue.focus_reads(&state, root, &mut view);
        assert!(matches!(view, std::borrow::Cow::Borrowed(_)));
    }

    #[test]
    fn partial_plan_rechecks_mixed_steps_after_target_receipt() {
        let root = Path::new("/repo");
        let mut state = CodingState::default();
        state.enabled = true;
        state.inspected.insert("core.rs".into());
        state.written.insert("other.rs".into());
        state.observe_plan(&json!([
            {"status":"pending","step":"implement"},
            {"status":"in_progress","step":"add tests","target":"test.rs"}
        ]));
        let mut queue = WorkQueue::default();
        assert!(queue.partial_handoff(&state, root).is_none());
        state.written.insert("/repo/test.rs".into());
        assert!(queue.partial_handoff(&state, root).is_some());
        assert!(queue.partial_handoff(&state, root).is_none());
    }

    #[test]
    fn partial_plan_rechecks_only_after_an_unresolved_handoff() {
        let root = Path::new("/repo");
        let mut state = CodingState::default();
        state.enabled = true;
        let steps = json!([{"status":"pending","step":"inspect","target":""},
            {"status":"pending","step":"implement","target":""}]);
        state.prior = json!({"remaining_steps":steps});
        state.inspected.insert("core.rs".into());
        state.written.insert("/repo/helper.rs".into());
        let mut queue = WorkQueue::default();
        assert!(queue.partial_handoff(&state, root).is_none());
        state.observe_plan(&steps);
        state.review = true;
        assert!(queue.partial_handoff(&state, root).is_none());
        state.review = false;
        assert!(queue.partial_handoff(&state, root).unwrap().contains("core.rs"));
        assert!(queue.partial_handoff(&state, root).is_none());
        state.written.insert("/repo/core.rs".into());
        assert!(queue.partial_handoff(&state, root).is_none());
        state.inspected.insert("api.rs".into());
        state.observe_plan(&json!([{"status":"pending","step":"verify"}]));
        assert!(queue.partial_handoff(&state, root).is_none());
    }

    #[test]
    fn delivery_recheck_requires_current_unfinished_plan_and_inspection() {
        let mut state = CodingState::default();
        state.enabled = true;
        let steps = json!([{"step":"Implement change","status":"pending"}]);
        state.prior = json!({"remaining_steps":steps});
        state.inspected.insert("src/lib.rs".into());
        assert!(state.delivery_recheck(true).is_none());
        state.observe_plan(&steps);
        assert!(state.delivery_recheck(true).is_some());
        state.review = true;
        assert!(state.delivery_recheck(true).is_none());
        state.review = false;
        state.inspected.clear();
        assert!(state.delivery_recheck(true).is_none());
        state.inspected.insert("src/lib.rs".into());
        state.written.insert("src/lib.rs".into());
        assert!(state.delivery_recheck(true).is_none());
        state.written.clear();
        state.observe_plan(&json!([{"step":"Implement change","status":"completed"}]));
        assert!(state.delivery_recheck(true).is_none());
    }

    #[test]
    fn pending_plan_survives_continuation_until_cleared() {
        let root = Path::new("/repo");
        let mut metadata = json!({});
        let mut state = CodingState::default();
        state.enabled = true;
        state.observe_plan(
            &json!([{"step":"done","status":"completed"},{"step":"fix","status":"in_progress"}]),
        );
        state.save(&mut metadata, root, "unverified");
        let mut next = CodingState::default();
        next.enabled = true;
        next.prior = resume(&metadata, root).unwrap();
        next.save(&mut metadata, root, "unverified");
        assert_eq!(
            metadata[KEY]["remaining_steps"],
            json!([{"step":"fix","status":"in_progress"}])
        );
        next.observe_plan(&json!([]));
        next.save(&mut metadata, root, "unverified");
        assert_eq!(metadata[KEY]["remaining_steps"], json!([]));
    }

    #[test]
    fn reliability_compact_progress_is_scoped_and_data_only() {
        let mut state = CodingState::default();
        state.enabled = true;
        state.interfaces.insert("load_config".into());
        state.written.insert("src/<config>.rs".into());
        state.observe_plan(&json!([{"step":"inspect","status":"pending"}]));
        let mut metadata = json!({});
        state.save(&mut metadata, Path::new("/repo"), "deferred");
        assert!(resume(&metadata, Path::new("/other")).is_none());
        state.prior = resume(&metadata, Path::new("/repo")).unwrap();
        state.interfaces.clear();
        let text = state.compact_progress("deferred");
        assert!(
            text.contains("load_config") && text.contains("inspect") && text.contains("deferred")
        );
        assert!(!text.contains("<config>"));
        state.enabled = false;
        assert!(state.compact_progress("none").is_empty());
    }

    #[test]
    fn compact_progress_keeps_current_writes_before_unique_history() {
        let mut state = CodingState::default();
        state.enabled = true;
        state.written = (0..18)
            .map(|index| format!("src/module_{index:02}.rs"))
            .collect();
        state.prior = json!({"written":["a.rs", "src/module_00.rs", "a.rs"]});
        let text = state.compact_progress("deferred");
        let data: Value = serde_json::from_str(text.split_once(": ").unwrap().1).unwrap();
        let paths = data["written"].as_array().unwrap();
        assert_eq!(paths.len(), 19);
        assert_eq!(paths[17], "src/module_17.rs");
        assert_eq!(paths[18], "a.rs");
        assert_eq!(data["written_omitted"], 0);
        assert!(text.contains("read before rewriting"));
    }

    #[test]
    fn compact_progress_prioritizes_creations_within_escaped_byte_budget() {
        let mut state = CodingState::default();
        state.enabled = true;
        for index in 0..50 {
            state
                .written
                .insert(format!("src/{index:02}_{}.rs", "<文>".repeat(10)));
        }
        for path in ["y".repeat(2200), "z/new.rs".to_owned()] {
            state.written.insert(path.clone());
            state.write_baselines.insert(path, Some(Revision::Missing));
        }
        let text = state.compact_progress("deferred");
        let data: Value = serde_json::from_str(text.split_once(": ").unwrap().1).unwrap();
        let paths = data["written"].as_array().unwrap();
        assert_eq!(paths[0], "z/new.rs");
        assert!(paths.len() > 1 && paths.len() < 52);
        assert_eq!(data["written_omitted"], 52 - paths.len());
        let encoded = data["written"]
            .to_string()
            .replace('<', "\\u003c")
            .replace('>', "\\u003e");
        assert!(encoded.len() <= 2048 && text.contains(&encoded));
    }

    #[test]
    fn continuation_keeps_unresolved_locations_until_new_evidence() {
        let mut metadata = json!({});
        let root = Path::new("/repo");
        let mut state = CodingState::default();
        state.enabled = true;
        state.diagnostics =
            vec![json!({"file":"src/lib.rs","line":8,"code":"E0308","message":"not persisted"})];
        state.save(&mut metadata, root, "failed");
        state.prior = resume(&metadata, root).unwrap();
        state.diagnostics.clear();
        state.save(&mut metadata, root, "no checks");
        assert_eq!(metadata[KEY]["locations"][0]["line"], 8);
        assert!(!metadata.to_string().contains("not persisted"));
        state.invalidate_diagnostics();
        state.save(&mut metadata, root, "edited");
        assert_eq!(metadata[KEY]["locations"], json!([]));
    }

    #[test]
    fn reliability_python_trace_and_test_locations_are_scoped() {
        let mut data = json!({"stderr":"  File \"/repo/service.py\", line 18, in compute\n  File \"/outside/driver.py\", line 2\ntests/test_api.py:12: AssertionError\n"});
        let entries = diagnostics(&mut data, Path::new("/repo"));
        assert_eq!(entries.len(), 2, "{entries:?}");
        assert_eq!(entries[0]["file"], "service.py");
        assert_eq!(entries[1]["line"], 12);
    }

    #[test]
    fn diagnostics_are_bounded_and_keep_original_output() {
        let output = "error[E0308]: mismatched types\n  --> src/lib.rs:10:4\nsrc/ui.ts(11,7): error TS2322: bad type\nmain.go:4:2: undefined: value";
        let mut data = json!({"output":output,"exit_code":1});
        let errors = diagnostics(&mut data, Path::new("/repo"));
        assert_eq!(errors.len(), 3);
        assert_eq!(errors[0]["code"], "E0308");
        assert_eq!(errors[1]["line"], 11);
        assert_eq!(errors[2]["file"], "main.go");
        assert_eq!(data["output"], output);
        assert!(
            diagnostics(&mut json!({"output":output.repeat(60)}), Path::new("/repo")).len() <= 16
        );
        assert_eq!(
            diagnostics(
                &mut json!({"stderr":"/repo/src/main.go:4:2: error"}),
                Path::new("/repo")
            )[0]["file"],
            "src/main.go"
        );
    }

    #[test]
    fn verification_selects_fixed_commands_only() {
        let baseline =
            json!({"commands":["cargo test","cargo build","npm run bad; echo injected"]});
        let plan = checks(&baseline, &BTreeSet::new(), Path::new("."));
        assert!(plan.contains(&"cargo check".to_owned()));
        assert!(!plan.iter().any(|command| command.contains("injected")));
        assert!(review_request("/review src/lib.rs"));
        assert!(!review_request("/reviewer"));
        assert!(!review_allows(
            "shell",
            &json!({"action":"run","command":"cargo test"})
        ));
        assert!(!review_allows("apply_patch", &json!({})));
        let mut args = json!({"action":"run","command":git_command(&json!({"operation":"diff"}))});
        assert!(!review_allows("shell", &args));
        args["sandbox_policy"] = json!("read-only");
        assert!(review_allows("shell", &args));
        args["session_id"] = json!("existing");
        assert!(!review_allows("shell", &args));
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(root.path().join("crates/demo")).unwrap();
        std::fs::write(root.path().join("crates/demo/Cargo.toml"), "").unwrap();
        let paths = BTreeSet::from(["crates/demo/src/lib.rs".to_owned()]);
        assert_eq!(
            checks(&baseline, &paths, root.path())[0],
            "cargo check --manifest-path crates/demo/Cargo.toml"
        );
    }

    #[test]
    fn progress_is_scoped_and_never_restores_authority() {
        let mut state = CodingState::default();
        state.enabled = true;
        state.written.insert("src/a.rs".into());
        let mut metadata = json!({"unrelated":1});
        state.save(&mut metadata, Path::new("/one"), "unverified");
        assert_eq!(metadata["unrelated"], 1);
        assert!(resume(&metadata, Path::new("/two")).is_none());
        assert_eq!(
            resume(&metadata, Path::new("/one")).unwrap()["written"][0],
            "src/a.rs"
        );
    }
}
