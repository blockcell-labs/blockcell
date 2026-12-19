use super::plugin_plan::{AgentPluginPlan, HostPluginPlan, PluginId, Selection};
use blockcell_core::{Config, Paths};
use blockcell_tools::registry_builder::{
    build_tool_registry_for_agent_config_with_catalog,
    build_tool_registry_with_all_mcp_with_catalog,
};
use blockcell_tools::{mcp::manager::McpManager, BuiltinToolCatalog, ToolRegistry};
use std::sync::Arc;

#[cfg(test)]
pub(super) fn all_compiled_agent_plan(agent_id: &str) -> anyhow::Result<AgentPluginPlan> {
    HostPluginPlan::all_compiled()?.agent(agent_id, Selection::default())
}

pub(super) fn configured_agent_plan(
    config: &Config,
    agent_id: &str,
) -> anyhow::Result<AgentPluginPlan> {
    HostPluginPlan::from_config(config)?.configured_agent(agent_id, Selection::default())
}

#[derive(Clone, Copy)]
pub(super) enum ToolExecution<'plan> {
    Host(&'plan HostPluginPlan),
    Agent(&'plan AgentPluginPlan),
}

impl ToolExecution<'_> {
    pub(super) fn allows_mcp(self) -> bool {
        self.selected(PluginId::Agent(blockcell_core::config::plugins::TOOLS_MCP))
    }

    pub(super) async fn load_mcp(self, paths: &Paths) -> anyhow::Result<Arc<McpManager>> {
        if let Self::Host(plan) = self {
            plan.validate_host_catalog()?;
        }
        match self {
            Self::Host(_) => load_mcp_manager(paths, self.allows_mcp()).await,
            Self::Agent(_) => Ok(Arc::new(McpManager::load_for_agent(
                paths,
                self.allows_mcp(),
            )?)),
        }
    }

    fn shared_mcp(self, manager: Option<&Arc<McpManager>>) -> Option<&Arc<McpManager>> {
        manager.filter(|_| self.allows_mcp())
    }

    fn selected(self, id: PluginId) -> bool {
        match self {
            Self::Host(plan) => {
                let decision = plan.decision(id);
                tracing::debug!(plugin = decision.id, selection = ?decision.state, "Resolved host tool package");
                plan.contains(id)
            }
            Self::Agent(plan) => {
                let decision = plan.decision(id);
                tracing::debug!(plugin = decision.id, selection = ?decision.state, "Resolved agent tool package");
                plan.contains(id)
            }
        }
    }

    fn catalog(self) -> anyhow::Result<BuiltinToolCatalog> {
        if let Self::Host(plan) = self {
            plan.validate_host_catalog()?;
        }
        let mut packages = BuiltinToolCatalog::default().selected_package_ids();
        packages.retain(|name| self.selected(PluginId::Agent(name)));
        Ok(BuiltinToolCatalog::from_package_ids(&packages)?)
    }

    async fn registry(
        self,
        config: &Config,
        manager: Option<&Arc<McpManager>>,
    ) -> anyhow::Result<ToolRegistry> {
        let catalog = self.catalog()?;
        let manager = self.shared_mcp(manager);
        Ok(match self {
            Self::Host(_) => {
                build_tool_registry_with_all_mcp_with_catalog(config, manager, catalog).await?
            }
            Self::Agent(_) => {
                build_tool_registry_for_agent_config_with_catalog(config, manager, catalog).await?
            }
        })
    }
}

async fn load_mcp_manager(paths: &Paths, start: bool) -> anyhow::Result<Arc<McpManager>> {
    Ok(Arc::new(McpManager::load_with_start(paths, start).await?))
}

fn gateway_needs_mcp<'plan>(agents: impl IntoIterator<Item = &'plan AgentPluginPlan>) -> bool {
    agents
        .into_iter()
        .any(|plan| ToolExecution::Agent(plan).allows_mcp())
}

pub(super) async fn load_gateway_mcp<'plan>(
    paths: &Paths,
    agents: impl IntoIterator<Item = &'plan AgentPluginPlan>,
) -> anyhow::Result<Arc<McpManager>> {
    load_mcp_manager(paths, gateway_needs_mcp(agents)).await
}

pub(super) async fn load_host_tools(
    paths: &Paths,
    plan: &HostPluginPlan,
    config: &Config,
) -> anyhow::Result<(Arc<McpManager>, ToolRegistry)> {
    let execution = ToolExecution::Host(plan);
    let manager = execution.load_mcp(paths).await?;
    let registry = execution.registry(config, Some(&manager)).await?;
    Ok((manager, registry))
}

#[cfg(test)]
pub(super) fn configured_host_builtin_catalog(
    plan: &HostPluginPlan,
) -> anyhow::Result<BuiltinToolCatalog> {
    ToolExecution::Host(plan).catalog()
}

pub(super) async fn build_host_tool_registry(
    plan: &HostPluginPlan,
    config: &Config,
    manager: Option<&Arc<McpManager>>,
) -> anyhow::Result<ToolRegistry> {
    ToolExecution::Host(plan).registry(config, manager).await
}

pub(super) async fn build_agent_tool_registry(
    plan: &AgentPluginPlan,
    config: &Config,
    manager: Option<&Arc<McpManager>>,
) -> anyhow::Result<ToolRegistry> {
    ToolExecution::Agent(plan).registry(config, manager).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[tokio::test]
    async fn independent_tool_packages_narrow_without_granting_mcp() -> anyhow::Result<()> {
        let config: Config = serde_json::from_value(json!({
            "plugins":{"only":["tools.filesystem","tools.discovery","tools.mcp"]},
            "agents":{"defaults":{"plugins":{"exclude":["tools.mcp"]}}}
        }))?;
        let host = HostPluginPlan::from_config(&config)?;
        let agent = host.configured_agent("default", Selection::default())?;
        assert!(ToolExecution::Host(&host).allows_mcp());
        assert!(!ToolExecution::Agent(&agent).allows_mcp());
        let registry = build_agent_tool_registry(&agent, &config, None).await?;
        assert!(registry.get("read_file").is_some());
        assert!(registry.get("tool_search").is_some());
        assert!(registry.get("exec").is_none());
        Ok(())
    }

    #[test]
    fn gateway_mcp_depends_only_on_actual_agents() -> anyhow::Result<()> {
        let config: Config = serde_json::from_value(json!({"agents":{"list":[
            {"id":"strict","plugins":{"only":[]}}, {"id":"compat"}
        ]}}))?;
        let host = HostPluginPlan::from_config(&config)?;
        let strict = host.configured_agent("strict", Selection::default())?;
        let compat = host.configured_agent("compat", Selection::default())?;
        assert!(ToolExecution::Host(&host).allows_mcp());
        assert!(!gateway_needs_mcp([]));
        assert!(!gateway_needs_mcp([&strict]));
        assert!(gateway_needs_mcp([&strict, &compat]));
        assert!(gateway_needs_mcp([&compat, &strict]));
        Ok(())
    }

    #[tokio::test]
    async fn strict_execution_rejects_shared_mcp_but_keeps_selected_packages() -> anyhow::Result<()>
    {
        let directory = tempfile::tempdir()?;
        let paths = blockcell_core::Paths::with_base(directory.path().to_owned());
        paths.ensure_dirs()?;
        let compat = HostPluginPlan::all_compiled()?;
        let manager = ToolExecution::Host(&compat).load_mcp(&paths).await?;
        assert!(ToolExecution::Host(&compat)
            .shared_mcp(Some(&manager))
            .is_some());
        let config: Config = serde_json::from_value(json!({"plugins":{"only":["tools.data"]}}))?;
        let host = HostPluginPlan::from_config(&config)?;
        let agent = host.configured_agent("default", Selection::default())?;
        for execution in [ToolExecution::Host(&host), ToolExecution::Agent(&agent)] {
            assert!(!execution.allows_mcp());
            assert!(execution.shared_mcp(Some(&manager)).is_none());
            let registry = execution.registry(&config, Some(&manager)).await?;
            assert_eq!(registry.tool_names(), vec!["data_process"]);
        }
        Ok(())
    }

    #[tokio::test]
    async fn host_catalog_uses_root_selection_not_agent_defaults() -> anyhow::Result<()> {
        let exclude = Selection {
            exclude: &["tools.data"],
            ..Default::default()
        };
        let all = Selection::default();
        let config = Config::default();
        for (root, defaults, host_has_data, agent_has_data) in [
            (all, all, true, true),
            (all, exclude, true, false),
            (exclude, all, false, false),
        ] {
            let plan = HostPluginPlan::compile(root, defaults)?;
            let host = build_host_tool_registry(&plan, &config, None).await?;
            let agent = build_agent_tool_registry(&plan.agent("a", all)?, &config, None).await?;
            assert_eq!(host.get("data_process").is_some(), host_has_data);
            assert_eq!(agent.get("data_process").is_some(), agent_has_data);
            assert!(host.get("read_file").is_some() && agent.get("read_file").is_some());
        }
        Ok(())
    }
}
