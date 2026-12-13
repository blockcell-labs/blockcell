use super::super::agent_catalog::build_agent_tool_registry;
use super::super::plugin_plan::{HostPluginPlan, PluginId, Selection};
use super::*;
use crate::commands::runtime_jobs::{start_process_jobs, JobEntry, ProcessJobContext};
use blockcell_core::config::AgentProfileConfig;
use std::time::Duration;

#[tokio::test]
async fn interactive_dream_obeys_selection_and_shutdown() -> anyhow::Result<()> {
    for excluded in [false, true] {
        let host = HostPluginPlan::compile(
            Selection {
                exclude: if excluded { &["job.dream"] } else { &[] },
                ..Selection::default()
            },
            Selection::default(),
        )?;
        let directory = tempfile::tempdir()?;
        let paths = Paths::with_base(directory.path().to_owned());
        paths.ensure_dirs()?;
        let mut config = Config::default();
        config.memory.memory_system.layer6.enabled = true;
        let (shutdown, _) = broadcast::channel(1);
        let mut workers = Vec::new();
        start_process_jobs(
            ProcessJobContext {
                host: &host,
                config: &config,
                paths: &paths,
                pool: None,
                inbound: None,
                shutdown: &shutdown,
                entry: JobEntry::Interactive,
            },
            |job, handle| workers.push((job.worker_name, handle)),
        )?;
        assert_eq!(workers.len(), usize::from(!excluded));
        if let Some((name, handle)) = workers.pop() {
            assert_eq!(name, "dream");
            shutdown.send(())?;
            tokio::time::timeout(Duration::from_secs(2), handle).await??;
        }
        assert_eq!(shutdown.receiver_count(), 0);
    }
    Ok(())
}

#[tokio::test]
async fn data_selection_changes_cli_tools_without_changing_dream() -> anyhow::Result<()> {
    for (root, defaults, data) in [
        (Selection::default(), Selection::default(), true),
        (
            Selection {
                exclude: &["tools.data"],
                ..Selection::default()
            },
            Selection::default(),
            false,
        ),
        (
            Selection::default(),
            Selection {
                only: Some(&[]),
                ..Selection::default()
            },
            false,
        ),
    ] {
        let host = HostPluginPlan::compile(root, defaults)?;
        let agent = host.agent("ops", Selection::default())?;
        let registry = build_agent_tool_registry(&agent, &Config::default(), None).await?;
        assert_eq!(registry.get("data_process").is_some(), data);
        assert_eq!(registry.get("read_file").is_some(), defaults.only.is_none());
        assert!(!agent.contains(PluginId::JOB_DREAM));
        assert!(host.contains(PluginId::JOB_DREAM));
    }
    Ok(())
}

#[test]
fn interactive_context_retains_named_agent_workspace_and_model_override() -> anyhow::Result<()> {
    let mut root_config = Config::default();
    root_config.agents.list.push(AgentProfileConfig {
        id: "ops".to_owned(),
        enabled: true,
        model: Some("agent-model".to_owned()),
        provider: Some("deepseek".to_owned()),
        ..AgentProfileConfig::default()
    });
    root_config.providers.get_mut("deepseek").unwrap().api_key = "test-key".to_owned();
    let root_paths = Paths::with_base(std::path::PathBuf::from("/tmp/blockcell-cli-dream"));
    let mut resolved = resolve_agent_context(&root_config, &root_paths, Some("ops"), None)?;
    let pool = build_pool_with_overrides(&mut resolved.config, Some("cli-model".to_owned()), None)?;
    assert_eq!(
        resolved.paths.workspace(),
        root_paths.for_agent("ops").workspace()
    );
    assert_ne!(resolved.paths.workspace(), root_paths.workspace());
    assert_eq!(resolved.config.agents.defaults.model, "cli-model");
    assert_eq!(
        resolved.config.agents.defaults.provider.as_deref(),
        Some("deepseek")
    );
    assert!(pool.acquire().is_some());
    Ok(())
}
