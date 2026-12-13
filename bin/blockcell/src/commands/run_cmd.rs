use std::sync::Arc;

use blockcell_core::{Config, Paths};
use blockcell_tools::mcp::manager::McpManager;
use blockcell_tools::ToolRegistry;
use serde_json::Value;

use super::agent_catalog::{build_agent_tool_registry, ToolExecution};
use super::plugin_plan::AgentPluginPlan;
use super::tools_cmd::{cli_tool_context, prepare_cli_tool};

#[derive(Debug)]
struct ToolCliContext {
    agent_id: String,
    session_key: String,
    config: Config,
    paths: Paths,
}

fn resolve_tool_context(
    config: &Config,
    paths: &Paths,
    requested_agent: Option<&str>,
) -> anyhow::Result<ToolCliContext> {
    let agent_id = requested_agent
        .map(str::trim)
        .filter(|agent_id| !agent_id.is_empty())
        .unwrap_or("default");

    if !config.agent_exists(agent_id) {
        anyhow::bail!("Unknown agent '{}'", agent_id);
    }

    let agent_config = config
        .config_for_agent(agent_id)
        .ok_or_else(|| anyhow::anyhow!("Unknown agent '{}'", agent_id))?;
    let agent_paths = paths.for_agent(agent_id);
    let session_key = if agent_id == "default" {
        "cli:run".to_string()
    } else {
        format!("cli:run:{}", agent_id)
    };

    Ok(ToolCliContext {
        agent_id: agent_id.to_string(),
        session_key,
        config: agent_config,
        paths: agent_paths,
    })
}

/// Run a direct tool call, bypassing the LLM.
pub async fn tool(tool_name: &str, params_json: &str, agent: Option<&str>) -> anyhow::Result<()> {
    let mut root_paths = Paths::new();
    let root_config = Config::load_or_default(&root_paths)?;
    root_paths.apply_workspace_config(&root_config.agents.defaults.workspace);
    let resolved = resolve_tool_context(&root_config, &root_paths, agent)?;
    let plan = super::agent_catalog::configured_agent_plan(&root_config, &resolved.agent_id)?;
    let mcp_manager = ToolExecution::Agent(&plan).load_mcp(&root_paths).await?;
    let run = DirectToolRun::build(resolved, Some(&mcp_manager), &plan).await?;
    let result = run.execute(tool_name, params_json).await?;
    println!("{}", serde_json::to_string_pretty(&result)?);
    Ok(())
}

struct DirectToolRun {
    resolved: ToolCliContext,
    registry: ToolRegistry,
}

impl DirectToolRun {
    async fn build(
        resolved: ToolCliContext,
        manager: Option<&Arc<McpManager>>,
        plan: &AgentPluginPlan,
    ) -> anyhow::Result<Self> {
        let registry = build_agent_tool_registry(plan, &resolved.config, manager).await?;
        Ok(Self { resolved, registry })
    }

    async fn execute(self, tool_name: &str, params_json: &str) -> anyhow::Result<Value> {
        let ToolCliContext {
            session_key,
            config,
            paths,
            agent_id,
        } = self.resolved;
        if self.registry.get(tool_name).is_none() {
            anyhow::bail!(
                "Tool '{}' not found. Use `blockcell tools list` to see available tools.",
                tool_name
            );
        }
        let call = prepare_cli_tool(&self.registry, &paths, tool_name, params_json, || {
            let mut context = cli_tool_context(&paths, config, session_key)?;
            context.agent_identity = Some(blockcell_core::AgentIdentity::lead(
                agent_id.clone(),
                agent_id,
            ));
            Ok(context)
        })?;
        Ok(blockcell_runtime_api::tool_execution::dispatch_prepared_tool(call).await?)
    }
}

/// Run a message through the agent (shortcut for `agent -m`).
pub async fn message(msg: &str, session: &str, agent: Option<&str>) -> anyhow::Result<()> {
    // Delegate to agent command with message mode
    super::agent::run(
        Some(msg.to_string()),
        agent.map(str::to_string),
        Some(session.to_string()),
        None,
        None,
        false,
        None,
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::super::agent_catalog::all_compiled_agent_plan;
    use super::super::plugin_plan::{HostPluginPlan, Selection};
    use super::*;
    use blockcell_core::config::AgentProfileConfig;
    use std::path::PathBuf;

    #[tokio::test]
    async fn named_agent_direct_tool_enforces_its_profile() -> anyhow::Result<()> {
        let temp = tempfile::tempdir()?;
        let paths = Paths::with_base(temp.path().to_owned());
        let mut config = Config::default();
        config.agents.list.push(AgentProfileConfig {
            id: "support".into(),
            enabled: true,
            intent_profile: Some("restricted".into()),
            ..Default::default()
        });
        config
            .intent_router
            .get_or_insert_with(Default::default)
            .profiles
            .entry("restricted".into())
            .or_default()
            .deny_tools
            .push("data_process".into());
        let resolved = resolve_tool_context(&config, &paths, Some("support"))?;
        let plan = super::super::agent_catalog::configured_agent_plan(&config, "support")?;
        let run = DirectToolRun::build(resolved, None, &plan).await?;
        let params =
            serde_json::json!({"action":"write_csv", "path":"blocked.csv", "data":[{"id":1}]});
        let error = run
            .execute("data_process", &params.to_string())
            .await
            .unwrap_err();
        assert!(error.to_string().contains("agent profile"), "{error}");
        assert!(!paths
            .for_agent("support")
            .workspace()
            .join("blocked.csv")
            .try_exists()?);
        Ok(())
    }

    #[tokio::test]
    async fn direct_tool_checks_named_workspace_even_after_registry_build() -> anyhow::Result<()> {
        let temp = tempfile::tempdir()?;
        let paths = Paths::with_base(temp.path().to_owned());
        let mut config = Config::default();
        config.agents.list.push(AgentProfileConfig {
            id: "support".into(),
            enabled: true,
            ..AgentProfileConfig::default()
        });
        let resolved = resolve_tool_context(&config, &paths, Some("support"))?;
        let plan = super::super::agent_catalog::configured_agent_plan(&config, "support")?;
        let run = DirectToolRun::build(resolved, None, &plan).await?;
        let named = paths.for_agent("support");
        blockcell_storage::toggle_settings::JsonToggleSettings::for_paths(&named)
            .write_tool_enabled("data_process", false)?;
        let params =
            serde_json::json!({"action":"write_csv", "path":"blocked.csv", "data":[{"id":1}]});
        let error = run
            .execute("data_process", &params.to_string())
            .await
            .unwrap_err();
        assert!(error.to_string().contains("disabled via toggles"));
        assert!(!named.workspace().join("blocked.csv").try_exists()?);
        assert!(!paths.toggles_file().try_exists()?);
        Ok(())
    }

    #[tokio::test]
    async fn alert_source_uses_direct_agent_selection() -> anyhow::Result<()> {
        use crate::commands::alerts_cmd::tests::{assert_data_alert_state, create_data_alert};
        let host = HostPluginPlan::all_compiled()?;
        for allowed in [true, false] {
            let temp = tempfile::tempdir()?;
            let paths = Paths::with_base(temp.path().to_owned());
            let resolved = resolve_tool_context(&Config::default(), &paths, None)?;
            let params = create_data_alert(&resolved.paths).await?;
            let selection = Selection {
                exclude: if allowed { &[] } else { &["tools.data"] },
                ..Selection::default()
            };
            let plan = host.agent(&resolved.agent_id, selection)?;
            let run = DirectToolRun::build(resolved, None, &plan).await?;
            let result = run.execute("alert_rule", &params).await?;
            assert_data_alert_state(&paths, allowed)?;
            assert_eq!(result.get("error").is_none(), allowed);
        }
        Ok(())
    }

    #[tokio::test]
    async fn direct_tool_plans_isolate_csv_execution() -> anyhow::Result<()> {
        let mut config = Config::default();
        for id in ["research", "support"] {
            config.agents.list.push(AgentProfileConfig {
                id: id.into(),
                enabled: true,
                ..AgentProfileConfig::default()
            });
        }
        let exclude_data = Selection {
            exclude: &["tools.data"],
            ..Selection::default()
        };
        for (host_denies, support_denies) in [(false, true), (true, false), (false, false)] {
            let temp = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR"))?;
            let paths = Paths::with_base(temp.path().to_owned());
            let host = HostPluginPlan::compile(
                if host_denies {
                    exclude_data
                } else {
                    Selection::default()
                },
                Selection::default(),
            )?;
            let plan_for = |id: &str| {
                if !host_denies && !support_denies {
                    return all_compiled_agent_plan(id);
                }
                let selection = if id == "support" && support_denies {
                    exclude_data
                } else {
                    Selection::default()
                };
                host.agent(id, selection)
            };
            let mut runs = Vec::new();
            for requested in ["research", " support "] {
                let resolved = resolve_tool_context(&config, &paths, Some(requested))?;
                let plan = plan_for(&resolved.agent_id)?;
                runs.push(DirectToolRun::build(resolved, None, &plan).await?);
            }
            for (id, run) in ["research", "support"].into_iter().zip(runs) {
                let agent_paths = paths.for_agent(id);
                let target = agent_paths.workspace().join("result.csv");
                let params = serde_json::json!({"action":"write_csv", "path":"result.csv", "data":[{"agent":id}]});
                let result = run.execute("data_process", &params.to_string()).await;
                if host_denies || (id == "support" && support_denies) {
                    assert_eq!(result.unwrap_err().to_string(), "Tool 'data_process' not found. Use `blockcell tools list` to see available tools.");
                    assert!(!target.try_exists()?, "denial wrote {id}'s CSV");
                } else {
                    assert_eq!(
                        result?,
                        serde_json::json!({"status":"written", "path":target, "rows":1})
                    );
                    assert_eq!(std::fs::read_to_string(target)?, format!("agent\n{id}\n"));
                }
            }
        }
        Ok(())
    }

    #[test]
    fn test_resolve_tool_context_defaults_to_default_agent() {
        let config = Config::default();
        let paths = Paths::with_base(PathBuf::from("/tmp/blockcell"));

        let resolved = resolve_tool_context(&config, &paths, None)
            .expect("default tool context should resolve");

        assert_eq!(resolved.agent_id, "default");
        assert_eq!(resolved.session_key, "cli:run");
        assert_eq!(
            resolved.paths.workspace(),
            PathBuf::from("/tmp/blockcell/workspace")
        );
    }

    #[test]
    fn test_resolve_tool_context_uses_named_agent_paths() {
        let mut config = Config::default();
        config.agents.list.push(AgentProfileConfig {
            id: "ops".to_string(),
            enabled: true,
            provider: Some("deepseek".to_string()),
            model: Some("deepseek-chat".to_string()),
            ..AgentProfileConfig::default()
        });
        let paths = Paths::with_base(PathBuf::from("/tmp/blockcell"));

        let resolved = resolve_tool_context(&config, &paths, Some("ops"))
            .expect("named tool context should resolve");

        assert_eq!(resolved.agent_id, "ops");
        assert_eq!(resolved.session_key, "cli:run:ops");
        assert_eq!(
            resolved.paths.workspace(),
            PathBuf::from("/tmp/blockcell/agents/ops/workspace")
        );
        assert_eq!(
            resolved.config.agents.defaults.provider.as_deref(),
            Some("deepseek")
        );
    }

    #[test]
    fn test_resolve_tool_context_rejects_unknown_agent() {
        let config = Config::default();
        let paths = Paths::with_base(PathBuf::from("/tmp/blockcell"));

        let err = resolve_tool_context(&config, &paths, Some("ops"))
            .expect_err("unknown tool agent should fail");

        assert!(err.to_string().contains("Unknown agent 'ops'"));
    }
}
