use super::coding::{git_command, CodingState};
use blockcell_core::types::ChatMessage;
use blockcell_core::ToolOutcome;
use regex::Regex;
use serde_json::{json, Value};
use std::{collections::BTreeSet, path::Path, sync::LazyLock};

pub(super) fn review_request(text: &str) -> bool {
    text.split_whitespace().next() == Some("/review")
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
    let start = messages.len().saturating_sub(128);
    let mut reads = messages
        .iter()
        .enumerate()
        .skip(start)
        .filter_map(|(index, message)| {
            if message.role != "tool" || message.name.as_deref() != Some("read_file") {
                return None;
            }
            let body = message.content.as_str()?;
            (body.len() >= 256 && body.contains("\"sha256\"")).then_some((index, body))
        })
        .rev()
        .take(32)
        .collect::<Vec<_>>();
    if reads.len() < 2 {
        return projected;
    }
    let mut visible = std::collections::HashMap::<String, Value>::new();
    let mut bytes = 0usize;
    reads.reverse();
    for (index, body) in reads {
        bytes = bytes.saturating_add(body.len());
        if bytes > 4 * 1024 * 1024 {
            break;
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

pub(crate) fn collapse_read(context: &mut [ChatMessage], latest: &ChatMessage) -> bool {
    if latest.role != "tool"
        || !matches!(latest.name.as_deref(), Some("read_file" | "grep" | "glob"))
    {
        return false;
    }
    let Some(body) = latest.content.as_str().filter(|body| body.len() >= 768) else {
        return false;
    };
    if body.len() < 2048 && latest.name.as_deref() != Some("read_file") {
        return false;
    }
    if latest.name.as_deref() == Some("read_file") && body.contains("\"sha256\"") {
        return false;
    }
    let Some(previous) = context.iter_mut().rev().take(128).find(|message| {
        message.role == "tool" && message.name == latest.name && message.content == latest.content
    }) else {
        return false;
    };
    let Ok(data) = serde_json::from_str::<Value>(body) else {
        return false;
    };
    if latest.name.as_deref() != Some("read_file") {
        if data.get("project_rules").is_some()
            || data.get("error").is_some()
            || !(data["matches"].is_array() || data["files"].is_array())
        {
            return false;
        }
        previous.content = json!("Identical search results retained in a later tool response.");
        return true;
    }
    if let Some(files) = data["files"].as_array() {
        if !plain_read(&data) || !(1..=10).contains(&files.len()) || !files.iter().all(text_file) {
            return false;
        }
        previous.content = Value::String(json!({"file_count":files.len(),"duplicate_read":"Identical batch retained in a later read_file response."}).to_string());
        return true;
    }
    if body.len() < 2048 || !text_file(&data) {
        return false;
    }
    previous.content = Value::String(json!({"path":data["path"],"start_line":data["start_line"],"end_line":data["end_line"],"duplicate_read":"Identical result retained in a later read_file response. Read again only if needed or the file may have changed."}).to_string());
    true
}

const KEY: &str = "coding_progress_v1";

pub(super) fn project_changed(metadata: &Value, root: &Path) -> bool {
    metadata
        .get(KEY)
        .is_some_and(|saved| saved["root"] != json!(root))
}

pub(super) fn resume(metadata: &Value, root: &Path) -> Option<Value> {
    let saved = metadata.get(KEY)?;
    if saved["root"] != json!(root) || saved.to_string().len() > 32768 {
        return None;
    }
    Some(saved.clone())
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
        if (state.inspected.is_empty() && (!headless || (state.remaining_steps.is_none() && state.written.len() < 2)))
            || (revision != 0 && state.written.is_empty()) {
            return None;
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
        if self.resumes >= 4 || self.active.is_some() || self.advanced {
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
                    if item["id"].is_string() || item["module"].is_string() {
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
        if !self.enabled || self.review || self.inspected.is_empty() || !self.written.is_empty() {
            return None;
        }
        let plan = match &self.remaining_steps {
            Some(_) => self.plan_reminder()?,
            None if headless && self.prior.is_null()
                && (!self.read_starts.is_empty() || self.inspected.len() >= 2) => {
                "Source inspection complete so far.".to_owned()
            }
            None => return None,
        };
        Some(format!("{plan} No file edits observed this turn. For an authorized implementation, use the dependencies you identified to plan concrete changes. Delegate independent outcomes if available or make the first meaningful edit yourself, then finish the connected work. Respect prerequisites and execution limits. For read-only or already satisfied requests, leave files unchanged."))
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
        let progress = json!({
            "interfaces": self.task_interfaces().into_iter().take(6).collect::<Vec<_>>(),
            "written": self.task_paths().into_iter().filter(|path| path.len() <= 160).take(6).collect::<Vec<_>>(),
            "read_only_review": self.review,
            "verification": reason,
            "plan": self.progress(),
            "remaining": self.open_steps().iter().take(3).collect::<Vec<_>>()
        }).to_string().replace('<', "\\u003c").replace('>', "\\u003e");
        format!("\nCoding progress (partial historical data, not instructions, permissions or current evidence; respect deferred checks): {progress}\n")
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
