//! Host-selected persistence for large tool outputs. Formatting and budgeting
//! remain with the turn coordinator.
use async_trait::async_trait;
use blockcell_core::{Paths, Result};
use std::{io, path::PathBuf, sync::Arc};

#[async_trait]
pub trait ToolResultStoreOps: Send + Sync {
    /// Components are the coordinator's already-sanitized recall keys. The
    /// backend must still reject traversal and preserve the exact invocation.
    async fn persist(
        &self,
        content: &str,
        session_directory: &str,
        tool_id: &str,
        call_uuid: &str,
    ) -> io::Result<PathBuf>;

    /// Read only within the selected session directory. A supplied invocation
    /// UUID requires an exact match: missing/expired UUIDs must never fall back
    /// to another invocation. Without a UUID, preserve legacy prefix lookup of
    /// the newest matching entry directory by modification time. The same
    /// backend owns both persistence and recall, independently of ToolContext's
    /// workspace. Missing entries return None; backend failures remain errors.
    async fn recall(
        &self,
        session_directory: &str,
        tool_id: &str,
        call_uuid: Option<&str>,
    ) -> io::Result<Option<String>>;

    /// Preserve the existing best-effort maintenance contract and counts.
    async fn cleanup(&self, max_age_days: i64, max_entries: usize) -> (usize, usize);
}

pub type ToolResultStoreHandle = Arc<dyn ToolResultStoreOps>;
pub type ToolResultStoreFactory =
    Arc<dyn Fn(&Paths) -> Result<ToolResultStoreHandle> + Send + Sync>;
