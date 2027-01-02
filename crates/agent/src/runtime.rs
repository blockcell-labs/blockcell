use blockcell_core::config::ApprovalPolicy;
use blockcell_core::path_policy::{resolve_for_policy, PathPolicy};
use blockcell_core::system_event::{EventPriority, EventScope, SessionSummary, SystemEvent};
use blockcell_core::tool_policy::{
    effective_tool_name, PolicyEvalResult, ToolCallContext, ToolPolicy, ToolPolicyDecision,
};
use blockcell_core::types::{
    ChatMessage, LLMResponse, StreamChunk, ToolCallAccumulator, ToolCallRequest,
};
use blockcell_core::{
    scope_abort_token, scope_agent_context, AbortToken, AgentIdentity, BudgetExhaustedError,
    BudgetTracker, BudgetTrackerHandle, Config, FailureKind, Idempotency, InboundMessage,
    OutboundMessage, Paths, RequestRetry, Result, ToolOutcome,
};
use blockcell_model_api::{CallResult, Provider, ProviderPool, RoutingContext, ServedBy};
use blockcell_runtime_api::audit::AuditSinkHandle;
use blockcell_runtime_api::ghost_ledger::{GhostEpisodeSource, NewGhostEpisode};
use blockcell_runtime_api::session::{SessionStoreHandle, SessionStoreOps};
use blockcell_runtime_api::skills::SkillCard;
use blockcell_runtime_api::session::TurnHistory;
use blockcell_runtime_api::{
    CapabilityRegistryHandle, CoreEvolutionHandle, EventEmitterHandle, MemoryStoreHandle,
    SessionSearchOps, SystemEventEmitter, TaskManagerHandle,
};
#[cfg(test)]
use blockcell_storage::GhostLedger;
#[cfg(test)]
use blockcell_storage::SessionStore;
use blockcell_tool_api::sandbox::{SandboxBackend, SandboxPolicy};
use blockcell_tool_api::ToolRegistry;
use regex::Regex;
use services::AgentServices;
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::SystemTime;
use tokio::sync::{broadcast, mpsc};
use tracing::{debug, error, info, warn};

use crate::context::{ActiveSkillContext, ContextBuilder, InteractionMode, SkillInvocationSource};
use crate::error::{
    classify_tool_failure, dangerous_exec_denied, dangerous_file_ops_denied, disabled_skill_result,
    disabled_tool_result, is_policy_rejection, llm_exhausted_error, scoped_tool_denied_result,
    ToolFailureKind, POLICY_REJECTION_WRAP_UP_THRESHOLD,
};
use crate::history_projector::{HistoryProjector, TimeBasedMCConfig};
use crate::hooks::HookAdapter;
use crate::intent::{IntentCategory, IntentToolResolver};
use crate::runtime_kernel::{AgentEvent, AgentEventContext, EventBus, EventDecision};
use crate::session_metrics::{ProcessingMetrics, ScopedTimer};
use crate::skill_executor::{determine_manual_load_mode, SkillExecutionResult};
use crate::skill_kernel::SkillRunMode;
#[cfg(test)]
use crate::steering::SteeringMessage;
use crate::steering::{ActiveConversationKey, SteeringChannel, SteeringRegistry, SteeringSender};
use crate::summary_queue::MainSessionSummaryQueue;
use crate::system_event_orchestrator::{
    HeartbeatDecision, NotificationRequest, SystemEventOrchestrator,
};
use crate::task_manager::{OriginScopedTaskManager, TaskManager, TaskOrigin, TaskStatus};
use blockcell_learning::ghost_learning::{
    estimate_turn_complexity_score, GhostEpisodeSnapshot, GhostLearningBoundary,
    GhostLearningBoundaryKind, LearningDecision,
};
use blockcell_learning::learning_coordinator::{LearningCoordinator, ReviewMode};
use blockcell_memory::ghost_memory_provider::GhostMemoryProviderManager;
use blockcell_memory::ghost_recall::should_inject_ghost_recall;
use blockcell_memory::memory_event;
use blockcell_memory::response_cache::{
    cleanup_tool_results, sanitize_session_key, sanitize_tool_use_id, ResponseCache,
};
use blockcell_memory::token::estimate_messages_tokens;
use blockcell_runtime_api::system_event_store::SystemEventStoreHandle;
#[cfg(test)]
use blockcell_storage::memory_file_store::MemoryFileStore;
use pre_step::PreStepDecision;

// 学习与记忆协调方法 — 已移至 runtime/learning.rs
pub mod learning;
// 路径安全检查方法 — 已移至 runtime/path_security.rs
pub mod path_security;

// --- submodules extracted from the original monolithic runtime.rs ---
pub mod agent_loop;
mod agent_pool;
mod agent_team;
mod background_tasks;
mod coding;
mod coding_context;
mod coding_contract;
mod coding_workflow;
mod interface_review;
pub(crate) use coding_workflow::visible_file_reads;
mod compaction;
#[cfg(test)]
mod contact_query_services_tests;
#[cfg(test)]
mod contacts_services_tests;
mod event_listeners;
mod evolution;
#[cfg(test)]
mod file_backend_services_tests;
#[cfg(test)]
mod fork_audit_tests;
mod fork_spawn;
mod ghost_boundary;
#[cfg(test)]
mod ghost_execution_tests;
#[cfg(test)]
mod ghost_services_tests;
#[cfg(test)]
mod hook_audit_tests;
mod lightweight_handle;
mod message_dispatch;
pub mod knowledge_agent;
mod markdown_library;
pub(crate) use message_dispatch::service_retry_delay_ms;
mod work_activity;
mod approval_description;
mod message_task;
mod post_sampling;
pub mod pre_step;
mod prefetch;
mod process_message_inner;
mod process_message_phases;
mod recovery;
mod run_loop;
pub mod services;
#[cfg(test)]
mod services_tests;
#[cfg(test)]
mod session_event_services_tests;
mod session_state;
mod skill_session;
mod subagent;
mod subagent_provider;
mod work_dispatch;
mod workspace_coordinator;
mod team;
mod task_progress;
mod tool_exec;
#[cfg(test)]
mod tool_execution_tests;
mod tool_pipeline;
mod turn_flow;
mod wiring;

pub(crate) use fork_spawn::{normalize_typed_agent_result, resolve_typed_workspace_scope};
pub(crate) use ghost_boundary::*;
pub use lightweight_handle::*;
pub use process_message_inner::desktop_chat_ui_hint;
pub(crate) use message_task::*;
use session_state::SessionState;
pub(crate) use subagent::*;
pub use subagent_provider::InProcessSubagentProvider;

const TOOL_ROUND_THROTTLE_MS: u64 = 600;
const TOOL_ROUND_THROTTLE_AFTER_RATE_LIMIT_MS: u64 = 2_500;
const MAX_IDENTICAL_TOOL_FAILURES: u32 = 3;

/// 一次工具调用交还给主循环的结果：返回给模型的内容与 Runtime 判定的执行结论。
pub(crate) struct ToolCallOutput {
    pub(crate) evidence: task_progress::ToolEvidence,
    pub(crate) text: String,
    pub(crate) outcome: ToolOutcome,
}

impl ToolCallOutput {
    /// 未执行（被拒绝、超出上限、不在作用域内）的调用。
    fn rejected(text: String) -> Self {
        Self {
            text,
            outcome: ToolOutcome::Rejected,
            evidence: task_progress::ToolEvidence::default(),
        }
    }
}

/// 回合内的工具调用守卫，主循环与技能循环共用：
/// - 同一调用（工具名 + 参数）连续未成功达到阈值即停止。
struct ToolLoopGuard {
    global_limit: u32,
    call_counts: HashMap<String, u32>,
    total_calls: u32,
    last_signature: Option<[u8; 32]>,
    consecutive_failures: u32,
}

impl ToolLoopGuard {
    fn new(global_limit: u32) -> Self {
        Self {
            global_limit,
            call_counts: HashMap::new(),
            total_calls: 0,
            last_signature: None,
            consecutive_failures: 0,
        }
    }

    fn call_counts(&self) -> &HashMap<String, u32> {
        &self.call_counts
    }

    /// 计入一次调用；超过该工具的调用上限或回合总上限时返回作为工具结果的拒绝内容。
    fn admit(&mut self, tool_name: &str) -> std::result::Result<(), String> {
        let limit = self.global_limit;
        let count = self.call_counts.entry(tool_name.to_string()).or_insert(0);
        *count += 1;
        self.total_calls += 1;
        if self.total_calls <= limit {
            return Ok(());
        }
        if *count > limit {
            return Err(serde_json::json!({
                "code": "TOOL_CALL_LIMIT_EXCEEDED",
                "error": format!("Tool '{}' exceeded max call limit ({}).", tool_name, limit),
                "tool": tool_name,
                "limit": limit,
                "hint": "Reduce repeated tool calls or adjust maxToolIterations."
            })
            .to_string());
        }
        Err(serde_json::json!({
            "code": "TOOL_TOTAL_CALL_LIMIT_EXCEEDED",
            "error": format!("Exceeded max total tool iterations ({}).", self.global_limit),
            "tool": tool_name,
            "limit": self.global_limit,
            "hint": "Reduce total tool calls in one turn or raise maxToolIterations."
        })
        .to_string())
    }

    fn would_admit_batch(&self, pending_total: u32) -> bool {
        self.total_calls.saturating_add(pending_total) < self.global_limit
    }

    /// 记录调用结论；同一调用连续未成功达到阈值时返回 `true`。
    fn record(&mut self, call: &ToolCallRequest, failed: bool) -> bool {
        if !failed {
            self.last_signature = None;
            self.consecutive_failures = 0;
            return false;
        }

        use sha2::{Digest, Sha256};
        let mut digest = Sha256::new();
        digest.update(call.name.as_bytes());
        digest.update([0]);
        digest.update(call.arguments.to_string().as_bytes());
        let signature = digest.finalize().into();
        if self.last_signature == Some(signature) {
            self.consecutive_failures = self.consecutive_failures.saturating_add(1);
        } else {
            self.last_signature = Some(signature);
            self.consecutive_failures = 1;
        }

        self.consecutive_failures >= MAX_IDENTICAL_TOOL_FAILURES
    }

    fn recovery_hint(&self) -> Option<&'static str> {
        (self.consecutive_failures + 1 == MAX_IDENTICAL_TOOL_FAILURES).then_some(
            "The same tool call failed twice. A third identical failure stops this turn. Inspect the error and correct the cause before retrying. Never bypass approvals or policy. If the outcome is uncertain, reconcile side effects first. If blocked, report the blocker and remaining work.",
        )
    }
}
/// 默认直接可见的工具：文件读写与检索、命令执行、能力发现、技能入口、联网。
///
/// 其余工具默认**不曝光**，但能力集不变——模型需要时用 `tool_search` 发现，
/// 用户点名、工具已被搜索激活、或当前技能声明时也会重新可见。
/// 曝光的是 schema（参数说明），不是权限，所以收敛不会让工具"消失"。
///
/// 这里只列**内置**工具。用户/宿主显式配置的扩展工具（MCP `<server>__<tool>`、
/// 运行时注册与授权）不走白名单，见 [`should_expose_tool`]。
pub(crate) const CORE_EXPOSURE_TOOL_NAMES: &[&str] = &[
    "read_file",
    "write_file",
    "edit_file",
    "apply_patch",
    "list_dir",
    "grep",
    "glob",
    "exec",
    "shell",
    "shell_run",
    "shell_poll",
    "shell_input",
    "shell_close",
    "tool_search",
    // MCP 渐进发现的入口：藏掉它，用户配好的 MCP 工具就没有可发现路径了。
    blockcell_tool_api::MCP_SEARCH_TOOL_NAME,
    "activate_skill",
    "list_skills",
    "skill_view",
    "web_search",
    "web_fetch",
    "file_ops",
];

/// 本轮是否直接下发该工具的 schema。
///
/// 白名单（[`CORE_EXPOSURE_TOOL_NAMES`]）只约束内置工具。以下三类必须保持可见，
/// 否则"省 token"会变成"功能消失"：
/// - 扩展工具：MCP 的 `<server>__<tool>` 与宿主授权/运行时注册的工具，名字不可猜、
///   数量少，藏起来等于让用户的配置失效；
/// - `tool_search` 已激活的工具（同轮晋升，之后持续可见）；
/// - 当前技能声明的工具，以及用户在消息里点名的工具。
pub(crate) fn should_expose_tool(
    name: &str,
    activated: &HashSet<String>,
    skill_tools: &HashSet<String>,
    granted: &HashSet<String>,
    user_content: &str,
) -> bool {
    CORE_EXPOSURE_TOOL_NAMES.contains(&name)
        || name.contains("__")
        || granted.contains(name)
        || activated.contains(name)
        || skill_tools.contains(name)
        || mentions_tool_name(user_content, name)
}

/// 用户消息里是否点名了某个工具（按词切分；中文与标点都算分隔符）。
pub(crate) fn mentions_tool_name(content: &str, name: &str) -> bool {
    if name.is_empty() {
        return false;
    }
    content
        .split(|character: char| {
            !(character.is_ascii_alphanumeric() || character == '_' || character == '-')
        })
        .any(|token| token.eq_ignore_ascii_case(name))
}

const ACTIVATE_SKILL_TOOL_NAME: &str = "activate_skill";

/// 请求体各部分的字节数，用于定位 token 花在哪：system / user / history。
/// 只统计 content，不含 role/name 等元数据——量级足够做前后对比。
pub(crate) fn request_part_bytes(messages: &[ChatMessage]) -> (usize, usize, usize) {
    let mut system = 0;
    let mut user = 0;
    let mut history = 0;
    for message in messages {
        let bytes = serde_json::to_vec(&message.content).map_or(0, |bytes| bytes.len());
        match message.role.as_str() {
            "system" => system += bytes,
            "user" => user += bytes,
            _ => history += bytes,
        }
    }
    (system, user, history)
}

pub(crate) enum PolicyOutcome {
    Proceed,
    ProceedConfirmed,
    Denied(String),
}

/// Memory Review 提示词
/// Memory Review 提示词 (与 Hermes _MEMORY_REVIEW_PROMPT 一致)
const MEMORY_REVIEW_PROMPT: &str = "\
Review the conversation above and consider saving to memory if appropriate.\n\n\
Focus on:\n\
1. Has the user revealed things about themselves — their persona, desires, \
preferences, or personal details worth remembering?\n\
2. Has the user expressed expectations about how you should behave, their work \
style, or ways they want you to operate?\n\n\
If something stands out, save it using the memory tool. \
If nothing is worth saving, just say 'Nothing to save.' and stop.";

/// Skill Review 提示词 (与 Hermes _SKILL_REVIEW_PROMPT 一致)
const SKILL_REVIEW_PROMPT: &str = "\
Review the conversation above and consider saving or updating a skill if appropriate.\n\n\
Focus on: was a non-trivial approach used to complete a task that required trial \
and error, or changing course due to experiential findings along the way, or did \
the user expect or desire a different method or outcome?\n\n\
If a relevant skill already exists, update it with what you learned. \
Otherwise, create a new skill if the approach is reusable.\n\
If nothing is worth saving, just say 'Nothing to save.' and stop.";

/// Combined Review 提示词 (与 Hermes _COMBINED_REVIEW_PROMPT 一致)
const COMBINED_REVIEW_PROMPT: &str = "\
Review the conversation above and consider two things:\n\n\
**Memory**: Has the user revealed things about themselves — their persona, \
desires, preferences, or personal details? Has the user expressed expectations \
about how you should behave, their work style, or ways they want you to operate? \
If so, save using the memory tool.\n\n\
**Skills**: Was a non-trivial approach used to complete a task that required trial \
and error, or changing course due to experiential findings along the way, or did \
the user expect or desire a different method or outcome? If a relevant skill \
already exists, update it. Otherwise, create a new one if the approach is reusable.\n\n\
Only act if there's something genuinely worth saving. \
If nothing stands out, just say 'Nothing to save.' and stop.";

/// Compact execution context - contains info needed for notifications.
///
/// Used to send user notifications before/after compression operations.
pub struct CompactContext<'a> {
    /// Channel to send notification to.
    pub channel: &'a str,
    /// Chat ID to send notification to.
    pub chat_id: &'a str,
    /// Account ID for multi-tenant scenarios.
    pub account_id: Option<&'a str>,
}

/// A request sent from the runtime to the UI layer asking the user to confirm
/// an operation that accesses paths outside the safe workspace directory.
pub struct ConfirmRequest {
    pub description: serde_json::Value,
    pub tool_name: String,
    pub paths: Vec<String>,
    pub response_tx: tokio::sync::oneshot::Sender<bool>,
    /// Agent that owns the originating message.
    pub agent_id: Option<String>,
    /// The channel the originating message came from (e.g. "ws", "lark", "telegram").
    pub channel: String,
    /// Channel account that received the originating message.
    pub account_id: Option<String>,
    /// Sender that must answer the confirmation prompt.
    pub sender_id: String,
    /// The chat_id of the originating message, used to route the confirmation
    /// prompt back to the correct conversation.
    pub chat_id: String,
    /// Server-generated id for the originating WebSocket connection, when the
    /// request came from an interactive WS client.
    pub ws_connection_id: Option<String>,
}

/// Truncate a string at a safe char boundary.
fn truncate_str(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        return s.to_string();
    }
    match s.char_indices().nth(max_chars) {
        Some((idx, _)) => s[..idx].to_string(),
        None => s.to_string(),
    }
}

/// Summarize a result to 1-2 sentences
#[allow(dead_code)]
fn summarize_result(result: &str) -> String {
    let max_chars = 200;
    if result.chars().count() <= max_chars {
        result.to_string()
    } else {
        format!("{}... (truncated)", truncate_str(result, max_chars))
    }
}

/// agent/request-error：错误分类与恢复策略由 Runtime 决定，Provider 只提供错误信息。
fn request_error_event(error: &blockcell_core::Error) -> AgentEvent {
    let kind = error.provider_failure_kind();
    let error = error.to_string();
    AgentEvent::AgentRequestError {
        error,
        kind,
        recovery: kind.request_recovery(),
    }
}

fn model_response_event(config: &Config, response: &LLMResponse, served_by: &ServedBy) -> AgentEvent {
    AgentEvent::ModelResponse {
        content: response.content.clone().unwrap_or_default(),
        tool_calls: serde_json::to_value(&response.tool_calls).unwrap_or_default(),
        finish_reason: response.finish_reason.clone(),
        model: served_by.model.clone(),
        provider: served_by.provider.clone(),
        usage: response.usage.clone(),
        separate_cache: config.get_provider(&served_by.provider)
            .is_some_and(|provider| provider.api_type == blockcell_core::config::ApiType::Anthropic),
    }
}

fn tool_round_throttle_delay(saw_rate_limit_this_turn: bool) -> std::time::Duration {
    if saw_rate_limit_this_turn {
        std::time::Duration::from_millis(TOOL_ROUND_THROTTLE_AFTER_RATE_LIMIT_MS)
    } else {
        std::time::Duration::from_millis(TOOL_ROUND_THROTTLE_MS)
    }
}

fn build_activate_skill_tool_schema(skill_cards: &[SkillCard]) -> Option<serde_json::Value> {
    if skill_cards.is_empty() {
        return None;
    }

    let mut skill_names = skill_cards
        .iter()
        .map(|card| card.name.as_str())
        .collect::<Vec<_>>();
    skill_names.sort_unstable();

    Some(serde_json::json!({
        "type": "function",
        "function": {
            "name": ACTIVATE_SKILL_TOOL_NAME,
            "description": "Activate an installed skill for a concrete task using the listed skill_name. This executes the skill within the agent capability ceiling; it does not grant permissions. For ordinary operations, use the relevant tool directly.",
            "parameters": {
                "type": "object",
                "properties": {
                    "skill_name": {
                        "type": "string",
                        "enum": skill_names
                    },
                    "goal": {"type": "string"}
                },
                "required": ["skill_name", "goal"],
                "additionalProperties": false
            }
        }
    }))
}

#[derive(Clone, Copy)]
enum SkillCatalogBudget {
    Tokens(usize),
    Characters(usize),
}

impl SkillCatalogBudget {
    fn for_context_window(window: u32) -> Self {
        if window == 0 {
            Self::Characters(8_000)
        } else {
            Self::Tokens(
                (window as usize)
                    .saturating_mul(2)
                    .saturating_div(100)
                    .max(1),
            )
        }
    }

    fn fits(self, text: &str) -> bool {
        let wrapped = format!("<runtime-context>\n{}\n</runtime-context>", text.trim());
        match self {
            Self::Tokens(limit) => {
                wrapped.chars().count() <= 1_000
                    || blockcell_memory::token::estimate_tokens(&wrapped) <= limit
            }
            Self::Characters(limit) => wrapped.chars().count() <= limit.max(1_000),
        }
    }
}

fn inject_skill_cards_into_system_prompt(
    messages: &mut Vec<ChatMessage>,
    skill_cards: &[SkillCard],
    recent_skill_name: Option<&str>,
    budget: SkillCatalogBudget,
) {
    if skill_cards.is_empty() {
        return;
    }

    let mut section = String::from(
        "## Installed Skills\nUse `activate_skill` when one installed skill is a better fit than general tools.\nIf you call `activate_skill`, do not call any other tools in the same assistant turn.\n",
    );
    section.push_str(
        "If a skill is relevant but you need to inspect the learned procedure before using or patching it, inspect it with `skill_view`. If a loaded skill is stale, incomplete, or wrong, patch it with `skill_manage(action=\"patch\")` before finishing.\n",
    );
    section.push_str(
        "If a skill card shows local execution entries, you may use `exec_local` only for those relative paths and only inside the active skill scope. Do not auto-run local scripts unless the skill is active.\n",
    );

    if let Some(skill_name) = recent_skill_name {
        section.push_str(&format!(
            "Recent active skill: `{}`. If the user is continuing that workflow, prefer re-entering the same skill.\n",
            skill_name
        ));
    }

    let mut cards = skill_cards.iter().collect::<Vec<_>>();
    cards.sort_by(|left, right| left.name.cmp(&right.name));
    let omission_note =
        |count| format!("{count} skills omitted; use `list_skills` to inspect them.\n");
    if !budget.fits(&format!("{}{}", section, omission_note(cards.len()))) {
        section.clear();
    }
    let mut carded = 0;
    for card in &cards {
        let local_exec_note = if card.supports_local_exec {
            if card.local_exec_entrypoints.is_empty() {
                " | 本地入口: active skill 目录内的相对脚本".to_string()
            } else {
                format!(" | 本地入口: {}", card.local_exec_entrypoints.join(", "))
            }
        } else {
            String::new()
        };

        // 这张卡每轮都会随 runtime-context 重发，所以只保留"决定要不要激活"必需的
        // 信息：名称、简介、布局、本地入口，以及一句"适合什么时候用"。
        // `outputs` 与 `when_to_use` 常常是同一段话，重复下发没有意义。
        let when_to_use = compact_skill_text(&card.when_to_use, 110);
        let outputs = compact_skill_text(&card.outputs, 110);
        let outputs_note = if outputs.is_empty() || is_same_skill_text(&when_to_use, &outputs) {
            String::new()
        } else {
            format!(" | 输出: {outputs}")
        };

        let card_text = format!(
            "- `{}`: {} | 布局: {}{}{} | 适合: {}\n",
            card.name,
            compact_skill_text(&card.description, 160),
            card.execution_layout,
            local_exec_note,
            outputs_note,
            when_to_use,
        );
        let card_text = blockcell_memory::prompt::truncate_to_token_budget(&card_text, 300);
        let remaining = cards.len() - carded - 1;
        let note = if remaining == 0 {
            String::new()
        } else {
            omission_note(remaining)
        };
        if !budget.fits(&format!("{section}{card_text}{note}")) {
            break;
        }
        section.push_str(&card_text);
        if !section.ends_with('\n') {
            section.push('\n');
        }
        carded += 1;
    }
    let mut names = String::new();
    let mut listed = 0;
    for card in &cards[carded..] {
        let candidate = if names.is_empty() {
            format!("Other skills: `{}`", card.name)
        } else {
            format!("{names}, `{}`", card.name)
        };
        let remaining = cards.len() - carded - listed - 1;
        let note = if remaining == 0 {
            String::new()
        } else {
            omission_note(remaining)
        };
        if !budget.fits(&format!("{section}{candidate}\n{note}")) {
            break;
        }
        names = candidate;
        listed += 1;
    }
    if !names.is_empty() {
        section.push_str(&names);
        section.push('\n');
    }
    let omitted = cards.len() - carded - listed;
    if omitted > 0 {
        let note = omission_note(omitted);
        warn!(
            omitted,
            "Installed skills catalog exceeded its total budget; use list_skills"
        );
        section.push_str(&note);
    }

    append_ephemeral_user_context(messages, &section);
}

/// 技能卡里的长段落截断到指定字符数（按字符，不破坏 UTF-8）。
fn compact_skill_text(text: &str, max_chars: usize) -> String {
    let trimmed = text.trim();
    if trimmed.chars().count() <= max_chars {
        return trimmed.to_string();
    }
    let head: String = trimmed.chars().take(max_chars).collect();
    format!("{head}…")
}

/// 两段技能文案是否实质重复（互相包含或去空白后相同）。
fn is_same_skill_text(left: &str, right: &str) -> bool {
    if left.is_empty() || right.is_empty() {
        return false;
    }
    let normalize = |text: &str| text.split_whitespace().collect::<String>();
    let left = normalize(left);
    let right = normalize(right);
    left == right || left.contains(&right) || right.contains(&left)
}

fn append_ephemeral_user_context(messages: &mut Vec<ChatMessage>, section: &str) {
    let Some(current_user_index) = messages.iter().rposition(|message| message.role == "user")
    else {
        return;
    };
    if current_user_index > 0 {
        let ephemeral = &mut messages[current_user_index - 1];
        if ephemeral.role == "user" {
            if let Some(existing) = ephemeral.content.as_str() {
                if existing.starts_with("<runtime-context>") {
                    let updated = if let Some(prefix) = existing.strip_suffix("</runtime-context>")
                    {
                        format!(
                            "{}\n{}\n</runtime-context>",
                            prefix.trim_end(),
                            section.trim()
                        )
                    } else {
                        format!("{}\n{}", existing, section.trim())
                    };
                    ephemeral.content = serde_json::Value::String(updated);
                    return;
                }
            }
        }
    }
    messages.insert(
        current_user_index,
        ChatMessage::user(&format!(
            "<runtime-context>\n{}\n</runtime-context>",
            section.trim()
        )),
    );
}

/// Inject current running typed-agent tasks into the system prompt.
///
/// This gives the LLM real-time awareness of background tasks, preventing it from
/// making incorrect judgments based on stale conversation history.
/// Only typed agent tasks (explore, plan, verification, viper, general) are included;
/// message tasks (msg_*) are excluded since they are just conversation sessions,
/// not actual background work.
async fn inject_running_tasks_into_system_prompt(
    messages: &mut Vec<ChatMessage>,
    task_manager: &TaskManager,
    origin: &TaskOrigin,
) -> Vec<String> {
    let task_list = task_manager
        .list_tasks_for_origin(origin, Some(&TaskStatus::Running))
        .await;

    // 只保留 typed agent 任务（有 agent_type 的），排除 msg_ 会话任务
    // 限制最多注入 10 个运行中任务，防止 system prompt 过长导致 LLM API 调用失败
    const MAX_INJECT_TASKS: usize = 10;
    let running_agents: Vec<_> = task_list
        .iter()
        .filter(|t| t.agent_type.is_some())
        .take(MAX_INJECT_TASKS)
        .collect();
    let running_truncated =
        task_list.iter().filter(|t| t.agent_type.is_some()).count() > MAX_INJECT_TASKS;

    // 查找已完成但结果尚未注入到LLM对话的子agent任务
    let completed_tasks = task_manager
        .list_tasks_for_origin(origin, Some(&TaskStatus::Completed))
        .await;
    let uninject_completed: Vec<_> = completed_tasks
        .iter()
        .filter(|t| t.agent_type.is_some() && !t.result_injected && t.result.is_some())
        .collect();

    if running_agents.is_empty() && uninject_completed.is_empty() {
        return Vec::new();
    }

    let mut section = String::from("## Background Tasks\n");
    let injected_completed_task_ids: Vec<String> =
        uninject_completed.iter().map(|t| t.id.clone()).collect();

    if !running_agents.is_empty() {
        section.push_str("The following agent tasks are currently running in the background:\n\n");
        for t in &running_agents {
            let short_id = {
                let meaningful = if let Some(rest) = t.id.strip_prefix("task-") {
                    rest
                } else {
                    &t.id
                };
                meaningful.chars().take(8).collect::<String>()
            };
            let agent_type = t.agent_type.as_deref().unwrap_or("unknown");
            let label = if t.label.is_empty() {
                agent_type
            } else {
                &t.label
            };
            section.push_str(&format!(
                "- `[{}]` **{}** agent: {}\n",
                short_id, agent_type, label
            ));
            if let Some(ref progress) = t.progress {
                section.push_str(&format!("  - Progress: {}\n", progress));
            }
        }
        section.push_str("\n- If the user asks to start a new task of the same type, ask whether to cancel the existing task first or wait for it to complete.\n- Use `/tasks` to check task status, `/tasks cancel <id>` to cancel a running task.\n");
        if running_truncated {
            section.push_str(&format!(
                "\n- (Showing {} of {} running tasks. Use `/tasks` to see all.)\n",
                MAX_INJECT_TASKS,
                task_list.iter().filter(|t| t.agent_type.is_some()).count()
            ));
        }
    }

    // 注入已完成的子agent结果
    if !uninject_completed.is_empty() {
        section.push_str("\n## Completed Agent Results\nThe following background agent tasks have completed. Use their results to answer the user's question:\n\n");
        for t in &uninject_completed {
            let short_id = {
                let meaningful = if let Some(rest) = t.id.strip_prefix("task-") {
                    rest
                } else {
                    &t.id
                };
                meaningful.chars().take(8).collect::<String>()
            };
            let agent_type = t.agent_type.as_deref().unwrap_or("unknown");
            let label = if t.label.is_empty() {
                agent_type
            } else {
                &t.label
            };
            section.push_str(&format!(
                "### `[{}]` **{}** agent: {}\n\n",
                short_id, agent_type, label
            ));
            if let Some(ref result) = t.result {
                // 截断过长的结果，避免 system prompt 过大
                let display = if result.chars().count() > 3000 {
                    let truncated: String = result.chars().take(3000).collect();
                    format!(
                        "{}...\n\n(Result truncated. Use `/tasks {}` to see full result)",
                        truncated, short_id
                    )
                } else {
                    result.clone()
                };
                section.push_str(&display);
                section.push('\n');
            }
            section.push('\n');
        }
        section.push_str("- You should integrate and summarize these results for the user.\n- If the user asks for details, reference the specific task_id.\n");

        // 只返回已注入的任务 ID，调用方在主响应成功后再标记 result_injected。
    }

    append_ephemeral_user_context(messages, &section);
    injected_completed_task_ids
}

fn normalize_selected_skill_name(
    raw_skill_name: &str,
    skill_cards: &[SkillCard],
) -> Option<String> {
    let candidates = skill_cards
        .iter()
        .map(|card| (card.name.clone(), card.description.clone()))
        .collect::<Vec<_>>();
    crate::skill_decision::SkillDecisionEngine::normalize_selected_skill_name(
        raw_skill_name,
        &candidates,
    )
}

fn extract_llm_usage_tokens(usage: &serde_json::Value) -> (u64, u64) {
    fn read_u64(usage: &serde_json::Value, keys: &[&str]) -> u64 {
        keys.iter()
            .find_map(|key| usage.get(*key))
            .and_then(|value| {
                value
                    .as_u64()
                    .or_else(|| value.as_i64().and_then(|n| u64::try_from(n).ok()))
                    .or_else(|| {
                        value
                            .as_str()
                            .and_then(|text| text.trim().parse::<u64>().ok())
                    })
            })
            .unwrap_or(0)
    }

    let input = read_u64(
        usage,
        &[
            "input_tokens",
            "inputTokens",
            "prompt_tokens",
            "promptTokens",
            "promptTokenCount",
        ],
    );
    let output = read_u64(
        usage,
        &[
            "output_tokens",
            "outputTokens",
            "completion_tokens",
            "completionTokens",
            "candidatesTokenCount",
        ],
    );

    (input, output)
}

fn extract_llm_cache_tokens(usage: &serde_json::Value) -> (u64, u64) {
    fn read_u64(usage: &serde_json::Value, key: &str) -> u64 {
        usage
            .get(key)
            .and_then(|value| {
                value
                    .as_u64()
                    .or_else(|| value.as_i64().and_then(|number| u64::try_from(number).ok()))
                    .or_else(|| value.as_str()?.trim().parse::<u64>().ok())
            })
            .unwrap_or(0)
    }

    (
        read_u64(usage, "cache_read_input_tokens"),
        read_u64(usage, "cache_creation_input_tokens"),
    )
}

fn summarize_tool_args(args: &serde_json::Value) -> String {
    let summary = compact_json_value(args, 0);
    let text = serde_json::to_string(&summary).unwrap_or_else(|_| "<unserializable>".to_string());
    truncate_str(&text, 500)
}

fn append_skill_reply(
    history: &mut Vec<ChatMessage>,
    current_messages: &mut Vec<ChatMessage>,
    activation_call_id: &str,
    result: serde_json::Value,
) {
    let mut activation_result = ChatMessage::tool_result(activation_call_id, &result.to_string());
    activation_result.name = Some(ACTIVATE_SKILL_TOOL_NAME.to_string());
    history.push(activation_result.clone());
    // Deferred review snapshots are built from `current_messages`; without the
    // activation tool_result here the assistant message's activate_skill
    // tool_use stays unpaired and fails provider-side validation.
    current_messages.push(activation_result);
}

#[allow(clippy::too_many_arguments)]
fn append_activated_skill_history(
    history: &mut Vec<ChatMessage>,
    current_messages: &mut Vec<ChatMessage>,
    activation_call_id: &str,
    skill_name: &str,
    goal: &str,
    allowed_tools: &[String],
    skill_result: &SkillExecutionResult,
    resume_coding: bool,
) {
    let mut result = serde_json::json!({
        "skill_name": skill_name,
        "goal": goal,
        "status": "completed"
    });
    if resume_coding {
        let report = blockcell_memory::prompt::truncate_to_token_budget(
            &skill_result.final_response,
            crate::context::MAX_ACTIVE_SKILL_TOKENS,
        );
        result["truncated"] = (report.len() < skill_result.final_response.len()).into();
        result["skill_result"] = report.into();
    }
    append_skill_reply(history, current_messages, activation_call_id, result);

    push_internal_skill_trace(
        history,
        "skill_enter",
        serde_json::json!({
            "skill_name": skill_name,
            "allowed_tools": allowed_tools,
            "goal": goal,
        }),
        &serde_json::json!({
            "skill_name": skill_name,
            "kind": "prompt",
            "allowed_tools": allowed_tools,
            "goal": goal,
        })
        .to_string(),
    );
    history.extend(skill_result.trace_messages.iter().cloned());
    if !resume_coding {
        history.push(ChatMessage::assistant(&skill_result.final_response));
    }
}

/// Compact JSON value for presentation.
fn compact_json_value(value: &serde_json::Value, depth: usize) -> serde_json::Value {
    const MAX_DEPTH: usize = 4;
    const MAX_ARRAY_ITEMS: usize = 8;
    const MAX_STRING_CHARS: usize = 400;

    if depth >= MAX_DEPTH {
        return match value {
            serde_json::Value::String(s) => serde_json::Value::String(truncate_str(s, 160)),
            serde_json::Value::Array(arr) => serde_json::json!({
                "kind": "array",
                "len": arr.len()
            }),
            serde_json::Value::Object(map) => serde_json::json!({
                "kind": "object",
                "keys": map.keys().take(12).cloned().collect::<Vec<_>>()
            }),
            other => other.clone(),
        };
    }

    match value {
        serde_json::Value::Null => serde_json::Value::Null,
        serde_json::Value::Bool(v) => serde_json::Value::Bool(*v),
        serde_json::Value::Number(v) => serde_json::Value::Number(v.clone()),
        serde_json::Value::String(s) => {
            serde_json::Value::String(truncate_str(s, MAX_STRING_CHARS))
        }
        serde_json::Value::Array(arr) => {
            let items = arr
                .iter()
                .take(MAX_ARRAY_ITEMS)
                .map(|item| compact_json_value(item, depth + 1))
                .collect::<Vec<_>>();
            if arr.len() > MAX_ARRAY_ITEMS {
                serde_json::json!({
                    "items": items,
                    "truncated": true,
                    "total": arr.len()
                })
            } else {
                serde_json::Value::Array(items)
            }
        }
        serde_json::Value::Object(map) => {
            let heavy_keys = [
                "content",
                "body",
                "html",
                "markdown",
                "raw",
                "text",
                "full_text",
            ];
            let mut result = serde_json::Map::new();

            for (key, value) in map.iter() {
                if heavy_keys.contains(&key.as_str()) {
                    match value {
                        serde_json::Value::String(s) => {
                            result.insert(
                                key.clone(),
                                serde_json::json!({
                                    "preview": truncate_str(s, 240),
                                    "truncated": s.chars().count() > 240,
                                    "length": s.chars().count()
                                }),
                            );
                        }
                        other => {
                            result.insert(key.clone(), compact_json_value(other, depth + 1));
                        }
                    }
                } else {
                    result.insert(key.clone(), compact_json_value(value, depth + 1));
                }
            }

            serde_json::Value::Object(result)
        }
    }
}

fn build_internal_skill_tool_call(
    tool_name: &str,
    arguments: serde_json::Value,
) -> ToolCallRequest {
    ToolCallRequest {
        id: format!("{}-{}", tool_name, uuid::Uuid::new_v4()),
        name: tool_name.to_string(),
        arguments,
        thought_signature: None,
    }
}

fn push_internal_skill_trace(
    history: &mut Vec<ChatMessage>,
    tool_name: &str,
    arguments: serde_json::Value,
    result: &str,
) {
    let tool_call = build_internal_skill_tool_call(tool_name, arguments);
    history.push(ChatMessage {
        id: None,
        role: "assistant".to_string(),
        content: serde_json::Value::String(String::new()),
        reasoning_content: None,
        tool_calls: Some(vec![tool_call.clone()]),
        tool_call_id: None,
        name: None,
    });

    let mut tool_result = ChatMessage::tool_result(&tool_call.id, result);
    tool_result.name = Some(tool_name.to_string());
    history.push(tool_result);
}

fn persist_prompt_skill_history(
    history: &mut Vec<ChatMessage>,
    user_input: &str,
    skill_name: &str,
    allowed_tools: &[String],
    trace_messages: &[ChatMessage],
    final_response: &str,
) {
    history.push(ChatMessage::user(user_input));
    push_internal_skill_trace(
        history,
        "skill_enter",
        serde_json::json!({
            "skill_name": skill_name,
            "allowed_tools": allowed_tools,
        }),
        &serde_json::json!({
            "skill_name": skill_name,
            "kind": "prompt",
            "allowed_tools": allowed_tools,
        })
        .to_string(),
    );
    history.extend(trace_messages.iter().cloned());
    history.push(ChatMessage::assistant(final_response));
}

#[allow(dead_code)]
fn persist_script_skill_history(
    history: &mut Vec<ChatMessage>,
    user_input: &str,
    skill_name: &str,
    internal_tool_name: &str,
    argv: &[String],
    raw_result: &str,
    final_response: &str,
) {
    history.push(ChatMessage::user(user_input));
    push_internal_skill_trace(
        history,
        internal_tool_name,
        serde_json::json!({
            "skill_name": skill_name,
            "argv": argv,
        }),
        raw_result,
    );
    history.push(ChatMessage::assistant(final_response));
}

fn find_recent_skill_name_from_history(history: &[ChatMessage]) -> Option<String> {
    HistoryProjector::new(history).analyze().latest_skill_name
}

const SESSION_ACTIVE_SKILL_NAME_KEY: &str = "active_skill_name";
const SESSION_ACTIVE_SKILL_CORRECTIONS_KEY: &str = "active_skill_correction_count";
const LEARNED_SKILL_DISABLE_THRESHOLD: u32 = 2;

fn active_skill_name_from_metadata(metadata: &serde_json::Value) -> Option<String> {
    metadata
        .get(SESSION_ACTIVE_SKILL_NAME_KEY)
        .and_then(|value| value.as_str())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
}

fn continued_skill_name(metadata: &serde_json::Value, history: &[ChatMessage]) -> Option<String> {
    active_skill_name_from_metadata(metadata)
        .or_else(|| find_recent_skill_name_from_history(history))
}

fn record_active_skill_name(metadata: &mut serde_json::Value, skill_name: &str) {
    let trimmed = skill_name.trim();
    if trimmed.is_empty() {
        return;
    }

    if !metadata.is_object() {
        *metadata = serde_json::Value::Object(serde_json::Map::new());
    }

    if let Some(map) = metadata.as_object_mut() {
        map.insert(
            SESSION_ACTIVE_SKILL_NAME_KEY.to_string(),
            serde_json::Value::String(trimmed.to_string()),
        );
        map.insert(
            SESSION_ACTIVE_SKILL_CORRECTIONS_KEY.to_string(),
            serde_json::Value::Number(0.into()),
        );
    }
}

fn disable_skill_toggle(
    settings: &blockcell_runtime_api::toggle_settings::ToggleSettingsHandle,
    skill_name: &str,
) -> Result<()> {
    settings.disable_skill(skill_name)
}

fn apply_skill_fallback_response(final_response: String, fallback_message: Option<&str>) -> String {
    let trimmed_response = final_response.trim();
    if !trimmed_response.is_empty() {
        return trimmed_response.to_string();
    }

    fallback_message
        .map(str::trim)
        .filter(|message| !message.is_empty())
        .map(str::to_string)
        .unwrap_or_default()
}

pub(crate) struct PromptSkillLoopOutput {
    task_contract: blockcell_core::task_contract::TaskContract,
    tool_outcomes: Vec<(String, String)>,
    final_response: String,
    trace_messages: Vec<ChatMessage>,
}

fn resolve_skill_run_mode(msg: &InboundMessage) -> SkillRunMode {
    match msg
        .metadata
        .get("skill_run_mode")
        .and_then(|value| value.as_str())
    {
        Some("test") => SkillRunMode::Test,
        Some("cron") => SkillRunMode::Cron,
        Some("chat") => SkillRunMode::Chat,
        _ if msg.channel == "cron" => SkillRunMode::Cron,
        _ if msg
            .metadata
            .get("skill_test")
            .and_then(|value| value.as_bool())
            .unwrap_or(false) =>
        {
            SkillRunMode::Test
        }
        _ => SkillRunMode::Chat,
    }
}

fn resolve_cron_deliver_target(msg: &InboundMessage) -> Option<(String, String)> {
    if resolve_skill_run_mode(msg) != SkillRunMode::Cron {
        return None;
    }

    if !msg
        .metadata
        .get("deliver")
        .and_then(|value| value.as_bool())
        .unwrap_or(false)
    {
        return None;
    }

    let channel = msg
        .metadata
        .get("deliver_channel")
        .and_then(|value| value.as_str())
        .map(str::trim)
        .filter(|value| !value.is_empty())?;
    let to = msg
        .metadata
        .get("deliver_to")
        .and_then(|value| value.as_str())
        .map(str::trim)
        .filter(|value| !value.is_empty())?;

    Some((channel.to_string(), to.to_string()))
}

fn expand_history_stubs_with_cache(
    response_cache: &ResponseCache,
    session_key: &str,
    history: &[ChatMessage],
) -> Vec<ChatMessage> {
    history
        .iter()
        .map(|msg| {
            let content_str = msg.content.as_str().unwrap_or("");
            if content_str.contains("ref:") {
                if let Some(ref_pos) = content_str.find("ref:") {
                    let after = &content_str[ref_pos + 4..];
                    let ref_id: String = after
                        .chars()
                        .take_while(|c| c.is_ascii_hexdigit())
                        .collect();
                    if !ref_id.is_empty() {
                        if let Some(full) = response_cache.recall(session_key, &ref_id) {
                            let mut expanded = msg.clone();
                            expanded.content = serde_json::Value::String(full);
                            return expanded;
                        }
                    }
                }
            }
            msg.clone()
        })
        .collect()
}

static FORCED_SKILL_REQUEST_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)(?:使用(?:已安装的)?|用|调用|执行|use|using|run|call)\s*([A-Za-z0-9_.@-]+)\s*(?:技能|skill)\s*[：:\-，,]?\s*(.*)",
    )
    .expect("forced skill request regex is valid")
});

fn parse_spawn_task_forced_skill_request(task: &str) -> Option<(String, String)> {
    let trimmed = task.trim();
    if trimmed.is_empty() {
        return None;
    }

    let captures = FORCED_SKILL_REQUEST_RE.captures(trimmed)?;
    let skill_name = captures.get(1)?.as_str().trim().to_string();
    if skill_name.is_empty() {
        return None;
    }
    let remainder = captures
        .get(2)
        .map(|m| m.as_str().trim())
        .filter(|text| !text.is_empty())
        .unwrap_or(trimmed)
        .to_string();

    Some((skill_name, remainder))
}

fn normalize_spawn_task(task: &str) -> String {
    if let Some((skill_name, user_query)) = parse_spawn_task_forced_skill_request(task) {
        format!("__SKILL_EXEC__:{}:{}", skill_name, user_query)
    } else {
        task.to_string()
    }
}

/// Prepare skill result for presentation.
#[allow(dead_code)]
struct SkillResultPresentation {
    direct_text: Option<String>,
    llm_payload: Option<String>,
    fallback_text: String,
}

#[allow(dead_code)]
fn prepare_skill_result_for_presentation(
    skill_name: &str,
    output: &str,
) -> SkillResultPresentation {
    let raw_fallback = format!(
        "[{}] 定时任务执行完成:\n\n{}",
        skill_name,
        truncate_str(output, 4000)
    );

    let parsed: serde_json::Value = match serde_json::from_str(output) {
        Ok(value) => value,
        Err(_) => {
            return SkillResultPresentation {
                direct_text: None,
                llm_payload: Some(truncate_str(output, 4000)),
                fallback_text: raw_fallback,
            };
        }
    };

    let Some(obj) = parsed.as_object() else {
        return SkillResultPresentation {
            direct_text: None,
            llm_payload: Some(truncate_str(output, 4000)),
            fallback_text: raw_fallback,
        };
    };

    let direct_text = obj
        .get("display_text")
        .and_then(|v| v.as_str())
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let instruction = obj
        .get("instruction")
        .and_then(|v| v.as_str())
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .unwrap_or("请把结果整理成清晰、简洁、用户可读的回复，不要编造未提供的信息。");

    let llm_source = if let Some(summary) = obj.get("summary_data") {
        serde_json::json!({
            "instruction": instruction,
            "summary_data": compact_json_value(summary, 0)
        })
    } else {
        let mut compact = serde_json::Map::new();
        for (key, value) in obj {
            if key == "raw_data" {
                continue;
            }
            compact.insert(key.clone(), compact_json_value(value, 0));
        }
        serde_json::Value::Object(compact)
    };

    let llm_payload =
        serde_json::to_string_pretty(&llm_source).unwrap_or_else(|_| truncate_str(output, 4000));

    let fallback_text = if let Some(text) = direct_text.as_ref() {
        text.clone()
    } else if let Some(summary) = obj.get("summary_data") {
        let compact = serde_json::to_string_pretty(&compact_json_value(summary, 0))
            .unwrap_or_else(|_| "{}".to_string());
        format!(
            "[{}] 定时任务执行完成（摘要整理失败，以下为结构化摘要）:\n\n{}",
            skill_name,
            truncate_str(&compact, 4000)
        )
    } else {
        raw_fallback
    };

    SkillResultPresentation {
        direct_text,
        llm_payload: Some(truncate_str(&llm_payload, 16000)),
        fallback_text,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct MainSessionTarget {
    channel: String,
    account_id: Option<String>,
    chat_id: String,
    session_key: String,
    agent_id: Option<String>,
}

#[derive(Clone)]
struct RuntimeSystemEventEmitter {
    store: SystemEventStoreHandle,
}

impl SystemEventEmitter for RuntimeSystemEventEmitter {
    fn emit(&self, event: SystemEvent) {
        self.store.emit(event);
    }
}

fn is_main_session_candidate(msg: &InboundMessage) -> bool {
    if matches!(
        msg.channel.as_str(),
        "system" | "cron" | "subagent" | "ghost"
    ) {
        return false;
    }
    if matches!(msg.sender_id.as_str(), "system" | "cron") {
        return false;
    }
    if msg
        .metadata
        .get("cancel")
        .and_then(|value| value.as_bool())
        .unwrap_or(false)
    {
        return false;
    }
    true
}

fn render_system_notification_text(request: &NotificationRequest) -> String {
    match request.priority {
        EventPriority::Critical => format!("🚨 {}\n{}", request.title, request.body),
        EventPriority::High => format!("⚠️ {}\n{}", request.title, request.body),
        _ => format!("ℹ️ {}\n{}", request.title, request.body),
    }
}

fn render_session_summary_text(summary: &SessionSummary) -> String {
    if summary.compact_text.trim().is_empty() {
        summary.title.clone()
    } else {
        format!("🗂️ {}\n{}", summary.title, summary.compact_text)
    }
}

fn is_im_channel(channel: &str) -> bool {
    matches!(
        channel,
        "wecom" | "feishu" | "lark" | "telegram" | "slack" | "discord" | "dingtalk" | "whatsapp"
    )
}

fn resolve_routed_agent_id(metadata: &serde_json::Value) -> Option<String> {
    metadata
        .get("route_agent_id")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(|value| value.to_string())
}

fn build_subagent_metadata(agent_id: Option<&str>) -> serde_json::Value {
    match agent_id.map(str::trim).filter(|id| !id.is_empty()) {
        Some(agent_id) => serde_json::json!({
            "route_agent_id": agent_id,
        }),
        None => serde_json::Value::Null,
    }
}

fn parse_structured_skill_task(task: &str) -> Option<(&str, &str)> {
    let rest = task.strip_prefix("__SKILL_EXEC__:")?;
    let (skill_name, user_query) = rest.split_once(':')?;
    let skill_name = skill_name.trim();
    if skill_name.is_empty() {
        return None;
    }
    Some((skill_name, user_query))
}

fn build_subagent_inbound_message(
    task: &str,
    origin_channel: &str,
    origin_chat_id: &str,
    base_metadata: &serde_json::Value,
    session_key: &str,
) -> InboundMessage {
    let mut metadata = if let Some(obj) = base_metadata.as_object() {
        serde_json::Value::Object(obj.clone())
    } else {
        serde_json::json!({})
    };

    if let Some(obj) = metadata.as_object_mut() {
        obj.insert(
            "subagent_session_key".to_string(),
            serde_json::json!(session_key),
        );

        if let Some((skill_name, _)) = parse_structured_skill_task(task) {
            obj.insert(
                "forced_skill_name".to_string(),
                serde_json::json!(skill_name),
            );
        }
    }

    let content = parse_structured_skill_task(task)
        .map(|(_, user_query)| user_query.to_string())
        .unwrap_or_else(|| task.to_string());

    InboundMessage {
        channel: origin_channel.to_string(),
        account_id: None,
        sender_id: "system".to_string(),
        chat_id: origin_chat_id.to_string(),
        content,
        media: vec![],
        metadata,
        timestamp_ms: chrono::Utc::now().timestamp_millis(),
    }
}

fn global_core_tool_names() -> Vec<String> {
    blockcell_tool_api::registry::GLOBAL_CORE_TOOL_NAMES
        .iter()
        .map(|name| (*name).to_string())
        .chain(std::iter::once(
            blockcell_tool_api::MCP_SEARCH_TOOL_NAME.to_string(),
        ))
        .chain(std::iter::once("tool_search".to_string()))
        .collect()
}

const CODING_DEFAULT_TOOL_NAMES: &[&str] =
    blockcell_tool_api::base_packs::CODING_DEFAULT_TOOL_NAMES;

/// 与主流任务无关、schema 又偏大的工具：默认不曝光，由 `tool_search` 按需发现，
/// 或在用户消息直接点名时恢复。静态能力集与 mode 无关，所以这份收敛不能只挂在
/// Coding 分支上（原先只作用于 `apply_coding_tool_defaults`）。
pub(crate) const NICHE_TOOL_NAMES: &[&str] = &[
    "termux_api",
    "alert_rule",
    "video_process",
    "knowledge_graph",
    "stream_subscribe",
    "encrypt",
    "email",
    "camera_capture",
    "app_control",
    "tts",
    "ocr",
    "audio_transcribe",
    "image_understand",
    "chart_generate",
    "network_monitor",
    "community_hub",
    "office_write",
    "browse",
];

/// schema 预算再紧也必须保持可见的工具。裁掉它们只会让模型多花一轮
/// `tool_search` 才能完成最基本的读写、检索与执行，净收益为负。
const SCHEMA_BUDGET_PROTECTED_TOOL_NAMES: &[&str] = &[
    "read_file",
    "write_file",
    "edit_file",
    "shell",
    "shell_run",
    "shell_poll",
    "shell_input",
    "shell_close",
    "grep",
    "glob",
    "http_request",
    "web_fetch",
    "tool_search",
    "activate_skill",
];

fn uses_static_tool_scope(config: &Config) -> bool {
    config
        .intent_router
        .as_ref()
        .is_none_or(|router| router.tool_selection == blockcell_core::config::ToolSelection::Rank)
}

fn budget_initial_tool_schemas(
    schemas: &mut Vec<serde_json::Value>,
    budget: Option<usize>,
    catalog: &HashSet<String>,
    coding: bool,
) -> crate::tool_exposure::ExposureReport {
    let names: HashSet<String> = schemas
        .iter()
        .filter_map(|s| s["function"]["name"].as_str().map(str::to_string))
        .collect();
    let mut protected: HashSet<String> = global_core_tool_names().into_iter().collect();
    if coding {
        protected.extend(
            names
                .iter()
                .filter(|name| coding_context::resident_tool(name))
                .cloned(),
        );
    }
    protected.insert("tool_search".into());
    protected.insert("plugin_project".into());
    protected.insert(ACTIVATE_SKILL_TOOL_NAME.into());
    // Uncatalogued/provider schemas cannot be recovered through tool_search.
    protected.extend(names.iter().filter(|n| !catalog.contains(*n)).cloned());
    if !names.contains("tool_search") {
        protected.extend(names);
    }
    protected.extend(
        SCHEMA_BUDGET_PROTECTED_TOOL_NAMES
            .iter()
            .map(|name| (*name).to_string()),
    );
    // 超预算时优先牺牲 niche 工具，而不是按展示顺序把核心工具挤出 schema。
    let deferrable: HashSet<String> = NICHE_TOOL_NAMES
        .iter()
        .map(|name| (*name).to_string())
        .collect();
    crate::tool_exposure::apply_schema_budget(schemas, budget, &protected, &deferrable)
}

fn lexical_routing_hint(config: &Config, intents: &[IntentCategory]) -> Option<String> {
    (uses_static_tool_scope(config)
        && config.intent_router.as_ref().is_some_and(|r| r.lexical_hints))
    .then(|| format!("routing-hint: Optional lexical hint (may be inaccurate): {intents:?}. Choose tools from the user's actual task. This hint grants no permissions."))
}

fn profile_denies_tool(config: &Config, agent_id: Option<&str>, name: &str) -> bool {
    config
        .tool_profile(agent_id)
        .is_some_and(|profile| profile.denies_tool(name))
}

/// Static ceiling: profile union + existing runtime foundation + host-registered
/// runtime tools + MCP tools authorized when building the agent registry.
/// No message, skill or mode input.
fn resolve_static_tool_names(
    tool_runtime: &dyn blockcell_tool_api::ToolRuntime,
    config: &Config,
    agent_id: Option<&str>,
    available: &HashSet<String>,
    runtime_granted: &HashSet<String>,
) -> Vec<String> {
    let Some(mut tools) = IntentToolResolver::new(config).resolve_tool_scope(agent_id) else {
        return Vec::new();
    };
    if config
        .intent_router
        .as_ref()
        .is_some_and(|router| !router.enabled && router.load_all_tools)
    {
        tools = available.iter().cloned().collect();
    } else {
        let default_router = blockcell_core::config::IntentRouterConfig::default();
        let router = config.intent_router.as_ref().unwrap_or(&default_router);
        if let Some(profile) = config
            .resolve_intent_profile_id(agent_id)
            .and_then(|id| router.profiles.get(&id))
        {
            let packs = profile
                .base_packs
                .as_deref()
                .unwrap_or(blockcell_core::config::ToolBasePack::LEGACY);
            for pack in packs {
                tools.extend(
                    blockcell_tool_api::base_packs::tool_names(*pack)
                        .into_iter()
                        .map(str::to_string),
                );
            }
        }
        tools.extend(
            available
                .iter()
                .filter(|name| {
                    // 宿主在运行时注册的工具（作用域工具、ghost provider）与构建期
                    // 通过 MCP 白名单授权的工具可以进入能力集；skill 声明与搜索
                    // 结果不在此列，它们只能改变曝光。
                    runtime_granted.contains(*name)
                })
                .cloned(),
        );
    }
    // `exec` 无沙箱运行。当 shell 侧存在"沙箱内自动执行"的后端时，保留 `exec`
    // 等于给模型一条绕过沙箱的通道，因此从能力集移除。全权限后端没有可绕过的
    // 沙箱，其危险命令由 workspace-auto 与路径策略治理，故保留。
    // 该规则原在 `apply_coding_tool_defaults` 内且只对 Coding 生效；静态能力集
    // 与 mode 无关，所以在这里无条件生效，否则 rank 模式会静默失去这层保护。
    if exec_bypasses_sandbox(tool_runtime, config) {
        tools.retain(|name| name != "exec");
    }
    replace_legacy_shell_tool(&mut tools, available);
    tools.retain(|name| {
        available.contains(name)
            && (config.channels.napcat.enabled || !name.starts_with("napcat_"))
            && !profile_denies_tool(config, agent_id, name)
    });
    tools.sort();
    tools.dedup();
    tools
}

fn replace_legacy_shell_tool(tool_names: &mut Vec<String>, available_tools: &HashSet<String>) {
    if !tool_names.iter().any(|name| name == "shell") {
        return;
    }
    tool_names.retain(|name| name != "shell");
    for name in ["shell_run", "shell_poll", "shell_input", "shell_close"] {
        if available_tools.contains(name) && !tool_names.iter().any(|current| current == name) {
            tool_names.push(name.to_string());
        }
    }
}

fn shell_runs_unattended_for_backend(
    backend: SandboxBackend,
    approval_policy: ApprovalPolicy,
) -> bool {
    match backend {
        SandboxBackend::FullAccess => approval_policy == ApprovalPolicy::WorkspaceAuto,
        SandboxBackend::MacOsSeatbelt
        | SandboxBackend::LinuxBubblewrap
        | SandboxBackend::LinuxLandlockSeccomp => true,
        SandboxBackend::ApprovalRequired => false,
    }
}

fn shell_runs_unattended(
    tool_runtime: &dyn blockcell_tool_api::ToolRuntime,
    config: &Config,
) -> bool {
    let Ok(policy) = config.tools.exec.shell_policy() else {
        return false;
    };
    let Ok(approval_policy) = ApprovalPolicy::parse(config.tools.exec.approval_policy.as_deref())
    else {
        return false;
    };
    shell_runs_unattended_for_backend(tool_runtime.native_backend(policy), approval_policy)
}

/// `exec` 是否绕过了当前配置下真实生效的沙箱。
///
/// 只有沙箱后端（seatbelt / bubblewrap / landlock）才会被 `exec` 绕过；全权限后端
/// 没有可绕过的边界，且 `workspace-auto` 正是为 `exec` 设计的审批档位
/// （见 `workspace_auto_*` 用例），因此不能把 `exec` 一起裁掉。
fn exec_bypasses_sandbox_for_backend(backend: SandboxBackend) -> bool {
    matches!(
        backend,
        SandboxBackend::MacOsSeatbelt
            | SandboxBackend::LinuxBubblewrap
            | SandboxBackend::LinuxLandlockSeccomp
    )
}

fn exec_bypasses_sandbox(
    tool_runtime: &dyn blockcell_tool_api::ToolRuntime,
    config: &Config,
) -> bool {
    let Ok(policy) = config.tools.exec.shell_policy() else {
        return true;
    };
    exec_bypasses_sandbox_for_backend(tool_runtime.native_backend(policy))
}

fn apply_coding_tool_defaults_with_runtime(
    tool_runtime: &dyn blockcell_tool_api::ToolRuntime,
    config: &Config,
    mode: InteractionMode,
    agent_id: Option<&str>,
    available_tools: &HashSet<String>,
    tool_names: &mut Vec<String>,
    user_message: &str,
) {
    if !matches!(mode, InteractionMode::Coding) {
        return;
    }
    if shell_runs_unattended(tool_runtime, config) {
        tool_names.retain(|name| name != "exec");
    }
    let denied = config
        .intent_router
        .as_ref()
        .and_then(|router| {
            config
                .resolve_intent_profile_id(agent_id)
                .and_then(|profile_id| router.profiles.get(&profile_id))
        })
        .map(|profile| profile.deny_tools.as_slice())
        .unwrap_or(&[]);
    for name in CODING_DEFAULT_TOOL_NAMES {
        if available_tools.contains(*name)
            && !denied.iter().any(|denied_name| denied_name == name)
            && !tool_names.iter().any(|tool_name| tool_name == name)
        {
            tool_names.push((*name).to_string());
        }
    }
    const NICHE_TOOLS: &[&str] = NICHE_TOOL_NAMES;
    for name in NICHE_TOOLS {
        if !user_message.contains(name) {
            tool_names.retain(|tool_name| tool_name != name);
        }
    }
}

fn normalize_ghost_memory_provider_tool_schema(
    schema: serde_json::Value,
) -> Option<serde_json::Value> {
    if schema.get("type").and_then(|value| value.as_str()) == Some("function") {
        let name = schema
            .get("function")
            .and_then(|function| function.get("name"))
            .and_then(|value| value.as_str())?;
        if !name.trim().is_empty() {
            return Some(schema);
        }
        return None;
    }

    let name = schema.get("name").and_then(|value| value.as_str())?.trim();
    if name.is_empty() {
        return None;
    }
    let description = schema
        .get("description")
        .and_then(|value| value.as_str())
        .unwrap_or("Ghost memory provider tool.");
    let parameters = schema
        .get("parameters")
        .cloned()
        .unwrap_or_else(|| serde_json::json!({"type": "object", "properties": {}}));

    Some(serde_json::json!({
        "type": "function",
        "function": {
            "name": name,
            "description": description,
            "parameters": parameters,
        }
    }))
}

fn ghost_memory_provider_tool_schemas(
    manager: Option<&GhostMemoryProviderManager>,
    disabled_tools: &HashSet<String>,
) -> Vec<serde_json::Value> {
    manager
        .map(|manager| {
            manager
                .get_all_tool_schemas()
                .into_iter()
                .filter_map(normalize_ghost_memory_provider_tool_schema)
                .filter(|schema| {
                    let name = schema
                        .get("function")
                        .and_then(|function| function.get("name"))
                        .and_then(|value| value.as_str())
                        .unwrap_or_default();
                    !disabled_tools.contains(name)
                })
                .collect()
        })
        .unwrap_or_default()
}

/// 生产入口：静态模式下把宿主运行时授权的工具并入能力集。
fn resolve_effective_tool_names_with_grants(
    tool_runtime: &dyn blockcell_tool_api::ToolRuntime,
    config: &Config,
    mode: InteractionMode,
    agent_id: Option<&str>,
    active_skill: Option<&ActiveSkillContext>,
    intents: &[IntentCategory],
    available_tools: &HashSet<String>,
    user_message: &str,
    runtime_granted: &HashSet<String>,
) -> Vec<String> {
    if uses_static_tool_scope(config) {
        return resolve_static_tool_names(
            tool_runtime,
            config,
            agent_id,
            available_tools,
            runtime_granted,
        );
    }
    // 1. 先检查 intent_router.enabled
    let router_enabled = config
        .intent_router
        .as_ref()
        .map(|r| r.enabled)
        .unwrap_or(true);

    if !router_enabled {
        // 2. enabled=false 时，检查 load_all_tools
        let load_all = config
            .intent_router
            .as_ref()
            .map(|r| r.load_all_tools)
            .unwrap_or(false);

        if load_all {
            // 全量加载模式：返回所有可用工具（扣除 deny_tools）
            let mut tool_names: Vec<String> = available_tools.iter().cloned().collect();
            // 应用 deny_tools 过滤
            if let Some(router) = config.intent_router.as_ref() {
                let profile_id = config.resolve_intent_profile_id(agent_id);
                if let Some(profile_id) = profile_id {
                    if let Some(profile) = router.profiles.get(&profile_id) {
                        for tool in &profile.deny_tools {
                            tool_names.retain(|name| name != tool);
                        }
                    } else {
                        warn!(
                            profile_id = %profile_id,
                            "Profile not found in load_all_tools mode, deny_tools filtering skipped"
                        );
                    }
                }
            }
            // 应用 napcat 过滤
            if !config.channels.napcat.enabled {
                tool_names.retain(|name| !name.starts_with("napcat_"));
            }
            // 应用 skill 工具（如果有 active skill）
            if let Some(skill) = active_skill {
                tool_names.extend(skill.tools.iter().cloned());
            }
            apply_coding_tool_defaults_with_runtime(
                tool_runtime,
                config,
                mode,
                agent_id,
                available_tools,
                &mut tool_names,
                user_message,
            );
            replace_legacy_shell_tool(&mut tool_names, available_tools);
            tool_names.sort();
            tool_names.dedup();
            return tool_names;
        }
        // load_all_tools=false: 走 Unknown profile（原有逻辑会处理）
    }

    // enabled=true 或 load_all_tools=false: 原有意图分类逻辑不变
    let mut tool_names = global_core_tool_names();

    let mut profile_tools = match mode {
        InteractionMode::Chat => {
            resolve_profile_tool_names(config, agent_id, &[IntentCategory::Chat], available_tools)
        }
        InteractionMode::General | InteractionMode::Coding | InteractionMode::Skill => {
            resolve_profile_tool_names(config, agent_id, intents, available_tools)
        }
    };

    tool_names.append(&mut profile_tools);

    if let Some(skill) = active_skill {
        tool_names.extend(skill.tools.iter().cloned());
    }

    // Filter by available tools (registry)
    tool_names.retain(|name| available_tools.contains(name));

    // Filter napcat tools by config enabled state
    if !config.channels.napcat.enabled {
        tool_names.retain(|name| !name.starts_with("napcat_"));
    }

    apply_coding_tool_defaults_with_runtime(
        tool_runtime,
        config,
        mode,
        agent_id,
        available_tools,
        &mut tool_names,
        user_message,
    );

    replace_legacy_shell_tool(&mut tool_names, available_tools);

    tool_names.sort();
    tool_names.dedup();
    tool_names
}

/// 配置层测试入口：只按配置解析，不注入运行时授权。
///
/// 生产路径必须用 [`resolve_effective_tool_names_with_grants`]，否则宿主在运行时
/// 注册的工具（ghost provider、作用域工具）会被漏掉。保留这个只读包装是为了让
/// 配置层用例不必关心注册表状态。
#[cfg(test)]
fn resolve_effective_tool_names(
    config: &Config,
    mode: InteractionMode,
    agent_id: Option<&str>,
    active_skill: Option<&ActiveSkillContext>,
    intents: &[IntentCategory],
    available_tools: &HashSet<String>,
    user_message: &str,
) -> Vec<String> {
    resolve_effective_tool_names_with_grants(
        &blockcell_tools::runtime_adapter::LocalToolRuntime,
        config,
        mode,
        agent_id,
        active_skill,
        intents,
        available_tools,
        user_message,
        &HashSet::new(),
    )
}

fn resolve_profile_tool_names(
    config: &Config,
    agent_id: Option<&str>,
    intents: &[IntentCategory],
    available_tools: &HashSet<String>,
) -> Vec<String> {
    IntentToolResolver::new(config)
        .resolve_tool_names(agent_id, intents, Some(available_tools))
        .unwrap_or_default()
}

// scoped_tool_denied_result moved to crate::error

pub(super) fn is_path_within_base(base: &Path, candidate: &Path) -> bool {
    let base_norm = resolve_for_policy(base);
    let candidate_norm = resolve_for_policy(candidate);
    candidate_norm.starts_with(&base_norm)
}

/// 工具调用是否未成功：以 Runtime 判定的 [`ToolOutcome`] 为准；工具以 `Ok` 返回
/// `{"error": ...}` / `{"status": "error"}` 的软失败同样计为未成功。
fn tool_call_failed(output: &ToolCallOutput) -> bool {
    output.outcome.is_error() || tool_result_indicates_error(&output.text)
}

fn tool_result_indicates_error(result: &str) -> bool {
    if result.starts_with("Tool error:")
        || result.starts_with("Error:")
        || result.starts_with("Validation error:")
        || result.starts_with("Config error:")
        || result.starts_with("Permission denied:")
    {
        return true;
    }

    if let Ok(value) = serde_json::from_str::<serde_json::Value>(result) {
        if value
            .get("error")
            .is_some_and(|error| !error.is_null() && error != &serde_json::Value::Bool(false))
        {
            return true;
        }
        if value.get("status").and_then(|v| v.as_str()) == Some("error") {
            return true;
        }
    }

    false
}

fn should_supplement_tool_schema(result: &str) -> bool {
    let lower = result.to_ascii_lowercase();
    lower.contains("unknown tool:")
        || lower.contains("validation error:")
        || lower.contains("config error:")
        || lower.contains("missing required parameter")
        || lower.contains("' is required for")
}

fn extract_mcp_search_revealed_tools(result: &str) -> Vec<String> {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(result) else {
        return Vec::new();
    };

    let mut seen = HashSet::new();
    value
        .get("tools")
        .and_then(|tools| tools.as_array())
        .into_iter()
        .flatten()
        .filter_map(|tool| tool.get("name").and_then(|name| name.as_str()))
        .map(str::trim)
        .filter(|name| {
            let Some((server, tool)) = name.split_once("__") else {
                return false;
            };
            !server.trim().is_empty() && !tool.trim().is_empty()
        })
        .map(str::to_string)
        .filter(|name| seen.insert(name.clone()))
        .collect()
}

#[derive(Debug, Clone)]
pub(crate) struct InteractionDecision {
    active_skill: Option<ActiveSkillContext>,
    chat_intents: Vec<IntentCategory>,
    mode: InteractionMode,
}

/// 会话持久化归属：cron 投递消息归属到投递目标会话，其余归属到来源会话。
/// 历史、事件日志与 hooks 都以它作为会话标识，保证同一回合的数据落在同一会话。
pub(crate) fn persist_session_key_for(msg: &InboundMessage) -> String {
    match resolve_cron_deliver_target(msg) {
        Some((channel, to)) => {
            let mut target = msg.clone();
            target.channel = channel;
            target.chat_id = to;
            target.session_key()
        }
        None => msg.session_key(),
    }
}

pub(crate) struct FinalResponseContext<'a> {
    msg: &'a InboundMessage,
    persist_session_key: &'a str,
    history: &'a TurnHistory,
    session_metadata: &'a serde_json::Value,
    final_response: &'a str,
    collected_media: Vec<String>,
    cron_deliver_target: Option<(String, String)>,
}

pub(crate) fn resolve_interaction_mode(
    has_active_skill: bool,
    chat_intents: &[IntentCategory],
    forced_mode: Option<InteractionMode>,
    code_workspace_fallback: bool,
) -> InteractionMode {
    if has_active_skill {
        return InteractionMode::Skill;
    }

    if let Some(mode) = forced_mode {
        return mode;
    }

    if chat_intents.len() == 1 && matches!(chat_intents[0], IntentCategory::Chat) {
        return InteractionMode::Chat;
    }

    if chat_intents.contains(&IntentCategory::Coding) {
        return InteractionMode::Coding;
    }

    if code_workspace_fallback {
        return InteractionMode::Coding;
    }

    InteractionMode::General
}

#[cfg(test)]
fn determine_interaction_mode(
    has_active_skill: bool,
    chat_intents: &[IntentCategory],
) -> InteractionMode {
    resolve_interaction_mode(has_active_skill, chat_intents, None, false)
}

pub(crate) fn workspace_looks_like_code(workspace: &Path) -> bool {
    const SOURCE_EXTENSIONS: &[&str] = &[
        "rs", "py", "go", "js", "ts", "tsx", "java", "c", "cpp", "h", "rb", "php", "swift", "kt",
        "sh", "toml",
    ];
    if workspace.join(".git").exists() {
        return true;
    }

    let mut pending = vec![(workspace.to_path_buf(), 0usize)];
    let mut scanned = 0usize;
    while let Some((directory, depth)) = pending.pop() {
        let Ok(entries) = std::fs::read_dir(directory) else {
            continue;
        };
        for entry in entries.flatten() {
            if scanned >= 200 {
                return false;
            }
            scanned += 1;
            let path = entry.path();
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            let has_source_extension = path
                .extension()
                .and_then(|extension| extension.to_str())
                .is_some_and(|extension| {
                    let extension = extension.to_ascii_lowercase();
                    SOURCE_EXTENSIONS.contains(&extension.as_str())
                });
            if file_type.is_file() && has_source_extension {
                return true;
            }
            if file_type.is_dir() && depth < 2 {
                pending.push((path, depth + 1));
            }
        }
    }
    false
}

fn user_wants_send_image(text: &str) -> bool {
    let t = text.to_lowercase();
    let has_send =
        t.contains("发") || t.contains("发送") || t.contains("发给") || t.contains("send");
    let has_image = t.contains("图片")
        || t.contains("照片")
        || t.contains("相片")
        || t.contains("截图")
        || t.contains("图像")
        || t.contains("image")
        || t.contains("photo");
    has_send && has_image
}

fn chat_message_text(msg: &ChatMessage) -> String {
    match &msg.content {
        serde_json::Value::String(s) => s.clone(),
        serde_json::Value::Array(parts) => parts
            .iter()
            .filter_map(|p| p.get("text").and_then(|t| t.as_str()))
            .collect::<Vec<_>>()
            .join(" "),
        _ => String::new(),
    }
}

#[derive(Clone)]
struct RuntimeSessionSearch {
    store: SessionStoreHandle,
    current_session_key: Option<String>,
}

impl RuntimeSessionSearch {
    fn new(store: SessionStoreHandle, current_session_key: Option<String>) -> Self {
        Self {
            store,
            current_session_key,
        }
    }
}

impl SessionSearchOps for RuntimeSessionSearch {
    fn search_session_json(&self, query: &str, limit: usize) -> Result<serde_json::Value> {
        let tokens = normalize_runtime_session_search_tokens(query);
        if limit == 0 || tokens.is_empty() {
            return Ok(serde_json::json!({
                "query": query,
                "count": 0,
                "results": []
            }));
        }

        let mut results = Vec::new();
        for session_key in self.store.list_session_keys()? {
            let Ok(messages) = self.store.load(&session_key) else {
                continue;
            };
            for message in messages {
                if !matches!(message.role.as_str(), "user" | "assistant") {
                    continue;
                }
                let text = chat_message_text(&message);
                let score = runtime_session_search_score(&text, &tokens);
                if score == 0 {
                    continue;
                }
                let current_boost = self
                    .current_session_key
                    .as_ref()
                    .is_some_and(|current| current == &session_key)
                    as usize;
                results.push((
                    score,
                    current_boost,
                    session_key.clone(),
                    message.role,
                    truncate_runtime_session_search_text(&text, 500),
                ));
            }
        }

        results.sort_by(|left, right| {
            right
                .0
                .cmp(&left.0)
                .then_with(|| right.1.cmp(&left.1))
                .then_with(|| left.2.cmp(&right.2))
        });
        results.truncate(limit.clamp(1, 20));
        Ok(serde_json::json!({
            "query": query,
            "count": results.len(),
            "results": results
                .into_iter()
                .map(|(score, _current_boost, session_key, role, text)| serde_json::json!({
                    "score": score,
                    "sessionKey": session_key,
                    "role": role,
                    "text": text,
                }))
                .collect::<Vec<_>>()
        }))
    }
}

fn normalize_runtime_session_search_tokens(query: &str) -> Vec<String> {
    query
        .split(|ch: char| !ch.is_alphanumeric())
        .map(|token| token.trim().to_lowercase())
        .filter(|token| token.len() >= 2)
        .collect()
}

fn runtime_session_search_score(text: &str, tokens: &[String]) -> usize {
    let lower = text.to_lowercase();
    tokens
        .iter()
        .map(|token| {
            if lower.contains(token) {
                token.len()
            } else {
                0
            }
        })
        .sum()
}

fn truncate_runtime_session_search_text(text: &str, max_chars: usize) -> String {
    let truncated = text.chars().take(max_chars).collect::<String>();
    if text.chars().count() > max_chars {
        format!("{truncated}...")
    } else {
        truncated
    }
}

/// Strip fake tool call blocks from LLM responses.
/// Some LLMs output pseudo-tool-call syntax in plain text instead of using the
/// real function calling mechanism. Remove these before sending to user.
fn strip_fake_tool_calls(text: &str) -> String {
    let mut result = text.to_string();

    // Remove [TOOL_CALL]...[/TOOL_CALL] blocks (case-insensitive)
    while let Some(start) = result.to_lowercase().find("[tool_call]") {
        if let Some(end_tag) = result.to_lowercase()[start..].find("[/tool_call]") {
            let end = start + end_tag + "[/tool_call]".len();
            result = format!("{}{}", &result[..start], &result[end..]);
        } else {
            // No closing tag — remove from [TOOL_CALL] to end
            result = result[..start].to_string();
            break;
        }
    }

    // Remove ```tool_call...``` blocks
    while let Some(start) = result.find("```tool_call") {
        if let Some(end_tag) = result[start + 3..].find("```") {
            let end = start + 3 + end_tag + 3;
            result = format!("{}{}", &result[..start], &result[end..]);
        } else {
            result = result[..start].to_string();
            break;
        }
    }

    result.trim().to_string()
}

fn is_tool_trace_content(text: &str) -> bool {
    let t = text.trim();
    if t.is_empty() {
        return false;
    }
    t.contains("[Called:")
        || t.contains("<tool_call")
        || t.contains("[TOOL_CALL]")
        || t.contains("[/TOOL_CALL]")
}

/// Detect if a web_search result is "thin" — only contains titles/URLs with no actual content.
/// This happens when the search engine returns page titles but the snippets are empty or near-empty.
/// In this case the LLM should be directed to web_fetch specific URLs instead of giving up.
fn is_thin_search_result(raw: &str) -> bool {
    let val: serde_json::Value = match serde_json::from_str(raw) {
        Ok(v) => v,
        Err(_) => return false,
    };
    let results = match val.get("results").and_then(|v| v.as_array()) {
        Some(r) => r,
        None => return false,
    };
    if results.is_empty() {
        return false;
    }
    // Count results that have meaningful snippet content (>30 chars)
    let rich_count = results
        .iter()
        .filter(|r| {
            let snippet = r
                .get("snippet")
                .and_then(|v| v.as_str())
                .or_else(|| r.get("description").and_then(|v| v.as_str()))
                .unwrap_or("");
            snippet.chars().count() > 30
        })
        .count();
    // Thin if fewer than half the results have meaningful snippets
    rich_count * 2 < results.len()
}

/// Extract URLs from a web_search result JSON (top 3 results).
fn extract_urls_from_search_result(raw: &str) -> Vec<String> {
    let val: serde_json::Value = match serde_json::from_str(raw) {
        Ok(v) => v,
        Err(_) => return vec![],
    };
    let results = match val.get("results").and_then(|v| v.as_array()) {
        Some(r) => r,
        None => return vec![],
    };
    results
        .iter()
        .filter_map(|r| r.get("url").and_then(|v| v.as_str()).map(|s| s.to_string()))
        .filter(|u| !u.is_empty())
        .take(3)
        .collect()
}

fn overwrite_last_assistant_message(history: &mut [ChatMessage], new_text: &str) {
    if let Some(last) = history.last_mut() {
        if last.role == "assistant" {
            last.content = serde_json::Value::String(new_text.to_string());
        }
    }
}

/// Session-scoped observations used by the final file-write admission checks.
#[derive(Default)]
struct FileObservationState {
    entries: HashMap<(String, PathBuf), (FileVersion, Option<String>)>,
    order: VecDeque<(String, PathBuf)>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct FileVersion {
    len: u64,
    modified: SystemTime,
}

/// Read selected tool/skill settings once. The backend owns file/cache semantics.
pub(crate) fn load_disabled_toggles_pair(
    settings: &blockcell_runtime_api::toggle_settings::ToggleSettingsHandle,
    category_a: &str,
    category_b: &str,
) -> (HashSet<String>, HashSet<String>) {
    let disabled = settings.disabled();
    let category = |name| match name {
        "tools" => disabled.tools.clone(),
        "skills" => disabled.skills.clone(),
        _ => HashSet::new(),
    };
    (category(category_a), category(category_b))
}

#[cfg(test)]
fn load_disabled_toggles(paths: &Paths, category: &str) -> HashSet<String> {
    let settings: blockcell_runtime_api::toggle_settings::ToggleSettingsHandle =
        std::sync::Arc::new(blockcell_storage::toggle_settings::JsonToggleSettings::new(
            paths.toggles_file(),
        ));
    load_disabled_toggles_pair(&settings, category, category).0
}

#[derive(Default, Clone)]
struct DelegationGroup(Arc<Mutex<HashSet<String>>>);

impl DelegationGroup {
    fn insert(&self, id: &str) {
        self.0
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .insert(id.into());
    }

    fn snapshot(&self) -> HashSet<String> {
        self.0
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clone()
    }

    fn wait_targets(
        &self,
        args: &serde_json::Value,
    ) -> Option<(HashSet<String>, std::time::Duration)> {
        let millis = args["wait_ms"].as_u64()?.min(90_000);
        let mut ids = self.snapshot();
        if let Some(id) = args.get("task_id") {
            ids.retain(|candidate| Some(candidate.as_str()) == id.as_str());
        }
        (millis > 0 && !ids.is_empty()).then(|| (ids, std::time::Duration::from_millis(millis)))
    }
}

#[test]
fn task_wait_targets_are_local_bounded_and_opt_in() {
    let group = DelegationGroup::default();
    group.insert("child");
    assert!(group.wait_targets(&serde_json::json!({})).is_none());
    assert!(group
        .wait_targets(&serde_json::json!({"wait_ms":50,"task_id":"other"}))
        .is_none());
    let (ids, timeout) = group
        .wait_targets(&serde_json::json!({"wait_ms":120000}))
        .unwrap();
    assert_eq!(ids, HashSet::from(["child".into()]));
    assert_eq!(timeout.as_secs(), 90);
}

#[derive(Default)]
struct TurnState {
    plan_only: bool,
    agent_team: Option<Arc<agent_team::AgentTeam>>,
    assignment: Option<agent_pool::Assignment>,
    workspace: Option<workspace_coordinator::SharedWorkspace>,
    team: Option<Arc<team::Team>>,
    child_scope: Option<Vec<crate::forked::WorkspaceScopeEntry>>,
    coding: coding::CodingState,
    delivery_error: std::sync::OnceLock<String>,
    delegations: DelegationGroup,
    id: Option<String>,
    tool_search_calls: u32,
    current_step: Option<u32>,
    step_counter: u32,
    verification_command: Option<String>,
    verification_reason: Option<String>,
    llm_failure: Option<String>,
    plugin_fallback: Option<ServedBy>,
}

pub struct AgentRuntime {
    config: Config,
    paths: Paths,
    context_builder: ContextBuilder,
    provider_pool: Arc<ProviderPool>,
    chat_pool: Option<tokio::sync::watch::Receiver<Option<Arc<ProviderPool>>>>,
    /// Layer4 压缩时生成摘要的策略。
    context_compactor: Arc<dyn crate::compact::ContextCompactor>,
    /// agent/pre-step 中内置策略之后运行的可注册策略链。
    pre_step_policies: crate::runtime_kernel::WaterfallChain<pre_step::PreStepState>,
    tool_registry: ToolRegistry,
    services: AgentServices,
    session_store: SessionStoreHandle,
    session_event_log: blockcell_runtime_api::session_event::SessionEventLogHandle,
    audit_logger: AuditSinkHandle,
    outbound_tx: Option<mpsc::Sender<OutboundMessage>>,
    inbound_tx: Option<mpsc::Sender<InboundMessage>>,
    confirm_tx: Option<mpsc::Sender<ConfirmRequest>>,
    session_state: Arc<SessionState>,
    /// Shared task manager for tracking background subagent tasks.
    task_manager: TaskManager,
    /// Agent id bound to this runtime.
    agent_id: Option<String>,
    /// Shared memory store handle for tools.
    memory_store: Option<MemoryStoreHandle>,
    memory_file_store: Option<blockcell_runtime_api::MemoryFileStoreHandle>,
    ghost_memory_lifecycle: Option<Arc<GhostMemoryProviderManager>>,
    skill_file_store: Option<blockcell_runtime_api::SkillFileStoreHandle>,
    /// Capability registry handle for tools.
    capability_registry: Option<CapabilityRegistryHandle>,
    /// Core evolution engine handle for tools.
    core_evolution: Option<CoreEvolutionHandle>,
    /// 核心进化工作流 worker — 后台独立运行，tick 只做轻量 notify
    evolution_worker: Option<Arc<dyn crate::capability_adapter::EvolutionNotifier>>,
    /// Skill evolution worker — runtime only triggers and notifies it.
    skill_evolution_worker: Option<Arc<dyn crate::capability_adapter::EvolutionNotifier>>,
    /// 核心进化工作流存储 — 快速入队，不拿 engine mutex
    evolution_workflow_store:
        Option<blockcell_runtime_api::evolution::EvolutionWorkflowRuntimeHandle>,
    /// Broadcast sender for streaming events to WebSocket clients (gateway mode).
    event_tx: Option<broadcast::Sender<String>>,
    /// Host-selected stores; message forks share these exact handles.
    checkpoint_store: blockcell_runtime_api::checkpoint::CheckpointStoreHandle,
    tool_results: blockcell_runtime_api::tool_results::ToolResultStoreHandle,
    system_event_store: SystemEventStoreHandle,
    /// Tick orchestrator for system event delivery.
    system_event_orchestrator: SystemEventOrchestrator,
    /// Shared emitter handle used by tools, task manager, and schedulers.
    system_event_emitter: EventEmitterHandle,
    /// Last interactive main-session target for summary / notification delivery.
    main_session_target: Option<MainSessionTarget>,
    /// Shared reference to main_session_target, also held by LightweightRuntimeHandle.
    /// When update_main_session_target() is called, both are updated so the handle
    /// always sees the current session info (not the stale None from init time).
    shared_session_target: Arc<std::sync::RwLock<Option<MainSessionTarget>>>,
    /// Cooldown tracker: capability_id → last auto-request timestamp (epoch secs).
    /// Prevents repeated auto-triggering of the same capability within 24h.
    cap_request_cooldown: HashMap<String, i64>,
    /// Persistent registry of known channel contacts for cross-channel messaging.
    channel_contacts: blockcell_runtime_api::contacts::ChannelContactsHandle,
    /// Loaded path-access policy engine (from `~/.blockcell/path_access.json5`).
    host_resources: blockcell_runtime_api::host_resources::HostResourcesHandle,
    path_policy: PathPolicy,
    /// Loaded tool-call policy engine (from `~/.blockcell/tool_policy.yaml`).
    tool_policy: ToolPolicy,
    /// Runtime event bus: hooks (`~/.blockcell/hooks.yaml`) and other listeners subscribe here.
    event_bus: EventBus,
    /// Shared WebSocket sender slot read by the WS tool event listener.
    event_tx_slot: event_listeners::EventTxSlot,
    turn: TurnState,
    /// Evolution candidate scope this runtime is evaluating (`None` in production).
    candidate_scope: Option<String>,
    /// Loop driver for each turn; defaults to the built-in loop.
    agent_loop: Arc<dyn agent_loop::AgentLoop>,
    /// Per-session cache for large list/table responses (prevents history token explosion).
    response_cache: ResponseCache,
    /// 7-Layer Memory System integration.
    memory_system: Option<blockcell_memory::memory_system::MemorySystem>,
    /// Shared session-indexed MemorySystem pool so per-message forked runtimes
    /// preserve Layer 4 trackers (FileTracker/SkillTracker) and avoid re-running init_memory_system I/O.
    session_memory_systems: Arc<Mutex<MemorySystemPool>>,
    /// Flag to signal that memory injector cache needs refresh after Layer 5 extraction.
    /// Uses Arc<AtomicBool> because background tasks need to set this flag.
    memory_injector_needs_reload: Arc<std::sync::atomic::AtomicBool>,
    /// Prevent repeated Layer 5 initialization attempts after a persistent
    /// load failure; an explicit reload signal clears this circuit breaker.
    memory_injector_init_failed: Arc<std::sync::atomic::AtomicBool>,
    /// AbortToken for cancelling this runtime and its sub-agents.
    abort_token: AbortToken,
    /// Self-referential handle for the agent tool (RuntimeHandle trait object).
    /// Set via `set_runtime_handle()` after construction.
    runtime_handle: Option<blockcell_runtime_api::AgentRuntimeHandle>,
    /// Skill Nudge 引擎 — 跟踪工具使用次数并在阈值到达时触发 Skill Review
    /// Unified learning coordinator — replaces scattered skill_nudge_engine + ghost_policy calls
    learning_coordinator: Arc<LearningCoordinator>,
    /// Skill 操作互斥锁 — 通过 WriteGuard 提供，防止 Skill 并发修改冲突
    skill_mutex: blockcell_runtime_api::SkillMutexHandle,
    /// Agent type registry — 共享的 agent 类型定义，避免每次调用重建
    agent_type_registry: crate::agent_types::AgentTypeRegistry,
    /// Unified write guard for coordinated write protection across memory + skill files
    write_guard: Arc<crate::write_guard::WriteGuard>,
    /// 子 Agent 运行时挂载的父会话预算；`None` 表示顶层会话。挂载后子消耗归并到父。
    parent_budget: Option<BudgetTrackerHandle>,
    /// Receives real-time user interjections for the currently running message task.
    steering: SteeringChannel,
    /// Cloneable send handle exposed to gateway/WS routing.
    steering_sender: SteeringSender,
    /// Shared gateway-visible registry of active steering senders.
    active_steering_registry: Option<SteeringRegistry>,
    background_tasks_enabled: bool,
    background_task_handles: Vec<tokio::task::JoinHandle<()>>,
    children: Arc<background_tasks::LoopTasks>,
    forced_interaction_mode: Option<InteractionMode>,
    one_shot_cli_auto_coding: bool,
}

fn registry_mcp_allows(
    registry: &dyn blockcell_tool_api::ToolRegistryOps,
    config: &Config,
    name: &str,
) -> bool {
    registry.live_mcp_grant(name).unwrap_or_else(|| {
        blockcell_tool_api::mcp::mcp_access_allows(
            &config.agents.defaults.allowed_mcp_servers,
            &config.agents.defaults.allowed_mcp_tools,
            name,
        )
    })
}

pub fn skill_tool_snapshot(
    runtime: &dyn blockcell_tool_api::ToolRuntime,
    config: &Config,
    agent_id: Option<&str>,
    registry: &dyn blockcell_tool_api::ToolRegistryOps,
    disabled: HashSet<String>,
) -> blockcell_runtime_api::skills::SkillToolSnapshot {
    let mut known: HashSet<_> = registry.known_tool_names().into_iter().collect();
    let installed: HashSet<_> = registry.tool_names().into_iter().collect();
    known.extend(installed.iter().cloned());
    let origins = registry.capability_grants();
    let permitted = |name: &str| {
        origins.get(name) != Some(&blockcell_tool_api::ToolCapabilityOrigin::McpAllowlist)
            || registry_mcp_allows(registry, config, name)
    };
    let mut available = if uses_static_tool_scope(config) {
        let granted = origins
            .keys()
            .filter(|name| permitted(name))
            .cloned()
            .collect();
        resolve_static_tool_names(runtime, config, agent_id, &installed, &granted)
            .into_iter()
            .collect()
    } else {
        installed
    };
    available.retain(|name| {
        permitted(name) && !profile_denies_tool(config, agent_id, name) && !disabled.contains(name)
    });
    blockcell_runtime_api::skills::SkillToolSnapshot {
        known,
        available,
        disabled,
    }
}

impl AgentRuntime {
    /// 宿主在运行时注册的工具名：作用域工具（`register_scoped`，含进化候选与会话级
    /// 工具）以及 ghost memory provider 暴露的工具。
    ///
    /// 这些名字由宿主代码产生，不是模型可控输入，因此可以作为能力来源；skill 声明、
    /// `tool_search` 结果与 MCP 搜索仍然只能改变曝光。`denyTools` 依旧最后生效。
    fn sync_skill_tools(&self, disabled: &HashSet<String>) {
        let mut snapshot = skill_tool_snapshot(
            self.services.tool_runtime().as_ref(),
            &self.config,
            self.agent_id.as_deref(),
            &self.tool_registry,
            disabled.clone(),
        );
        let mut available: Vec<_> = self
            .available_capability_tools()
            .into_iter()
            .filter(|name| !snapshot.known.contains(name))
            .collect();
        snapshot.known.extend(available.iter().cloned());
        self.filter_capability_tools(&mut available);
        snapshot.available.extend(
            available
                .into_iter()
                .filter(|name| !disabled.contains(name)),
        );
        self.context_builder.sync_skill_tools(snapshot);
    }

    fn runtime_granted_tools(&self) -> HashSet<String> {
        let mut granted: HashSet<String> = self
            .tool_registry
            .capability_grants()
            .into_iter()
            .filter(|(name, origin)| {
                *origin != blockcell_tool_api::ToolCapabilityOrigin::McpAllowlist
                    || registry_mcp_allows(&self.tool_registry, &self.config, name)
            })
            .map(|(name, _)| name)
            .collect();
        granted.extend(
            ghost_memory_provider_tool_schemas(
                self.ghost_memory_lifecycle.as_deref(),
                &HashSet::new(),
            )
            .iter()
            .filter_map(|schema| schema["function"]["name"].as_str().map(str::to_string)),
        );
        granted
    }

    fn available_capability_tools(&self) -> HashSet<String> {
        let mut available: HashSet<_> = self.tool_registry.tool_names().into_iter().collect();
        available.extend(
            ghost_memory_provider_tool_schemas(
                self.ghost_memory_lifecycle.as_deref(),
                &HashSet::new(),
            )
            .iter()
            .filter_map(|schema| schema["function"]["name"].as_str().map(str::to_string)),
        );
        available.insert(ACTIVATE_SKILL_TOOL_NAME.to_string());
        available
    }

    /// A late declaration, discovery result or direct call cannot grant a tool.
    /// Unknown but configured tools still reach normal validation/Unknown-tool
    /// errors; the registry remains the authority on whether they can execute.
    fn tool_within_capability(&self, name: &str, args: &serde_json::Value) -> bool {
        if self.turn.plan_only {
            return false;
        }
        if let Some(assignment) = self.turn.assignment.as_ref().filter(|_| self.turn.child_scope.is_some()) {
            if !assignment.names.iter().any(|allowed| allowed == name) {
                return false;
            }
        }
        if self.turn.agent_team.is_some() && agent_team::is_tool(name) {
            return !profile_denies_tool(&self.config, self.agent_id.as_deref(), name)
                && !(self.turn.assignment.is_some() && matches!(name, "spawn_agent" | "wait_agent"))
                && self.base_tool_within_capability("agent", args);
        }
        self.base_tool_within_capability(name, args)
    }

    fn base_tool_within_capability(&self, name: &str, args: &serde_json::Value) -> bool {
        if name == "apply_patch"
            && ["write_file", "edit_file"]
                .iter()
                .any(|base| !self.tool_within_capability(base, args))
        {
            return false;
        }
        let Some(effective) = effective_tool_name(name, args) else {
            return false;
        };
        if !self.mcp_registration_allows(effective) {
            return false;
        }
        if profile_denies_tool(&self.config, self.agent_id.as_deref(), name)
            || profile_denies_tool(&self.config, self.agent_id.as_deref(), effective)
        {
            return false;
        }
        if !uses_static_tool_scope(&self.config) {
            return true;
        }
        let mut available = self.available_capability_tools();
        available.insert(effective.to_string());
        resolve_static_tool_names(
            self.services.tool_runtime().as_ref(),
            &self.config,
            self.agent_id.as_deref(),
            &available,
            &self.runtime_granted_tools(),
        )
        .iter()
        .any(|allowed| allowed == effective)
    }

    fn filter_capability_tools(&self, names: &mut Vec<String>) {
        let scope: HashSet<_> = resolve_static_tool_names(
            self.services.tool_runtime().as_ref(),
            &self.config,
            self.agent_id.as_deref(),
            &self.available_capability_tools(),
            &self.runtime_granted_tools(),
        )
        .into_iter()
        .collect();
        names.retain(|name| {
            self.mcp_registration_allows(name)
                && !profile_denies_tool(&self.config, self.agent_id.as_deref(), name)
                && (!uses_static_tool_scope(&self.config) || scope.contains(name))
        });
    }

    /// A profile grant or load-all request never overrides a revoked MCP allowlist.
    fn mcp_registration_allows(&self, name: &str) -> bool {
        self.tool_registry.capability_grants().get(name)
            != Some(&blockcell_tool_api::ToolCapabilityOrigin::McpAllowlist)
            || registry_mcp_allows(&self.tool_registry, &self.config, name)
    }

    pub fn bind_chat_pool(
        &mut self,
        pool: tokio::sync::watch::Receiver<Option<Arc<ProviderPool>>>,
    ) {
        self.chat_pool = Some(pool);
    }

    pub fn set_forced_interaction_mode(&mut self, mode: Option<InteractionMode>) {
        self.forced_interaction_mode = mode;
    }

    pub fn set_one_shot_cli_auto_coding(&mut self, enabled: bool) {
        self.one_shot_cli_auto_coding = enabled;
    }

    pub fn set_background_tasks_enabled(&mut self, enabled: bool) {
        self.background_tasks_enabled = enabled;
        self.context_builder.set_ghost_learning_enabled(
            enabled && blockcell_learning::ghost_learning::ghost_capture_enabled(&self.config),
        );
    }

    pub fn set_shell_execution_unavailable(&mut self, unavailable: bool) {
        self.context_builder
            .set_shell_execution_unavailable(unavailable);
    }

    pub fn last_verification_command(&self) -> Option<&str> {
        self.turn.verification_command.as_deref()
    }

    pub fn last_verification_reason(&self) -> Option<&str> {
        self.turn.verification_reason.as_deref()
    }

    pub fn take_last_turn_llm_failure(&mut self) -> Option<String> {
        self.turn.llm_failure.take()
    }

    pub async fn wait_for_background_tasks(&mut self) {
        self.children.finish().await;
        let handles = std::mem::take(&mut self.background_task_handles);
        background_tasks::drain(handles, std::time::Duration::from_secs(30)).await;
    }

    #[cfg(test)]
    pub fn new(
        config: Config,
        paths: Paths,
        provider_pool: Arc<ProviderPool>,
        tool_registry: impl Into<ToolRegistry>,
    ) -> Result<Self> {
        Self::with_services(
            config,
            paths,
            provider_pool,
            tool_registry,
            AgentServices::local_filesystem(),
        )
    }

    /// Construct using host-supplied factories, retained across forks and children.
    pub fn with_services(
        config: Config,
        paths: Paths,
        provider_pool: Arc<ProviderPool>,
        tool_registry: impl Into<ToolRegistry>,
        services: AgentServices,
    ) -> Result<Self> {
        let tool_registry = tool_registry.into();
        let allow_graph = !tool_registry.is_excluded_builtin("knowledge_graph")
            && tool_registry.get("knowledge_graph").is_some();
        let context_builder = services.context_builder(&paths, &config, allow_graph)?;

        // 默认使用 pool 中第一个可用 provider 作为 evolution provider
        // 可以通过 set_evolution_provider() 方法覆盖
        if let Some((_, p)) = provider_pool.acquire() {
            context_builder.set_evolution_provider(p);
            info!("🧠 [自进化] Evolution LLM provider wired from provider pool");
        } else {
            warn!("🧠 [自进化] Failed to acquire provider from pool for evolution — evolution pipeline will not auto-drive");
        }

        let session_store = services.session_store(&paths);
        let audit_logger = services.audit_sink(&paths);
        let channel_contacts = services.channel_contacts(&paths);
        let host_resources = services.host_resources(&paths, &config);
        let path_policy = host_resources.path_policy();
        let tool_policy = host_resources.tool_policy();
        let event_bus = EventBus::new();
        let hook_manager = services
            .hook_manager(&paths)
            .with_audit_sink_factory(paths.clone(), services.audit_sink_factory());
        if !hook_manager.is_empty() {
            event_bus.register(Arc::new(HookAdapter::new(
                hook_manager,
                paths.workspace().display().to_string(),
            )));
        }
        let session_event_log = services.session_event_log(&paths);
        let event_tx_slot: event_listeners::EventTxSlot = Arc::default();
        event_bus.register_observer(
            blockcell_kernel::ListenerSpec::new("session_event_log").priority(i32::MAX - 1),
            Arc::new(event_listeners::SessionEventRecorder::new(
                session_event_log.clone(),
                event_tx_slot.clone(),
            )),
        );
        event_bus.register_observer(
            blockcell_kernel::ListenerSpec::new("ws_tool_events").priority(i32::MAX),
            Arc::new(event_listeners::WsToolEventListener::new(
                event_tx_slot.clone(),
            )),
        );
        let checkpoint_store = services.checkpoint_store(&paths)?;
        let tool_results = services.tool_results(&paths)?;
        let system_event_store = services.system_event_store(&paths)?;
        let summary_queue = MainSessionSummaryQueue::with_backend(
            5,
            config.tools.tick_interval_secs.clamp(10, 300) as i64 * 1000,
            services.summary_queue_persistence(&paths)?,
        )?;
        let system_event_orchestrator =
            SystemEventOrchestrator::new(system_event_store.clone(), summary_queue.clone());
        let system_event_emitter: EventEmitterHandle = Arc::new(RuntimeSystemEventEmitter {
            store: system_event_store.clone(),
        });
        let ghost_memory_lifecycle = services.ghost_memory_provider(&paths, &config)?;

        // 构建 Skill 索引摘要并注入到系统提示词
        context_builder.refresh_skill_index_summary();

        let response_cache_config = blockcell_memory::response_cache::ResponseCacheConfig::from(
            &config.memory.memory_system.layer1,
        );

        // Learning owns policy selection and its disabled-state construction.
        let learning_coordinator = Arc::new(LearningCoordinator::with_policy(
            &config,
            services.learning_policy.clone(),
        ));

        // Create unified write guard for coordinated write protection
        let write_guard = Arc::new(crate::write_guard::WriteGuard::new(paths.base.clone()));

        // 加载 Agent 类型注册表 (从多种来源: Built-in → User-level → Project-level)
        let agent_type_registry = {
            let loader = crate::agent_loader::AgentDefinitionLoader::new(
                services.agent_definition_catalog(&paths)?,
            );
            loader.load_all()
        };

        let (steering, steering_sender) = SteeringChannel::new(16);
        let task_manager = TaskManager::with_record_store(services.task_record_store(&paths)?);

        // Initialize only after every fallible required backend has been assembled.
        if let Some(manager) = ghost_memory_lifecycle.as_ref() {
            manager.initialize_all("runtime", "primary");
        }

        let mut runtime = Self {
            config,
            paths,
            context_builder,
            provider_pool,
            chat_pool: None,
            context_compactor: Arc::new(crate::compact::ModelSummaryCompactor),
            pre_step_policies: crate::runtime_kernel::WaterfallChain::new(),
            tool_registry,
            services,
            session_store,
            session_event_log,
            audit_logger,
            outbound_tx: None,
            inbound_tx: None,
            confirm_tx: None,
            session_state: Arc::new(SessionState::default()),
            task_manager,
            agent_id: None,
            memory_store: None,
            memory_file_store: None,
            ghost_memory_lifecycle,
            skill_file_store: None,
            capability_registry: None,
            core_evolution: None,
            evolution_worker: None,
            skill_evolution_worker: None,
            evolution_workflow_store: None,
            event_tx: None,
            checkpoint_store,
            tool_results,
            system_event_store,
            system_event_orchestrator,
            system_event_emitter,
            main_session_target: None,
            shared_session_target: Arc::new(std::sync::RwLock::new(None)),
            cap_request_cooldown: HashMap::new(),
            channel_contacts,
            host_resources,
            path_policy,
            tool_policy,
            event_bus,
            event_tx_slot,
            turn: TurnState::default(),
            candidate_scope: None,
            agent_loop: Arc::new(agent_loop::DefaultLoop),
            response_cache: ResponseCache::with_config(response_cache_config),
            memory_system: None,
            session_memory_systems: Arc::new(Mutex::new(MemorySystemPool::new())),
            memory_injector_needs_reload: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            memory_injector_init_failed: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            abort_token: AbortToken::new(),
            runtime_handle: None,
            agent_type_registry,
            learning_coordinator,
            // 使用 WriteGuard 作为 SkillMutexHandle，替换已废弃的 SkillMutex
            skill_mutex: write_guard.clone() as blockcell_runtime_api::SkillMutexHandle,
            write_guard,
            parent_budget: None,
            steering,
            steering_sender,
            active_steering_registry: None,
            background_tasks_enabled: true,
            background_task_handles: Vec::new(),
            children: Arc::default(),
            forced_interaction_mode: None,
            one_shot_cli_auto_coding: false,
        };
        runtime.sync_tool_scope_view("");
        runtime.sync_skill_tools(
            &runtime
                .services
                .toggle_settings(&runtime.paths)
                .disabled()
                .tools,
        );
        Ok(runtime)
    }

    /// 从长生命周期父 `AgentRuntime` 派生每消息执行器。
    ///
    /// 共享所有昂贵构造产物、有状态缓存（`SessionContextCache`、`ResponseCache`、
    /// `skill_index_summary`、`SessionState`）与已装配能力
    /// （`skill_evolution_worker`、`evolution_workflow_store`、`evolution_provider`、
    /// `memory_file_store`、`skill_file_store`、`memory_injector`），
    /// 同时保持单消息执行状态（`abort_token`、`steering`、`turn`）严格隔离。
    pub(crate) fn fork_for_message_task(
        &self,
        steering: SteeringChannel,
        steering_sender: SteeringSender,
        abort_token: AbortToken,
    ) -> Self {
        let mut runtime = Self {
            config: self.config.clone(),
            paths: self.paths.clone(),
            context_builder: self.context_builder.clone(),
            provider_pool: Arc::clone(&self.provider_pool),
            chat_pool: self.chat_pool.clone(),
            context_compactor: Arc::clone(&self.context_compactor),
            pre_step_policies: self.pre_step_policies.clone(),
            tool_registry: self.tool_registry.clone(),
            services: self.services.clone(),
            session_store: self.services.session_store(&self.paths),
            session_event_log: self.session_event_log.clone(),
            audit_logger: self.services.audit_sink(&self.paths),
            outbound_tx: self.outbound_tx.clone(),
            inbound_tx: self.inbound_tx.clone(),
            confirm_tx: self.confirm_tx.clone(),
            session_state: Arc::clone(&self.session_state),
            task_manager: self.task_manager.clone(),
            agent_id: self.agent_id.clone(),
            memory_store: self.memory_store.clone(),
            memory_file_store: self.memory_file_store.clone(),
            ghost_memory_lifecycle: self.ghost_memory_lifecycle.clone(),
            skill_file_store: self.skill_file_store.clone(),
            capability_registry: self.capability_registry.clone(),
            core_evolution: self.core_evolution.clone(),
            evolution_worker: self.evolution_worker.clone(),
            skill_evolution_worker: self.skill_evolution_worker.clone(),
            evolution_workflow_store: self.evolution_workflow_store.clone(),
            event_tx: self.event_tx.clone(),
            checkpoint_store: self.checkpoint_store.clone(),
            tool_results: self.tool_results.clone(),
            system_event_store: self.system_event_store.clone(),
            system_event_orchestrator: self.system_event_orchestrator.clone(),
            system_event_emitter: self.system_event_emitter.clone(),
            main_session_target: self.main_session_target.clone(),
            shared_session_target: Arc::clone(&self.shared_session_target),
            cap_request_cooldown: HashMap::new(),
            channel_contacts: self.channel_contacts.clone(),
            host_resources: self.host_resources.clone(),
            path_policy: self.path_policy.clone(),
            tool_policy: self.tool_policy.clone(),
            event_bus: self.event_bus.clone(),
            event_tx_slot: self.event_tx_slot.clone(),
            turn: TurnState::default(),
            candidate_scope: None,
            agent_loop: Arc::clone(&self.agent_loop),
            response_cache: self.response_cache.clone(),
            memory_system: None,
            session_memory_systems: Arc::clone(&self.session_memory_systems),
            memory_injector_needs_reload: Arc::clone(&self.memory_injector_needs_reload),
            memory_injector_init_failed: Arc::clone(&self.memory_injector_init_failed),
            abort_token,
            runtime_handle: None,
            learning_coordinator: Arc::clone(&self.learning_coordinator),
            skill_mutex: self.skill_mutex.clone(),
            agent_type_registry: self.agent_type_registry.clone(),
            write_guard: Arc::clone(&self.write_guard),
            parent_budget: self.parent_budget.clone(),
            steering,
            steering_sender,
            active_steering_registry: None,
            background_tasks_enabled: self.background_tasks_enabled,
            background_task_handles: Vec::new(),
            children: self.children.clone(),
            forced_interaction_mode: self.forced_interaction_mode,
            one_shot_cli_auto_coding: self.one_shot_cli_auto_coding,
        };
        if runtime.memory_file_store.is_none() {
            if let Err(e) = runtime.init_memory_file_store() {
                tracing::warn!(error = %e, "Failed to initialize file memory store");
            }
        }
        if runtime.skill_file_store.is_none() {
            if let Err(e) = runtime.init_skill_file_store() {
                tracing::warn!(error = %e, "Failed to initialize skill file store");
            }
        }
        runtime.sync_tool_scope_view("");
        runtime.init_runtime_handle();
        runtime
    }

    /// Set the self-referential runtime handle for the agent tool.
    /// Creates a `LightweightRuntimeHandle` from current runtime state.
    pub fn init_runtime_handle(&mut self) {
        let handle = Arc::new(LightweightRuntimeHandle::from_runtime(self))
            as blockcell_runtime_api::AgentRuntimeHandle;
        self.runtime_handle = Some(handle);
    }

    /// Test-only hook: production runtimes share the coordinator through
    /// `fork_for_message_task`, which clones the `Arc` directly. Keeping this
    /// setter out of production builds avoids a dead public method.
    #[cfg(test)]
    pub(crate) fn install_shared_learning_coordinator(
        &mut self,
        coordinator: Arc<LearningCoordinator>,
    ) {
        self.learning_coordinator = coordinator;
    }
}

/// 创建技能部署成功后的回调，记录 EvolutionSuccess ghost learning boundary。
///
/// 此函数可被不同运行路径（run_message_task、CLI interactive、gateway、scheduler worker）共享，
/// 确保所有部署路径都能触发 ghost learning boundary 记录。
#[allow(clippy::type_complexity)]
pub fn create_evolution_deploy_callback(
    config: &Config,
    paths: &Paths,
    services: AgentServices,
) -> Option<Arc<dyn Fn(&str) + Send + Sync>> {
    if !blockcell_learning::ghost_learning::ghost_capture_enabled(config) {
        return None;
    }

    let config = config.clone();
    let paths = paths.clone();

    let ledger_factory = services.ghost_ledger_factory().clone();
    let policy = services.learning_policy.clone();
    Some(Arc::new(move |skill_name: &str| {
        let boundary = GhostLearningBoundary::evolution_success(skill_name);

        let decision =
            LearningCoordinator::ghost_decide_with_policy(&config, &boundary, policy.as_ref());

        if let Err(e) = persist_ghost_learning_boundary_with_decision(
            &config,
            &paths,
            boundary,
            vec![],
            decision,
            &ledger_factory,
        ) {
            tracing::warn!(
                skill = %skill_name,
                error = %e,
                "[evolution] Failed to persist EvolutionSuccess ghost boundary"
            );
        }
    }))
}

#[cfg(test)]
impl AgentRuntime {
    fn test_ghost_ledger(&self) -> GhostLedger {
        GhostLedger::open(&self.paths.ghost_ledger_db()).expect("open ghost ledger")
    }

    fn test_ghost_metrics(&self) -> blockcell_learning::GhostMetricsSnapshot {
        blockcell_learning::ghost_metrics_summary(&self.paths)
    }

    async fn test_trigger_pre_compress(&mut self) -> Result<()> {
        let session_key = blockcell_core::build_session_key("cli", "ghost-pre-compress");
        let history = vec![
            ChatMessage::user("figure out the correct deploy sequence"),
            ChatMessage::assistant("captured deploy analysis before compact"),
        ];
        self.capture_pre_compress_learning_boundary(&session_key, &history)
            .await
            .map(|_| ())
    }

    async fn test_trigger_session_end(&mut self) -> Result<()> {
        self.capture_main_session_end_learning_boundary()
            .await
            .map(|_| ())
    }

    async fn test_complete_delegated_task(
        &self,
        task_goal: &str,
        child_summary: &str,
    ) -> Result<Option<String>> {
        capture_delegation_end_learning_boundary_with_config(
            self.services.learning_policy.as_ref(),
            &self.config,
            &self.paths,
            &blockcell_core::build_session_key("cli", "ghost-delegation"),
            "ghost-delegation",
            None,
            task_goal,
            child_summary,
            true,
            self.services.ghost_ledger_factory(),
        )
    }
}

/// RuntimeHandle trait implementation for AgentRuntime
///
/// Allows tools to spawn subagents and read context-window estimates.
impl blockcell_runtime_api::RuntimeHandle for AgentRuntime {
    fn subagents(&self) -> Arc<dyn blockcell_runtime_api::subagent::SubagentProvider> {
        Arc::new(InProcessSubagentProvider::from_runtime(self))
    }

    fn context_window_snapshot(&self, session_key: &str) -> blockcell_core::ContextWindowSnapshot {
        self.budget_tracker_for_session(session_key)
            .context_window_snapshot()
    }
}

/// Cap on the shared session MemorySystem pool. Entries are reconstructible (the pool
/// only avoids re-running Layer 4 init I/O), so eviction need not be LRU-exact; without a
/// cap a long-lived gateway process grows with every session it has ever served.
const MAX_SESSION_MEMORY_SYSTEMS: usize = 64;

/// Bounded pool of idle values keyed by session id.
///
/// Generic (and separate from `MemorySystem`) so the eviction policy can be
/// regression-tested without constructing a real one. Eviction picks the entry
/// with the oldest `seq`, i.e. the one returned to the pool longest ago: pooled
/// systems are reconstructible, so a wrong guess costs an init round-trip but is
/// never fatal. This is what makes it LRU-ish instead of arbitrary (P3-026) —
/// `HashMap::keys().next()` used to evict a hot session as readily as a cold one.
struct IdlePool<T> {
    entries: HashMap<String, (u64, T)>,
    next_tick: u64,
}

impl<T> IdlePool<T> {
    fn new() -> Self {
        Self {
            entries: HashMap::new(),
            next_tick: 0,
        }
    }

    /// Remove and return the pooled value, marking the session as in use.
    fn take(&mut self, session_id: &str) -> Option<T> {
        self.entries.remove(session_id).map(|(_, value)| value)
    }

    /// Return a value to the pool, evicting the least-recently-returned entry
    /// when full. Re-putting an existing key only refreshes its recency.
    fn put(&mut self, session_id: String, value: T) {
        if self.entries.len() >= MAX_SESSION_MEMORY_SYSTEMS
            && !self.entries.contains_key(&session_id)
        {
            if let Some(victim) = self
                .entries
                .iter()
                .min_by_key(|(_, (seq, _))| *seq)
                .map(|(key, _)| key.clone())
            {
                self.entries.remove(&victim);
            }
        }
        self.next_tick += 1;
        self.entries.insert(session_id, (self.next_tick, value));
    }
}

type MemorySystemPool = IdlePool<blockcell_memory::memory_system::MemorySystem>;

impl AgentRuntime {
    /// Return a MemorySystem to the shared pool, evicting the least recently
    /// returned session when full.
    fn return_memory_system_to_pool(&self, ms: blockcell_memory::memory_system::MemorySystem) {
        // Pooled systems are idle until reused; do not leave their `.active`
        // marker behind and prevent Dream pruning from reclaiming the session.
        ms.clear_session_active_sync();
        let Ok(mut pool) = self.session_memory_systems.lock() else {
            return;
        };
        let session_id = ms.session_id().to_string();
        pool.put(session_id, ms);
    }
}

impl Drop for AgentRuntime {
    fn drop(&mut self) {
        if let Some(ms) = self.memory_system.take() {
            self.return_memory_system_to_pool(ms);
        }
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
fn apply_coding_tool_defaults(
    config: &Config,
    mode: InteractionMode,
    agent_id: Option<&str>,
    available_tools: &HashSet<String>,
    tool_names: &mut Vec<String>,
    user_message: &str,
) {
    apply_coding_tool_defaults_with_runtime(
        &blockcell_tools::runtime_adapter::LocalToolRuntime,
        config,
        mode,
        agent_id,
        available_tools,
        tool_names,
        user_message,
    )
}
