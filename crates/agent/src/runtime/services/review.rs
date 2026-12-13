use std::sync::Arc;

use blockcell_core::{Config, Paths, Result};
use blockcell_learning::review_services::ReviewServices;
use blockcell_memory::ghost_memory_provider::GhostMemoryProviderManager;
use blockcell_runtime_api::ghost_ledger::GhostLedgerHandle;
use blockcell_runtime_api::skills::SkillCatalogHandle;
use blockcell_runtime_api::tool_execution::ToolExecutorHandle;
use blockcell_runtime_api::tool_results::{ToolResultStoreFactory, ToolResultStoreHandle};
use blockcell_runtime_api::write_guard::WriteGuard;
use blockcell_runtime_api::{MemoryFileStoreHandle, SkillFileStoreHandle};
use blockcell_tool_api::{ToolCatalog, ToolRuntimeHandle};

use super::{AgentServices, GhostLedgerFactory, GhostMemoryProviderFactory, SkillFileStoreFactory};
use blockcell_runtime_api::file_memory::ReviewMemoryFileStoreFactory;
use blockcell_runtime_api::knowledge_index::KnowledgeIndexFactory;

type SkillCatalogFactory =
    Box<dyn Fn(&Paths, &Config) -> Result<Option<SkillCatalogHandle>> + Send + Sync>;

pub(crate) struct ReviewResources {
    ledger: GhostLedgerFactory,
    memory_provider: GhostMemoryProviderFactory,
    executor: ToolExecutorHandle,
    runtime: ToolRuntimeHandle,
    parent: ToolCatalog,
    write_guard: Arc<WriteGuard>,
    skill_catalog: SkillCatalogFactory,
    memory_store: ReviewMemoryFileStoreFactory,
    knowledge_index: KnowledgeIndexFactory,
    skill_store: SkillFileStoreFactory,
    results: ToolResultStoreFactory,
}

impl AgentServices {
    pub(crate) fn review_services(
        &self,
        parent: ToolCatalog,
        write_guard: Arc<WriteGuard>,
    ) -> Arc<ReviewResources> {
        let context_builder = self.context_builder.clone();
        Arc::new(ReviewResources {
            ledger: self.backends.ghost_ledger.clone(),
            memory_provider: self.backends.ghost_memory_provider.clone(),
            executor: self.tool_executor(),
            runtime: self.tool_runtime(),
            parent,
            write_guard,
            skill_catalog: Box::new(move |paths, config| {
                Ok(context_builder(paths, config)?.skill_manager().cloned())
            }),
            memory_store: self.backends.review_memory_file_store.clone(),
            knowledge_index: self.backends.knowledge_index.clone(),
            skill_store: self.backends.skill_file_store.clone(),
            results: self.backends.tool_results.clone(),
        })
    }
}

impl ReviewServices for ReviewResources {
    fn ghost_ledger(&self, paths: &Paths) -> Result<GhostLedgerHandle> {
        (self.ledger)(paths)
    }

    fn ghost_memory_provider(
        &self,
        paths: &Paths,
        config: &Config,
    ) -> Result<Option<Arc<GhostMemoryProviderManager>>> {
        (self.memory_provider)(paths, config, self.knowledge_index.clone())
    }

    fn tool_executor(&self) -> ToolExecutorHandle {
        self.executor.clone()
    }

    fn tool_runtime(&self) -> ToolRuntimeHandle {
        self.runtime.clone()
    }

    fn review_parent_catalog(&self) -> &ToolCatalog {
        &self.parent
    }

    fn skill_catalog(&self, paths: &Paths, config: &Config) -> Result<Option<SkillCatalogHandle>> {
        (self.skill_catalog)(paths, config)
    }

    fn review_memory_file_store(
        &self,
        paths: &Paths,
        session_key: Option<&str>,
        write_enabled: bool,
    ) -> Result<MemoryFileStoreHandle> {
        (self.memory_store)(
            paths,
            session_key,
            write_enabled,
            self.knowledge_index.clone(),
            Some(self.write_guard.clone()),
        )
    }

    fn skill_file_store(
        &self,
        paths: &Paths,
        catalog: Option<SkillCatalogHandle>,
    ) -> Result<SkillFileStoreHandle> {
        (self.skill_store)(paths, catalog, Some(self.write_guard.clone()))
    }

    fn tool_results(&self, paths: &Paths) -> Result<ToolResultStoreHandle> {
        (self.results)(paths)
    }
}
