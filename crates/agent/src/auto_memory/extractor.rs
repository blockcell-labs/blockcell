//! Host extraction adapter; extraction policy and transactions live in Memory.

use super::execution::AgentMemoryExtractionRunner;
use blockcell_core::types::ChatMessage;
use blockcell_memory::auto_memory::{
    AutoMemoryConfig, ExtractionCursor, ExtractionParams, ExtractionResult, MemoryType,
};
use blockcell_model_api::ProviderPool;
use std::{path::Path, sync::Arc};
#[cfg(test)]
use uuid::Uuid;

pub struct AutoMemoryExtractor {
    inner: blockcell_memory::auto_memory::extractor::AutoMemoryExtractor,
}

impl AutoMemoryExtractor {
    #[cfg(test)]
    pub async fn new(config_dir: &Path) -> std::io::Result<Self> {
        Self::with_config(config_dir, AutoMemoryConfig::default()).await
    }

    #[cfg(test)]
    pub async fn with_config(config_dir: &Path, config: AutoMemoryConfig) -> std::io::Result<Self> {
        let extractor = Self::with_config_and_cursor_store(
            config_dir,
            config,
            Arc::new(blockcell_storage::extraction_cursor::LocalCursorStore::new(
                config_dir,
            )),
        )
        .await?;
        Ok(extractor
            .with_file_memory_access(
                crate::AgentServices::local_filesystem()
                    .file_memory_access(&blockcell_core::Paths::with_base(config_dir.to_path_buf()))
                    .map_err(std::io::Error::other)?,
            )
            .with_fork_tool_executor(crate::AgentServices::local_filesystem().fork_tool_executor()))
    }

    pub async fn with_config_and_cursor_store(
        config_dir: &Path,
        config: AutoMemoryConfig,
        cursor_store: blockcell_runtime_api::extraction_cursor::CursorStoreHandle,
    ) -> std::io::Result<Self> {
        let inner = blockcell_memory::auto_memory::extractor::AutoMemoryExtractor::with_config_and_cursor_store(
            config_dir, config, cursor_store, Arc::new(AgentMemoryExtractionRunner),
        ).await?;
        #[cfg(test)]
        let inner = inner
            .with_file_memory_access(
                crate::AgentServices::local_filesystem()
                    .file_memory_access(&blockcell_core::Paths::with_base(config_dir.to_path_buf()))
                    .map_err(std::io::Error::other)?,
            )
            .with_fork_tool_executor(crate::AgentServices::local_filesystem().fork_tool_executor());
        Ok(Self { inner })
    }

    pub fn with_file_memory_access(
        mut self,
        access: blockcell_runtime_api::file_memory::FileMemoryAccessHandle,
    ) -> Self {
        self.inner = self.inner.with_file_memory_access(access);
        self
    }

    pub fn with_fork_tool_executor(
        mut self,
        executor: blockcell_runtime_api::fork_tools::ForkToolExecutorHandle,
    ) -> Self {
        self.inner = self.inner.with_fork_tool_executor(executor);
        self
    }

    pub fn should_extract(&self, message_count: usize, content: &str) -> Vec<MemoryType> {
        self.inner.should_extract(message_count, content)
    }

    pub async fn extract(&mut self, params: ExtractionParams) -> ExtractionResult {
        self.inner.extract(params).await
    }
}

#[deprecated(since = "0.1.5", note = "Use AutoMemoryExtractor::extract() instead")]
#[allow(dead_code, clippy::too_many_arguments)]
pub async fn extract_auto_memory(
    provider_pool: Arc<ProviderPool>,
    config_dir: &Path,
    memory_type: MemoryType,
    system_prompt: Arc<String>,
    model: &str,
    messages: Vec<ChatMessage>,
    cursor: ExtractionCursor,
    file_memory_access: blockcell_runtime_api::file_memory::FileMemoryAccessHandle,
    fork_tool_executor: blockcell_runtime_api::fork_tools::ForkToolExecutorHandle,
) -> ExtractionResult {
    #[allow(deprecated)]
    blockcell_memory::auto_memory::extractor::extract_auto_memory(
        provider_pool,
        config_dir,
        memory_type,
        system_prompt,
        model,
        messages,
        cursor,
        file_memory_access,
        fork_tool_executor,
        &AgentMemoryExtractionRunner,
    )
    .await
}

#[cfg(test)]
#[path = "extractor/external_backend_tests.rs"]
mod external_backend_tests;
