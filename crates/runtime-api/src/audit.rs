//! Audit payloads and the runtime-facing audit sink contract.

use blockcell_core::Result;
use serde::{Deserialize, Serialize};
use std::sync::Arc;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AuditEvent {
    SessionStart {
        session_key: String,
        provider: String,
        model: String,
        channel: String,
        timestamp_ms: i64,
    },
    SessionEnd {
        session_key: String,
        turns: u32,
        total_tokens: u64,
        total_cost_cents: u64,
        timestamp_ms: i64,
    },
    ToolCall {
        tool_name: String,
        params: serde_json::Value,
        result: serde_json::Value,
        timestamp_ms: i64,
        session_key: String,
        trace_id: Option<String>,
        duration_ms: Option<u64>,
        /// 与 Session Event Log 中同一调用的 `call_id` 对齐；旧记录没有该字段。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        call_id: Option<String>,
        /// Runtime 判定的执行结论（`ToolOutcome`），被拒绝 / 未开始的调用同样记录。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        outcome: Option<String>,
        /// 工具对本次调用声明的执行环境（与 `tool/call` 事件同名对齐）；旧记录没有该字段。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        environment: Option<String>,
    },
    PermissionDecision {
        tool_name: String,
        decision: String,
        matched_rule: Option<String>,
        description: Option<String>,
        simulated: bool,
        timestamp_ms: i64,
        session_key: String,
    },
    ProviderCall {
        provider: String,
        model: String,
        input_tokens: u64,
        output_tokens: u64,
        cost_cents: u64,
        duration_ms: u64,
        timestamp_ms: i64,
        session_key: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        outcome: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        failure_kind: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cost_known: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        timing: Option<serde_json::Value>,
    },
    HookExecution {
        session_key: String,
        hook_event: String,
        tool_name: Option<String>,
        success: bool,
        timed_out: bool,
        duration_ms: u64,
        timestamp_ms: i64,
    },
    BudgetEvent {
        event_kind: String,
        usage_ratio: f64,
        tokens_used: u64,
        cost_cents: u64,
        timestamp_ms: i64,
        session_key: String,
    },
    SkillSwitch {
        skill_name: String,
        from_version: Option<String>,
        to_version: String,
        reason: String,
        timestamp_ms: i64,
        session_key: String,
    },
    UpgradeAction {
        action: String,
        from_version: Option<String>,
        to_version: String,
        result: String,
        timestamp_ms: i64,
        error: Option<String>,
    },
}

/// 一次工具调用的审计内容。`trace_id`（回合 id）、`call_id` 与 `environment` 用于和
/// Session Event Log 对齐。
pub struct ToolCallAudit<'a> {
    pub tool_name: &'a str,
    pub params: serde_json::Value,
    pub result: serde_json::Value,
    pub session_key: &'a str,
    pub trace_id: Option<String>,
    pub duration_ms: Option<u64>,
    pub call_id: Option<String>,
    pub outcome: Option<&'a str>,
    /// 工具声明的执行环境；嵌套调用等拿不到注册表的场景为 `None`。
    pub environment: Option<&'a str>,
}

/// Mutable audit sink supplied by the host for a runtime or fork.
pub trait AuditSink: Send + Sync {
    fn set_session_id(&mut self, session_id: &str);

    fn log_tool_call_audit(&mut self, call: ToolCallAudit<'_>) -> Result<()>;

    fn log_permission_decision(
        &mut self,
        tool_name: &str,
        decision: String,
        matched_rule: Option<String>,
        description: Option<String>,
        simulated: bool,
        session_key: &str,
    ) -> Result<()>;

    #[allow(clippy::too_many_arguments)]
    fn log_provider_call(
        &mut self,
        session_key: &str,
        provider: &str,
        model: &str,
        input_tokens: u64,
        output_tokens: u64,
        cost_cents: u64,
        duration_ms: u64,
    ) -> Result<()>;

    fn log_observed_event(&mut self, session_key: &str, event: AuditEvent) -> Result<()>;

    fn log_budget_event(
        &mut self,
        session_key: &str,
        event_kind: &str,
        usage_ratio: f64,
        tokens_used: u64,
        cost_cents: u64,
    ) -> Result<()>;
}

/// Shared access within one runtime; hosts create a fresh sink for each fork.
pub type AuditSinkHandle = Arc<std::sync::Mutex<Box<dyn AuditSink>>>;

/// Return an independent mutable sink per invocation, targeting the same backend.
pub type AuditSinkFactory = Arc<dyn Fn(&blockcell_core::Paths) -> AuditSinkHandle + Send + Sync>;
