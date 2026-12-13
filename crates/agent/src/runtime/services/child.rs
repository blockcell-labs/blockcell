use super::{AgentServices, GhostLedgerFactory};
use crate::runtime::AgentRuntime;
use blockcell_core::{Config, Paths, Result};
use blockcell_model_api::ProviderPool;
use blockcell_runtime_api::{session::SessionStoreHandle, MemoryFileStoreHandle};
use blockcell_tool_api::ToolCatalog;
use std::sync::Arc;

#[derive(Clone)]
pub(in crate::runtime) struct ChildRuntimeFactory {
    services: AgentServices,
    parent_catalog: ToolCatalog,
    grant: std::collections::HashSet<String>,
    memory: Option<MemoryFileStoreHandle>,
}

impl AgentServices {
    pub(in crate::runtime) fn child_runtime_factory(
        &self,
        parent_catalog: ToolCatalog,
        grant: std::collections::HashSet<String>,
        memory: Option<MemoryFileStoreHandle>,
    ) -> ChildRuntimeFactory {
        ChildRuntimeFactory {
            services: self.clone(),
            parent_catalog,
            grant,
            memory,
        }
    }
}

impl ChildRuntimeFactory {
    pub(in crate::runtime) fn build(
        self,
        config: Config,
        paths: Paths,
        pool: Arc<ProviderPool>,
    ) -> Result<(AgentRuntime, SessionStoreHandle, GhostLedgerFactory)> {
        let registry = self
            .services
            .tool_runtime()
            .independent_child_registry_with_config(
                &self.parent_catalog,
                &self.grant,
                &config.tools.exec,
            )?;
        let delivery = self.services.session_store(&paths);
        let ledger = self.services.ghost_ledger_factory().clone();
        let mut runtime =
            AgentRuntime::with_services(config, paths, pool, registry, self.services)?;
        runtime.memory_file_store = self.memory;
        if runtime.memory_file_store.is_none() {
            if let Err(error) = runtime.init_memory_file_store() {
                tracing::warn!(%error, "Failed to initialize subagent file memory store");
            }
        }
        if let Err(error) = runtime.init_skill_file_store() {
            tracing::warn!(%error, "Failed to initialize subagent skill file store");
        }
        Ok((runtime, delivery, ledger))
    }
}
