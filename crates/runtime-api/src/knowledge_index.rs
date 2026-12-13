//! Runtime knowledge index contract. Indexing and confirmed-entry parsing stay in storage.
use blockcell_core::Result;
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::sync::Arc;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct KnowledgeIndexEntry {
    pub id: String,
    pub file: String,
    pub anchor: String,
    pub content: String,
    pub content_hash: String,
    pub scope: String,
    pub source: String,
    pub updated_at: String,
    pub supersedes: Option<String>,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct KnowledgeIndexRebuildResult {
    pub indexed: usize,
    pub removed: usize,
    pub unchanged_files: usize,
}

pub type KnowledgeIndexHandle = Arc<dyn KnowledgeIndexOps>;

/// Opens the implementation backend only when an index operation needs it.
pub type OpenKnowledgeIndex<'a> =
    dyn Fn(&blockcell_core::Paths) -> Result<KnowledgeIndexHandle> + Send + Sync + 'a;
pub type KnowledgeIndexFactory = Arc<OpenKnowledgeIndex<'static>>;

pub trait KnowledgeIndexOps: Send + Sync + std::fmt::Debug {
    fn rebuild_from_files(
        &self,
        paths: &blockcell_core::Paths,
    ) -> Result<KnowledgeIndexRebuildResult>;
    fn rebuild_file(
        &self,
        file: &str,
        path: &Path,
        scope: &str,
    ) -> Result<KnowledgeIndexRebuildResult>;
    fn search(&self, query: &str, limit: usize) -> Result<Vec<KnowledgeIndexEntry>>;
    fn get_by_id(&self, id: &str) -> Result<Option<KnowledgeIndexEntry>>;
    fn record_forgotten_content(&self, content: &str, reason: &str) -> Result<String>;
    fn remove_forgotten_content(&self, content: &str) -> Result<()>;
    fn is_forgotten_content(&self, content: &str) -> Result<bool>;
    fn parse_entries(&self, file: &str, content: &str, scope: &str) -> Vec<KnowledgeIndexEntry>;
    fn remove_confirmed_entry(
        &self,
        file: &str,
        text: &mut String,
        scope: &str,
        id: &str,
        expected: &str,
    ) -> Result<()>;
}
