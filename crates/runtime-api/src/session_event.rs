//! Stable session event payloads and host-supplied log contracts.

use blockcell_core::{Paths, Result};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::sync::Arc;

pub const SESSION_EVENT_SCHEMA_VERSION: u16 = 1;

/// 会话超过该天数未产生新事件时，整个事件日志会被维护任务清理。
pub const SESSION_EVENT_RETENTION_DAYS: u64 = 30;

/// 单个字符串字段写入 payload 时的最大字符数，避免大工具结果撑爆日志。
pub const MAX_PAYLOAD_STRING_CHARS: usize = 8_000;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RequestContextTokens {
    pub system: usize,
    pub user: usize,
    pub assistant: usize,
    pub tool_results: usize,
    pub tools: usize,
    pub window: u32,
    pub compact_at: Option<usize>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SessionEventKind {
    #[serde(rename = "session/start")]
    SessionStart,
    #[serde(rename = "turn/start")]
    TurnStart,
    #[serde(rename = "turn/end")]
    TurnEnd,
    #[serde(rename = "user/message")]
    UserMessage,
    #[serde(rename = "assistant/message")]
    AssistantMessage,
    /// 模型产生但最终未被采用的输出（例如流式中断后重试被丢弃的部分回答）。
    #[serde(rename = "assistant/attempt")]
    AssistantAttempt,
    #[serde(rename = "step/start")]
    StepStart,
    #[serde(rename = "step/end")]
    StepEnd,
    #[serde(rename = "model/request")]
    ModelRequest,
    #[serde(rename = "run/activity")]
    RunActivity,
    #[serde(rename = "model/response")]
    ModelResponse,
    /// 模型请求最终失败：失败类型与 Runtime 选择的恢复策略。
    #[serde(rename = "model/request-error")]
    ModelRequestError,
    #[serde(rename = "tool/call")]
    ToolCall,
    #[serde(rename = "tool/result")]
    ToolResult,
    #[serde(rename = "skill/load")]
    SkillLoad,
    #[serde(rename = "memory/write")]
    MemoryWrite,
    #[serde(rename = "subagent/spawn")]
    SubagentSpawn,
    /// 后台子代理结束（回合外事件，没有 turn_id）。
    #[serde(rename = "subagent/completed")]
    SubagentCompleted,
    /// 旧版单条压缩事件，仅用于读取历史日志；新日志写 `compaction/start` / `compaction/end`。
    #[serde(rename = "compaction")]
    Compaction,
    #[serde(rename = "compaction/start")]
    CompactionStart,
    #[serde(rename = "compaction/end")]
    CompactionEnd,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionEvent {
    pub schema_version: u16,
    pub seq: u64,
    pub session_id: String,
    pub timestamp: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step: Option<u32>,
    pub kind: SessionEventKind,
    #[serde(default)]
    pub payload: Value,
}

/// 待追加的事件；`seq` / `timestamp` / `schema_version` 由 writer 分配。
#[derive(Debug, Clone)]
pub struct NewSessionEvent {
    pub turn_id: Option<String>,
    pub step: Option<u32>,
    pub kind: SessionEventKind,
    pub payload: Value,
}

pub trait SessionEventReader: Send + Sync {
    fn read(&self, session_id: &str) -> Result<Vec<SessionEvent>>;

    fn read_since(&self, session_id: &str, after_seq: u64) -> Result<Vec<SessionEvent>> {
        Ok(self
            .read(session_id)?
            .into_iter()
            .filter(|event| event.seq > after_seq)
            .collect())
    }
}

pub trait SessionEventWriter: Send + Sync {
    fn append(&self, session_id: &str, event: NewSessionEvent) -> Result<SessionEvent>;
}

/// Host-provided event log. Backends may opt into retention maintenance.
pub trait SessionEventLog: SessionEventReader + SessionEventWriter {
    fn cleanup_older_than(&self, _max_age: std::time::Duration) -> Result<usize> {
        Ok(0)
    }
}

pub type SessionEventLogHandle = Arc<dyn SessionEventLog>;
pub type SessionEventLogFactory = Arc<dyn Fn(&Paths) -> SessionEventLogHandle + Send + Sync>;
