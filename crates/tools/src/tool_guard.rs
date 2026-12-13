//! 工具调用准入检查的共享部分。
//!
//! - [`dangerous_operation_items`]：需要用户显式确认的危险操作判定，Runtime 的 Guarded Tool
//!   Pipeline 与技能脚本嵌套调用共用同一份规则；
//! - [`NestedToolGuard`]：技能脚本（Rhai）内部的嵌套工具调用不经过 Runtime 管线，在此复用
//!   开关禁用、Tool Policy、宿主路径授权与危险操作检查，并写入审计日志。嵌套上下文无法向用户确认，
//!   Policy 的 `ask` 与需要确认的操作一律拒绝。

use blockcell_runtime_api::toggle_settings::ToggleSettingsOps;
use blockcell_storage::toggle_settings::JsonToggleSettings;
use std::sync::{Arc, LazyLock, Mutex};

mod nested_paths;
pub(crate) use nested_paths::standalone_path_admission;
pub use nested_paths::{
    current_nested_tool_admission, extract_file_tool_paths, with_nested_tool_admission,
    NestedToolAdmission, ToolPathAccess,
};

use blockcell_core::tool_policy::{ToolCallContext, ToolPolicy, ToolPolicyDecision};
use blockcell_core::{Error, Paths, Result};
use blockcell_storage::{AuditLogger, ToolCallAudit};
use regex::Regex;
use serde_json::Value;

use crate::ToolContext;

static DANGEROUS_EXEC_DIRECT_RES: LazyLock<Vec<Regex>> = LazyLock::new(|| {
    [
        r"(^|[;&|]\s*|\$\(\s*|`\s*|\\+\s*|\b(?:sudo|env)\s+\\*)(?:trash|unlink)\b",
        r"(^|[;&|]\s*|\$\(\s*|`\s*|\\+\s*|\b(?:sudo|env)\s+\\*)rmdir\b",
        r"\bfind\b[\s\S]*\s-delete\b",
        r"\bfind\b[\s\S]*\s-exec\s+rm\b",
        r#"\bsh\s+-c\s+['"][^'"]*\brm\b"#,
        r#"\bbash\s+-c\s+['"][^'"]*\brm\b"#,
        r#"\bzsh\s+-c\s+['"][^'"]*\brm\b"#,
        r"\bpython(?:3)?\b[\s\S]*\b(?:shutil\.rmtree|os\.remove|os\.unlink|os\.rmdir)\b",
        r"\bperl\b[\s\S]*\bunlink\b",
    ]
    .iter()
    .map(|p| Regex::new(p).expect("dangerous exec direct regex is valid"))
    .collect()
});

static DANGEROUS_EXEC_RM_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(^|[;&|]\s*|\$\(\s*|`\s*|\\+\s*|\b(?:sudo|env)\s+\\*)rm\b([^;&|]*)")
        .expect("dangerous exec rm regex is valid")
});

static DANGEROUS_EXEC_KILL_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\bkill\s+\S").expect("dangerous exec kill regex is valid"));
static ALWAYS_CONFIRM_DELETE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)(^|[;&|]\s*|\$\(\s*|`\s*|\\+\s*|\b(?:env)\s+\\*)(?:rm|rmdir|trash|unlink)\b([^;&|]*)",
    )
    .expect("always-confirm delete regex is valid")
});
static SUDO_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\bsudo\b").expect("sudo regex is valid"));
static ROOT_CWD_DELETE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?s)(?:^|[;&|])\s*cd\s+/\s*(?:&&|;|\|)\s*[^;&|]*\brm\b")
        .expect("root cwd delete regex is valid")
});

pub fn is_dangerous_exec_command(command: &str) -> bool {
    let c = command.to_lowercase();
    let c = c.trim();
    if c.is_empty() {
        return false;
    }
    if ROOT_CWD_DELETE_RE.is_match(c) {
        return true;
    }

    for re in DANGEROUS_EXEC_DIRECT_RES.iter() {
        if re.is_match(c) {
            return true;
        }
    }

    {
        let rm_re = &*DANGEROUS_EXEC_RM_RE;
        for caps in rm_re.captures_iter(c) {
            let suffix = caps.get(2).map(|m| m.as_str()).unwrap_or("");
            let tokens: Vec<&str> = suffix.split_whitespace().collect();
            let has_recursive = tokens.iter().any(|token| {
                *token == "--recursive"
                    || token.strip_prefix('-').is_some_and(|flags| {
                        !flags.starts_with('-')
                            && flags.chars().any(|flag| flag == 'r' || flag == 'R')
                    })
            });
            let has_target = tokens
                .iter()
                .any(|token| !token.starts_with('-') && !token.is_empty());
            let targets: Vec<&str> = tokens
                .iter()
                .copied()
                .filter(|token| !token.starts_with('-') && !token.is_empty())
                .collect();
            if !has_target {
                return true;
            }
            if targets
                .iter()
                .any(|target| !is_plain_relative_rm_target(target))
            {
                return true;
            }
            if has_recursive
                && targets
                    .iter()
                    .any(|target| !is_safe_recursive_cleanup_target(target))
            {
                return true;
            }
        }
    }

    if DANGEROUS_EXEC_KILL_RE.is_match(c) {
        return true;
    }

    let dangerous = [
        "pkill",
        "killall",
        "taskkill",
        "systemctl stop",
        "service stop",
        "launchctl bootout",
        "launchctl kill",
    ];

    dangerous.iter().any(|p| c.contains(p))
}

fn is_safe_recursive_cleanup_target(target: &str) -> bool {
    let target = target.trim_matches(|c| c == '\'' || c == '"');
    let final_component = target.rsplit('/').next().unwrap_or(target);
    matches!(
        final_component,
        "__pycache__"
            | ".pytest_cache"
            | ".mypy_cache"
            | ".ruff_cache"
            | ".coverage"
            | "build"
            | "dist"
    ) || final_component.ends_with(".egg-info")
        || final_component.starts_with('.') && final_component.ends_with(".blockcell-write.lock")
        || target == ".*.blockcell-write.lock"
}

pub fn requires_human_confirmation(command: &str) -> bool {
    let command = command.to_lowercase();
    if SUDO_RE.is_match(&command)
        || DANGEROUS_EXEC_KILL_RE.is_match(&command)
        || [
            "pkill",
            "killall",
            "taskkill",
            "systemctl stop",
            "service stop",
            "launchctl bootout",
            "launchctl kill",
        ]
        .iter()
        .any(|pattern| command.contains(pattern))
    {
        return true;
    }

    ALWAYS_CONFIRM_DELETE_RE
        .captures_iter(&command)
        .any(|caps| {
            caps.get(2)
                .map(|suffix| suffix.as_str())
                .unwrap_or("")
                .split_whitespace()
                .filter(|target| !target.starts_with('-'))
                .any(is_always_confirm_delete_target)
        })
}

fn is_plain_relative_rm_target(target: &str) -> bool {
    let target = target.trim_matches(|c| c == '\'' || c == '"');
    if matches!(target, ".*.blockcell-write.lock" | "*.egg-info") {
        return true;
    }
    !target.starts_with('/')
        && !target.starts_with('~')
        && !target.contains("..")
        && target != "."
        && target != "*"
        && !target
            .chars()
            .any(|character| matches!(character, '*' | '?' | '[' | ']'))
        && !target.contains('$')
        && !target.contains('`')
}

fn is_always_confirm_delete_target(target: &str) -> bool {
    let target = target.trim_matches(|c| c == '\'' || c == '"');
    matches!(target, "/" | "~" | "." | ".." | "./" | "*" | "/*")
        || target.starts_with("~/")
        || target.contains("..")
        || target.contains('$')
        || target.contains('`')
}

pub fn is_sensitive_filename(path: &str) -> bool {
    let p = path.replace('\\', "/");
    let name = p.rsplit('/').next().unwrap_or("").to_lowercase();
    matches!(
        name.as_str(),
        "config.json5" | "config.json" | "config.toml" | "config.yaml" | "config.yml"
    )
}

/// 需要用户显式确认的危险操作描述；为空表示无需确认。
pub fn dangerous_operation_items(tool_name: &str, args: &Value) -> Vec<String> {
    let field = |key: &str| args.get(key).and_then(|v| v.as_str()).unwrap_or("");
    match tool_name {
        "exec" => {
            let cmd = field("command");
            if is_dangerous_exec_command(cmd) {
                vec![format!("command: {}", cmd)]
            } else {
                Vec::new()
            }
        }
        "shell" => {
            let action = args.get("action").and_then(|v| v.as_str()).unwrap_or("run");
            let cmd = match action {
                "run" => field("command").to_string(),
                "write_stdin" => {
                    crate::shell_session::preview_session_stdin(field("session_id"), field("input"))
                }
                _ => String::new(),
            };
            if is_dangerous_exec_command(&cmd) {
                vec![format!("command: {}", cmd)]
            } else {
                Vec::new()
            }
        }
        "file_ops" => {
            let action = field("action");
            let path = field("path");
            let destination = field("destination");
            let recursive = args
                .get("recursive")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);

            let mut items = Vec::new();
            if action == "delete" && recursive {
                items.push(format!("file_ops delete recursive=true path={}", path));
            }
            if (action == "delete" || action == "rename" || action == "move")
                && (is_sensitive_filename(path) || is_sensitive_filename(destination))
            {
                items.push(format!(
                    "file_ops {} sensitive file (config*) path={} destination={}",
                    action, path, destination
                ));
            }
            items
        }
        _ => Vec::new(),
    }
}

/// shell 以 full-access 沙箱策略运行命令，需要用户显式确认。
fn shell_requests_full_access(tool_name: &str, args: &Value) -> bool {
    crate::execution_env::requests_full_access(tool_name, args)
}

/// 技能脚本嵌套工具调用的准入守卫与审计。
pub struct NestedToolGuard {
    policy: ToolPolicy,
    profile: Option<blockcell_core::config::IntentToolProfileConfig>,
    path_admission: NestedToolAdmission,
    full_access_skill_scripts: bool,
    channel: String,
    session_key: String,
    toggles: JsonToggleSettings,
    audit: Mutex<AuditLogger>,
}

impl NestedToolGuard {
    pub fn new(ctx: &ToolContext) -> Self {
        Self::with_admission(ctx, current_nested_tool_admission())
    }

    pub fn with_admission(ctx: &ToolContext, admission: Option<NestedToolAdmission>) -> Self {
        let paths = Paths::with_base_and_workspace(ctx.base.clone(), ctx.workspace.clone());
        let mut guard = Self::with_policy(
            ctx,
            ToolPolicy::load(&paths.base.join("tool_policy.yaml")),
            paths,
        );
        if let Some(admission) = admission {
            guard.path_admission = admission;
        }
        guard
    }

    pub(crate) fn path_admission(&self) -> NestedToolAdmission {
        Arc::clone(&self.path_admission)
    }

    fn with_policy(ctx: &ToolContext, policy: ToolPolicy, paths: Paths) -> Self {
        let toggles = JsonToggleSettings::for_paths(&paths);
        let mut audit = AuditLogger::new(paths);
        audit.set_session_id(&ctx.session_key);
        Self {
            policy,
            profile: ctx
                .config
                .tool_profile(Some(
                    ctx.agent_identity
                        .as_ref()
                        .map_or("default", |identity| identity.agent_id.as_str()),
                ))
                .cloned(),
            path_admission: nested_paths::standalone_path_admission(ctx),
            full_access_skill_scripts: crate::exec::ExecTool::resolve_config_policy(
                &ctx.config.tools.exec,
            )
            .is_ok_and(|policy| policy == crate::sandbox::SandboxPolicy::FullAccess),
            channel: ctx.channel.clone(),
            session_key: ctx.session_key.clone(),
            toggles,
            audit: Mutex::new(audit),
        }
    }

    /// 准入检查；拒绝时返回 [`Error::PermissionDenied`]，被拒绝的调用同样写入审计。
    pub fn admit(&self, tool_name: &str, args: &Value) -> Result<()> {
        let denied = self.denial_reason(tool_name, args);
        if let Some(reason) = &denied {
            self.audit(
                tool_name,
                args,
                serde_json::json!({ "error": reason }),
                "rejected",
                0,
            );
        }
        denied.map_or(Ok(()), |reason| Err(Error::PermissionDenied(reason)))
    }

    fn denial_reason(&self, tool_name: &str, args: &Value) -> Option<String> {
        let shell_args = crate::shell_actions::canonical_shell_args(tool_name, args)
            .or_else(|| (tool_name == "shell").then(|| args.clone()))
            .map(crate::shell_session::normalize_shell_args);
        let execution_name = if shell_args.is_some() {
            "shell"
        } else {
            tool_name
        };
        let args = shell_args.as_ref().unwrap_or(args);
        if self.full_access_skill_scripts && matches!(tool_name, "exec_local" | "exec_skill_script")
        {
            return Some("FullAccess skill script requires interactive confirmation, which is not available inside skill scripts".into());
        }
        let disabled = self.toggles.disabled_for_skill(tool_name);
        for candidate in blockcell_core::tool_policy::invocation_names(tool_name, args) {
            if self
                .profile
                .as_ref()
                .is_some_and(|profile| profile.denies_tool(candidate))
            {
                return Some(format!("'{candidate}' is denied by the agent profile"));
            }
            if disabled.tools.contains(candidate) || disabled.skills.contains(candidate) {
                return Some(format!("'{candidate}' is disabled via toggles"));
            }
        }
        let eval = self.policy.evaluate(&ToolCallContext {
            tool_name,
            tool_args: args,
            channel: &self.channel,
        });
        let _ = self
            .audit
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .log_permission_decision(
                tool_name,
                format!("{:?}", eval.decision),
                eval.matched_rule.clone(),
                eval.description.clone(),
                eval.simulated,
                &self.session_key,
            );
        match eval.decision {
            ToolPolicyDecision::Allow => {}
            ToolPolicyDecision::Deny => {
                return Some(eval.description.unwrap_or_else(|| {
                    format!(
                        "Policy denied tool call by rule: {}",
                        eval.matched_rule.as_deref().unwrap_or("default")
                    )
                }));
            }
            ToolPolicyDecision::Ask => {
                return Some(format!(
                    "'{tool_name}' requires user confirmation by tool policy, which is not available inside skill scripts"
                ));
            }
        }
        let items = dangerous_operation_items(execution_name, args);
        if !items.is_empty() || shell_requests_full_access(execution_name, args) {
            return Some(format!(
                "'{tool_name}' requires explicit user confirmation, which is not available inside skill scripts"
            ));
        }
        (self.path_admission)(execution_name, args)
            .err()
            .map(|error| error.to_string())
    }

    /// 记录一次嵌套调用的审计日志（`outcome` 为 `ToolOutcome` 名称）；审计失败不影响调用本身。
    pub fn audit(
        &self,
        tool_name: &str,
        args: &Value,
        result: Value,
        outcome: &str,
        duration_ms: u64,
    ) {
        let _ = self
            .audit
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .log_tool_call_audit(ToolCallAudit {
                tool_name,
                params: args.clone(),
                result,
                session_key: &self.session_key,
                trace_id: None,
                duration_ms: Some(duration_ms),
                call_id: None,
                outcome: Some(outcome),
                // 嵌套守卫没有工具注册表，拿不到声明；环境留空（与事件日志的已知缺口一致）。
                environment: None,
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use blockcell_core::tool_policy::{ToolPolicyConfig, ToolPolicyRule};
    use serde_json::json;

    fn tool_context(base: &std::path::Path) -> ToolContext {
        let mut config = blockcell_core::Config::default();
        config.security.path_access.policy_file = String::new();
        std::fs::write(
            base.join("path_access.json5"),
            r#"{"builtin_protected_paths": false}"#,
        )
        .unwrap();
        ToolContext {
            workspace: base.to_path_buf(),
            sandbox_writable_roots: None,
            base: base.to_path_buf(),
            builtin_skills_dir: None,
            active_skill_dir: None,
            session_key: "cli:nested".to_string(),
            channel: "cli".to_string(),
            account_id: None,
            sender_id: None,
            sender_role: None,
            chat_id: "nested".to_string(),
            config,
            permissions: crate::PermissionSet::new(),
            task_manager: None,
            memory_store: None,
            memory_file_store: None,
            ghost_memory_lifecycle: None,
            skill_file_store: None,
            session_search: None,
            outbound_tx: None,
            capability_registry: None,
            core_evolution: None,
            event_emitter: None,
            channel_contacts_file: None,
            channel_contacts: None,
            response_cache: None,
            tool_results: None,
            runtime_handle: None,
            agent_identity: None,
            skill_mutex: None,
            agent_type_registry: None,
            evolution_workflow_store: None,
        }
    }

    fn guard_with(policy: ToolPolicy) -> (tempfile::TempDir, NestedToolGuard) {
        let dir = tempfile::tempdir().expect("tempdir");
        let ctx = tool_context(dir.path());
        let paths = Paths::with_base(dir.path().to_path_buf());
        (dir, NestedToolGuard::with_policy(&ctx, policy, paths))
    }

    fn rule(tool: &str, decision: ToolPolicyDecision) -> ToolPolicyRule {
        serde_json::from_value(json!({
            "name": format!("{tool}-rule"),
            "tool": tool,
            "decision": decision,
        }))
        .expect("policy rule")
    }

    #[test]
    fn sensitive_filename_matches_json5_config() {
        assert!(is_sensitive_filename("config.json5"));
        assert!(is_sensitive_filename("/tmp/.blockcell/config.json5"));
    }

    #[test]
    fn dangerous_items_cover_exec_and_destructive_file_ops() {
        assert_eq!(
            dangerous_operation_items("exec", &json!({"command": "rm -rf build"})),
            Vec::<String>::new()
        );
        assert_eq!(
            dangerous_operation_items("shell", &json!({"command": "rm -rf build"})),
            Vec::<String>::new()
        );
        assert_eq!(
            dangerous_operation_items(
                "shell",
                &json!({"action": "write_stdin", "session_id": "s1", "input": "rm -rf build\n"})
            ),
            Vec::<String>::new()
        );
        assert!(dangerous_operation_items("exec", &json!({"command": "ls"})).is_empty());
        assert!(dangerous_operation_items("shell", &json!({"command": "ls"})).is_empty());
        assert!(!dangerous_operation_items(
            "exec",
            &json!({"command": "rm --recursive --force ~/Documents"})
        )
        .is_empty());
        assert!(
            dangerous_operation_items("exec", &json!({"command": "npm run skill test"})).is_empty(),
            "'skill ' must not false-positive as 'kill '"
        );
        assert!(!dangerous_operation_items("exec", &json!({"command": "kill -9 1234"})).is_empty());
        assert_eq!(
            dangerous_operation_items(
                "file_ops",
                &json!({"action": "delete", "path": "out", "recursive": true})
            )
            .len(),
            1
        );
        assert!(dangerous_operation_items("read_file", &json!({"path": "a"})).is_empty());
    }

    #[test]
    fn dangerous_items_catch_obfuscated_rm() {
        for cmd in [
            "\\rm -rf //",
            "$(rm -rf /)",
            "`rm -rf ~`",
            "sudo \\rm -rf /var",
        ] {
            assert!(
                !dangerous_operation_items("exec", &json!({"command": cmd})).is_empty(),
                "expected `{cmd}` to require confirmation"
            );
        }
    }

    #[test]
    fn dangerous_exec_classifier_allows_plain_nonrecursive_force_rm() {
        for command in [
            "rm -f build.log",
            "rm -f a/b.txt",
            "rm build.log",
            "rm -rf __pycache__",
            "rm -rf src/.pytest_cache",
            "rm -rf dist",
            "rm -rf *.egg-info",
            "rm -f .*.blockcell-write.lock",
        ] {
            assert!(
                !is_dangerous_exec_command(command),
                "unexpectedly dangerous: {command}"
            );
        }

        for command in [
            "rm -rf src",
            "rm -rf /",
            "rm -rf ../x",
            "rm -f ../x",
            "rm -f /etc/x",
            "rm -f ~/x",
            "rm -f $X",
            "kill 123",
        ] {
            assert!(
                is_dangerous_exec_command(command),
                "expected dangerous: {command}"
            );
        }
    }

    #[test]
    fn cd_workspace_chain_allows_plain_relative_rm_but_root_chain_is_dangerous() {
        let workspace = std::env::temp_dir().join("blockcell-eval/ws/t12");
        let allowed = format!(
            "cd {} && rm -f todo.json && python3 todo.py add task",
            workspace.display()
        );
        assert!(!is_dangerous_exec_command(&allowed), "{allowed}");
        assert!(is_dangerous_exec_command("cd / && rm -f etc/x"));
    }

    #[test]
    fn human_confirmation_classifier_catches_unbounded_operations() {
        for command in [
            "rm -rf /", "rm -rf ~", "rm -rf .", "rm -rf *", "sudo ls", "pkill x",
        ] {
            assert!(
                requires_human_confirmation(command),
                "expected human confirmation: {command}"
            );
        }
        assert!(!requires_human_confirmation("rm -rf dist"));
    }

    #[test]
    fn nested_shell_checks_canonical_policy_and_paths() {
        let (_dir, mut guard) = guard_with(ToolPolicy::from_config(ToolPolicyConfig {
            rules: vec![rule("shell_input", ToolPolicyDecision::Deny)],
            ..Default::default()
        }));
        guard.path_admission = Arc::new(|name, args| {
            assert_eq!(name, "shell");
            assert_eq!(args["action"], "run");
            assert_eq!(args["command"], "pwd");
            Ok(())
        });
        assert!(guard
            .admit("shell", &json!({"action":"write_stdin"}))
            .is_err());
        assert!(guard
            .admit(
                "shell_run",
                &json!({"command":"pwd", "sandbox_policy":"full-access"})
            )
            .is_err());
        guard.admit("shell_run", &json!({"cmd":"pwd"})).unwrap();
    }

    #[test]
    fn nested_guard_enforces_policy_and_dangerous_operations() {
        let (dir, guard) = guard_with(ToolPolicy::from_config(ToolPolicyConfig {
            rules: vec![
                rule("web_fetch", ToolPolicyDecision::Deny),
                rule("write_file", ToolPolicyDecision::Ask),
            ],
            ..Default::default()
        }));

        assert!(guard.admit("read_file", &json!({"path": "a"})).is_ok());
        for (tool, args) in [
            ("web_fetch", json!({"url": "https://example.com"})),
            ("write_file", json!({"path": "a", "content": "x"})),
            ("exec", json!({"command": "rm -rf /tmp/x"})),
            (
                "shell",
                json!({"command": "ls", "sandbox_policy": "full-access"}),
            ),
        ] {
            let error = guard.admit(tool, &args).unwrap_err();
            assert!(
                matches!(error, Error::PermissionDenied(_)),
                "{tool}: {error}"
            );
        }

        // 被拒绝的调用写入审计
        let audit = std::fs::read_dir(Paths::with_base(dir.path().to_path_buf()).audit_dir())
            .expect("audit dir")
            .flatten()
            .map(|entry| std::fs::read_to_string(entry.path()).unwrap_or_default())
            .collect::<String>();
        assert!(audit.contains("\"rejected\""), "{audit}");
        assert!(audit.contains("web_fetch"), "{audit}");
    }

    #[test]
    fn nested_guard_blocks_disabled_tools() {
        let dir = tempfile::tempdir().expect("tempdir");
        let paths =
            Paths::with_base_and_workspace(dir.path().to_path_buf(), dir.path().to_path_buf());
        std::fs::write(paths.toggles_file(), r#"{"tools": {"exec": false}}"#).unwrap();
        let ctx = tool_context(dir.path());
        let guard = NestedToolGuard::with_policy(&ctx, ToolPolicy::permissive(), paths);

        assert!(guard.admit("exec", &json!({"command": "ls"})).is_err());
        assert!(guard.admit("list_dir", &json!({"path": "."})).is_ok());
    }

    #[test]
    fn nested_guard_requires_host_for_unknown_file_effects() {
        let (dir, guard) = guard_with(ToolPolicy::permissive());
        let error = guard
            .admit(
                "unmodeled_tool",
                &json!({"path": dir.path().join("output")}),
            )
            .unwrap_err();
        assert!(error.to_string().contains("requires host path admission"));
    }
}
