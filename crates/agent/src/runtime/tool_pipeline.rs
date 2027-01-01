//! Guarded Tool Pipeline：把安全与观测逻辑从具体工具中集中出来。
//!
//! ```text
//! ToolCall
//!  → admission: Toggle → tool/pre-execute（listener 可改写参数或拒绝）
//!               → ExecutionContract → Policy → DangerousOperation → PathAccess → FileObservation → ExplicitConfirmation
//!  → tool/call（任一阶段拒绝则直接记录 outcome=rejected 的 tool/result）
//!  → execute（含 shell sandbox escalation 审批与重试）
//!  → tool/post-execute
//!  → classify outcome（自进化上报 / 学习提示）
//!  → tool/result + audit + 学习计数 + Layer4 追踪
//! ```
//!
//! 具体工具只需实现业务 `execute`，不再自行处理 permission / approval / audit。
//! 所有安全检查都作用于 listener 改写之后的最终参数。

use super::tool_exec::{
    full_access_retry_args, shell_action_is_run, shell_sandbox_escalation_reason,
};
use super::*;
use blockcell_core::config::ApprovalPolicy;
use blockcell_core::path_policy::{resolve_for_policy, PathOp, PolicyAction};
use blockcell_core::task_contract::VerificationPolicy;
use blockcell_tool_api::file_observation::ToolFileObservationOps;
use serde_json::{json, Value};

pub(super) fn file_version(
    observer: &dyn ToolFileObservationOps,
    path: &Path,
) -> std::io::Result<Option<FileVersion>> {
    observer.metadata(path).map(|metadata| {
        metadata.map(|metadata| FileVersion {
            len: metadata.version.len,
            modified: metadata.version.modified,
        })
    })
}

fn observed_text(observer: &dyn ToolFileObservationOps, path: &Path) -> std::io::Result<String> {
    String::from_utf8(observer.read_snapshot(path)?.content)
        .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))
}

/// A bounded diagnostic preview is not a complete, versioned read observation.
fn file_observation_required(observer: &dyn ToolFileObservationOps, path: &Path) -> String {
    const PREVIEW_CHARS: usize = 8000;
    const PREVIEW_BYTES: usize = PREVIEW_CHARS * 4;
    let preview = observer.preview(path, PREVIEW_BYTES, PREVIEW_CHARS);
    let mut error = serde_json::json!({
        "error": format!(
            "FS_NOT_OBSERVED: {} has no recorded read observation. Call read_file on this path, inspect the content, then retry. A diagnostic preview does not satisfy the read requirement.",
            path.display()
        ),
        "code": "FS_NOT_OBSERVED",
        "next_action": "read_file",
        "path": path.to_string_lossy(),
    });
    match preview {
        Ok(preview) => {
            error["current_content"] = serde_json::json!(preview.content);
            error["current_content_truncated"] = serde_json::json!(preview.truncated);
        }
        Err(read_error) => error["preview_error"] = serde_json::json!(read_error.to_string()),
    }
    error.to_string()
}

fn canonicalize_shell_tool_call_with_runtime(
    runtime: &dyn blockcell_tool_api::ToolRuntime,
    call: &ToolCallRequest,
) -> ToolCallRequest {
    let Some(args) = runtime.canonical_shell_args(&call.name, &call.arguments) else {
        return call.clone();
    };
    let mut canonical = call.clone();
    canonical.name = "shell".to_string();
    canonical.arguments = args;
    canonical
}

#[cfg(test)]
fn canonicalize_shell_tool_call(call: &ToolCallRequest) -> ToolCallRequest {
    canonicalize_shell_tool_call_with_runtime(
        &blockcell_tools::runtime_adapter::LocalToolRuntime,
        call,
    )
}

#[cfg(test)]
mod shell_wrapper_tests {
    use super::canonicalize_shell_tool_call;
    use blockcell_core::types::ToolCallRequest;
    use serde_json::json;

    #[test]
    fn canonicalization_keeps_call_id_for_original_wrapper_result() {
        let original = ToolCallRequest {
            id: "call-123".to_string(),
            name: "shell_run".to_string(),
            arguments: json!({"command":"echo hi"}),
            thought_signature: None,
        };
        let canonical = canonicalize_shell_tool_call(&original);
        assert_eq!(canonical.id, original.id);
        assert_eq!(canonical.name, "shell");
        assert_eq!(canonical.arguments["action"], "run");
        assert_eq!(original.name, "shell_run");
    }
}

#[derive(Clone, Copy)]
pub(super) enum InvocationPolicy {
    Direct(VerificationPolicy),
}

/// 单次工具调用在管线中流动的状态。
pub(crate) struct ToolInvocation<'a> {
    pub(crate) call: &'a ToolCallRequest,
    pub(crate) original_name: &'a str,
    pub(crate) msg: &'a InboundMessage,
    /// 经 listener 改写后、被所有 guard 检查并最终交给工具的参数。
    pub(crate) args: serde_json::Value,
    /// Policy 阶段已获得用户显式确认，后续审批阶段不再重复询问。
    pub(crate) policy_confirmed: bool,
    /// DangerousOperation 阶段已获得用户批准。与 `policy_confirmed` 的区别：
    /// 危险命令批准只证明"用户同意这条命令"，作用域限于本次调用——可以跳过
    /// 后续确认弹窗，但不能把 Confirm 级路径写入会话级授权缓存。
    pub(crate) dangerous_confirmed: bool,
    active_skill_dir: Option<PathBuf>,
    policy: Option<InvocationPolicy>,
}

/// 工具实际执行后的返回内容。
pub(crate) struct ToolExecution {
    pub(crate) result_str: String,
    pub(crate) result_json: serde_json::Value,
    pub(crate) duration_ms: u64,
    pub(crate) outcome: ToolOutcome,
    pub(crate) idempotency: Idempotency,
}

impl ToolExecution {
    pub(crate) fn is_error(&self) -> bool {
        self.outcome.is_error()
    }
}

/// 准入阶段拒绝时直接作为工具结果返回给模型的字符串。
type GuardResult = std::result::Result<(), String>;

#[derive(Debug, Clone, Copy)]
enum AdmissionStage {
    Toggle,
    PreExecute,
    ExecutionContract,
    Policy,
    DangerousOperation,
    PathAccess,
    FileObservation,
    /// 工具声明 [`blockcell_tool_api::Tool::requires_confirmation`] 时要求用户显式确认（P2-3）。
    /// 判定依据是"是否需要确认"这一声明，而非执行环境，也不是硬编码的工具名。
    ExplicitConfirmation,
}

/// pre-execute 必须先于所有安全检查，确保检查的是 listener 改写后的最终参数。
const ADMISSION_STAGES: [AdmissionStage; 8] = [
    AdmissionStage::Toggle,
    AdmissionStage::PreExecute,
    AdmissionStage::ExecutionContract,
    AdmissionStage::Policy,
    AdmissionStage::DangerousOperation,
    AdmissionStage::PathAccess,
    AdmissionStage::FileObservation,
    AdmissionStage::ExplicitConfirmation,
];

fn workspace_auto_command(
    runtime: &dyn blockcell_tool_api::ToolRuntime,
    tool_name: &str,
    args: &serde_json::Value,
) -> Option<String> {
    let field = |key: &str| args.get(key).and_then(|value| value.as_str()).unwrap_or("");
    match tool_name {
        "exec" => args
            .get("command")
            .and_then(|value| value.as_str())
            .map(str::to_string),
        "shell" => match args
            .get("action")
            .and_then(|value| value.as_str())
            .unwrap_or("run")
        {
            "run" => args
                .get("command")
                .and_then(|value| value.as_str())
                .map(str::to_string),
            "write_stdin" => {
                Some(runtime.preview_session_stdin(field("session_id"), field("input")))
            }
            _ => None,
        },
        _ => None,
    }
}

// Registered memory-writing tools. `auto_memory` is a background subsystem,
// not a tool in the registry, so it must not appear here (a dead entry makes
// future readers believe such a tool exists).
const MEMORY_WRITE_TOOLS: [&str; 3] = ["memory_manage", "memory_upsert", "memory_forget"];

/// 成功的工具调用对应的领域事件：记忆写入、后台子代理启动。
fn semantic_tool_event(call: &ToolCallRequest, result: &serde_json::Value) -> Option<AgentEvent> {
    let tool_name = call.name.clone();
    let call_id = call.id.clone();
    if MEMORY_WRITE_TOOLS.contains(&call.name.as_str()) {
        return Some(AgentEvent::MemoryWrite { tool_name, call_id });
    }
    if matches!(call.name.as_str(), "spawn" | "agent") {
        let task_id = result.get("task_id")?.as_str()?.to_string();
        return Some(AgentEvent::SubagentSpawn {
            task_id,
            tool_name,
            call_id,
        });
    }
    None
}

/// 工具结论对技能进化的意义：`Some(is_error)` 表示计入观察窗口，`None` 表示不计入。
///
/// 只有"工具已执行并明确失败"才算技能缺陷；取消、超时、结果未知、执行前被拒绝或未开始
/// 都不是技能本身的问题，既不触发进化，也不污染观察窗口的错误率。
pub(super) fn evolution_signal(outcome: ToolOutcome) -> Option<bool> {
    match outcome {
        ToolOutcome::Succeeded => Some(false),
        ToolOutcome::Failed => Some(true),
        ToolOutcome::Rejected
        | ToolOutcome::Cancelled
        | ToolOutcome::TimedOut
        | ToolOutcome::NotStarted
        | ToolOutcome::Unknown => None,
    }
}

/// Unknown ≠ Failed：调用可能已经生效，必须先对账再决定是否重试。
fn unknown_outcome_hint(tool_name: &str) -> String {
    format!(
        "[系统] 工具 `{tool_name}` 的执行结果未知（超时或中断，操作可能已经生效）。\
        不要直接重试；先查询目标状态确认是否已生效，无法确认时请用户决定是否重试。"
    )
}

fn edit_old_texts_match_uniquely(content: &str, args: &serde_json::Value) -> bool {
    let edits: Vec<&serde_json::Value> = match args.get("edits") {
        Some(serde_json::Value::Array(edits)) => edits.iter().collect(),
        Some(_) => return false,
        None => vec![args],
    };
    if edits.is_empty() {
        return false;
    }

    let mut content = content.to_string();
    for edit in edits {
        let Some(old_text) = edit
            .get("old_text")
            .and_then(serde_json::Value::as_str)
            .or_else(|| edit.get("old_string").and_then(serde_json::Value::as_str))
            .filter(|text| !text.is_empty())
        else {
            return false;
        };
        let Some(new_text) = edit
            .get("new_text")
            .and_then(serde_json::Value::as_str)
            .or_else(|| edit.get("new_string").and_then(serde_json::Value::as_str))
        else {
            return false;
        };
        if content.matches(old_text).count() != 1 {
            return false;
        }
        content = content.replacen(old_text, new_text, 1);
    }
    true
}

impl AgentRuntime {
    #[cfg(test)]
    pub(crate) async fn execute_tool_call(
        &mut self,
        tool_call: &ToolCallRequest,
        msg: &InboundMessage,
        active_skill_dir: Option<PathBuf>,
    ) -> ToolCallOutput {
        self.execute_tool_call_prefetched(tool_call, msg, active_skill_dir, None)
            .await
    }

    /// 与 [`Self::execute_tool_call`] 相同，但可携带只读预取结果；命中时跳过工具体执行，
    /// 仍完整走准入 / 事件 / 审计 / 归类流程。
    #[cfg(test)]
    pub(crate) async fn execute_tool_call_prefetched(
        &mut self,
        tool_call: &ToolCallRequest,
        msg: &InboundMessage,
        active_skill_dir: Option<PathBuf>,
        prefetched: Option<super::prefetch::PrefetchedToolResult>,
    ) -> ToolCallOutput {
        // 管线 future 较大，放到堆上避免把调用方（主循环）的 future 撑大导致栈溢出。
        Box::pin(self.run_tool_pipeline(tool_call, msg, active_skill_dir, prefetched, None)).await
    }

    pub(crate) async fn execute_tool_call_with_verification_policy(
        &mut self,
        tool_call: &ToolCallRequest,
        msg: &InboundMessage,
        active_skill_dir: Option<PathBuf>,
        prefetched: Option<super::prefetch::PrefetchedToolResult>,
        policy: VerificationPolicy,
    ) -> ToolCallOutput {
        Box::pin(self.run_tool_pipeline(
            tool_call,
            msg,
            active_skill_dir,
            prefetched,
            Some(InvocationPolicy::Direct(policy)),
        ))
        .await
    }

    pub(super) async fn run_tool_pipeline(
        &mut self,
        tool_call: &ToolCallRequest,
        msg: &InboundMessage,
        active_skill_dir: Option<PathBuf>,
        prefetched: Option<super::prefetch::PrefetchedToolResult>,
        policy: Option<InvocationPolicy>,
    ) -> ToolCallOutput {
        let original_name = tool_call.name.clone();
        if self.turn.plan_only || (original_name == "plugin_project" && !crate::desktop_project::plugin_tool_available(msg))
            || !self.tool_within_capability(&original_name, &tool_call.arguments) {
            let denied = scoped_tool_denied_result(&original_name);
            self.record_unexecuted_tool_call(tool_call, msg, ToolOutcome::Rejected, &denied)
                .await;
            return ToolCallOutput::rejected(denied);
        }
        if original_name == "tool_search" {
            if self.turn.tool_search_calls >= 2 {
                let denied = serde_json::json!({
                    "error": "Tool discovery budget exhausted for this user turn.",
                    "code": "DISCOVERY_BUDGET_EXHAUSTED", "tool": "tool_search",
                    "hint": "At most two searches (initial query plus one reformulation) are allowed across all loops. Use existing results, explain the limitation or ask for clarification. Do not retry discovery or bypass a denial."
                }).to_string();
                self.record_unexecuted_tool_call(tool_call, msg, ToolOutcome::Rejected, &denied)
                    .await;
                return ToolCallOutput::rejected(denied);
            }
            self.turn.tool_search_calls += 1;
        }
        // 预取阶段已触发过 tool/pre-execute：以（可能被 listener 改写后的）
        // 预取参数为准并跳过重复触发，保证 hook 每次调用只执行一次且
        // 后续准入检查作用于同一组参数。
        let pre_execute_done = prefetched.is_some();
        let mut args = prefetched
            .as_ref()
            .map(|prefetched| prefetched.args.clone())
            .unwrap_or_else(|| tool_call.arguments.clone());
        if let Some(canonical_args) = self
            .services
            .tool_runtime()
            .canonical_shell_args(&original_name, &args)
        {
            args = canonical_args;
        }
        let mut canonical_call = canonicalize_shell_tool_call_with_runtime(
            self.services.tool_runtime().as_ref(),
            tool_call,
        );
        canonical_call.arguments = args.clone();
        let tool_call = &canonical_call;
        if tool_call.name == "shell" {
            args = self.services.tool_runtime().normalize_shell_args(args);
        }
        if tool_call.name == "shell"
            && args
                .get("action")
                .and_then(|value| value.as_str())
                .unwrap_or("run")
                == "run"
        {
            if let Some(object) = args.as_object_mut() {
                if !object.contains_key("sandbox_policy") {
                    if let Some(policy) = self.config.tools.exec.shell_override() {
                        object.insert(
                            "sandbox_policy".to_string(),
                            serde_json::Value::String(policy.to_owned()),
                        );
                    }
                }
            }
        }
        let mut inv = ToolInvocation {
            call: tool_call,
            original_name: &original_name,
            msg,
            args,
            policy_confirmed: false,
            dangerous_confirmed: false,
            active_skill_dir: active_skill_dir.clone(),
            policy,
        };
        let workspace = self.turn.workspace.clone();
        let _lease = match &workspace {
            Some(shared) => shared.enter(&inv.call.name).await,
            None => None,
        };
        if let Err(denied) = self.admit_tool_call(&mut inv, pre_execute_done).await {
            self.record_rejected_tool_call(&inv, &denied).await;
            return ToolCallOutput::rejected(denied);
        }
        let checklist = self.turn.agent_team.is_some() && inv.call.name == "update_plan";
        if checklist && !agent_team::checklist(&inv.args) {
            let reason = r#"Use only {"plan":[{"step":"...","status":"pending"}]}. The checklist does not dispatch work."#;
            self.record_rejected_tool_call(&inv, reason).await;
            return ToolCallOutput::rejected(reason.into());
        }
        if !checklist && self.one_shot_cli_auto_coding && self.turn.coding.enabled && !self.turn.coding.review
            && self.turn.assignment.is_none() && inv.call.name == "update_plan"
        {
            if let Err(reason) = coding_contract::validate_personal_review(&self.turn.coding, &inv.args["plan"]) {
                self.record_rejected_tool_call(&inv, &reason).await;
                return ToolCallOutput::rejected(reason);
            }
        }
        let contract = if !checklist && self.one_shot_cli_auto_coding && self.turn.coding.context.is_some()
            && inv.call.name == "update_plan" && !self.turn.coding.review
        {
            match coding_contract::CodingContract::prepare(&self.turn.coding, &inv.args) {
                Ok(contract) => contract,
                Err(reason) => {
                    self.record_rejected_tool_call(&inv, &reason).await;
                    return ToolCallOutput::rejected(reason);
                }
            }
        } else {
            None
        };
        if !checklist && self.one_shot_cli_auto_coding && self.turn.coding.enabled && inv.call.name == "update_plan" {
            if let Some(plan) = inv.args.get_mut("plan") {
                self.turn.coding.align_cursor(plan, &crate::desktop_project::workspace(&self.paths));
            }
        }
        self.record_tool_attempt(tool_call, &inv.args, msg, true)
            .await;

        if inv.call.name == "list_tasks"
            && (crate::desktop_project::active() || self.turn.team.is_some())
        {
            if let Some((ids, wait)) = self.turn.delegations.wait_targets(&inv.args) {
                let token = blockcell_core::current_abort_token()
                    .unwrap_or_else(|| self.abort_token.clone());
                tokio::select! {
                    _ = token.cancelled() => {},
                    _ = tokio::time::timeout(wait, self.task_manager.wait_for_group(&ids)) => {},
                }
            }
        }

        if matches!(inv.call.name.as_str(), "agent" | "spawn") {
            let parent = self.turn.team.as_ref()
                .filter(|_|crate::desktop_project::active())
                .map(|team| &team.parent)
                .or_else(|| {
                    self.turn
                        .coding
                        .context
                        .as_ref()
                        .map(|context| &context.parent)
                });
            if let Some(parent) = parent {
                parent.get_or_init(|| {
                    let (steering, sender) = SteeringChannel::new(1);
                    tokio::sync::Mutex::new(self.fork_for_message_task(
                        steering,
                        sender,
                        self.abort_token.child(),
                    ))
                });
            }
        }
        let mut ctx = self.build_tool_context(msg, active_skill_dir);
        if inv.call.name == "shell" {
            ctx.session_key = crate::desktop_project::shell_session(&ctx.session_key);
        }
        if inv.call.name == "exec" {
            if let Some(working_dir) = inv.args.get("working_dir").and_then(|value| value.as_str())
            {
                let root = resolve_for_policy(&self.resolve_path(working_dir));
                if self.path_policy.evaluate(&root, PathOp::Write) != PolicyAction::Deny {
                    if let Some(roots) = ctx.sandbox_writable_roots.as_mut() {
                        if !roots.contains(&root) {
                            roots.push(root);
                        }
                    }
                }
            }
        }
        let before = if workspace.is_some() || self.turn.coding.enabled {
            workspace_coordinator::WorkspaceCoordinator::snapshots(self, &inv.call.name, &inv.args)
        } else {
            Vec::new()
        };
        let mut outcome = self.execute_guarded_tool(&mut inv, ctx, prefetched).await;
        let tracked_write = !before.is_empty() && !outcome.is_error();
        if !before.is_empty() {
            workspace_coordinator::WorkspaceCoordinator::reconcile(self, before, tracked_write);
        }
        let mut current_diagnostics = Vec::new();
        if self.turn.coding.enabled
            && inv.call.name == "update_plan"
            && outcome.outcome == ToolOutcome::Succeeded
        {
            if let (Some(context), Some(contract)) = (&self.turn.coding.context, contract) {
                context.freeze_contract(contract);
            }
            self.turn.coding.observe_plan(&outcome.result_json["steps"]);
            if self.one_shot_cli_auto_coding && !self.turn.coding.review {
                self.turn.coding.require_reads(&inv.args["read_before_edit"]);
            }
        }
        if self.turn.coding.enabled
            && !self.turn.coding.review
            && matches!(inv.call.name.as_str(), "shell" | "exec" | "job_output")
            && outcome.result_json["exit_code"]
                .as_i64()
                .is_some_and(|code| code != 0)
        {
            let inline = outcome.result_str.len() < 32768
                && outcome.result_str == outcome.result_json.to_string();
            current_diagnostics = coding_workflow::diagnostics(
                &mut outcome.result_json,
                &crate::desktop_project::workspace(&self.paths),
            );
            self.turn.coding.invalidate_diagnostics();
            if !current_diagnostics.is_empty() {
                self.turn
                    .coding
                    .diagnostics
                    .clone_from(&current_diagnostics);
                if inline {
                    outcome.result_str = outcome.result_json.to_string();
                }
            }
        }
        if self.turn.coding.enabled && !outcome.is_error()
            && matches!(inv.call.name.as_str(), "grep" | "glob" | "list_dir" | "read_file")
        {
            self.turn.coding.explored = true;
        }
        if self.turn.coding.enabled
            && !outcome.is_error()
            && matches!(inv.call.name.as_str(), "read_file" | "list_dir")
        {
            let targets = self
                .extract_path_accesses(&inv.call.name, &inv.args)
                .into_iter()
                .map(|access| {
                    let path = self.resolve_path(&access.path);
                    if inv.call.name == "list_dir" {
                        path.join("AGENTS.md")
                    } else {
                        path
                    }
                })
                .collect::<Vec<_>>();
            let rules = self.coding_rules(&targets, &msg.channel);
            if inv.call.name == "read_file" {
                let root = crate::desktop_project::workspace(&self.paths);
                if (self.one_shot_cli_auto_coding || self.turn.agent_team.is_some()) && !self.turn.coding.review && inv.args["view"] != "outline"
                    && outcome.result_str.chars().count() <= self.response_cache.max_result_size_chars()
                {
                    self.turn.coding.accept_reads(&outcome.result_json, &root);
                }
                for target in &targets {
                    if let Ok(path) = target.strip_prefix(&root) {
                        self.turn
                            .coding
                            .inspected
                            .insert(path.display().to_string());
                    }
                }
            }
            if !rules.is_empty() && outcome.result_json.is_object() {
                outcome.result_json["project_rules"] = json!(rules);
                outcome.result_str = outcome.result_json.to_string();
            }
        }
        if self.turn.coding.enabled && !outcome.is_error() && outcome.result_json.is_object() {
            if let Some(check) = coding_contract::browser_test_check(&inv.call.name, &inv.args) {
                outcome.result_json["test_runtime_check"] = json!(check);
                outcome.result_str = outcome.result_json.to_string();
            }
        }
        let mut evidence = self
            .tool_registry
            .get(&inv.call.name)
            .map(|tool| {
                super::task_progress::ToolEvidence::from_execution_with_runtime(
                    self.services.tool_runtime().as_ref(),
                    tool.as_ref(),
                    &inv.args,
                    &outcome.result_json,
                    &self.config.agents.defaults.verification,
                )
            })
            .unwrap_or_default();

        evidence.diagnostics = current_diagnostics;
        if tracked_write && evidence.effect == blockcell_tool_api::evidence::WorkspaceEffect::Changed {
            self.turn.coding.tracked_writes += 1;
        }
        if (self.one_shot_cli_auto_coding || self.turn.agent_team.is_some()) && self.turn.coding.enabled && !self.turn.coding.review {
            use blockcell_tool_api::evidence::WorkspaceEffect;
            match inv.call.name.as_str() {
                "write_file" | "edit_file" | "apply_patch" if !outcome.is_error() => {
                    let root = crate::desktop_project::workspace(&self.paths);
                    self.turn.coding.interface_review.wrote(&root, &inv.args);
                }
                "shell" | "exec" | "job_output" if matches!(evidence.effect, WorkspaceEffect::Changed | WorkspaceEffect::Unknown) => {
                    self.turn.coding.interface_review = Default::default();
                }
                _ => {}
            }
        }
        if self.turn.coding.enabled
            && evidence.failed
            && evidence.check_candidate
            && evidence.diagnostics.is_empty()
        {
            self.turn.coding.invalidate_diagnostics();
        }
        self.after_tool_execute(&inv, &outcome).await;
        let learning_hint = self.classify_tool_outcome(tool_call, &outcome).await;
        self.record_tool_result(&inv, &outcome).await;

        // 结果未知时提示先对账，避免模型直接重试造成重复副作用；再追加学习提示，让 LLM 自然地回复用户
        let reconcile_hint = (outcome.outcome == ToolOutcome::Unknown)
            .then(|| unknown_outcome_hint(&tool_call.name));
        let text = [reconcile_hint, learning_hint]
            .into_iter()
            .flatten()
            .fold(outcome.result_str, |text, hint| format!("{text}\n\n{hint}"));
        ToolCallOutput {
            evidence,
            text,
            outcome: outcome.outcome,
        }
    }

    pub(super) async fn admit_team_call(
        &mut self,
        call: &ToolCallRequest,
        msg: &InboundMessage,
    ) -> std::result::Result<ToolCallRequest, String> {
        let mut inv = ToolInvocation {
            call, original_name: &call.name, msg, args: call.arguments.clone(),
            policy_confirmed: false, dangerous_confirmed: false, active_skill_dir: None, policy: None,
        };
        if let Err(reason) = self.admit_tool_call(&mut inv, false).await {
            self.record_rejected_tool_call(&inv, &reason).await;
            return Err(reason);
        }
        Ok(ToolCallRequest { arguments: inv.args, ..call.clone() })
    }

    async fn admit_tool_call(
        &mut self,
        inv: &mut ToolInvocation<'_>,
        pre_execute_done: bool,
    ) -> GuardResult {
        for stage in ADMISSION_STAGES {
            if pre_execute_done && matches!(stage, AdmissionStage::PreExecute) {
                continue;
            }
            match stage {
                AdmissionStage::Toggle => self.guard_disabled_toggles(inv),
                AdmissionStage::PreExecute => self.dispatch_tool_pre_execute(inv).await,
                AdmissionStage::ExecutionContract => self.guard_execution_contract(inv),
                AdmissionStage::Policy => self.guard_tool_policy(inv).await,
                AdmissionStage::DangerousOperation => self.guard_dangerous_operation(inv).await,
                AdmissionStage::PathAccess => self.guard_path_access(inv).await,
                AdmissionStage::FileObservation => self.guard_file_observation(inv),
                AdmissionStage::ExplicitConfirmation => self.guard_explicit_confirmation(inv).await,
            }?;
        }
        if inv.call.name == "apply_patch"
            || (inv.call.name == "write_file" && inv.args.get("files").is_some())
        {
            self.guard_file_observation(inv)?;
        }
        Ok(())
    }

    fn scoped_write_targets(&self, inv: &ToolInvocation<'_>) -> std::result::Result<Vec<PathBuf>, String> {
        let files = team::write_targets(&inv.call.name, &inv.args).map_err(str::to_owned)?;
        let root = crate::desktop_project::workspace(&self.paths);
        let canonical_root = resolve_for_policy(&root);
        let mut targets = Vec::with_capacity(files.len());
        for file in files {
            if file.get("file_path").is_some() && file.get("path").is_some() {
                return Err("Ambiguous child write path".into());
            }
            let path = file["path"].as_str().ok_or("Missing child write path")?;
            let requested = self.resolve_path(path);
            let relative = requested
                .strip_prefix(&root)
                .or_else(|_| requested.strip_prefix(&canonical_root))
                .map_err(|_| "Write outside delegated workspace")?;
            let target = resolve_for_policy(&requested);
            if file.get("delete").is_some()
                || file.get("move_to").is_some()
                || relative.components().any(|part| matches!(part, std::path::Component::ParentDir))
                || canonical_root.join(relative) != target
            {
                return Err("Write outside delegated scope".into());
            }
            targets.push(target);
        }
        Ok(targets)
    }

    fn guard_execution_contract(&self, inv: &mut ToolInvocation<'_>) -> GuardResult {
        if inv.call.name == "apply_patch" {
            if let Some(files) = blockcell_tool_api::patch::decode(&inv.args).map_err(|error| error.to_string())? {
                inv.args = files;
            }
        }
        if (self.turn.agent_team.is_some() || self.turn.workspace.is_some()) && matches!(inv.call.name.as_str(), "agent"|"spawn") {
            return Err(
                "Direct delegation is disabled. Use only the available tools.".into(),
            );
        }
        if let Some(scope) = &self.turn.child_scope {
            if self.turn.assignment.is_some() && matches!(inv.call.name.as_str(), "read_file" | "list_dir" | "grep" | "glob") {
                let root = resolve_for_policy(&crate::desktop_project::workspace(&self.paths));
                let outside = self.extract_path_accesses(&inv.call.name, &inv.args).iter().any(|access| {
                    !resolve_for_policy(&self.resolve_path(&access.path)).starts_with(&root)
                });
                if outside || crate::desktop_project::current_grant().is_some_and(|grant| !grant.allows_child_read(&inv.call.name, &inv.args)) {
                    return Err("Read outside delegated workspace".into());
                }
            }
            if matches!(
                inv.call.name.as_str(),
                "edit_file" | "write_file" | "apply_patch"
            ) {
                for target in self.scoped_write_targets(inv)? {
                    if !scope.iter().any(|entry| entry.allows(&target)) {
                        return Err("Write outside delegated scope".into());
                    }
                }
            }
        } else if (crate::desktop_project::active() || self.turn.agent_team.is_some() || self.turn.workspace.is_some())
            && matches!(
                inv.call.name.as_str(),
                "write_file"
                    | "edit_file"
                    | "apply_patch"
                    | "file_ops"
                    | "shell"
                    | "exec"
                    | "shell_run"
                    | "shell_input"
            )
            && self.task_manager.workspace_busy(&resolve_for_policy(&crate::desktop_project::workspace(&self.paths)))
            && !self.scoped_write_targets(inv).is_ok_and(|targets| {
                targets.iter().all(|target| !self.task_manager.workspace_busy(target))
            })
        {
            return Err(json!({
                "code": "WORKSPACE_BUSY",
                "error": "A delegated task is editing this scope. Wait with list_tasks, then re-read affected files before retrying. Independent file writes may proceed."
            }).to_string());
        }
        if self.turn.coding.review && !coding_workflow::review_allows(&inv.call.name, &inv.args) {
            return Err("Read-only review rejected the final tool arguments".into());
        }
        let Some(tool) = self.tool_registry.get(&inv.call.name) else {
            return Ok(());
        };
        let annotations = if tool.accepts_execution_annotations() {
            blockcell_tool_api::evidence::ExecutionAnnotations::parse(&inv.args)
                .map_err(|error| error.to_string())?
        } else {
            blockcell_tool_api::evidence::ExecutionAnnotations::default()
        };
        // Run immediately after PreExecute, before approvals or any file reads.
        // A listener may strengthen a contract but cannot erase a turn policy.
        let forbidden = matches!(inv.policy, Some(InvocationPolicy::Direct(policy)) if !policy.permits_execution())
            || annotations
                .task_contract
                .as_ref()
                .is_some_and(|contract| !contract.verification.permits_execution());
        if forbidden && inv.call.name == "update_plan" && coding_contract::claims_execution(&inv.args) {
            return Err("Verification is deferred or forbidden. Describe source evidence instead of claiming execution.".into());
        }
        if forbidden
            && self
                .services
                .tool_runtime()
                .violates_verification_prohibition(tool.as_ref(), &inv.args)
        {
            return Err(self
                .services
                .tool_runtime()
                .prohibited_execution_hint()
                .into());
        }
        Ok(())
    }

    /// 被拒绝的调用同样产生 durable 的 tool/result，保证拦截行为可审计、可回放。
    /// 审计记录使用经 listener 改写、实际被 guard 检查的参数。
    async fn record_rejected_tool_call(&mut self, inv: &ToolInvocation<'_>, denied: &str) {
        self.record_unexecuted(inv.call, &inv.args, inv.msg, ToolOutcome::Rejected, denied)
            .await;
    }

    /// 没有执行的调用（被拒绝、未开始）以 tool/result 收尾，保证模型提议的每个调用都有结论。
    /// `result_text` 是返回给模型的内容，JSON 对象原样记录，其余包装为 `{"error": ...}`。
    pub(crate) async fn record_unexecuted_tool_call(
        &mut self,
        call: &ToolCallRequest,
        msg: &InboundMessage,
        outcome: ToolOutcome,
        result_text: &str,
    ) {
        self.record_unexecuted(call, &call.arguments, msg, outcome, result_text)
            .await;
    }

    async fn record_unexecuted(
        &mut self,
        call: &ToolCallRequest,
        args: &serde_json::Value,
        msg: &InboundMessage,
        outcome: ToolOutcome,
        result_text: &str,
    ) {
        self.record_tool_attempt(call, args, msg, false).await;
        let result = serde_json::from_str::<serde_json::Value>(result_text)
            .ok()
            .filter(serde_json::Value::is_object)
            .unwrap_or_else(|| serde_json::json!({ "error": result_text }));
        self.finish_tool_event(call, args, msg, outcome, result, 0).await;
    }

    pub(super) async fn finish_tool_event(
        &mut self,
        call: &ToolCallRequest,
        args: &serde_json::Value,
        msg: &InboundMessage,
        outcome: ToolOutcome,
        result: serde_json::Value,
        duration_ms: u64,
    ) {
        self.audit_tool_call(call, args, result.clone(), msg, outcome, duration_ms)
            .await;
        self.dispatch_event(
            msg,
            &persist_session_key_for(msg),
            &mut AgentEvent::ToolResult {
                tool_name: call.name.clone(),
                call_id: call.id.clone(),
                result,
                duration_ms,
                outcome,
                idempotency: self.tool_registry.idempotency(&call.name, args),
            },
        )
        .await;
    }

    /// A tool/call event records an attempt, including calls denied before execution.
    pub(super) async fn record_tool_attempt(
        &mut self,
        call: &ToolCallRequest,
        args: &serde_json::Value,
        msg: &InboundMessage,
        admitted: bool,
    ) {
        self.dispatch_event(
            msg,
            &persist_session_key_for(msg),
            &mut AgentEvent::ToolCall {
                admitted,
                tool_name: call.name.clone(),
                call_id: call.id.clone(),
                arguments: args.clone(),
                environment: self.tool_registry.execution_environment(&call.name, args),
            },
        )
        .await;
    }

    /// 审计记录以回合 id 作为 trace_id，并携带 call_id 与执行结论，与 Session Event Log 对齐。
    async fn audit_tool_call(
        &self,
        call: &ToolCallRequest,
        args: &serde_json::Value,
        result: serde_json::Value,
        msg: &InboundMessage,
        outcome: ToolOutcome,
        duration_ms: u64,
    ) {
        // Audit must use the same session key as the `tool/call` event and the
        // persisted session log; cron delivery resolves to the target session.
        let session_key = persist_session_key_for(msg);
        // 与 `tool/call` 事件同名对齐：审计同样记录本次调用声明的执行环境。
        let environment = self.tool_registry.execution_environment(&call.name, args);
        // 写盘 + 双锁（AUDIT_WRITE_LOCK + fs2 advisory）可能耗时数 ms，移入
        // spawn_blocking 避免阻塞 async worker；调用点串行 await，哈希链顺序不变。
        let logger = std::sync::Arc::clone(&self.audit_logger);
        let tool_name = call.name.clone();
        let params = args.clone();
        let trace_id = self.turn.id.clone();
        let call_id = call.id.clone();
        let outcome_str = outcome.as_str();
        let env_str = environment.as_str();
        match blockcell_core::blocking::spawn_blocking(move || {
            let mut logger = logger.lock().unwrap_or_else(|e| e.into_inner());
            logger.set_session_id(&session_key);
            logger.log_tool_call_audit(blockcell_runtime_api::audit::ToolCallAudit {
                tool_name: &tool_name,
                params,
                result,
                session_key: &session_key,
                trace_id,
                duration_ms: Some(duration_ms),
                call_id: Some(call_id),
                outcome: Some(outcome_str),
                environment: Some(env_str),
            })
        })
        .await
        {
            Ok(Ok(())) => {}
            Ok(Err(e)) => warn!(tool = %call.name, error = %e, "Tool-call audit write failed"),
            Err(e) => warn!(tool = %call.name, error = %e, "Tool-call audit task failed"),
        }
    }

    /// 非交互通道依据用户原文中的显式确认，交互通道走确认请求。
    pub(super) async fn approve_dangerous_operation(
        &mut self,
        tool_name: &str,
        args: &serde_json::Value,
        items: Vec<String>,
        msg: &InboundMessage,
    ) -> bool {
        if self.confirm_tx.is_none() {
            let prefix = format!("确认执行 {} ", tool_name);
            let supplied = msg
                .content
                .trim()
                .strip_prefix(&prefix)
                .and_then(|json| serde_json::from_str::<serde_json::Value>(json).ok());
            if supplied.as_ref() != Some(args) {
                return false;
            }
            // 文本确认按消息一次性消费：同一条用户消息最多放行一个危险操作。
            // 否则"确认执行"四字等价于本回合全部危险操作全权放行。
            let key = format!(
                "{}\u{1f}{}\u{1f}{}\u{1f}{}",
                msg.channel, msg.sender_id, msg.timestamp_ms, tool_name
            );
            let mut used = self
                .session_state
                .consumed_text_confirmations
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            // Fail closed at capacity instead of making old approvals replayable.
            if used.len() >= 1024 {
                return false;
            }
            used.insert(key)
        } else {
            self.confirm_dangerous_operation(tool_name, args, items, msg)
                .await
        }
    }

    /// Hard block: reject disabled tools at execution level (not just prompt filtering)
    fn guard_disabled_toggles(&self, inv: &ToolInvocation<'_>) -> GuardResult {
        let name = &inv.call.name;
        let disabled = self
            .services
            .toggle_settings(&self.paths)
            .disabled_for_skill(name);
        if self.turn.agent_team.is_some() && agent_team::is_tool(name)
            && (disabled.tools.contains("agent") || disabled.tools.contains("dispatch_team"))
        {
            return Err(disabled_tool_result(name));
        }
        if name == "apply_patch"
            && (disabled.tools.contains("write_file") || disabled.tools.contains("edit_file"))
        {
            return Err(disabled_tool_result(name));
        }
        if blockcell_core::tool_policy::invocation_names(inv.original_name, &inv.args)
            .any(|candidate| disabled.tools.contains(candidate))
        {
            return Err(disabled_tool_result(name));
        }
        // Also block disabled skills invoked as tools (skill scripts registered as tools)
        if disabled.skills.contains(name) {
            return Err(disabled_skill_result(name));
        }
        Ok(())
    }

    async fn guard_tool_policy(&mut self, inv: &mut ToolInvocation<'_>) -> GuardResult {
        if inv.msg.channel == "ghost" || inv.msg.metadata["ghost"] == true {
            let name = inv.call.name.as_str();
            if MEMORY_WRITE_TOOLS.contains(&name)
                || matches!(name, "knowledge_forget" | "auto_memory")
            {
                return Err("Ghost 只能提出记忆整理建议，不能直接修改正式记忆".into());
            }
            if name == "memory_maintenance" {
                let args = inv.args.as_object_mut().ok_or("无效的记忆维护参数")?;
                args.insert("dry_run".into(), json!(true));
            }
        }
        // Recheck after the hook: legacy shell actions can be rewritten.
        if inv.call.name == "shell" {
            self.guard_disabled_toggles(inv)?;
        }
        if !self.tool_within_capability(&inv.call.name, &inv.args) {
            return Err(scoped_tool_denied_result(&inv.call.name));
        }
        if self.turn.agent_team.is_some() && inv.call.name == "spawn_agent" {
            if let PolicyOutcome::Denied(reason) = self.check_tool_policy("agent", "agent", &inv.args, inv.msg).await {
                return Err(reason);
            }
        }
        if inv.call.name == "apply_patch" {
            if let Some(tool) = self.tool_registry.get("apply_patch") {
                tool.validate(&inv.args)
                    .map_err(|error| error.to_string())?;
            }
            crate::desktop_project::validate("apply_patch", &inv.args)
                .map_err(|error| error.to_string())?;
            for file in inv.args["files"].as_array().into_iter().flatten() {
                if file["delete"] == true || file.get("move_to").is_some() {
                    let operation = if file["delete"] == true {
                        "delete"
                    } else {
                        "move"
                    };
                    let args = json!({"action":operation,"path":file["path"],"destination":file["move_to"]});
                    if !self.tool_within_capability("file_ops", &args)
                        || self
                            .services
                            .toggle_settings(&self.paths)
                            .disabled_for_skill("file_ops")
                            .tools
                            .contains("file_ops")
                    {
                        return Err(scoped_tool_denied_result("file_ops"));
                    }
                    if let PolicyOutcome::Denied(reason) = self
                        .check_tool_policy("file_ops", "file_ops", &args, inv.msg)
                        .await
                    {
                        return Err(reason);
                    }
                }
                let base = if file.get("edits").is_some() {
                    "edit_file"
                } else {
                    "write_file"
                };
                for path in [file["path"].as_str(), file["move_to"].as_str()]
                    .into_iter()
                    .flatten()
                {
                    let mut args = file.clone();
                    args["path"] = json!(path);
                    if let PolicyOutcome::Denied(reason) =
                        self.check_tool_policy(base, base, &args, inv.msg).await
                    {
                        return Err(reason);
                    }
                }
            }
        }
        match self
            .check_tool_policy(inv.original_name, &inv.call.name, &inv.args, inv.msg)
            .await
        {
            PolicyOutcome::Proceed => Ok(()),
            PolicyOutcome::ProceedConfirmed => {
                inv.policy_confirmed = true;
                Ok(())
            }
            PolicyOutcome::Denied(reason) => Err(serde_json::json!({
                "error": reason,
                "tool": inv.call.name,
                "policy": "tool_policy"
            })
            .to_string()),
        }
    }

    /// Dangerous-operation gate: require explicit user confirmation before executing
    /// self-destructive commands or destructive file operations.
    async fn guard_dangerous_operation(&mut self, inv: &mut ToolInvocation<'_>) -> GuardResult {
        if inv.policy_confirmed {
            return Ok(());
        }
        let tool_name = inv.call.name.as_str();
        let approval_policy =
            ApprovalPolicy::parse(self.config.tools.exec.approval_policy.as_deref())
                .map_err(|error| error.to_string())?;
        let workspace_auto = approval_policy == ApprovalPolicy::WorkspaceAuto
            && matches!(tool_name, "exec" | "shell" | "file_ops");
        let mut items = self
            .services
            .tool_runtime()
            .dangerous_operation_items(tool_name, &inv.args);
        if workspace_auto {
            if workspace_auto_command(self.services.tool_runtime().as_ref(), tool_name, &inv.args)
                .as_deref()
                .is_some_and(|command| {
                    self.services
                        .tool_runtime()
                        .requires_human_confirmation(command)
                })
                || self.workspace_auto_deletes_root(inv)
            {
                return Err(self.workspace_auto_denial(tool_name));
            }
            if items.is_empty() {
                return Ok(());
            }
            if self.workspace_auto_can_approve(inv) {
                return Ok(());
            }
            return Err(self.workspace_auto_denial(tool_name));
        }
        if items.is_empty() {
            return Ok(());
        }
        // 披露本次调用的执行环境（如 shell sandbox_policy=full-access）：批准
        // 危险命令会置 dangerous_confirmed 并短路 ExplicitConfirmation 阶段，
        // 提示若只显示 command 会让用户在不知情的情况下放行提权执行。
        let environment = self
            .tool_registry
            .execution_environment(tool_name, &inv.args);
        items.insert(0, format!("environment: {}", environment.as_str()));
        let interactive = self.confirm_tx.is_some();
        if self
            .approve_dangerous_operation(tool_name, &inv.args, items, inv.msg)
            .await
        {
            // 危险操作批准即视为本次调用的整体确认：后续的 PathAccess/ExplicitConfirmation
            // 阶段不再重复弹窗（Confirm 路径本次放行但不写入会话缓存，Deny 路径仍然硬性拒绝）。
            inv.dangerous_confirmed = true;
            Ok(())
        } else if matches!(tool_name, "exec" | "shell") {
            let denial = dangerous_exec_denied(tool_name, interactive);
            Err(if interactive {
                denial
            } else {
                format!("{}\n确认格式：确认执行 {} {}", denial, tool_name, inv.args)
            })
        } else {
            Err(dangerous_file_ops_denied())
        }
    }

    /// Check path safety before executing filesystem/exec tools
    async fn guard_path_access(&mut self, inv: &ToolInvocation<'_>) -> GuardResult {
        self.check_skill_path_permission_with_confirmation(
            &inv.call.name,
            &inv.args,
            inv.msg,
            inv.policy_confirmed || inv.dangerous_confirmed,
            inv.policy_confirmed,
            inv.active_skill_dir.as_deref(),
        )
        .await
        .map_err(|reason| crate::error::path_access_denied(&inv.call.name, &reason))
    }

    fn guard_file_observation(&mut self, inv: &ToolInvocation<'_>) -> GuardResult {
        if self.turn.coding.enabled
            && matches!(
                inv.call.name.as_str(),
                "write_file" | "edit_file" | "apply_patch"
            )
        {
            let targets = self
                .extract_path_accesses(&inv.call.name, &inv.args)
                .into_iter()
                .map(|access| self.resolve_path(&access.path))
                .collect::<Vec<_>>();
            let rules = self.coding_rules(&targets, &inv.msg.channel);
            if !rules.is_empty() {
                return Err(json!({"code":"PROJECT_RULES_CHANGED","error":"Review newly applicable repository guidance before retrying. No files written.","project_rules":rules}).to_string());
            }
        }
        if inv.call.name == "apply_patch" {
            for file in inv.args["files"].as_array().into_iter().flatten() {
                if let Some(path) = file["path"]
                    .as_str()
                    .filter(|_| file.get("content").is_none())
                {
                    self.guard_file_observation_path(inv, path)?;
                }
            }
            return Ok(());
        }
        if !matches!(inv.call.name.as_str(), "edit_file" | "write_file") {
            return Ok(());
        }
        if inv.call.name == "write_file" {
            if let Some(files) = inv.args.get("files").and_then(serde_json::Value::as_array) {
                for file in files {
                    if let Some(path) = file.get("path").and_then(serde_json::Value::as_str) {
                        self.guard_file_observation_path(inv, path)?;
                    }
                }
                return Ok(());
            }
        }
        let Some(path_str) = inv.args.get("path").and_then(serde_json::Value::as_str) else {
            return Ok(());
        };
        self.guard_file_observation_path(inv, path_str)
    }

    fn guard_file_observation_path(&self, inv: &ToolInvocation<'_>, path_str: &str) -> GuardResult {
        let path = self.resolve_observed_file_path(path_str);
        let observer = self.services.tool_file_observation();
        let metadata = observer.metadata(&path);
        let is_file = metadata
            .as_ref()
            .is_ok_and(|metadata| metadata.as_ref().is_some_and(|metadata| metadata.is_file));
        let current = metadata.map(|metadata| {
            metadata.map(|metadata| FileVersion {
                len: metadata.version.len,
                modified: metadata.version.modified,
            })
        });
        if inv.call.name == "write_file" && current.as_ref().is_ok_and(|version| version.is_none())
        {
            return Ok(());
        }

        let key = (inv.msg.session_key(), path.clone());
        let observed = self
            .session_state
            .file_observations
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .entries
            .get(&key)
            .cloned();
        match observed {
            None if inv.call.name == "edit_file" && is_file => {
                let content = observed_text(observer.as_ref(), &path).unwrap_or_default();
                if edit_old_texts_match_uniquely(&content, &inv.args) {
                    return Ok(());
                }
                Err(file_observation_required(observer.as_ref(), &path))
            }
            None => Err(file_observation_required(observer.as_ref(), &path)),
            Some((observed, digest))
                if current.as_ref().ok().and_then(|version| *version) != Some(observed)
                    || digest.as_ref().is_some_and(|expected| {
                        !observer
                            .read_snapshot(&path)
                            .is_ok_and(|snapshot| snapshot.sha256 == *expected)
                    }) =>
            {
                let still_matches = inv.call.name == "edit_file"
                    && observed_text(observer.as_ref(), &path)
                        .is_ok_and(|content| edit_old_texts_match_uniquely(&content, &inv.args));
                if still_matches {
                    Ok(())
                } else {
                    Err(serde_json::json!({
                        "error": format!(
                            "FS_STALE_VERSION: {} changed since you last read it — read_file it again, then retry",
                            path.display()
                        ),
                        "code": "FS_STALE_VERSION"
                    })
                    .to_string())
                }
            }
            Some(_) => Ok(()),
        }
    }

    fn resolve_observed_file_path(&self, path: &str) -> PathBuf {
        let path = self.resolve_path(path);
        self.services
            .tool_file_observation()
            .canonicalize(&path)
            .unwrap_or(path)
    }

    pub(super) fn record_file_observations(&self, session_key: &str, paths: &[String]) {
        for path in paths {
            self.update_file_observation(session_key, path, None);
        }
    }

    fn update_file_observation(
        &self,
        session_key: &str,
        path: &str,
        read: Option<&serde_json::Value>,
    ) {
        const MAX_FILE_OBSERVATIONS: usize = 4096;

        let path = self.resolve_observed_file_path(path);
        let Ok(Some(version)) = file_version(self.services.tool_file_observation().as_ref(), &path)
        else {
            return;
        };
        let key = (session_key.to_string(), path);
        let mut state = self
            .session_state
            .file_observations
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        state.order.retain(|existing| existing != &key);
        state.order.push_back(key.clone());
        let digest = read.and_then(|result| {
            result["sha256"].as_str().map(str::to_owned).or_else(|| {
                state
                    .entries
                    .get(&key)
                    .filter(|(prior, _)| *prior == version)
                    .and_then(|(_, digest)| digest.clone())
            })
        });
        state.entries.insert(key, (version, digest));
        while state.entries.len() > MAX_FILE_OBSERVATIONS {
            if let Some(oldest) = state.order.pop_front() {
                state.entries.remove(&oldest);
            }
        }
    }

    /// 工具声明"本次调用需要用户显式确认"（如 `sandbox_policy=full-access` 的 shell）时，
    /// 先确认再执行。判定依据来自工具自身的 [`blockcell_tool_api::Tool::requires_confirmation`]
    /// 声明，而非执行环境，也不是硬编码工具名——环境是描述性的，只有需要确认才拦截。
    async fn guard_explicit_confirmation(&mut self, inv: &mut ToolInvocation<'_>) -> GuardResult {
        if matches!(inv.call.name.as_str(), "exec_local" | "exec_skill_script")
            && self
                .tool_registry
                .requires_confirmation(&inv.call.name, &inv.args)
        {
            return self.guard_skill_script_confirmation(inv).await;
        }
        if inv.policy_confirmed || inv.dangerous_confirmed {
            return Ok(());
        }
        let config = &self.config.tools.exec;
        let mut escalation = None;
        if inv.call.name == "shell"
            && (shell_action_is_run(&inv.args) || inv.args["action"] == "write_stdin")
        {
            let configured = config.shell_policy().map_err(|error| error.to_string())?;
            let requested = inv
                .args
                .get("session_id")
                .and_then(Value::as_str)
                .and_then(|id| self.services.tool_runtime().session_sandbox_policy(id))
                .map(Ok)
                .unwrap_or_else(|| {
                    SandboxPolicy::parse(inv.args.get("sandbox_policy").and_then(Value::as_str))
                })
                .map_err(|error| error.to_string())?;
            escalation = requested.exceeds(configured).then_some(requested);
        }
        if escalation.is_none()
            && matches!(inv.call.name.as_str(), "exec" | "shell")
            && ApprovalPolicy::parse(config.approval_policy.as_deref())
                .map_err(|error| error.to_string())?
                == ApprovalPolicy::WorkspaceAuto
        {
            return Ok(());
        }
        if escalation.is_none()
            && !self
                .tool_registry
                .requires_confirmation(&inv.call.name, &inv.args)
        {
            return Ok(());
        }
        let environment = self
            .tool_registry
            .execution_environment(&inv.call.name, &inv.args);
        // Non-command tools would otherwise render an empty confirmation popup;
        // fall back to the generic argument summary so users see what is approved.
        let detail = inv
            .args
            .get("command")
            .and_then(|value| value.as_str())
            .map(str::to_string)
            .unwrap_or_else(|| summarize_tool_args(&inv.args));
        let mut items = vec![format!(
            "{} {}: {}",
            environment.as_str(),
            inv.call.name,
            detail
        )];
        if let Some(policy) = escalation {
            items.push(format!("sandbox_policy: {}", policy.as_str()));
        }
        if self
            .approve_dangerous_operation(&inv.call.name, &inv.args, items, inv.msg)
            .await
        {
            Ok(())
        } else {
            Err(serde_json::json!({
                "error": format!(
                    "{} {} execution was not approved",
                    environment.as_str(),
                    inv.call.name
                ),
                "tool": inv.call.name,
                "environment": environment.as_str()
            })
            .to_string())
        }
    }

    async fn guard_skill_script_confirmation(
        &mut self,
        inv: &mut ToolInvocation<'_>,
    ) -> GuardResult {
        if matches!(
            super::resolve_skill_run_mode(inv.msg),
            super::SkillRunMode::Cron
        ) {
            return Err(
                "FullAccess skill script execution is denied in non-interactive cron contexts"
                    .into(),
            );
        }
        let dir = inv
            .active_skill_dir
            .as_ref()
            .ok_or("FullAccess skill script requires an active skill directory")?;
        let relative = inv
            .args
            .get("path")
            .and_then(Value::as_str)
            .ok_or("FullAccess skill script requires a script path")?;
        let path = self
            .services
            .tool_runtime()
            .resolve_script_path(dir, relative)
            .map_err(|error| error.to_string())?;
        let observation = self
            .services
            .tool_file_observation()
            .read_snapshot(&path)
            .map_err(|error| format!("Cannot read skill script for approval: {error}"))?;
        let digest = observation.sha256;
        let skill = self
            .context_builder
            .skill_manager()
            .and_then(|manager| {
                manager.list_available().into_iter().find(|skill| {
                    self.services
                        .tool_file_observation()
                        .canonicalize(&skill.path)
                        .is_ok_and(|path| path == *dir)
                })
            })
            .map(|skill| skill.name.clone())
            .unwrap_or_else(|| {
                dir.file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned()
            });
        let key = (
            persist_session_key_for(inv.msg),
            skill.clone(),
            path.clone(),
            digest.clone(),
        );
        let Some(tx) = self.confirm_tx.clone() else {
            return Err("FullAccess skill script execution requires an interactive confirmation channel; non-interactive execution is denied".into());
        };
        if tx.is_closed() {
            return Err(
                "FullAccess skill script confirmation channel unavailable; execution denied".into(),
            );
        }
        let cached = self
            .session_state
            .skill_script_approvals
            .lock()
            .map_err(|_| "Skill script approval cache unavailable")?
            .contains(&key);
        if inv.msg.channel == "ws" || !cached {
            let runner = self
                .services
                .tool_runtime()
                .script_runner_description(&inv.args, &path);
            let args = inv.args.get("args").cloned().unwrap_or_else(|| json!([]));
            let detail = format!(
                "[full-access] skill: {skill}; script: {}; runner: {runner}; args: {args}",
                path.display()
            );
            let (response_tx, response_rx) = tokio::sync::oneshot::channel();
            let request = ConfirmRequest {
                description: super::approval_description::describe(
                    &inv.call.name,
                    &inv.args,
                    self.tool_registry
                        .execution_environment(&inv.call.name, &inv.args)
                        .as_str(),
                ),
                tool_name: inv.call.name.clone(),
                paths: vec![detail],
                response_tx,
                agent_id: resolve_routed_agent_id(&inv.msg.metadata)
                    .or_else(|| self.agent_id.clone()),
                channel: inv.msg.channel.clone(),
                account_id: inv.msg.account_id.clone(),
                sender_id: inv.msg.sender_id.clone(),
                chat_id: inv.msg.chat_id.clone(),
                ws_connection_id: inv
                    .msg
                    .metadata
                    .get("ws_connection_id")
                    .and_then(Value::as_str)
                    .map(str::to_string),
            };
            if tx.send(request).await.is_err() {
                return Err(
                    "FullAccess skill script confirmation channel unavailable; execution denied"
                        .into(),
                );
            }
            match self.observe_confirmation(inv.msg, &inv.call.name, "skill", std::time::Duration::from_secs(120), response_rx).await {
                Ok(Ok(true)) if inv.msg.channel == "ws" => {}
                Ok(Ok(true)) => {
                    let mut approvals = self
                        .session_state
                        .skill_script_approvals
                        .lock()
                        .map_err(|_| "Skill script approval cache unavailable")?;
                    if approvals.len() < 1024 {
                        approvals.insert(key);
                    }
                }
                _ => return Err("FullAccess skill script execution was not approved".into()),
            }
        }
        inv.args["_approved_script_sha256"] = Value::String(digest);
        Ok(())
    }

    fn workspace_auto_can_approve(&self, inv: &ToolInvocation<'_>) -> bool {
        let accesses = super::path_security::extract_path_accesses_with_runtime(
            self.services.tool_runtime().as_ref(),
            &inv.call.name,
            &inv.args,
        );
        if accesses.is_empty() {
            return false;
        }
        let session_key = persist_session_key_for(inv.msg);
        accesses.iter().all(|access| {
            let resolved = self.resolve_path(&access.path);
            let action = self.path_policy.evaluate(&resolved, access.op);
            action != PolicyAction::Deny
                && (self.is_path_safe(&resolved)
                    || self.is_path_authorized(&resolved, access.op, &session_key)
                    || action == PolicyAction::Allow)
        })
    }

    fn workspace_auto_deletes_root(&self, inv: &ToolInvocation<'_>) -> bool {
        let tool_name = inv.call.name.as_str();
        let mut targets = Vec::new();
        match tool_name {
            "file_ops"
                if inv.args.get("action").and_then(|value| value.as_str()) == Some("delete") =>
            {
                if let Some(path) = inv.args.get("path").and_then(|value| value.as_str()) {
                    targets.push((path.to_string(), PathOp::Write));
                }
                if let Some(paths) = inv.args.get("paths").and_then(|value| value.as_array()) {
                    targets.extend(paths.iter().filter_map(|value| {
                        value.as_str().map(|path| (path.to_string(), PathOp::Read))
                    }));
                }
            }
            "exec" | "shell" => {
                let Some(command) = workspace_auto_command(
                    self.services.tool_runtime().as_ref(),
                    tool_name,
                    &inv.args,
                ) else {
                    return false;
                };
                for segment in command.split(['&', '|', ';', '\n']) {
                    let command_name = segment
                        .split_whitespace()
                        .next()
                        .unwrap_or("")
                        .trim_start_matches(['!', '{', '('])
                        .trim_end_matches(')');
                    if matches!(command_name, "cd" | "pushd")
                        || !segment
                            .split(|character: char| !character.is_ascii_alphanumeric())
                            .any(|word| matches!(word, "rm" | "rmdir" | "trash" | "unlink"))
                    {
                        continue;
                    }
                    let segment_args = serde_json::json!({"command": segment});
                    let accesses = super::path_security::extract_path_accesses_with_runtime(
                        self.services.tool_runtime().as_ref(),
                        tool_name,
                        &segment_args,
                    );
                    targets.extend(accesses.into_iter().map(|access| (access.path, access.op)));
                }
            }
            _ => return false,
        }

        let workspace_root = resolve_for_policy(&crate::desktop_project::workspace(&self.paths));
        let session_key = persist_session_key_for(inv.msg);
        let authorized_dirs = self
            .session_state
            .authorized_dirs
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        targets.into_iter().any(|(path, op)| {
            let resolved = resolve_for_policy(&self.resolve_path(&path));
            resolved == workspace_root
                || authorized_dirs.iter().any(|(key, root, authorized_op)| {
                    key == &session_key && *authorized_op == op && root == &resolved
                })
        })
    }

    fn workspace_auto_denial(&self, tool_name: &str) -> String {
        let denial = if matches!(tool_name, "exec" | "shell") {
            dangerous_exec_denied(tool_name, self.confirm_tx.is_some())
        } else {
            dangerous_file_ops_denied()
        };
        let mut payload = serde_json::from_str::<serde_json::Value>(&denial)
            .unwrap_or_else(|_| serde_json::json!({"error": denial}));
        if let Some(object) = payload.as_object_mut() {
            object.insert(
                "hint".to_string(),
                serde_json::Value::String(
                    "approvalPolicy=workspace-auto only auto-approves workspace-internal operations; use workspace paths or ask the user."
                        .to_string(),
                ),
            );
        }
        payload.to_string()
    }

    async fn dispatch_tool_pre_execute(&mut self, inv: &mut ToolInvocation<'_>) -> GuardResult {
        let mut event = AgentEvent::ToolPreExecute {
            tool_name: inv.call.name.clone(),
            call_id: inv.call.id.clone(),
            arguments: inv.args.clone(),
        };
        let decision = self
            .dispatch_event(inv.msg, &persist_session_key_for(inv.msg), &mut event)
            .await;
        match event {
            AgentEvent::ToolPreExecute { arguments, .. } => inv.args = arguments,
            other => warn!(
                tool = %inv.call.name,
                event = other.name(),
                "tool/pre-execute listener replaced the event kind; keeping original arguments"
            ),
        }
        match decision {
            EventDecision::Continue => Ok(()),
            EventDecision::Reject { reason } => Err(serde_json::json!({
                "error": reason,
                "tool": inv.call.name,
                "policy": "event_listener"
            })
            .to_string()),
        }
    }

    pub(super) fn sandbox_writable_roots_for_session(&self, session_key: &str) -> Vec<PathBuf> {
        let mut roots = vec![resolve_for_policy(&crate::desktop_project::workspace(
            &self.paths,
        ))];
        if crate::desktop_project::active() {
            roots.retain(|root| {
                self.path_policy.evaluate(root, PathOp::Write) != PolicyAction::Deny
            });
            return roots;
        }
        roots.extend(self.path_policy.allowed_write_roots());
        let authorized_dirs = self
            .session_state
            .authorized_dirs
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        roots.extend(
            authorized_dirs
                .iter()
                .filter(|(key, _, op)| {
                    key == session_key && matches!(op, PathOp::Write | PathOp::Exec)
                })
                .map(|(_, root, _)| root.clone())
                .filter(|root| {
                    self.path_policy.evaluate(root, PathOp::Write) != PolicyAction::Deny
                }),
        );
        roots.retain(|root| {
            root.parent().is_some()
                && self.path_policy.evaluate(root, PathOp::Write) != PolicyAction::Deny
        });
        roots.sort();
        roots.dedup();
        roots
    }

    pub(crate) fn build_tool_context(
        &self,
        msg: &InboundMessage,
        active_skill_dir: Option<PathBuf>,
    ) -> blockcell_runtime_api::ToolContext {
        // Build TaskManager handle for tools
        let tm_handle: TaskManagerHandle = Arc::new(OriginScopedTaskManager::new(
            self.task_manager.clone(),
            TaskOrigin::new(msg.session_key(), self.agent_id.as_deref()),
        ));

        let workspace = crate::desktop_project::workspace(&self.paths);
        let mut config = self.config.clone();
        config.agents.defaults.workspace = workspace.to_string_lossy().into_owned();
        blockcell_runtime_api::ToolContext {
            workspace,
            sandbox_writable_roots: Some(
                self.sandbox_writable_roots_for_session(&persist_session_key_for(msg)),
            ),
            base: self.paths.base.clone(),
            builtin_skills_dir: Some(self.paths.builtin_skills_dir()),
            active_skill_dir,
            session_key: msg.session_key(),
            channel: msg.channel.clone(),
            account_id: msg.account_id.clone(),
            sender_id: Some(msg.sender_id.clone()),
            sender_role: msg
                .metadata
                .get("sender_role")
                .and_then(|v| v.as_str())
                .map(str::to_string),
            chat_id: msg.chat_id.clone(),
            config,
            permissions: self.build_tool_permissions(
                &msg.channel,
                Some(&msg.sender_id),
                &msg.chat_id,
            ),
            task_manager: Some(tm_handle),
            memory_store: self.memory_store.clone(),
            memory_file_store: self.memory_file_store.clone(),
            ghost_memory_lifecycle: self.ghost_memory_lifecycle.clone().map(|manager| {
                manager as Arc<dyn blockcell_runtime_api::GhostMemoryLifecycleOps + Send + Sync>
            }),
            skill_file_store: self.skill_file_store.clone(),
            session_search: Some(Arc::new(RuntimeSessionSearch::new(
                self.session_store.clone(),
                Some(msg.session_key()),
            ))),
            outbound_tx: self.outbound_tx.clone(),
            capability_registry: self.capability_registry.clone(),
            core_evolution: self.core_evolution.clone(),
            event_emitter: Some(self.system_event_emitter.clone()),
            channel_contacts_file: Some(self.paths.channel_contacts_file()),
            channel_contacts: Some(self.channel_contacts.clone()),
            tool_results: Some(self.tool_results.clone()),
            response_cache: Some(
                Arc::new(self.response_cache.clone()) as blockcell_runtime_api::ResponseCacheHandle
            ),
            runtime_handle: Some(Arc::new(
                super::lightweight_handle::LightweightRuntimeHandle::for_invocation(self, msg),
            )),
            agent_identity: blockcell_core::current_agent_context(),
            skill_mutex: Some(self.skill_mutex.clone()),
            agent_type_registry: Some(Arc::new(self.turn_registry().clone())
                as blockcell_runtime_api::AgentTypeRegistryHandle),
            evolution_workflow_store: self
                .evolution_workflow_store
                .clone()
                .map(|store| store as blockcell_runtime_api::EvolutionWorkflowStoreHandle),
        }
    }

    /// 执行工具；shell 在沙箱内失败且需要提权时，审批通过后以 full-access 重试。
    ///
    /// 若携带了只读预取结果且准入阶段未改写参数，则直接复用预取结果，跳过工具体的实际
    /// 执行（准入、事件、审计、归类流程保持不变）。
    async fn execute_guarded_tool(
        &mut self,
        inv: &mut ToolInvocation<'_>,
        ctx: blockcell_runtime_api::ToolContext,
        prefetched: Option<super::prefetch::PrefetchedToolResult>,
    ) -> ToolExecution {
        let tool_name = &inv.call.name;
        if let Some(prefetched) = prefetched {
            if prefetched.args == inv.args {
                return self.finish_tool_execution(
                    tool_name,
                    &inv.args,
                    prefetched.result,
                    prefetched.duration_ms,
                );
            }
        }
        let start = std::time::Instant::now();
        let mut result = self
            .execute_runtime_tool_call(
                tool_name,
                ctx.clone(),
                inv.args.clone(),
                &persist_session_key_for(inv.msg),
            )
            .await;
        if !self.turn.coding.review && tool_name == "shell" && shell_action_is_run(&inv.args) {
            if let Some(reason) = shell_sandbox_escalation_reason(&result) {
                let approved = self
                    .approve_dangerous_operation(
                        "shell",
                        &full_access_retry_args(&inv.args),
                        vec![format!(
                            "sandbox escalation ({reason}): {}",
                            inv.args
                                .get("command")
                                .and_then(|value| value.as_str())
                                .unwrap_or_default()
                        )],
                        inv.msg,
                    )
                    .await;
                if approved {
                    inv.args = full_access_retry_args(&inv.args);
                    result = self
                        .execute_runtime_tool_call(
                            tool_name,
                            ctx,
                            inv.args.clone(),
                            &persist_session_key_for(inv.msg),
                        )
                        .await;
                } else {
                    result = Err(blockcell_core::Error::PermissionDenied(format!(
                        "sandbox escalation was not approved: {reason}"
                    )));
                }
            }
        }
        let duration_ms = start.elapsed().as_millis() as u64;
        self.finish_tool_execution(tool_name, &inv.args, result, duration_ms)
    }

    /// 由工具执行结果构造 [`ToolExecution`]（结论、幂等性、结果字符串）。
    fn finish_tool_execution(
        &self,
        tool_name: &str,
        args: &serde_json::Value,
        result: blockcell_core::Result<serde_json::Value>,
        duration_ms: u64,
    ) -> ToolExecution {
        let idempotency = self.tool_registry.idempotency(tool_name, args);
        let failure = result
            .as_ref()
            .err()
            .map(|error| FailureKind::classify_tool_error(error, idempotency));
        let (result_str, result_json) = match result {
            Ok(val) => (val.to_string(), val),
            Err(e) => {
                let err_str = format!("Error: {}", e);
                (err_str.clone(), serde_json::json!({"error": err_str}))
            }
        };
        // Tools often report failure as `Ok({"error": ...})` / `{"status": "error"}`
        // instead of an Err. Classify those as failed as well, consistent with
        // `tool_call_failed` on the main loop — otherwise evolution signals and
        // audit outcomes record soft failures as successes.
        let outcome = ToolOutcome::from_failure(failure.or_else(|| {
            tool_result_indicates_error(&result_str).then_some(FailureKind::ToolFailed)
        }));
        ToolExecution {
            result_str,
            result_json,
            duration_ms,
            outcome,
            idempotency,
        }
    }

    /// tool/post-execute 事件以及依赖执行结果的运行时副作用（技能热加载、索引刷新）。
    async fn after_tool_execute(&mut self, inv: &ToolInvocation<'_>, outcome: &ToolExecution) {
        let tool_call = inv.call;
        self.dispatch_event(
            inv.msg,
            &persist_session_key_for(inv.msg),
            &mut AgentEvent::ToolPostExecute {
                tool_name: tool_call.name.clone(),
                call_id: tool_call.id.clone(),
                arguments: inv.args.clone(),
                result: outcome.result_json.clone(),
                is_error: outcome.is_error(),
                duration_ms: outcome.duration_ms,
            },
        )
        .await;

        if outcome.is_error() {
            return;
        }

        if matches!(tool_call.name.as_str(), "shell" | "exec")
            && outcome.result_json["exit_code"].as_i64() == Some(0)
            && outcome.result_json["running"].as_bool() != Some(true)
            && outcome.result_json["truncated"].as_bool() != Some(true)
            && (tool_call.name == "exec" || inv.args["action"].as_str().unwrap_or("run") == "run")
        {
            let command = inv
                .args
                .get("command")
                .and_then(serde_json::Value::as_str)
                .or_else(|| inv.args.get("input").and_then(serde_json::Value::as_str));
            if let Some(command) = command {
                // `shell` 的 cwd 来自持久会话；`exec` 用 working_dir（缺省为工作区）。
                let tracked_cwd = (tool_call.name == "shell")
                    .then(|| {
                        inv.args
                            .get("session_id")
                            .and_then(serde_json::Value::as_str)
                    })
                    .flatten()
                    .and_then(|id| self.services.tool_runtime().session_cwd(id));
                // Never resolve an unknown persistent cwd against the workspace.
                if tracked_cwd == Some(None) {
                    return;
                }
                let session_cwd = tracked_cwd.flatten().or_else(|| {
                    (tool_call.name == "exec")
                        .then(|| {
                            inv.args
                                .get("working_dir")
                                .and_then(serde_json::Value::as_str)
                        })
                        .flatten()
                        .map(|dir| self.resolve_path(dir))
                });
                let paths = crate::runtime::path_security::extract_literal_shell_read_paths(
                    command,
                    &session_cwd,
                );
                self.record_file_observations(&inv.msg.session_key(), &paths);
            }
        }

        if tool_call.name == "read_file"
            && (inv.args["view"] == "outline" || outcome.result_json["unchanged"] == true)
        {
            return;
        }
        if matches!(
            tool_call.name.as_str(),
            "read_file" | "write_file" | "edit_file" | "apply_patch"
        ) {
            if let Some(path) = inv.args.get("path").and_then(serde_json::Value::as_str) {
                self.update_file_observation(
                    &inv.msg.session_key(),
                    path,
                    (tool_call.name == "read_file").then_some(&outcome.result_json),
                );
            }
            if tool_call.name == "read_file" {
                if let (Some(paths), Some(files)) = (
                    inv.args["paths"].as_array(),
                    outcome.result_json["files"].as_array(),
                ) {
                    for (path, file) in paths.iter().zip(files) {
                        if file["unchanged"] == true || !file["content"].is_string() {
                            continue;
                        }
                        if let Some(path) = path.as_str() {
                            self.update_file_observation(&inv.msg.session_key(), path, Some(file));
                        }
                    }
                }
            }
            if matches!(tool_call.name.as_str(), "write_file" | "apply_patch") {
                if let Some(files) = inv.args.get("files").and_then(serde_json::Value::as_array) {
                    for path in files
                        .iter()
                        .flat_map(|file| [file["path"].as_str(), file["move_to"].as_str()])
                        .flatten()
                    {
                        self.update_file_observation(&inv.msg.session_key(), path, None);
                    }
                }
            }
        }

        // Detect writes to the skills directory and trigger hot-reload + Dashboard refresh
        if matches!(
            tool_call.name.as_str(),
            "write_file" | "edit_file" | "apply_patch" | "skill_manage"
        ) {
            let mut changed_paths = inv
                .args
                .get("path")
                .and_then(|value| value.as_str())
                .map(|path| vec![path])
                .unwrap_or_default();
            if matches!(tool_call.name.as_str(), "write_file" | "apply_patch") {
                if let Some(files) = inv.args.get("files").and_then(serde_json::Value::as_array) {
                    changed_paths.extend(
                        files
                            .iter()
                            .flat_map(|file| [file["path"].as_str(), file["move_to"].as_str()])
                            .flatten(),
                    );
                }
            }
            for path_str in changed_paths {
                if self.turn.coding.enabled && tool_call.name != "skill_manage" {
                    self.turn.coding.invalidate_diagnostics();
                }
                let resolved = self.resolve_path(path_str);
                let skills_dir = self.paths.skills_dir();
                let in_skills = resolved.starts_with(&skills_dir)
                    || self
                        .services
                        .tool_file_observation()
                        .canonicalize(&resolved)
                        .ok()
                        .is_some_and(|c| {
                            self.services
                                .tool_file_observation()
                                .canonicalize(&skills_dir)
                                .ok()
                                .is_some_and(|sd| c.starts_with(&sd))
                        });
                if in_skills {
                    info!(path = %path_str, "🔄 Detected write to skills directory, reloading...");
                    let new_skills = self.context_builder.reload_skills();
                    if !new_skills.is_empty() {
                        info!(skills = ?new_skills, "🔄 Hot-reloaded new skills");
                    }
                    // 刷新 Skill 索引摘要 (使下次 LLM 调用获取最新 Skill 列表)
                    self.context_builder.refresh_skill_index_summary();
                    // Always broadcast so Dashboard refreshes (even for updates to existing skills)
                    if let Some(ref event_tx) = self.event_tx {
                        let event = serde_json::json!({
                            "type": "skills_updated",
                            "new_skills": new_skills,
                        });
                        let _ = event_tx.send(event.to_string());
                    }
                }
            }
        }

        // Detect skill_manage changes and refresh Skill index summary
        if tool_call.name == "skill_manage" {
            let action = inv
                .args
                .get("action")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            if matches!(
                action,
                "create" | "patch" | "delete" | "edit" | "write_file" | "remove_file"
            ) {
                debug!(
                    action = action,
                    "🔄 skill_manage modified skills, refreshing index summary"
                );
                self.context_builder.refresh_skill_index_summary();
            }
        }
    }

    /// tool/result 事件、审计日志、学习计数与 Layer4 文件追踪。
    async fn record_tool_result(&mut self, inv: &ToolInvocation<'_>, outcome: &ToolExecution) {
        let tool_call = inv.call;
        let msg = inv.msg;
        self.dispatch_event(
            msg,
            &persist_session_key_for(msg),
            &mut AgentEvent::ToolResult {
                tool_name: tool_call.name.clone(),
                call_id: tool_call.id.clone(),
                result: outcome.result_json.clone(),
                duration_ms: outcome.duration_ms,
                outcome: outcome.outcome,
                idempotency: outcome.idempotency,
            },
        )
        .await;
        if !outcome.is_error() {
            if let Some(mut event) = semantic_tool_event(tool_call, &outcome.result_json) {
                self.dispatch_event(msg, &persist_session_key_for(msg), &mut event)
                    .await;
            }
        }

        self.audit_tool_call(
            tool_call,
            &inv.args,
            outcome.result_json.clone(),
            msg,
            outcome.outcome,
            outcome.duration_ms,
        )
        .await;

        // Skill Nudge: 两个独立计数器 (Skill + Memory)
        // 与 Hermes 一致: 只有 skill_manage 写操作重置 Skill 计数器 (view/list_skills 等只读操作不重置)
        // 与 Hermes 一致: 只有 memory 写操作重置 Memory 计数器 (memory_query 等只读操作不重置)
        let tool_name_str = tool_call.name.as_str();
        let is_skill_write_tool = tool_name_str == "skill_manage"
            && matches!(
                inv.args
                    .get("action")
                    .and_then(|v| v.as_str())
                    .unwrap_or(""),
                "create" | "patch" | "edit" | "delete" | "write_file" | "remove_file"
            );
        let is_memory_write_tool = matches!(
            tool_name_str,
            "memory_manage" | "memory_upsert" | "memory_forget" | "auto_memory"
        );

        // Skill/Memory write tools reset corresponding counters via learning coordinator
        if is_skill_write_tool {
            self.learning_coordinator.reset_skill();
        }
        if is_memory_write_tool {
            self.learning_coordinator.reset_memory();
        }
        if is_memory_write_tool
            || (inv.call.name == "knowledge_forget"
                && inv.args.get("action").and_then(|action| action.as_str()) == Some("confirm"))
        {
            self.context_builder.invalidate_file_memory_snapshots();
        }

        // Layer 4: Track file reads for Post-Compact recovery
        // 追踪多种文件访问工具的结果，用于 Compact 后恢复
        if !outcome.is_error() {
            let result_str = &outcome.result_str;
            let file_content_to_track: Option<(std::path::PathBuf, &str)> =
                match tool_call.name.as_str() {
                    "read_file" => {
                        // read_file: 直接追踪文件内容
                        if let Some(path_str) = inv.args.get("path").and_then(|v| v.as_str()) {
                            Some((self.resolve_path(path_str), result_str))
                        } else {
                            None
                        }
                    }
                    "grep" | "rg" => {
                        // grep/rg: 追踪搜索路径和匹配结果
                        let path = inv.args.get("path").and_then(|v| v.as_str()).unwrap_or(".");
                        Some((self.resolve_path(path), result_str))
                    }
                    "glob" => {
                        // glob: 追踪匹配的文件列表
                        let path = inv.args.get("path").and_then(|v| v.as_str()).unwrap_or(".");
                        Some((self.resolve_path(path), result_str))
                    }
                    _ => None,
                };

            if let Some((path, content)) = file_content_to_track {
                if let Some(memory_system) = self.memory_system.as_mut() {
                    memory_system.record_file_read(path.clone(), content);
                    debug!(path = %path.display(), tool = %tool_call.name, "[layer4] Tracked file access for recovery");
                }
            }
        }
    }
}
