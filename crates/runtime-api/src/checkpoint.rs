//! Checkpoint DTOs and atomic persistence contract. Implementations belong to storage.
use blockcell_core::{types::ChatMessage, Paths};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

/// Immutable authorization identity for a task's source conversation and owner.
/// History and delivery session keys must not be used in place of the source key.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TaskOrigin {
    session_key: String,
    agent_id: String,
}

impl TaskOrigin {
    pub fn new(session_key: impl Into<String>, agent_id: Option<&str>) -> Self {
        Self {
            session_key: session_key.into(),
            agent_id: agent_id
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .unwrap_or("default")
                .to_string(),
        }
    }

    pub fn session_key(&self) -> &str {
        &self.session_key
    }

    pub fn agent_id(&self) -> &str {
        &self.agent_id
    }

    pub fn is_valid(&self) -> bool {
        !self.session_key.trim().is_empty()
    }
}

/// 任务断点信息
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskCheckpoint {
    /// 任务 ID
    pub task_id: String,
    /// 对话历史（完整消息列表）
    pub messages: Vec<ChatMessage>,
    /// 当前轮次
    pub turn: u32,
    /// 创建时间
    pub created_at: DateTime<Utc>,
    /// 是否已完成（完成后不再需要恢复）
    pub completed: bool,
    /// Origin channel that owns this checkpoint.
    #[serde(default)]
    pub origin_channel: String,
    /// Origin chat that owns this checkpoint.
    #[serde(default)]
    pub origin_chat_id: String,
    /// Exact session key whose history is stored in this checkpoint.
    #[serde(default)]
    pub session_key: String,
    /// Complete source identity. Legacy checkpoints without it are not resumable
    /// through conversation-scoped APIs.
    #[serde(default)]
    pub origin: Option<TaskOrigin>,
}

impl TaskCheckpoint {
    /// Creates a new checkpoint for the default agent on an accountless source.
    /// `session_key` identifies history storage. Account or named-agent callers
    /// must use `new_for_task_origin` with the complete source identity.
    pub fn new_for_origin(
        task_id: impl Into<String>,
        messages: Vec<ChatMessage>,
        turn: u32,
        origin_channel: impl Into<String>,
        origin_chat_id: impl Into<String>,
        session_key: impl Into<String>,
    ) -> Self {
        let origin_channel = origin_channel.into();
        let origin_chat_id = origin_chat_id.into();
        let origin = if origin_channel.trim().is_empty() || origin_chat_id.trim().is_empty() {
            None
        } else {
            Some(TaskOrigin::new(
                blockcell_core::session_key::build_session_key(&origin_channel, &origin_chat_id),
                None,
            ))
        };
        Self {
            task_id: task_id.into(),
            messages,
            turn,
            created_at: Utc::now(),
            completed: false,
            origin_channel,
            origin_chat_id,
            session_key: session_key.into(),
            origin,
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn new_for_task_origin(
        task_id: impl Into<String>,
        messages: Vec<ChatMessage>,
        turn: u32,
        origin_channel: impl Into<String>,
        origin_chat_id: impl Into<String>,
        history_session_key: impl Into<String>,
        origin: TaskOrigin,
    ) -> Self {
        let mut checkpoint = Self::new_for_origin(
            task_id,
            messages,
            turn,
            origin_channel,
            origin_chat_id,
            history_session_key,
        );
        checkpoint.origin = Some(origin);
        checkpoint
    }

    pub fn belongs_to_origin(&self, origin: &TaskOrigin) -> bool {
        origin.is_valid() && self.origin.as_ref() == Some(origin)
    }
}

/// A backend must preserve monotonic turns/completion in `save`. Origin-scoped
/// completion must check identity and mutate under the same backend lock;
/// implementations must not compose an unlocked read followed by a write.
/// Scoped enumeration filters before applying the backend's result limit.
pub trait CheckpointStoreOps: Send + Sync {
    fn save(&self, checkpoint: &TaskCheckpoint) -> Result<(), String>;
    fn load(&self, task_id: &str) -> Result<Option<TaskCheckpoint>, String>;
    fn load_for_origin(
        &self,
        task_id: &str,
        origin: &TaskOrigin,
    ) -> Result<Option<TaskCheckpoint>, String>;
    fn find_unfinished(&self) -> Vec<TaskCheckpoint>;
    fn find_unfinished_for_origin(&self, origin: &TaskOrigin) -> Vec<TaskCheckpoint>;
    fn mark_completed(&self, task_id: &str) -> Result<(), String>;
    fn mark_completed_for_origin(&self, task_id: &str, origin: &TaskOrigin)
        -> Result<bool, String>;
    fn remove(&self, task_id: &str) -> Result<(), String>;
    fn cleanup_completed(&self) -> usize;
}

pub type CheckpointStoreHandle = Arc<dyn CheckpointStoreOps>;
pub type CheckpointStoreFactory =
    Arc<dyn Fn(&Paths) -> blockcell_core::Result<CheckpointStoreHandle> + Send + Sync>;
