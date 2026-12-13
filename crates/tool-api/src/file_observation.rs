//! Physical observations only. Admission, freshness and approval decisions stay in Agent.
use std::{
    io,
    path::{Path, PathBuf},
    sync::Arc,
    time::SystemTime,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ToolFileVersion {
    pub len: u64,
    pub modified: SystemTime,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ToolFileMetadata {
    pub version: ToolFileVersion,
    pub is_file: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolFilePreview {
    pub content: String,
    pub truncated: bool,
}

/// Bytes and hash must describe one read from one opened file handle. Version
/// records that same handle. An implementation must reject a detected mutation
/// during the read instead of returning mismatched observations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolFileReadSnapshot {
    pub version: ToolFileVersion,
    pub content: Vec<u8>,
    pub sha256: String,
}

pub trait ToolFileObservationOps: Send + Sync {
    fn metadata(&self, path: &Path) -> io::Result<Option<ToolFileMetadata>>;
    /// A bounded diagnostic preview never constitutes a complete read observation.
    fn preview(
        &self,
        path: &Path,
        max_bytes: usize,
        max_chars: usize,
    ) -> io::Result<ToolFilePreview>;
    fn read_snapshot(&self, path: &Path) -> io::Result<ToolFileReadSnapshot>;
    fn canonicalize(&self, path: &Path) -> io::Result<PathBuf>;
}

pub type ToolFileObservationHandle = Arc<dyn ToolFileObservationOps>;
