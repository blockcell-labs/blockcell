use super::plugin_plan::{AgentPluginPlan, PluginId};
use blockcell_core::{Config, InboundMessage, Paths};
use blockcell_scheduler::CronService;
use blockcell_tools::EventEmitterHandle;
use std::sync::Arc;
use tokio::sync::mpsc;

pub(super) async fn prepare_agent_cron(
    plan: &AgentPluginPlan,
    config: &Config,
    paths: Paths,
    route_agent_id: Option<&str>,
    inbound: mpsc::Sender<InboundMessage>,
    emitter: Option<EventEmitterHandle>,
) -> anyhow::Result<Option<Arc<CronService>>> {
    if !plan.contains(PluginId::Agent(blockcell_core::config::plugins::JOB_CRON)) {
        return Ok(None);
    }
    let service = Arc::new(CronService::new_with_options(
        paths,
        inbound,
        route_agent_id.map(str::to_owned),
        Some(config.cron_tick_interval_secs),
        config.default_timezone.as_deref(),
    ));
    if let Some(emitter) = emitter {
        service.set_event_emitter(emitter);
    }
    service.load().await?;
    Ok(Some(service))
}

#[cfg(test)]
mod tests {
    use super::prepare_agent_cron;
    use crate::commands::plugin_plan::{HostPluginPlan, Selection};
    use blockcell_core::{Config, Paths};
    use tokio::sync::mpsc;

    #[tokio::test]
    async fn malformed_named_store_fails_before_subscribing_or_dispatching() -> anyhow::Result<()> {
        let directory = tempfile::tempdir()?;
        let root = Paths::with_base(directory.path().to_owned());
        let paths = root.for_agent("support");
        std::fs::create_dir_all(paths.cron_dir())?;
        std::fs::write(paths.cron_jobs_file(), b"not a job store")?;
        let (inbound, mut messages) = mpsc::channel(1);
        let host = HostPluginPlan::all_compiled()?;
        let excluded = host.agent(
            "support",
            Selection {
                only: Some(&[]),
                ..Selection::default()
            },
        )?;
        assert!(prepare_agent_cron(
            &excluded,
            &Config::default(),
            paths.clone(),
            Some("support"),
            inbound.clone(),
            None
        )
        .await?
        .is_none());
        assert!(prepare_agent_cron(
            &host.agent("support", Selection::default())?,
            &Config::default(),
            paths,
            Some("support"),
            inbound,
            None,
        )
        .await
        .is_err());
        assert!(messages.recv().await.is_none());
        assert!(!root.cron_jobs_file().exists());
        Ok(())
    }
}
