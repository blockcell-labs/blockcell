//! Persisted task data and physical record storage. Scheduling belongs to Agent.
use crate::checkpoint::TaskOrigin;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::{io, sync::Arc};

/// Status of a background task.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum TaskStatus {
    /// Task is queued but not yet started.
    Queued,
    /// Task is currently being processed by a subagent.
    Running,
    /// Task completed successfully.
    Completed,
    /// Task failed with an error.
    Failed,
    /// Task was cancelled before completion.
    Cancelled,
}

impl std::fmt::Display for TaskStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            TaskStatus::Queued => write!(f, "queued"),
            TaskStatus::Running => write!(f, "running"),
            TaskStatus::Completed => write!(f, "completed"),
            TaskStatus::Failed => write!(f, "failed"),
            TaskStatus::Cancelled => write!(f, "cancelled"),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Collaboration {
    pub name: String,
    pub provider: String,
    pub model: String,
    pub project: Option<String>,
    pub tokens: Option<u64>,
    pub calls: usize,
    pub steps: Vec<CollaborationStep>,
    pub files: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CollaborationStep {
    pub tool: String,
    pub path: Option<String>,
    pub success: Option<bool>,
    pub elapsed_ms: Option<u64>,
}

/// A background task tracked by the TaskManager.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskInfo {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub collaboration: Option<Collaboration>,
    pub id: String,
    pub label: String,
    pub task_description: String,
    pub status: TaskStatus,
    pub created_at: DateTime<Utc>,
    pub started_at: Option<DateTime<Utc>>,
    pub completed_at: Option<DateTime<Utc>>,
    /// Short progress note updated by the subagent during execution.
    pub progress: Option<String>,
    /// Final result summary (truncated).
    pub result: Option<String>,
    /// Error message if failed.
    pub error: Option<String>,
    /// Origin channel that spawned this task.
    pub origin_channel: String,
    /// Origin chat_id that spawned this task.
    pub origin_chat_id: String,
    /// Optional channel account that owns this task's origin conversation.
    #[serde(default)]
    pub origin_account_id: Option<String>,
    /// Canonical immutable source session key for authorization and event delivery.
    #[serde(default)]
    pub origin_session_key: Option<String>,
    /// Agent that owns this task. Missing values are treated as the default agent.
    pub agent_id: Option<String>,
    #[serde(default)]
    pub emit_system_events: bool,
    /// Agent type identifier (e.g., "explore", "plan", "verification", "viper", "general").
    #[serde(default)]
    pub agent_type: Option<String>,
    /// Whether this is a ONE_SHOT task (cannot receive SendMessage after completion).
    #[serde(default)]
    pub one_shot: bool,
    /// Transcript storage ID for retrieving full conversation history.
    #[serde(default)]
    pub transcript_id: Option<String>,

    // ===== 新增字段 =====
    /// 是否已发送完成通知（防止重复通知）
    #[serde(default)]
    pub notified: bool,
    /// 输出文件路径（用于断点恢复和结果持久化）
    #[serde(default)]
    pub output_file: Option<String>,
    /// 延迟清理截止时间（失败后保留一段时间供用户查看）
    #[serde(default)]
    pub evict_after: Option<DateTime<Utc>>,
    /// 结果是否已注入到主agent的LLM对话中（防止重复注入）
    #[serde(default)]
    pub result_injected: bool,
    /// Set when an unfinished persisted task is converted to Failed on startup.
    #[serde(default)]
    pub restored_after_restart: bool,
}

impl TaskInfo {
    pub fn belongs_to_origin(&self, origin: &TaskOrigin) -> bool {
        origin.is_valid()
            && self.origin_session_key.as_deref() == Some(origin.session_key())
            && self
                .agent_id
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .unwrap_or("default")
                == origin.agent_id()
    }

    /// 是否发送系统事件
    pub fn emit_system_events(&self) -> bool {
        self.emit_system_events
    }

    /// 获取任务执行时长（毫秒）
    /// 利用现有 started_at/completed_at 计算
    /// 负值（时钟偏移/数据损坏）返回 0 而非 wrap 为巨大值
    pub fn duration_ms(&self) -> Option<u64> {
        match (self.started_at, self.completed_at) {
            (Some(start), Some(end)) => {
                let ms = (end - start).num_milliseconds();
                Some(ms.try_into().unwrap_or(0))
            }
            (Some(start), None) if self.status == TaskStatus::Running => {
                let ms = (Utc::now() - start).num_milliseconds();
                Some(ms.try_into().unwrap_or(0))
            }
            _ => None,
        }
    }
}

/// Enumerate records without applying runtime recovery/retention policy.
/// Invalid individual records are logged and skipped by the backend.
pub struct TaskRecord {
    /// Backend resource identity, distinct from the embedded task id in legacy files.
    pub record_id: String,
    pub task: TaskInfo,
}

/// Lazy enumeration avoids loading an unbounded directory into memory before
/// Agent applies its recovery limit. Advance only on an owned blocking worker.
pub type TaskRecordIter = Box<dyn Iterator<Item = std::io::Result<TaskRecord>> + Send>;

pub trait TaskRecordStoreOps: Send + Sync {
    fn save(&self, task: &TaskInfo) -> io::Result<()>;
    fn list(&self) -> io::Result<TaskRecordIter>;
    fn remove(&self, task_id: &str) -> io::Result<()>;
}
pub type TaskRecordStoreHandle = Arc<dyn TaskRecordStoreOps>;
pub type TaskRecordStoreFactory = Arc<
    dyn Fn(&blockcell_core::Paths) -> blockcell_core::Result<TaskRecordStoreHandle> + Send + Sync,
>;
