//! Host runner adapter for domain session extraction.

use blockcell_core::types::ChatMessage;
use blockcell_memory::session_memory::ExtractionError;
use blockcell_model_api::ProviderPool;
use blockcell_runtime_api::{fork_tools::ForkToolExecutorHandle, memory_io::MemoryIoHandle};
use std::sync::Arc;

#[allow(clippy::too_many_arguments)]
pub async fn extract_session_memory(
    provider_pool: Arc<ProviderPool>,
    system_prompt: &str,
    model: &str,
    messages: Vec<ChatMessage>,
    session_id: &str,
    memory_io: MemoryIoHandle,
    fork_executor: ForkToolExecutorHandle,
    current_memory: &str,
    template: &str,
    max_section_length: usize,
) -> Result<(), ExtractionError> {
    blockcell_memory::session_memory::extractor::extract_session_memory(
        provider_pool,
        system_prompt,
        model,
        messages,
        session_id,
        memory_io,
        fork_executor,
        current_memory,
        template,
        max_section_length,
        &crate::auto_memory::execution::AgentMemoryExtractionRunner,
    )
    .await
}
