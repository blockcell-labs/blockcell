//! Cursor persistence DTOs. Trigger, cooldown and content-change policy stay in Agent.
use crate::file_memory::MemoryType;
use serde::{Deserialize, Serialize};
use std::{collections::HashMap, path::PathBuf, sync::Arc, time::Instant};
use uuid::Uuid;

/// 单个记忆类型的游标
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CursorRecord {
    /// 记忆类型
    pub memory_type: MemoryType,
    /// 上次提取的消息 UUID
    pub last_extracted_uuid: Option<Uuid>,
    /// 上次提取时的消息数
    pub last_message_count: usize,
    /// 上次提取时间戳（秒，用于持久化）
    pub last_extraction_time: Option<u64>,
    /// 提取次数
    pub extraction_count: usize,
    /// 上次提取时的内容签名（用于检测内容变化）
    pub last_content_signature: Option<u64>,
    /// 上次提取时的内容长度（用于精确计算内容变化量）
    pub last_content_length: Option<usize>,
    /// 上次提取的 monotonic 时间点（不序列化，运行时使用）
    #[serde(skip)]
    pub last_extraction_instant: Option<Instant>,
}

impl CursorRecord {
    /// 创建新游标
    pub fn new(memory_type: MemoryType) -> Self {
        Self {
            memory_type,
            last_extracted_uuid: None,
            last_message_count: 0,
            last_extraction_time: None,
            extraction_count: 0,
            last_content_signature: None,
            last_content_length: None,
            last_extraction_instant: None,
        }
    }
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CursorSnapshot {
    pub cursors: HashMap<String, CursorRecord>,
    /// Serialized for compatibility only; backends never accept it as an edit path.
    pub cursor_file_path: PathBuf,
}

/// The backend owns the complete lock/read/merge/atomic-write transaction.
pub trait CursorStoreOps: Send + Sync {
    fn load(&self) -> std::io::Result<CursorSnapshot>;
    fn save(&self, snapshot: &CursorSnapshot) -> std::io::Result<()>;
    fn merge_and_save(
        &self,
        snapshot: &CursorSnapshot,
        cursor: CursorRecord,
    ) -> std::io::Result<CursorSnapshot>;
}
pub type CursorStoreHandle = Arc<dyn CursorStoreOps>;
