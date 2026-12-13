//! Physical memory resources. Scheduling, validation and recovery policy stay in Agent.
use crate::file_memory::LegacyMemoryEditLocation;
use blockcell_core::Paths;
use serde::{Deserialize, Serialize};
use std::{io, sync::Arc, time::SystemTime};

/// Auto names are persisted resource identifiers (including names from older
/// versions). Backends must reject path separators and traversal components.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExtractionKey {
    Session(String),
    Auto(String),
}

#[derive(Debug, Clone)]
pub struct ExtractionMarkerSnapshot {
    pub modified: Option<SystemTime>,
    pub timestamp_ms: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtractionJournal {
    pub task_type: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory_type: Option<String>,
    #[serde(default)]
    pub message_count: usize,
    #[serde(default)]
    pub started_at: String,
    #[serde(default)]
    pub owner_pid: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionMemoryProgress {
    pub tokens_at_last_extraction: usize,
    pub initialized: bool,
    pub last_memory_message_id: Option<String>,
    pub last_memory_message_index: Option<usize>,
}

pub trait MemoryIoOps: Send + Sync {
    fn is_process_alive(&self, pid: u32) -> bool;
    fn cursor_store(&self) -> crate::extraction_cursor::CursorStoreHandle;
    fn session_summary_exists(&self, session_id: &str) -> io::Result<bool>;
    fn read_session_summary(&self, session_id: &str) -> io::Result<Option<String>>;
    fn ensure_session_summary(&self, session_id: &str, template: &str) -> io::Result<String>;
    /// Direct edit identity must match read/write/backup operations. Unsupported
    /// backends reject before any model or tool execution.
    fn session_edit_location(
        &self,
        session_id: &str,
    ) -> blockcell_core::Result<LegacyMemoryEditLocation>;
    fn write_session_summary(&self, session_id: &str, content: &str) -> io::Result<()>;
    fn backup_session_summary(&self, session_id: &str, content: &str) -> io::Result<()>;
    fn read_session_template(&self) -> io::Result<Option<String>>;
    fn load_session_progress(&self, session_id: &str) -> io::Result<Option<SessionMemoryProgress>>;
    fn save_session_progress(
        &self,
        session_id: &str,
        progress: &SessionMemoryProgress,
    ) -> io::Result<()>;
    /// Atomic create_new claim, performed before spawning a worker. False only
    /// denotes contention; other failures are returned to the caller.
    fn claim_extraction(&self, key: &ExtractionKey, timestamp_ms: Option<u64>) -> io::Result<bool>;
    fn extraction_marker_exists(&self, key: &ExtractionKey) -> io::Result<bool>;
    fn extraction_marker(
        &self,
        key: &ExtractionKey,
    ) -> io::Result<Option<ExtractionMarkerSnapshot>>;
    fn clear_extraction_marker(&self, key: &ExtractionKey) -> io::Result<()>;
    fn extraction_journal_exists(&self, key: &ExtractionKey) -> io::Result<bool>;
    fn read_extraction_journal(&self, key: &ExtractionKey)
        -> io::Result<Option<ExtractionJournal>>;
    fn write_extraction_journal(
        &self,
        key: &ExtractionKey,
        journal: &ExtractionJournal,
    ) -> io::Result<()>;
    fn clear_extraction_journal(&self, key: &ExtractionKey) -> io::Result<()>;
    fn list_auto_extraction_journals(&self) -> io::Result<Vec<ExtractionKey>>;
    fn set_session_active(&self, session_id: &str, timestamp: Option<&str>) -> io::Result<()>;
}

pub type MemoryIoHandle = Arc<dyn MemoryIoOps>;
pub type MemoryIoFactory =
    Arc<dyn Fn(&Paths) -> blockcell_core::Result<MemoryIoHandle> + Send + Sync>;
