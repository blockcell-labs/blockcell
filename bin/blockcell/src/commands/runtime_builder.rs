use super::{agent_catalog::build_agent_tool_registry, plugin_plan::AgentPluginPlan};
use blockcell_agent::{AgentRuntime, InteractionMode};
use blockcell_core::{Config, Paths};
#[cfg(test)]
use blockcell_host_services::optional_ghost_memory_provider_factory;
use blockcell_providers::ProviderPool;
use blockcell_tools::mcp::manager::McpManager;
use blockcell_tools::ToolRegistry;
use std::sync::Arc;

mod host;
pub(super) use host::resolve_agent;

#[cfg(test)]
mod data_turn;
#[cfg(test)]
mod ordering_tests;
#[cfg(test)]
mod selection_tests;

#[cfg(test)]
mod assembly_tests;
#[cfg(test)]
mod delivery_tests;
#[cfg(test)]
mod optional_services_tests;

pub(super) enum RuntimeBuilder {
    OneShot {
        background: bool,
        shell_unavailable: bool,
        mode: Option<InteractionMode>,
    },
    Interactive {
        shell_unavailable: bool,
        mode: Option<InteractionMode>,
    },
    Gateway,
}

impl RuntimeBuilder {
    pub(super) fn from_registry(
        config: &Config,
        paths: &Paths,
        provider_pool: &Arc<ProviderPool>,
        registry: ToolRegistry,
    ) -> anyhow::Result<AgentRuntime> {
        Ok(blockcell_host_services::new_runtime(
            config.clone(),
            paths.clone(),
            Arc::clone(provider_pool),
            registry,
        )?)
    }

    #[cfg(test)]
    pub(super) async fn build(
        self,
        plan: &AgentPluginPlan,
        config: &Config,
        paths: &Paths,
        provider_pool: &Arc<ProviderPool>,
        mcp_manager: &Arc<McpManager>,
    ) -> anyhow::Result<AgentRuntime> {
        let registry = build_agent_tool_registry(plan, config, Some(mcp_manager)).await?;
        self.build_prepared(config, paths, provider_pool, registry, false)
    }

    fn build_prepared(
        self,
        config: &Config,
        paths: &Paths,
        provider_pool: &Arc<ProviderPool>,
        registry: ToolRegistry,
        deferred_mcp: bool,
    ) -> anyhow::Result<AgentRuntime> {
        let mut runtime = Self::from_registry(config, paths, provider_pool, registry)?;
        match self {
            Self::OneShot {
                background,
                shell_unavailable,
                mode,
            } => {
                runtime.set_background_tasks_enabled(background);
                runtime.set_shell_execution_unavailable(shell_unavailable);
                runtime.set_forced_interaction_mode(mode);
                runtime.set_one_shot_cli_auto_coding(true);
            }
            Self::Interactive {
                shell_unavailable,
                mode,
            } => {
                runtime.set_shell_execution_unavailable(shell_unavailable);
                runtime.set_forced_interaction_mode(mode);
            }
            Self::Gateway => {}
        }
        if deferred_mcp {
            runtime.validate_deferred_intent_router()?;
        } else {
            runtime.validate_intent_router()?;
        }
        Ok(runtime)
    }
}

#[cfg(test)]
mod tests {
    use super::super::agent_catalog::all_compiled_agent_plan;
    use super::RuntimeBuilder;
    use blockcell_core::{Config, Paths};
    use blockcell_providers::ProviderPool;
    use blockcell_tools::mcp::manager::McpManager;
    use std::sync::Arc;

    #[tokio::test]
    async fn all_entry_profiles_reuse_the_injected_provider_pool() -> anyhow::Result<()> {
        let directory = tempfile::tempdir()?;
        let root = Paths::with_base(directory.path().to_owned());
        root.ensure_dirs()?;
        let manager = Arc::new(McpManager::load(&root).await?);
        let pool = ProviderPool::from_entries(Vec::new());
        for (agent, profile) in [
            (
                "single",
                RuntimeBuilder::OneShot {
                    background: false,
                    shell_unavailable: true,
                    mode: None,
                },
            ),
            (
                "interactive",
                RuntimeBuilder::Interactive {
                    shell_unavailable: false,
                    mode: None,
                },
            ),
            ("gateway", RuntimeBuilder::Gateway),
        ] {
            let paths = root.for_agent(agent);
            paths.ensure_dirs()?;
            let plan = all_compiled_agent_plan(agent)?;
            let prepared = profile
                .prepare(agent, &plan, &Config::default(), &paths, &pool, &manager)
                .await?;
            assert!(Arc::ptr_eq(prepared.runtime.provider_pool(), &pool));
            assert_eq!(prepared.id, agent);
            assert!(prepared.evaluation.is_none());
        }
        Ok(())
    }
}
