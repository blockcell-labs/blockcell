//! Restricted execution port for memory extraction. No forked runtime types cross it.

use crate::auto_memory::MemoryType;
use blockcell_core::{types::ChatMessage, UsageMetrics};
use blockcell_model_api::ProviderPool;
use blockcell_runtime_api::fork_tools::{ForkToolExecutorHandle, ForkedAgentError};
use std::{path::PathBuf, sync::Arc};

/// The selected backend determines these locations. Execution must preserve the scope.
#[derive(Debug, Clone)]
pub enum MemoryExtractionScope {
    AutoDirectory {
        memory_type: MemoryType,
        directory: PathBuf,
    },
    SessionFile {
        directory: PathBuf,
        file: PathBuf,
    },
}

pub struct MemoryExtractionRequest {
    pub provider_pool: Arc<ProviderPool>,
    pub tool_executor: ForkToolExecutorHandle,
    pub context_messages: Vec<ChatMessage>,
    pub system_prompt: Arc<String>,
    pub model: String,
    pub prompt: String,
    pub scope: MemoryExtractionScope,
}

#[derive(Debug, Default)]
pub struct MemoryExtractionOutcome {
    pub total_usage: UsageMetrics,
    pub had_tool_error: bool,
}

#[derive(Debug, thiserror::Error)]
pub enum MemoryExtractionRunError {
    #[error("{0}")]
    Build(String),
    #[error(transparent)]
    Run(#[from] ForkedAgentError),
}

#[async_trait::async_trait]
pub trait MemoryExtractionRunner: Send + Sync {
    async fn run(
        &self,
        request: MemoryExtractionRequest,
    ) -> Result<MemoryExtractionOutcome, MemoryExtractionRunError>;
}

pub type MemoryExtractionRunnerHandle = Arc<dyn MemoryExtractionRunner>;

#[cfg(test)]
mod tests;
