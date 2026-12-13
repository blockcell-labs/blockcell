use std::sync::Arc;

pub trait KnowledgeGraphOps: Send + Sync {
    fn search(&self, query: &str, limit: usize) -> blockcell_core::Result<Vec<String>>;
}

pub type KnowledgeGraphHandle = Arc<dyn KnowledgeGraphOps>;
