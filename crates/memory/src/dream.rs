use blockcell_core::UsageMetrics;
use blockcell_model_api::ProviderPool;
use blockcell_runtime_api::fork_tools::ForkedAgentError;
use std::{path::PathBuf, sync::Arc};

pub struct DreamRequest {
    pub provider_pool: Arc<ProviderPool>,
    pub prompt: String,
    pub memory_dir: PathBuf,
    pub max_turns: u32,
}

#[derive(Debug, Default)]
pub struct DreamOutcome {
    pub total_usage: UsageMetrics,
    pub had_tool_error: bool,
    pub truncated: bool,
}

#[derive(Debug, thiserror::Error)]
pub enum DreamRunError {
    #[error("Failed to build params: {0}")]
    Build(String),
    #[error(transparent)]
    Run(#[from] ForkedAgentError),
}

#[async_trait::async_trait]
pub trait DreamRunner: Send + Sync {
    async fn run(&self, request: DreamRequest) -> Result<DreamOutcome, DreamRunError>;
}

pub type DreamRunnerHandle = Arc<dyn DreamRunner>;
