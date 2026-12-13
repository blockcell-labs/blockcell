use std::sync::Arc;

use blockcell_core::{Config, Result};

use crate::mcp::manager::McpManager;
use crate::ToolRegistry;

pub async fn build_tool_registry_for_agent_config_with_catalog(
    config: &Config,
    mcp_manager: Option<&Arc<McpManager>>,
    catalog: crate::BuiltinToolCatalog,
) -> Result<ToolRegistry> {
    let mut registry = ToolRegistry::with_configured_exec_and_catalog(&config.tools.exec, catalog);
    if let Some(manager) = mcp_manager {
        manager
            .extend_registry_for_rules(
                &mut registry,
                &config.agents.defaults.allowed_mcp_servers,
                &config.agents.defaults.allowed_mcp_tools,
            )
            .await?;
    }
    registry.set_presentation_overrides(config.agents.defaults.tool_presentation.clone());
    Ok(registry)
}

pub async fn build_tool_registry_with_all_mcp_with_catalog(
    config: &Config,
    mcp_manager: Option<&Arc<McpManager>>,
    catalog: crate::BuiltinToolCatalog,
) -> Result<ToolRegistry> {
    let mut registry = ToolRegistry::with_configured_exec_and_catalog(&config.tools.exec, catalog);
    if let Some(manager) = mcp_manager {
        manager.extend_registry_all(&mut registry).await?;
    }
    Ok(registry)
}

pub async fn build_tool_registry_for_agent_config(
    config: &Config,
    mcp_manager: Option<&Arc<McpManager>>,
) -> Result<ToolRegistry> {
    build_tool_registry_for_agent_config_with_catalog(
        config,
        mcp_manager,
        crate::BuiltinToolCatalog::default(),
    )
    .await
}

/// 构建包含全部 MCP 工具的 registry（doctor/status/tools/gateway 等命令使用）。
/// 与 [`build_tool_registry_for_agent_config`] 保持一致：`exec` 的沙箱策略同样来自
/// `config.tools.exec`，否则展示的 execution environment / 确认声明会与运行时执行不符。
pub async fn build_tool_registry_with_all_mcp(
    config: &Config,
    mcp_manager: Option<&Arc<McpManager>>,
) -> Result<ToolRegistry> {
    build_tool_registry_with_all_mcp_with_catalog(
        config,
        mcp_manager,
        crate::BuiltinToolCatalog::default(),
    )
    .await
}

#[cfg(test)]
mod data_package_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn configured_builtins_keep_names_and_configure_all_three_execution_tools() {
        let exec_config = blockcell_core::config::ExecConfig {
            sandbox_policy: Some("full-access".into()),
            ..Default::default()
        };
        let configured =
            ToolRegistry::with_configured_exec_and_catalog(&exec_config, Default::default());
        let defaults = ToolRegistry::with_defaults();
        assert_eq!(configured.tool_names(), defaults.tool_names());
        let params = serde_json::json!({"path":"scripts/probe.py"});
        for name in ["exec", "exec_local", "exec_skill_script"] {
            assert_eq!(
                configured.get(name).unwrap().execution_environment(&params),
                crate::ExecutionEnvironment::FullAccess
            );
            assert_eq!(
                defaults.get(name).unwrap().execution_environment(&params),
                crate::ExecutionEnvironment::Shell
            );
        }
    }

    #[tokio::test]
    async fn both_catalogs_use_configured_exec_but_only_agent_overrides_presentation() -> Result<()>
    {
        let mut config = Config::default();
        config.tools.exec.timeout = 31;
        config.agents.defaults.tool_presentation.insert(
            "exec".into(),
            blockcell_core::config::ToolPresentationConfig {
                description: Some("Agent-specific description".into()),
                ..Default::default()
            },
        );
        let agent = build_tool_registry_for_agent_config(&config, None).await?;
        let host = build_tool_registry_with_all_mcp(&config, None).await?;
        for registry in [&agent, &host] {
            let schema = registry.get("exec").unwrap().schema();
            assert!(schema.description.contains("timeout of 31 seconds"));
        }
        assert_eq!(
            agent.presentation("exec").unwrap().description.as_deref(),
            Some("Agent-specific description")
        );
        assert_ne!(
            host.presentation("exec").unwrap().description,
            agent.presentation("exec").unwrap().description
        );
        Ok(())
    }
}
