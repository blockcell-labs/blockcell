//! Host model execution adapters for Memory compaction.

mod compactor;
#[path = "summary.rs"]
mod summary_execution;

pub use compactor::{
    CompactionRequest, CompactionSummary, ContextCompactor, ExtractiveCompactor,
    ModelSummaryCompactor,
};
pub use summary_execution::generate_compact_summary;
