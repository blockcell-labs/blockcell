use super::*;
use crate::commands::{
    memory_store::open_runtime_memory_store, provider, runtime_evolution::AgentWorkflows,
    runtime_jobs::JobCriticality,
};
use blockcell_agent::{ConfirmRequest, TaskManager};
use blockcell_core::{InboundMessage, OutboundMessage};
use blockcell_scheduler::CronService;
use blockcell_tools::MemoryStoreHandle;
use tokio::sync::{broadcast, mpsc};
use tokio::task::JoinHandle;
use tracing::{info, warn};

pub(in crate::commands) fn resolve_agent(
    config: &Config,
    paths: &Paths,
    id: &str,
) -> anyhow::Result<(Config, Paths)> {
    let config = config
        .config_for_agent(id)
        .ok_or_else(|| anyhow::anyhow!("Unknown agent '{id}'"))?;
    Ok((config, paths.for_agent(id)))
}

pub(in crate::commands) struct PreparedAgent {
    pub(in crate::commands) id: String,
    pub(in crate::commands) runtime: AgentRuntime,
    pub(in crate::commands) workflows: AgentWorkflows,
    pub(in crate::commands) memory: Option<MemoryStoreHandle>,
    pub(in crate::commands) evaluation: Option<ToolRegistry>,
}

impl RuntimeBuilder {
    pub(in crate::commands) async fn prepare(
        self,
        id: &str,
        plan: &AgentPluginPlan,
        config: &Config,
        paths: &Paths,
        pool: &Arc<ProviderPool>,
        mcp: &Arc<McpManager>,
    ) -> anyhow::Result<PreparedAgent> {
        let gateway = matches!(self, Self::Gateway);
        let mut registry = build_agent_tool_registry(plan, config, Some(mcp)).await?;
        if let Some(live) = &mcp.live {
            let selected = crate::commands::agent_catalog::ToolExecution::Agent(plan).allows_mcp();
            let defaults = &config.agents.defaults;
            live.bind(
                &mut registry,
                id,
                selected,
                defaults.allowed_mcp_servers.clone(),
                defaults.allowed_mcp_tools.clone(),
            );
        }
        let evaluation = (gateway && id == "default").then(|| registry.clone());
        let mut runtime = self.build_prepared(config, paths, pool, registry, mcp.live.is_some())?;
        runtime.set_agent_id(Some(id.to_owned()));
        let workflows = AgentWorkflows::open(plan, config, paths, pool, id).await?;
        let memory = open_runtime_memory_store(paths, config, |error| {
            if gateway {
                warn!(agent_id = id, %error, "Memory migration failed");
            } else {
                eprintln!("Warning: memory migration failed: {error}");
            }
        }).map_err(|error| {
            if gateway {
                warn!(agent_id = id, %error, "Failed to open memory store; memory tools will be unavailable");
            } else {
                eprintln!("Warning: failed to open memory store: {error}. Memory tools will be unavailable.");
            }
        }).ok();
        if let Some(store) = &memory {
            runtime.set_memory_store(store.clone());
        }
        if let Err(error) = runtime.init_memory_file_store() {
            warn!(agent_id = id, %error, "Failed to initialize file memory store");
        }
        if let Err(error) = runtime.init_skill_file_store() {
            warn!(agent_id = id, %error, "Failed to initialize skill file store");
        }
        let defaults = &config.agents.defaults;
        if defaults.evolution_model.is_some() || defaults.evolution_provider.is_some() {
            match provider::create_evolution_provider(config) {
                Ok(provider) => runtime.set_evolution_provider(provider),
                Err(error) => {
                    warn!(agent_id = id, %error, "Failed to create evolution provider; using main provider")
                }
            }
        }
        workflows.attach(&mut runtime);
        if let Err(error) = runtime.init_memory_injector().await {
            warn!(agent_id = id, %error, "Failed to initialize memory injector");
        }
        Ok(PreparedAgent {
            id: id.to_owned(),
            runtime,
            workflows,
            memory,
            evaluation,
        })
    }
}

impl PreparedAgent {
    pub(in crate::commands) async fn bind_resident(
        &mut self,
        tasks: &TaskManager,
        outbound: mpsc::Sender<OutboundMessage>,
        confirm: mpsc::Sender<ConfirmRequest>,
        events: broadcast::Sender<String>,
    ) {
        self.runtime.set_outbound(outbound);
        self.runtime.set_confirm(confirm);
        self.runtime.set_event_tx(events);
        self.runtime.set_task_manager(tasks.clone());
        self.runtime.init_runtime_handle();
        self.runtime.wire_evolution_deploy_callback();
        let replayed = tasks
            .replay_restored_failure_notifications(Some(&self.id))
            .await;
        if replayed > 0 {
            info!(replayed, agent_id = %self.id, "Queued interrupted task failure notifications");
        }
    }

    pub(in crate::commands) fn start(
        self,
        inbound: mpsc::Receiver<InboundMessage>,
        cron: Option<Arc<CronService>>,
        shutdown: &broadcast::Sender<()>,
        mut track: impl FnMut(String, JobCriticality, JoinHandle<()>),
    ) {
        let Self {
            id,
            mut runtime,
            workflows,
            ..
        } = self;
        let stop = shutdown.subscribe();
        track(
            format!("runtime:{id}"),
            JobCriticality::Critical,
            tokio::spawn(async move {
                runtime.run_loop(inbound, Some(stop)).await;
            }),
        );
        workflows.start(&id, shutdown, |name, handle| {
            track(name, JobCriticality::Optional, handle);
        });
        if let Some(service) = cron {
            track(
                format!("cron:{id}"),
                JobCriticality::Critical,
                tokio::spawn(service.run_loop(shutdown.subscribe())),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::plugin_plan::{HostPluginPlan, Selection};
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[derive(Default)]
    struct Events(AtomicUsize);

    impl blockcell_tools::SystemEventEmitter for Events {
        fn emit(&self, _: blockcell_core::system_event::SystemEvent) {
            self.0.fetch_add(1, Ordering::Relaxed);
        }
    }

    #[tokio::test]
    async fn resident_binding_isolates_default_events_and_tracks_shutdown() -> anyhow::Result<()> {
        let directory = tempfile::tempdir()?;
        let root = Paths::with_base(directory.path().to_owned());
        root.ensure_dirs()?;
        let manager = Arc::new(McpManager::load(&root).await?);
        let pool = ProviderPool::from_entries(Vec::new());
        let host = HostPluginPlan::all_compiled()?;
        let tasks = TaskManager::new();
        let (shutdown, _) = broadcast::channel(1);
        let mut residents = Vec::new();
        let counters = [Arc::new(Events::default()), Arc::new(Events::default())];
        for (id, counter) in ["default", "support"].into_iter().zip(&counters) {
            let paths = root.for_agent(id);
            paths.ensure_dirs()?;
            let plan = host.agent(
                id,
                Selection {
                    only: Some(&[]),
                    ..Selection::default()
                },
            )?;
            let mut agent = RuntimeBuilder::Gateway
                .prepare(id, &plan, &Config::default(), &paths, &pool, &manager)
                .await?;
            assert_eq!(agent.evaluation.is_some(), id == "default");
            agent.runtime.set_event_emitter(counter.clone());
            agent
                .bind_resident(
                    &tasks,
                    mpsc::channel(1).0,
                    mpsc::channel(1).0,
                    broadcast::channel(1).0,
                )
                .await;
            residents.push(agent);
        }
        assert_eq!(shutdown.receiver_count(), 0);
        tasks
            .create_task("first", "test", "", "cli", "a", None, true, None, false)
            .await;
        assert_eq!(counters[0].0.load(Ordering::Relaxed), 1);
        assert_eq!(counters[1].0.load(Ordering::Relaxed), 0);
        tasks
            .create_task(
                "second",
                "test",
                "",
                "cli",
                "a",
                Some("support"),
                true,
                None,
                false,
            )
            .await;
        assert_eq!(counters[1].0.load(Ordering::Relaxed), 1);
        for agent in residents {
            let (sender, receiver) = mpsc::channel(1);
            let mut workers = Vec::new();
            agent.start(receiver, None, &shutdown, |name, role, handle| {
                assert!(matches!(role, JobCriticality::Critical));
                assert!(name.starts_with("runtime:"));
                workers.push(handle);
            });
            assert_eq!(workers.len(), 1);
            assert_eq!(shutdown.send(())?, 1);
            tokio::time::timeout(std::time::Duration::from_secs(3), workers.pop().unwrap())
                .await??;
            assert!(sender.is_closed());
        }
        Ok(())
    }
}
