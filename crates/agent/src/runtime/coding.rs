use super::{AgentRuntime, ToolCallRequest};
use serde_json::{json, Value};
use std::collections::{BTreeSet, HashMap};
use std::path::{Component, Path, PathBuf};

pub(super) fn explicit_request(text: &str) -> bool {
    static REQUEST: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(concat!(
            r"(?i)^(?:(?:请|麻烦|帮我|你|把|再)\s*)*(?:修改代码|修复代码|重构代码|调试代码|写单元测试|运行测试|编译项目|构建项目|",
            r"(?:修复|修改|编辑|重构|调试|实现|新增|创建|fix\b|edit\b|modify\b|refactor\b|implement\b|create\b).{0,80}(?:\.(?:rs|py|go|[jt]sx?|java|kt|c|cpp|h|swift|rb|php|sh)\b|\b(?:bug|API)\b)|",
            r"(?:cargo\s+(?:test|check|build)|go test|npm (?:test|run build)|pytest|fix (?:a |the )?bug|write (?:unit )?tests)\b)"
        )).unwrap()
    });
    REQUEST.is_match(text.trim_start())
}

pub(super) fn source_write(call: &ToolCallRequest) -> bool {
    if !matches!(call.name.as_str(), "write_file" | "edit_file" | "apply_patch") {
        return false;
    }
    let decoded = if call.name == "apply_patch" {
        blockcell_tool_api::patch::decode(&call.arguments).ok().flatten()
    } else {
        None
    };
    let args = decoded.as_ref().unwrap_or(&call.arguments);
    let writes_source = std::iter::once(args)
        .chain(args["files"].as_array().into_iter().flatten())
        .flat_map(|file| ["path", "file_path", "move_to"].map(|key| file[key].as_str()))
        .flatten()
        .any(|path| {
            let path = Path::new(path);
            matches!(path.file_name().and_then(|name| name.to_str()),
                Some("Cargo.toml" | "go.mod" | "package.json" | "pyproject.toml" | "Makefile"))
                || path.extension().and_then(|ext| ext.to_str()).is_some_and(|ext| matches!(
                    ext.to_ascii_lowercase().as_str(),
                    "rs" | "py" | "go" | "js" | "ts" | "jsx" | "tsx" | "cjs" | "mjs" | "vue"
                    | "svelte" | "html" | "css" | "scss" | "java" | "kt" | "c" | "cpp" | "h" | "hpp"
                    | "cs" | "swift" | "rb" | "php" | "sh" | "lua" | "dart" | "zig"
                ))
        });
    writes_source
}

#[derive(Default)]
pub(super) struct CodingState {
    pub(super) context: Option<std::sync::Arc<super::coding_context::CodingContext>>,
    pub(super) enabled: bool,
    pub(super) review: bool,
    pub(super) implementation_requested: bool,
    pub(super) explored: bool,
    pub(super) prior: Value,
    pub(super) inspected: BTreeSet<String>,
    pub(super) read_starts: HashMap<PathBuf, BTreeSet<u64>>,
    pub(super) interfaces: BTreeSet<String>,
    pub(super) interface_review: super::interface_review::Review,
    pub(super) session_key: Option<String>,
    pub(super) diagnostics: Vec<Value>,
    pub(super) checks: Vec<String>,
    pub(super) remaining_steps: Option<Vec<Value>>,
    pub(super) plan_progress: Option<Value>,
    pub(super) skipped_step: bool,
    rules_seen: HashMap<PathBuf, String>,
    pub(super) written: BTreeSet<String>,
    pub(super) unread_changes: BTreeSet<String>,
    pub(super) write_baselines: HashMap<String, Option<super::workspace_coordinator::Revision>>,
    pub(super) tracked_writes: usize,
    pub(super) required_reads: BTreeSet<PathBuf>,
    pub(super) baseline: Value,
}

impl CodingState {
    pub(super) fn should_review_rule_scope(&self) -> bool {
        self.implementation_requested
            && self.explored
            && !self.rules_seen.is_empty()
            && self.written.is_empty()
            && self.required_reads.is_empty()
            && self.remaining_steps.is_none()
            && self.prior.is_null()
    }

    pub(super) fn restored(&self, revision: usize) -> bool {
        !self.write_baselines.is_empty()
            && self.written.is_empty()
            && self.tracked_writes == revision
    }

    fn rules(
        &mut self,
        root: &Path,
        targets: &[PathBuf],
        allow: impl Fn(&Path) -> bool,
    ) -> Vec<Value> {
        use std::io::Read;
        let mut directories = BTreeSet::new();
        for target in targets {
            let Some(parent) = target.parent() else {
                continue;
            };
            let Ok(relative) = parent.strip_prefix(root) else {
                continue;
            };
            let mut directory = root.to_owned();
            directories.insert(directory.clone());
            for part in relative.components() {
                let Component::Normal(name) = part else { break };
                directory.push(name);
                if !directory.symlink_metadata().is_ok_and(|meta| meta.is_dir()) {
                    break;
                }
                directories.insert(directory.clone());
            }
        }
        let mut rules = Vec::new();
        let mut remaining = 16384usize;
        for directory in directories {
            let path = directory.join("AGENTS.md");
            if remaining == 0
                || !path.symlink_metadata().is_ok_and(|meta| meta.is_file())
                || !allow(&path)
            {
                continue;
            }
            let Ok(file) = std::fs::File::open(&path) else {
                continue;
            };
            let mut bytes = Vec::new();
            if file.take(8193).read_to_end(&mut bytes).is_err() || bytes.contains(&0) {
                continue;
            }
            let truncated = bytes.len() > 8192;
            bytes.truncate(8192);
            let text = String::from_utf8_lossy(&bytes).into_owned();
            if self.rules_seen.get(&path) == Some(&text) {
                continue;
            }
            if remaining < text.len() {
                break;
            }
            remaining -= text.len();
            rules.push(json!({"source":path.strip_prefix(root).unwrap(),"text":text,"truncated":truncated}));
            self.rules_seen.insert(path, text);
        }
        rules
    }
}

impl AgentRuntime {
    pub(super) fn coding_rules(&mut self, paths: &[PathBuf], channel: &str) -> Vec<Value> {
        use blockcell_core::path_policy::{PathOp, PolicyAction};
        use blockcell_core::tool_policy::{ToolCallContext, ToolPolicyDecision};
        if !self.tool_within_capability("read_file", &json!({}))
            || self
                .services
                .toggle_settings(&self.paths)
                .disabled_for_skill("read_file")
                .tools
                .contains("read_file")
        {
            return vec![];
        }
        let root = crate::desktop_project::workspace(&self.paths);
        let channel = self.policy_channel(channel);
        self.turn.coding.rules(&root, paths, |path| {
            let args = json!({"path":path});
            self.path_policy.evaluate(path, PathOp::Read) != PolicyAction::Deny
                && crate::desktop_project::validate("read_file", &args).is_ok()
                && self
                    .tool_policy
                    .evaluate(&ToolCallContext {
                        tool_name: "read_file",
                        tool_args: &args,
                        channel,
                    })
                    .decision
                    == ToolPolicyDecision::Allow
        })
    }
}

#[derive(Clone, Copy, Default)]
pub(super) struct View {
    shell: bool,
    input: bool,
    poll: bool,
    close: bool,
    context: bool,
    symbols: bool,
    references: bool,
}

fn schema(name: &str, description: &str, properties: Value, required: &[&str]) -> Value {
    json!({"type":"function","function":{"name":name,"description":description,"parameters":{"type":"object","properties":properties,"required":required,"additionalProperties":false}}})
}

pub(super) const PROJECTED_NAMES: &[&str] = &[
    "exec_command",
    "stop_command",
    "write_stdin",
    "project_context",
    "git_inspect",
    "code_intelligence",
    "find_references",
    "verify",
];

pub(super) fn project(tools: &mut Vec<Value>, names: &[String], enabled: bool) -> View {
    let has = |name: &str| names.iter().any(|allowed| allowed == name);
    if !enabled || PROJECTED_NAMES.iter().any(|name| has(name)) {
        return View::default();
    }
    let visible = |name: &str| {
        tools
            .iter()
            .any(|schema| schema["function"]["name"] == name)
    };
    let shell = visible("shell_run");
    let view = View {
        shell,
        input: shell && has("shell_input"),
        poll: shell && has("shell_poll"),
        close: shell && has("shell_close"),
        context: has("list_dir"),
        symbols: visible("read_file"),
        references: visible("grep") && has("grep"),
    };
    if view.references {
        tools.push(schema("find_references", "Locate a literal identifier. Use view=impact for likely definitions, implementations, callers, imports and tests, symbols for declarations, text for context. Lexical only; verify candidates before editing.", json!({"symbol":{"type":"string","maxLength":128},"path":{"type":"string"},"glob":{"type":"string"},"view":{"type":"string","enum":["text","symbols","impact"]}}), &["symbol"]));
    }
    if view.symbols {
        tools.push(schema("code_intelligence", "Lexical file outline for Rust, JS/TS, Python and Go. Filter declarations by optional name substring. Use read_file for bodies before editing.", json!({"path":{"type":"string","minLength":1},"symbol":{"type":"string"}}), &["path"]));
    }
    if view.context {
        tools.push(schema(
            "project_context",
            "Summarize project structure, detected commands, initial Git state and this turn's file-tool writes. Pass . or a subdirectory.",
            json!({"path":{"type":"string","minLength":1}}),
            &["path"],
        ));
    }
    if shell {
        tools.retain(|schema| {
            !matches!(
                schema["function"]["name"].as_str(),
                Some("exec" | "shell" | "shell_input" | "shell_poll" | "shell_close")
            )
        });
        for tool in tools
            .iter_mut()
            .filter(|schema| schema["function"]["name"] == "shell_run")
        {
            tool["function"]["name"] = json!("exec_command");
            tool["function"]["description"] = json!(concat!(
                "Run a permitted project command. Shell cwd and environment persist. yield_time_ms limits waiting, not command lifetime. If running=true, poll with write_stdin and the returned session_id. ",
                "Prefer direct test/build/lint commands. Investigate a nonzero exit code. Numeric head/tail filters preserve verification evidence only with executor-confirmed pipefail."
            ));
            tool["function"]["parameters"]["properties"]["yield_time_ms"] =
                json!({"type":"integer","minimum":0,"maximum":3600000});
        }
        if view.poll {
            let mut props = json!({"session_id":{"type":"string"},"yield_time_ms":{"type":"integer","minimum":0,"maximum":3600000}});
            if view.input {
                props["chars"] = json!({"type":"string"});
            }
            tools.push(schema(
                "write_stdin",
                "Poll a running command with empty chars, or send input when permitted.",
                props,
                &["session_id"],
            ));
        }
        if view.close {
            tools.push(schema(
                "stop_command",
                "Close a project shell session.",
                json!({"session_id":{"type":"string"}}),
                &["session_id"],
            ));
        }
        tools.push(schema(
            "git_inspect",
            "Inspect Git in the current shell using fixed read-only commands. show uses HEAD. blame requires a simple relative path.",
            json!({"operation":{"type":"string","enum":["status","diff","staged","log","show","blame"]},"path":{"type":"string"}}),
            &["operation"],
        ));
    }
    view
}

pub(super) fn coder_conflicts(calls: &[ToolCallRequest], root: &Path) -> BTreeSet<usize> {
    let mut conflicts = BTreeSet::new();
    let mut assigned: Vec<(usize, PathBuf)> = Vec::new();
    for (index, call) in calls.iter().enumerate() {
        if call.name != "agent" || call.arguments["subagent_type"] != "coder" {
            continue;
        }
        let Some(scopes) = call.arguments["workspace_scope"].as_array() else {
            continue;
        };
        if scopes.len() > 64 {
            conflicts.insert(index);
            continue;
        }
        for raw in scopes.iter().filter_map(Value::as_str) {
            let path = Path::new(raw);
            if raw.is_empty()
                || !path
                    .components()
                    .all(|part| matches!(part, Component::Normal(_)))
            {
                conflicts.insert(index);
                continue;
            }
            let resolved = blockcell_core::path_policy::resolve_for_policy(&root.join(path));
            for (other, previous) in &assigned {
                if *other != index
                    && (resolved.starts_with(previous) || previous.starts_with(&resolved))
                {
                    conflicts.extend([*other, index]);
                }
            }
            assigned.push((index, resolved));
        }
    }
    conflicts
}

pub(super) fn git_command(args: &Value) -> Option<String> {
    let operation = args["operation"].as_str()?;
    if operation == "blame" && args.get("path").is_none() {
        return None;
    }
    let mut command = blockcell_tool_api::evidence::git_inspection(operation)?;
    if let Some(value) = args.get("path") {
        let path = value.as_str()?;
        if path.is_empty()
            || !path
                .chars()
                .all(|ch| ch.is_alphanumeric() || "_./-".contains(ch))
            || Path::new(path)
                .components()
                .any(|part| !matches!(part, Component::Normal(_)))
        {
            return None;
        }
        command.push_str(" -- ");
        command.push_str(path);
    }
    Some(command)
}

impl View {
    pub(super) fn expose_entry(&mut self, tools: &mut Vec<Value>) {
        self.context = true;
        tools.push(schema(
            "project_context",
            "Inspect the current workspace. For building or changing software, scripts, games or websites, use purpose=implement before editing to load project rules, coding tools and verification. Use inspect for read-only exploration. Not for documents or Desktop plugin proposals. Does not grant access.",
            json!({"path":{"type":"string","minLength":1,"description":". or a workspace subdirectory"},"purpose":{"type":"string","enum":["inspect","implement"]}}),
            &["path", "purpose"],
        ));
    }

    pub(super) fn refresh_checks(
        &self,
        tools: &mut Vec<Value>,
        state: &CodingState,
        policy: blockcell_core::task_contract::VerificationPolicy,
    ) {
        if !self.shell || state.review {
            return;
        }
        tools.retain(|schema| schema["function"]["name"] != "verify");
        if !policy.permits_execution() {
            for schema in tools {
                let function = &mut schema["function"];
                match function["name"].as_str() {
                    Some("exec_command") => {
                        function["description"] = json!("Verification is deferred or prohibited. Prefer file tools. Only simple read-only inspection is permitted if the user allows shell access.");
                    }
                    Some("write_stdin") => {
                        function["description"] = json!("Poll a running command by session_id without sending input.");
                        if let Some(properties) = function["parameters"]["properties"].as_object_mut() {
                            properties.remove("chars");
                        }
                    }
                    Some("git_inspect") => {
                        function["parameters"]["properties"] = json!({"operation":{"type":"string","enum":["status","diff","staged"]}});
                    }
                    _ => {}
                }
            }
            return;
        }
        if !state.checks.is_empty() {
            tools.push(schema("verify", "Run ONE suggested project check through the normal shell. Prefer a relevant scoped check; full workspace tests only if appropriate. Poll running checks using write_stdin.",json!({"command":{"type":"string","enum":state.checks}}),&["command"]));
        }
    }

    pub(super) fn resolve_workflow(&self, call: &mut ToolCallRequest, state: &CodingState) {
        if state.enabled && matches!(call.name.as_str(), "read_file" | "write_file" | "edit_file") {
            if let Some(args) = call.arguments.as_object_mut() {
                if !args.contains_key("path") && !args.contains_key("files") && !args.contains_key("paths") {
                    if let Some(path) = args.remove("file_path") {
                        args.insert("path".into(), path);
                    }
                }
            }
        }
        if self.shell
            && !state.review
            && call.name == "verify"
            && state
                .checks
                .iter()
                .any(|command| call.arguments["command"] == *command)
        {
            call.arguments = json!({"command":call.arguments["command"],"timeout_secs":if self.poll {5} else {120}});
            call.name = "shell_run".into();
        } else {
            self.resolve(call);
        }
    }

    pub(super) fn resolve(&self, call: &mut ToolCallRequest) {
        let args = &mut call.arguments;
        if call.name == "apply_patch" {
            if let Ok(Some(files)) = blockcell_tool_api::patch::decode(args) {
                *args = files;
            }
            return;
        }
        let numeric: &[&str] = match call.name.as_str() {
            "read_file" => &["offset", "limit"],
            "grep" => &["context", "max_results"],
            "glob" => &["max_results"],
            "exec_command" | "write_stdin" => &["yield_time_ms", "timeout_secs"],
            _ => &[],
        };
        for key in numeric {
            if let Some(number) = args[*key]
                .as_str()
                .and_then(|text| text.parse::<u64>().ok())
            {
                args[*key] = json!(number);
            }
        }
        let name = match call.name.as_str() {
            "exec_command" if self.shell => {
                if self.poll && args.is_object() && args.get("timeout_secs").is_none() {
                    args["timeout_secs"] = json!(2);
                }
                "shell_run"
            }
            "git_inspect" if self.shell => {
                let Some(command) = git_command(args) else {
                    return;
                };
                *args = json!({"command":command,"sandbox_policy":"read-only"});
                "shell_run"
            }
            "project_context" if self.context => {
                if let Some(fields) = args.as_object_mut() {
                    fields.remove("purpose");
                }
                "list_dir"
            }
            "find_references" if self.references => {
                let Some(symbol) = args["symbol"].as_str().filter(|symbol| {
                    !symbol.is_empty()
                        && symbol.len() <= 128
                        && symbol.chars().all(|ch| ch == '_' || ch.is_alphanumeric())
                }) else {
                    return;
                };
                let mut query =
                    json!({"pattern":format!(r"\b{symbol}\b"),"context":1,"max_results":20});
                if let Some(view) = args.get("view") {
                    if !matches!(view.as_str(), Some("text" | "impact" | "symbols")) {
                        return;
                    }
                    query["view"] = view.clone();
                }
                for field in ["path", "glob"] {
                    if let Some(value) = args.get(field) {
                        if !value.is_string() {
                            return;
                        }
                        query[field] = value.clone();
                    }
                }
                *args = query;
                "grep"
            }
            "code_intelligence" if self.symbols && args["path"].is_string() => {
                args["view"] = json!("outline");
                "read_file"
            }
            "stop_command" if self.close && args["session_id"].is_string() => "shell_close",
            "write_stdin" if self.poll && args["session_id"].is_string() => {
                match args.get("chars").map(Value::as_str) {
                    None | Some(Some("")) => "shell_poll",
                    Some(Some(text)) if self.input => {
                        args["input"] = json!(text);
                        "shell_input"
                    }
                    _ => return,
                }
            }
            _ => return,
        };
        if let Some(object) = args.as_object_mut() {
            object.remove("chars");
            if let Some(wait) = object.remove("yield_time_ms") {
                let Some(ms) = wait.as_u64().filter(|ms| *ms <= 3600000) else {
                    return;
                };
                object.insert("timeout_secs".into(), json!(ms.div_ceil(1000)));
            }
        }
        call.name = name.to_string();
    }
}

pub(super) fn git_result(args: &Value, result: String) -> String {
    let Ok(mut data) = serde_json::from_str::<Value>(&result) else {
        return result;
    };
    if args["operation"] != "status"
        || data["exit_code"] != 0
        || data["running"] != false
        || data["truncated"] != false
    {
        return result;
    }
    let Some(output) = data["output"].as_str() else {
        return result;
    };
    let mut lines = output.lines();
    let Some(branch) = lines.next().and_then(|line| line.strip_prefix("## ")) else {
        return result;
    };
    let mut changes = Vec::new();
    for line in lines {
        let Some(status) = line
            .get(..2)
            .filter(|_| line.as_bytes().get(2) == Some(&b' '))
        else {
            return result;
        };
        changes.push(json!({"status":status,"path_display":&line[3..]}));
    }
    let status = json!({"branch":branch,"changes":changes});
    data["output"] = status;
    data.to_string()
}

pub(super) fn summarize(state: &CodingState, result: &str) -> String {
    let Ok(data) = serde_json::from_str::<Value>(result) else {
        return result.into();
    };
    let Some(entries) = data["entries"].as_array() else {
        return result.into();
    };
    let mut names: Vec<_> = entries
        .iter()
        .filter_map(|entry| entry["name"].as_str())
        .collect();
    names.sort_unstable();
    let manifests: Vec<_> = names
        .iter()
        .copied()
        .filter(|name| {
            matches!(
                *name,
                "Cargo.toml"
                    | "package.json"
                    | "go.mod"
                    | "pyproject.toml"
                    | "pom.xml"
                    | "Makefile"
                    | "AGENTS.md"
            )
        })
        .collect();
    json!({
        "path":data["path"],"manifests":manifests,
        "entries":names.iter().take(80).collect::<Vec<_>>(),"truncated":names.len()>80,
        "turn_start":state.baseline,"file_tool_writes":state.written,"rules":data["project_rules"],
        "suggested_checks":state.checks,"recent_diagnostics":state.diagnostics,
        "plan_progress":state.progress(),"remaining_steps":state.open_steps()
    })
    .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn references_use_visible_grep_and_literal_identifiers_only() {
        let mut tools = vec![json!({"function":{"name":"grep"}})];
        let view = project(&mut tools, &["grep".into()], true);
        let mut call = ToolCallRequest {
            id: "references".into(),
            name: "find_references".into(),
            arguments: json!({"symbol":"turn_id","path":"src","max_results":9999}),
            thought_signature: None,
        };
        view.resolve(&mut call);
        assert_eq!(call.name, "grep");
        assert_eq!(call.arguments["pattern"], r"\bturn_id\b");
        assert_eq!(call.arguments["path"], "src");
        assert_eq!(call.arguments["max_results"], 20);
        call.name = "find_references".into();
        call.arguments = json!({"symbol":"save", "view":"impact", "path":"src"});
        view.resolve(&mut call);
        assert_eq!(call.name, "grep");
        assert_eq!(call.arguments["view"], "impact");
        assert_eq!(call.arguments["path"], "src");
        call.name = "find_references".into();
        call.arguments = json!({"symbol":".*"});
        view.resolve(&mut call);
        assert_eq!(call.name, "find_references");
        let mut hidden = Vec::new();
        project(&mut hidden, &["grep".into()], true);
        assert!(hidden.is_empty());
    }

    #[test]
    fn overlapping_coder_batches_reject_every_conflicting_participant() {
        let coder = |scope: &str| ToolCallRequest {
            id: scope.into(),
            name: "agent".into(),
            arguments: json!({"subagent_type":"coder","workspace_scope":[scope]}),
            thought_signature: None,
        };
        let calls = [
            coder("src/"),
            coder("src/main.rs"),
            coder("src2/"),
            coder("tests/unit.rs"),
        ];
        assert_eq!(
            coder_conflicts(&calls, Path::new(".")),
            BTreeSet::from([0, 1])
        );
    }

    #[test]
    fn shell_projection_respects_scope_and_does_not_forward_arbitrary_fields() {
        let run = json!({"function":{"name":"shell_run","parameters":{"properties":{}}}});
        let mut tools = vec![run];
        let view = project(&mut tools, &["shell_run".into(), "shell_poll".into()], true);
        assert!(view.shell && !view.input);
        assert!(tools
            .iter()
            .any(|schema| schema["function"]["name"] == "exec_command"));
        let mut call = ToolCallRequest {
            id: "1".into(),
            name: "write_stdin".into(),
            arguments: json!({"session_id":"a","chars":""}),
            thought_signature: None,
        };
        view.resolve(&mut call);
        assert_eq!(call.name, "shell_poll");
        call.name = "git_inspect".into();
        call.arguments =
            json!({"operation":"status","command":"bad","sandbox_policy":"full-access"});
        view.resolve(&mut call);
        assert_eq!(call.name, "shell_run");
        assert!(call.arguments["command"]
            .as_str()
            .unwrap()
            .ends_with("status --porcelain=v1 --branch"));
        assert_eq!(call.arguments["sandbox_policy"], "read-only");
        assert!(git_command(&json!({"operation":"blame","path":"a;id"})).is_none());
    }

    #[test]
    fn workflow_projection_only_runs_suggested_checks_and_isolates_review_git() {
        let mut tools =
            vec![json!({"function":{"name":"shell_run","parameters":{"properties":{}}}})];
        let view = project(&mut tools, &["shell_run".into()], true);
        let mut state = CodingState::default();
        let mut call = ToolCallRequest {
            id: "verify".into(),
            name: "verify".into(),
            arguments: json!({"command":"cargo test","sandbox_policy":"full-access"}),
            thought_signature: None,
        };
        view.resolve_workflow(&mut call, &state);
        assert_eq!(call.name, "verify");
        state.checks.push("cargo test".into());
        view.resolve_workflow(&mut call, &state);
        assert_eq!(call.name, "shell_run");
        assert!(call.arguments.get("sandbox_policy").is_none());
        state.review = true;
        call.name = "git_inspect".into();
        call.arguments = json!({"operation":"diff","session_id":"old"});
        view.resolve_workflow(&mut call, &state);
        assert_eq!(call.arguments["sandbox_policy"], "read-only");
        assert!(call.arguments.get("session_id").is_none());
    }

    #[test]
    fn git_inspection_never_discovers_a_parent_repository() {
        let parent = tempfile::tempdir().unwrap();
        let project = parent.path().join("project");
        std::fs::create_dir(&project).unwrap();
        let init = |dir: &std::path::Path| {
            assert!(std::process::Command::new("git")
                .args(["init", "-q", "--initial-branch=main"])
                .current_dir(dir)
                .status()
                .unwrap()
                .success());
        };
        init(parent.path());
        std::fs::write(parent.path().join("parent-only.txt"), "private").unwrap();
        let inspect = || {
            let command = git_command(&json!({"operation":"status"})).unwrap();
            let mut args = command.split_whitespace();
            std::process::Command::new(args.next().unwrap())
                .args(args)
                .current_dir(&project)
                .output()
                .unwrap()
        };
        let outside = inspect();
        assert!(!outside.status.success() && outside.stdout.is_empty());
        init(&project);
        std::fs::write(project.join("local.txt"), "local").unwrap();
        let inside = inspect();
        assert!(inside.status.success());
        assert!(String::from_utf8_lossy(&inside.stdout).contains("local.txt"));
    }

    #[test]
    fn git_status_preserves_columns_and_incomplete_output() {
        let args = json!({"operation":"status"});
        let mut response = json!({"output":"## main\n M src/file name\n?? new\n", "running":false,"truncated":false,"exit_code":0});
        let parsed: Value = serde_json::from_str(&git_result(&args, response.to_string())).unwrap();
        assert_eq!(parsed["output"]["changes"][0]["status"], " M");
        assert_eq!(
            parsed["output"]["changes"][0]["path_display"],
            "src/file name"
        );
        response["truncated"] = json!(true);
        assert_eq!(
            git_result(&args, response.to_string()),
            response.to_string()
        );
    }

    #[test]
    fn rules_are_scoped_ordered_and_refresh_when_changed() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir(root.join("src")).unwrap();
        std::fs::write(root.join("AGENTS.md"), "root").unwrap();
        std::fs::write(root.join("src/AGENTS.md"), "nested").unwrap();
        let mut state = CodingState::default();
        let rules = state.rules(root, &[root.join("src/a.rs")], |_| true);
        assert_eq!(rules.len(), 2);
        assert_eq!(rules[1]["text"], "nested");
        assert!(state
            .rules(root, &[root.join("src/b.rs")], |_| true)
            .is_empty());
        std::fs::write(root.join("src/AGENTS.md"), "new").unwrap();
        assert!(state
            .rules(root, &[root.join("src/b.rs")], |_| false)
            .is_empty());
        assert_eq!(
            state.rules(root, &[root.join("src/b.rs")], |_| true)[0]["text"],
            "new"
        );
    }
}
