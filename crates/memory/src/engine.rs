use crate::{
    memory_system::{evaluate_memory_hooks, PostSamplingActions},
    MemorySystem, MemorySystemConfig,
};
use blockcell_core::types::ChatMessage;
use blockcell_runtime_api::memory_io::MemoryIoHandle;
use std::path::PathBuf;

pub struct SessionInit {
    pub config: MemorySystemConfig,
    pub base: PathBuf,
    pub session_id: String,
    pub io: MemoryIoHandle,
}

#[async_trait::async_trait]
pub trait MemoryEngine: Send + Sync {
    async fn start(&self, init: SessionInit) -> std::io::Result<MemorySystem>;
    async fn after_turn(
        &self,
        system: &mut MemorySystem,
        history: &[ChatMessage],
        tokens: usize,
    ) -> PostSamplingActions;
}

pub struct LayeredMemoryEngine;

#[async_trait::async_trait]
impl MemoryEngine for LayeredMemoryEngine {
    async fn start(&self, init: SessionInit) -> std::io::Result<MemorySystem> {
        let system = MemorySystem::new_initialized(
            init.config,
            init.base.clone(),
            init.base,
            init.session_id,
            init.io,
        )
        .await?;
        system.cleanup_orphaned_journals();
        Ok(system)
    }

    async fn after_turn(
        &self,
        system: &mut MemorySystem,
        history: &[ChatMessage],
        tokens: usize,
    ) -> PostSamplingActions {
        evaluate_memory_hooks(system, history, tokens).await
    }
}
