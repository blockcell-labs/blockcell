//! Host-selected resources for Learning review orchestration.
use std::sync::Arc;

use blockcell_core::{Config, Paths, Result};
use blockcell_memory::ghost_memory_provider::GhostMemoryProviderManager;
use blockcell_runtime_api::ghost_ledger::GhostLedgerHandle;
use blockcell_runtime_api::skills::SkillCatalogHandle;
use blockcell_runtime_api::tool_execution::ToolExecutorHandle;
use blockcell_runtime_api::tool_results::ToolResultStoreHandle;
use blockcell_runtime_api::{MemoryFileStoreHandle, SkillFileStoreHandle};
use blockcell_tool_api::{ToolCatalog, ToolRuntimeHandle};

/// Supplies independently owned review resources without selecting local backends.
///
/// Learning owns review policy and lease orchestration. The host retains resource
/// selection and the concrete tool/model execution implementations.
pub trait ReviewServices: Send + Sync {
    fn ghost_ledger(&self, paths: &Paths) -> Result<GhostLedgerHandle>;
    fn ghost_memory_provider(
        &self,
        paths: &Paths,
        config: &Config,
    ) -> Result<Option<Arc<GhostMemoryProviderManager>>>;
    fn tool_executor(&self) -> ToolExecutorHandle;
    fn tool_runtime(&self) -> ToolRuntimeHandle;
    fn review_parent_catalog(&self) -> &ToolCatalog;
    fn skill_catalog(&self, paths: &Paths, config: &Config) -> Result<Option<SkillCatalogHandle>>;
    fn review_memory_file_store(
        &self,
        paths: &Paths,
        session_key: Option<&str>,
        write_enabled: bool,
    ) -> Result<MemoryFileStoreHandle>;
    fn skill_file_store(
        &self,
        paths: &Paths,
        catalog: Option<SkillCatalogHandle>,
    ) -> Result<SkillFileStoreHandle>;
    fn tool_results(&self, paths: &Paths) -> Result<ToolResultStoreHandle>;
}
