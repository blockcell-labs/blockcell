//! Dream state value schema and host-injected atomic increment contract; no file IO.
use blockcell_core::Paths;
use serde::{Deserialize, Serialize};
use std::sync::Arc;

/// .dream_state.json 的数据结构（与 scheduler 中的 DreamState 保持一致）
///
/// 注意：字段名和类型必须与 `scheduler::consolidator::DreamState` 完全匹配，
/// 否则 scheduler 反序列化失败会回退 default，导致 `current_session_count` 丢失。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DreamStateData {
    /// 上次整合时间戳（Unix 秒，u64 — 与 scheduler 一致）
    #[serde(default)]
    pub last_consolidation_time: Option<u64>,
    /// 上次整合时的会话数
    #[serde(default)]
    pub last_session_count: usize,
    /// 当前会话数
    #[serde(default)]
    pub current_session_count: usize,
    /// 整合次数
    #[serde(default)]
    pub consolidation_count: usize,
    /// 是否正在整合中
    #[serde(default)]
    pub is_consolidating: bool,
    /// 整合开始时间戳（Unix 秒），用于 stale 检测
    #[serde(default)]
    pub consolidating_started_at: Option<u64>,
}

pub trait DreamStateOps: Send + Sync {
    fn increment_session_count(
        &self,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = std::io::Result<()>> + Send + '_>>;
}

pub type DreamStateHandle = Arc<dyn DreamStateOps>;
pub type DreamStateFactory = Arc<dyn Fn(&Paths) -> DreamStateHandle + Send + Sync>;
