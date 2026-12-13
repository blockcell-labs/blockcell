use super::plugin_plan::{AgentPluginPlan, PluginId};
use super::runtime_jobs::{
    evolution_worker::EvolutionWorker, skill_evolution_worker::SkillEvolutionWorker,
};
use blockcell_agent::AgentRuntime;
use blockcell_core::config::plugins::{JOB_CORE_EVOLUTION, JOB_SKILL_EVOLUTION};
use blockcell_core::{Config, Paths};
use blockcell_host_services::skills::{
    CapabilityRegistryAdapter, CoreEvolutionAdapter, ProviderLLMBridge, SkillEvolutionLLMBridge,
};
use blockcell_providers::{Provider, ProviderPool};
use blockcell_skills::{new_registry_handle, CoreEvolution, LLMProvider};
use blockcell_storage::EvolutionWorkflowStore;
use blockcell_tools::{CapabilityRegistryHandle, CoreEvolutionHandle};
use std::sync::Arc;
use tokio::sync::{broadcast, Mutex};
use tracing::{info, warn};

struct CoreWorkflow {
    services: EvolutionServices,
    store: Arc<EvolutionWorkflowStore>,
    worker: Arc<EvolutionWorker>,
}

impl CoreWorkflow {
    async fn open(paths: &Paths, pool: &ProviderPool, id: &str) -> anyhow::Result<Self> {
        let services = EvolutionServices::new(paths, pool, id).await;
        let store = EvolutionWorkflowStore::open(&paths.evolution_workflow_db())?;
        let worker = EvolutionWorker::new(store.clone(), services.core.clone());
        Ok(Self {
            services,
            store: Arc::new(store),
            worker: Arc::new(worker),
        })
    }

    fn attach(&self, runtime: &mut AgentRuntime) {
        self.services.attach(runtime);
        runtime.set_evolution_workflow_store(self.store.clone());
        runtime.set_evolution_worker(self.worker.clone());
    }
}

pub(super) struct AgentWorkflows {
    core: Option<CoreWorkflow>,
    skill: Option<SkillWorkflow>,
}

impl AgentWorkflows {
    pub(super) async fn open(
        plan: &AgentPluginPlan,
        config: &Config,
        paths: &Paths,
        pool: &ProviderPool,
        id: &str,
    ) -> anyhow::Result<Self> {
        let core = if plan.contains(PluginId::Agent(JOB_CORE_EVOLUTION)) {
            Some(CoreWorkflow::open(paths, pool, id).await?)
        } else {
            None
        };
        let skill = plan
            .contains(PluginId::Agent(JOB_SKILL_EVOLUTION))
            .then(|| SkillWorkflow::open(config, paths, pool, id))
            .transpose()?;
        Ok(Self { core, skill })
    }

    pub(super) fn attach(&self, runtime: &mut AgentRuntime) {
        if let Some(core) = &self.core {
            core.attach(runtime);
        }
        if let Some(skill) = &self.skill {
            skill.attach(runtime);
        }
    }

    pub(super) fn start(
        self,
        id: &str,
        shutdown: &broadcast::Sender<()>,
        mut track: impl FnMut(String, tokio::task::JoinHandle<()>),
    ) {
        if let Some(core) = self.core {
            track(
                format!("evolution:{id}"),
                tokio::spawn(core.worker.run_loop(shutdown.subscribe())),
            );
        }
        if let Some(skill) = self.skill {
            track(
                format!("skill_evolution:{id}"),
                skill.start(shutdown.subscribe()),
            );
        }
    }

    pub(super) async fn finish_one_shot(self, background: bool) {
        if let Some(skill) = self.skill {
            skill.finish_one_shot(background).await;
        }
    }
}

pub(super) struct EvolutionServices {
    pub(super) core: Arc<Mutex<CoreEvolution>>,
    registry: CapabilityRegistryHandle,
    adapter: CoreEvolutionHandle,
}

impl EvolutionServices {
    pub(super) async fn new(paths: &Paths, pool: &ProviderPool, agent_id: &str) -> Self {
        let registry = new_registry_handle(paths.evolved_tools_dir());
        {
            let mut registry = registry.lock().await;
            let _ = registry.load();
            let rehydrated = registry.rehydrate_executors();
            if rehydrated > 0 {
                info!(agent_id, rehydrated, "Rehydrated evolved tool executors");
            }
        }
        let mut core = CoreEvolution::new(paths.workspace(), registry.clone(), 300);
        if let Some((_, provider)) = pool.acquire() {
            core.set_llm_provider(Arc::new(ProviderLLMBridge::new_arc(provider)));
            info!(agent_id, "Core evolution LLM provider configured");
        }
        let core = Arc::new(Mutex::new(core));
        Self {
            adapter: Arc::new(Mutex::new(CoreEvolutionAdapter::new(core.clone()))),
            core,
            registry: Arc::new(CapabilityRegistryAdapter::new(registry)),
        }
    }

    pub(super) fn attach(&self, runtime: &mut AgentRuntime) {
        runtime.set_capability_registry(self.registry.clone());
        runtime.set_core_evolution(self.adapter.clone());
    }
}

pub(super) struct SkillWorkflow(Arc<SkillEvolutionWorker>);

impl SkillWorkflow {
    pub(super) fn open(
        config: &Config,
        paths: &Paths,
        pool: &ProviderPool,
        agent_id: &str,
    ) -> anyhow::Result<Self> {
        let provider = skill_provider(config, pool, agent_id);
        let store = EvolutionWorkflowStore::open(&paths.skill_evolution_workflow_db())?;
        let mut worker = SkillEvolutionWorker::new(
            store,
            paths.skills_dir(),
            config.evolution.clone().into(),
            provider,
        );
        if let Some(callback) =
            blockcell_host_services::skills::create_evolution_deploy_callback(config, paths)
        {
            worker.set_deploy_callback(callback);
            info!("[evolution-deploy-callback] 已连接到 SkillEvolutionWorker EvolutionService");
        }
        Ok(Self(Arc::new(worker)))
    }

    pub(super) fn attach(&self, runtime: &mut AgentRuntime) {
        runtime.set_skill_evolution_worker(self.0.clone());
    }

    pub(super) fn start(self, shutdown: broadcast::Receiver<()>) -> tokio::task::JoinHandle<()> {
        tokio::spawn(self.0.run_loop(shutdown))
    }

    pub(super) async fn finish_one_shot(self, background: bool) {
        const MAX_TICKS: usize = 10;
        if background {
            let _ = tokio::spawn(async move {
                for _ in 0..MAX_TICKS {
                    if !self.0.tick().await {
                        break;
                    }
                }
            })
            .await;
        }
    }
}

fn skill_provider(
    config: &Config,
    pool: &ProviderPool,
    agent_id: &str,
) -> Option<Arc<dyn LLMProvider>> {
    let defaults = &config.agents.defaults;
    let fallback = || pool.acquire().map(|(_, provider)| provider);
    let provider: Arc<dyn Provider> = if defaults.evolution_model.is_some()
        || defaults.evolution_provider.is_some()
    {
        match super::provider::create_evolution_provider(config) {
            Ok(provider) => {
                info!(
                    agent_id,
                    "Skill evolution provider configured with independent model"
                );
                Arc::from(provider)
            }
            Err(error) => {
                warn!(agent_id, %error, "Failed to create skill evolution provider; using main provider");
                fallback()?
            }
        }
    } else {
        fallback()?
    };
    Some(Arc::new(SkillEvolutionLLMBridge::new_arc(provider)))
}

#[cfg(test)]
mod tests {
    use super::{EvolutionServices, SkillWorkflow};
    use blockcell_core::{CapabilityDescriptor, CapabilityType, Config, Paths, ProviderKind};
    use blockcell_providers::ProviderPool;

    #[tokio::test]
    async fn skill_loop_uses_named_store_and_exits_on_shutdown() -> anyhow::Result<()> {
        let directory = tempfile::tempdir()?;
        let root = Paths::with_base(directory.path().to_owned());
        let paths = root.for_agent("support");
        let pool = ProviderPool::from_entries(Vec::new());
        let worker = SkillWorkflow::open(&Config::default(), &paths, &pool, "support")?;
        assert!(paths.skill_evolution_workflow_db().is_file());
        assert!(!root.skill_evolution_workflow_db().exists());
        let (shutdown, receiver) = tokio::sync::broadcast::channel(1);
        let task = worker.start(receiver);
        shutdown.send(())?;
        tokio::time::timeout(std::time::Duration::from_secs(5), task).await??;
        Ok(())
    }

    #[tokio::test]
    async fn worker_registry_changes_are_agent_scoped_and_restored() -> anyhow::Result<()> {
        let directory = tempfile::tempdir()?;
        let root = Paths::with_base(directory.path().to_owned());
        let support = root.for_agent("support");
        let pool = ProviderPool::from_entries(Vec::new());
        let services = EvolutionServices::new(&support, &pool, "support").await;
        {
            let core = services.core.lock().await;
            let mut registry = core.registry().lock().await;
            registry.register(CapabilityDescriptor::new(
                "probe",
                "probe",
                "fixture",
                CapabilityType::Internal,
                ProviderKind::BuiltIn,
            ));
            registry.save()?;
        }
        assert!(services
            .registry
            .get_descriptor_json("probe")
            .await
            .is_some());
        drop(services);
        let restored = EvolutionServices::new(&support, &pool, "support").await;
        assert!(restored
            .registry
            .get_descriptor_json("probe")
            .await
            .is_some());
        let other = EvolutionServices::new(&root, &pool, "default").await;
        assert!(other.registry.get_descriptor_json("probe").await.is_none());
        Ok(())
    }
}
