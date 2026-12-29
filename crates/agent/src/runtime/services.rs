//! Explicit construction inputs supplied by the host.
//!
//! Factories are retained for message forks and child runtimes. In particular,
//! an audit factory must return an independent logger on every call: loggers
//! carry session identity and hash recovery state and must not be shared by forks.
mod child;
pub(crate) mod review;
pub(super) use child::ChildRuntimeFactory;

use super::ContextBuilder;
use blockcell_core::{Config, Paths};
use blockcell_memory::ghost_memory_provider::GhostMemoryProviderManager;
pub use blockcell_runtime_api::agent_definition::AgentDefinitionCatalogFactory;
use blockcell_runtime_api::agent_definition::AgentDefinitionCatalogHandle;
pub use blockcell_runtime_api::audit::AuditSinkFactory;
use blockcell_runtime_api::audit::AuditSinkHandle;
pub use blockcell_runtime_api::checkpoint::CheckpointStoreFactory;
use blockcell_runtime_api::checkpoint::CheckpointStoreHandle;
pub use blockcell_runtime_api::contacts::ChannelContactsFactory;
use blockcell_runtime_api::contacts::ChannelContactsHandle;
pub use blockcell_runtime_api::dream_state::DreamStateFactory;
use blockcell_runtime_api::dream_state::DreamStateHandle;
pub use blockcell_runtime_api::file_memory::FileMemoryAccessFactory;
use blockcell_runtime_api::file_memory::{
    CanonicalMemoryFileStoreFactory, ReviewMemoryFileStoreFactory,
};
use blockcell_runtime_api::fork_tools::ForkToolExecutorHandle;
pub use blockcell_runtime_api::host_resources::HostResourcesFactory;
use blockcell_runtime_api::host_resources::HostResourcesHandle;
use blockcell_runtime_api::knowledge_index::KnowledgeIndexFactory;
pub use blockcell_runtime_api::memory_io::MemoryIoFactory;
use blockcell_runtime_api::memory_io::MemoryIoHandle;
use blockcell_runtime_api::session::SessionStoreHandle;
pub use blockcell_runtime_api::session_event::SessionEventLogFactory;
use blockcell_runtime_api::session_event::SessionEventLogHandle;
use blockcell_runtime_api::summary_queue::SummaryQueuePersistenceHandle;
pub use blockcell_runtime_api::system_event_store::SystemEventStoreFactory;
use blockcell_runtime_api::system_event_store::SystemEventStoreHandle;
pub use blockcell_runtime_api::task_record::TaskRecordStoreFactory;
use blockcell_runtime_api::task_record::TaskRecordStoreHandle;
pub use blockcell_runtime_api::toggle_settings::ToggleSettingsFactory;
use blockcell_runtime_api::toggle_settings::ToggleSettingsHandle;
use blockcell_runtime_api::tool_execution::{InlineToolExecutor, ToolExecutorHandle};
pub use blockcell_runtime_api::tool_results::ToolResultStoreFactory;
use blockcell_runtime_api::tool_results::ToolResultStoreHandle;
use std::sync::Arc;

/// Repeated calls for the same logical paths must access the same backend.
/// An in-memory implementation should clone a shared store handle instead of
/// creating an empty store for every message fork or child runtime.
pub type SessionStoreFactory = Arc<dyn Fn(&Paths) -> SessionStoreHandle + Send + Sync>;
/// Create an independent builder for each runtime; message forks clone it instead.
pub type ContextBuilderFactory =
    Arc<dyn Fn(&Paths, &Config) -> blockcell_core::Result<ContextBuilder> + Send + Sync>;
pub type HookManagerFactory = Arc<dyn Fn(&Paths) -> crate::hooks::HookManager + Send + Sync>;
pub type SummaryQueuePersistenceFactory =
    Arc<dyn Fn(&Paths) -> blockcell_core::Result<SummaryQueuePersistenceHandle> + Send + Sync>;
/// Return an independently owned provider aggregate for each call. A runtime
/// shares its selected instance with message forks; independent runtimes and
/// background reviews initialize and shut down their own factory results.
/// Do not return the same manager across those owners. `None` omits this service.
pub type GhostMemoryProviderFactory = Arc<
    dyn Fn(
            &Paths,
            &Config,
            KnowledgeIndexFactory,
        ) -> blockcell_core::Result<Option<Arc<GhostMemoryProviderManager>>>
        + Send
        + Sync,
>;

pub type GhostLedgerFactory = Arc<
    dyn Fn(&Paths) -> blockcell_core::Result<blockcell_runtime_api::ghost_ledger::GhostLedgerHandle>
        + Send
        + Sync,
>;
pub type SkillFileStoreFactory = Arc<
    dyn Fn(
            &Paths,
            Option<blockcell_runtime_api::skills::SkillCatalogHandle>,
            Option<Arc<blockcell_runtime_api::write_guard::WriteGuard>>,
        ) -> blockcell_core::Result<blockcell_runtime_api::SkillFileStoreHandle>
        + Send
        + Sync,
>;

/// Every implementation backend is supplied explicitly by the composition root.
/// An omitted optional Ghost provider is represented by a factory returning None.
#[derive(Clone)]
pub struct AgentServiceBackends {
    pub tool_runtime: blockcell_tool_api::ToolRuntimeHandle,
    pub fork_tool_executor: ForkToolExecutorHandle,
    pub session_event_log: SessionEventLogFactory,
    pub channel_contacts: ChannelContactsFactory,
    pub ghost_memory_provider: GhostMemoryProviderFactory,
    pub ghost_ledger: GhostLedgerFactory,
    pub knowledge_index: KnowledgeIndexFactory,
    pub knowledge_graph: blockcell_knowledge::GraphFactory,
    pub memory_engine: Arc<dyn blockcell_memory::engine::MemoryEngine>,
    pub canonical_memory_file_store: CanonicalMemoryFileStoreFactory,
    pub review_memory_file_store: ReviewMemoryFileStoreFactory,
    pub skill_file_store: SkillFileStoreFactory,
    pub file_memory_access: FileMemoryAccessFactory,
    pub checkpoint_store: CheckpointStoreFactory,
    pub system_event_store: SystemEventStoreFactory,
    pub tool_results: ToolResultStoreFactory,
    pub summary_queue_persistence: SummaryQueuePersistenceFactory,
    pub memory_io: MemoryIoFactory,
    pub dream_state: DreamStateFactory,
    pub agent_definition_catalog: AgentDefinitionCatalogFactory,
    pub toggle_settings: ToggleSettingsFactory,
    pub host_resources: HostResourcesFactory,
    pub hook_manager: HookManagerFactory,
    pub tool_file_observation: blockcell_tool_api::file_observation::ToolFileObservationHandle,
    pub workspace_isolation: blockcell_runtime_api::workspace_isolation::WorkspaceIsolationHandle,
    pub task_record_store: TaskRecordStoreFactory,
}

/// Host-owned factories and execution handles, with no global registry.
#[derive(Clone)]
pub struct AgentServices {
    intent_classifier: Option<crate::IntentClassifier>,
    pub(super) learning_policy: Arc<dyn blockcell_learning::LearningPolicy>,
    sources: blockcell_knowledge::SourceRegistry,
    backends: Arc<AgentServiceBackends>,
    session_store: SessionStoreFactory,
    audit_sink: AuditSinkFactory,
    context_builder: ContextBuilderFactory,
    tool_executor: ToolExecutorHandle,
}

impl AgentServices {
    /// Construct from explicit host factories; no concrete backend is recovered here.
    pub fn new(
        session_store: SessionStoreFactory,
        audit_sink: AuditSinkFactory,
        context_builder: ContextBuilderFactory,
        backends: AgentServiceBackends,
    ) -> Self {
        Self {
            backends: Arc::new(backends),
            intent_classifier: None,
            learning_policy: Arc::new(blockcell_learning::DefaultLearningPolicy),
            sources: blockcell_knowledge::SourceRegistry::default(),
            session_store,
            audit_sink,
            context_builder,
            tool_executor: Arc::new(InlineToolExecutor),
        }
    }

    pub fn with_learning_policy(
        mut self,
        policy: Arc<dyn blockcell_learning::LearningPolicy>,
    ) -> Self {
        self.learning_policy = policy;
        self
    }

    pub fn with_intent_policy(
        mut self,
        policy: Arc<dyn crate::intent::IntentClassificationPolicy>,
    ) -> Self {
        self.intent_classifier = Some(crate::IntentClassifier::with_policy(policy));
        self
    }

    pub(super) fn intent_classifier(&self, config: &Config) -> crate::IntentClassifier {
        if let Some(classifier) = &self.intent_classifier {
            return classifier.clone();
        }
        let rules = config
            .intent_router
            .as_ref()
            .filter(|router| !super::uses_static_tool_scope(config) || router.lexical_hints)
            .map(|router| router.intent_rules.as_slice())
            .unwrap_or_default();
        crate::IntentClassifier::with_extra_rules(rules)
    }

    /// Execute calls admitted by the runtime, including Ghost provider operations.
    /// Registry-backed calls additionally retain their registry validation.
    pub fn with_tool_executor(mut self, executor: ToolExecutorHandle) -> Self {
        self.tool_executor = executor;
        self
    }

    /// Explicit backend for restricted fork/typed tool execution.
    pub fn with_fork_tool_executor(mut self, executor: ForkToolExecutorHandle) -> Self {
        Arc::make_mut(&mut self.backends).fork_tool_executor = executor;
        self
    }

    /// Bind one log backend for this runtime family, including observed child calls.
    pub fn with_session_event_log_factory(mut self, factory: SessionEventLogFactory) -> Self {
        Arc::make_mut(&mut self.backends).session_event_log = factory;
        self
    }

    pub fn with_channel_contacts_factory(mut self, factory: ChannelContactsFactory) -> Self {
        Arc::make_mut(&mut self.backends).channel_contacts = factory;
        self
    }

    /// Select providers explicitly; an empty selection never falls back to local memory.
    pub fn with_ghost_memory_provider_factory(
        mut self,
        factory: GhostMemoryProviderFactory,
    ) -> Self {
        Arc::make_mut(&mut self.backends).ghost_memory_provider = factory;
        self
    }

    pub(crate) fn session_event_log(&self, paths: &Paths) -> SessionEventLogHandle {
        (self.backends.session_event_log)(paths)
    }

    pub(crate) fn channel_contacts(&self, paths: &Paths) -> ChannelContactsHandle {
        (self.backends.channel_contacts)(paths)
    }

    pub(crate) fn ghost_memory_provider(
        &self,
        paths: &Paths,
        config: &Config,
    ) -> blockcell_core::Result<Option<Arc<GhostMemoryProviderManager>>> {
        (self.backends.ghost_memory_provider)(paths, config, self.backends.knowledge_index.clone())
    }

    pub(crate) fn tool_executor(&self) -> ToolExecutorHandle {
        self.tool_executor.clone()
    }

    pub(crate) fn fork_tool_executor(&self) -> ForkToolExecutorHandle {
        self.backends.fork_tool_executor.clone()
    }

    pub(crate) fn session_store(&self, paths: &Paths) -> SessionStoreHandle {
        (self.session_store)(paths)
    }

    pub(crate) fn audit_sink(&self, paths: &Paths) -> AuditSinkHandle {
        (self.audit_sink)(paths)
    }

    pub(crate) fn audit_sink_factory(&self) -> AuditSinkFactory {
        self.audit_sink.clone()
    }

    pub fn with_knowledge_sources(mut self, sources: blockcell_knowledge::SourceRegistry) -> Self {
        self.sources = sources;
        self
    }

    pub fn with_memory_engine(
        mut self,
        engine: Arc<dyn blockcell_memory::engine::MemoryEngine>,
    ) -> Self {
        Arc::make_mut(&mut self.backends).memory_engine = engine;
        self
    }

    pub(super) fn memory_engine(&self) -> &dyn blockcell_memory::engine::MemoryEngine {
        self.backends.memory_engine.as_ref()
    }

    pub(crate) fn context_builder(
        &self,
        paths: &Paths,
        config: &Config,
        allow_graph: bool,
    ) -> blockcell_core::Result<ContextBuilder> {
        let plan = self
            .sources
            .select(&config.memory.knowledge_system.source_ids())?;
        let mut builder = (self.context_builder)(paths, config)?
            .with_tool_runtime(self.tool_runtime())
            .with_file_memory_access_factory(self.backends.file_memory_access.clone())
            .with_toggle_settings(self.toggle_settings(paths))
            .with_host_resources(self.host_resources(paths, config));
        builder.set_knowledge_index_factory(self.backends.knowledge_index.clone());
        builder.set_retrieval(
            plan,
            allow_graph.then(|| self.backends.knowledge_graph.clone()),
        );
        Ok(builder)
    }

    pub(crate) fn ghost_ledger_factory(&self) -> &GhostLedgerFactory {
        &self.backends.ghost_ledger
    }

    pub fn ghost_ledger(
        &self,
        paths: &Paths,
    ) -> blockcell_core::Result<blockcell_runtime_api::ghost_ledger::GhostLedgerHandle> {
        (self.backends.ghost_ledger)(paths)
    }

    pub fn with_knowledge_index_factory(mut self, factory: KnowledgeIndexFactory) -> Self {
        Arc::make_mut(&mut self.backends).knowledge_index = factory;
        self
    }

    pub fn knowledge_index(
        &self,
        paths: &Paths,
    ) -> blockcell_core::Result<blockcell_runtime_api::knowledge_index::KnowledgeIndexHandle> {
        (self.backends.knowledge_index)(paths)
    }

    pub fn with_canonical_memory_file_store_factory(
        mut self,
        factory: CanonicalMemoryFileStoreFactory,
    ) -> Self {
        Arc::make_mut(&mut self.backends).canonical_memory_file_store = factory;
        self
    }
    pub fn with_review_memory_file_store_factory(
        mut self,
        factory: ReviewMemoryFileStoreFactory,
    ) -> Self {
        Arc::make_mut(&mut self.backends).review_memory_file_store = factory;
        self
    }
    pub fn with_skill_file_store_factory(mut self, factory: SkillFileStoreFactory) -> Self {
        Arc::make_mut(&mut self.backends).skill_file_store = factory;
        self
    }
    pub fn with_file_memory_access_factory(mut self, factory: FileMemoryAccessFactory) -> Self {
        Arc::make_mut(&mut self.backends).file_memory_access = factory;
        self
    }

    pub fn file_memory_access(
        &self,
        paths: &Paths,
    ) -> blockcell_core::Result<blockcell_runtime_api::file_memory::FileMemoryAccessHandle> {
        (self.backends.file_memory_access)(paths, self.backends.knowledge_index.clone())
    }

    pub fn canonical_memory_file_store(
        &self,
        paths: &Paths,
        guard: Arc<blockcell_runtime_api::write_guard::WriteGuard>,
    ) -> blockcell_core::Result<blockcell_runtime_api::MemoryFileStoreHandle> {
        (self.backends.canonical_memory_file_store)(
            paths,
            self.backends.knowledge_index.clone(),
            guard,
        )
    }

    pub fn review_memory_file_store(
        &self,
        paths: &Paths,
        session_key: Option<&str>,
        write_enabled: bool,
        guard: Option<Arc<blockcell_runtime_api::write_guard::WriteGuard>>,
    ) -> blockcell_core::Result<blockcell_runtime_api::MemoryFileStoreHandle> {
        (self.backends.review_memory_file_store)(
            paths,
            session_key,
            write_enabled,
            self.backends.knowledge_index.clone(),
            guard,
        )
    }

    pub fn skill_file_store(
        &self,
        paths: &Paths,
        catalog: Option<blockcell_runtime_api::skills::SkillCatalogHandle>,
        guard: Option<Arc<blockcell_runtime_api::write_guard::WriteGuard>>,
    ) -> blockcell_core::Result<blockcell_runtime_api::SkillFileStoreHandle> {
        (self.backends.skill_file_store)(paths, catalog, guard)
    }

    pub fn tool_runtime(&self) -> blockcell_tool_api::ToolRuntimeHandle {
        self.backends.tool_runtime.clone()
    }

    pub fn checkpoint_store(&self, paths: &Paths) -> blockcell_core::Result<CheckpointStoreHandle> {
        (self.backends.checkpoint_store)(paths)
    }

    pub fn with_checkpoint_store_factory(mut self, factory: CheckpointStoreFactory) -> Self {
        Arc::make_mut(&mut self.backends).checkpoint_store = factory;
        self
    }

    pub fn system_event_store(
        &self,
        paths: &Paths,
    ) -> blockcell_core::Result<SystemEventStoreHandle> {
        (self.backends.system_event_store)(paths)
    }

    pub fn with_system_event_store_factory(mut self, factory: SystemEventStoreFactory) -> Self {
        Arc::make_mut(&mut self.backends).system_event_store = factory;
        self
    }

    pub fn tool_results(&self, paths: &Paths) -> blockcell_core::Result<ToolResultStoreHandle> {
        (self.backends.tool_results)(paths)
    }

    pub fn with_tool_results_factory(mut self, factory: ToolResultStoreFactory) -> Self {
        Arc::make_mut(&mut self.backends).tool_results = factory;
        self
    }

    pub fn summary_queue_persistence(
        &self,
        paths: &Paths,
    ) -> blockcell_core::Result<SummaryQueuePersistenceHandle> {
        (self.backends.summary_queue_persistence)(paths)
    }

    pub fn with_summary_queue_persistence_factory(
        mut self,
        factory: SummaryQueuePersistenceFactory,
    ) -> Self {
        Arc::make_mut(&mut self.backends).summary_queue_persistence = factory;
        self
    }

    pub fn memory_io(&self, paths: &Paths) -> blockcell_core::Result<MemoryIoHandle> {
        (self.backends.memory_io)(paths)
    }

    pub fn with_memory_io_factory(mut self, factory: MemoryIoFactory) -> Self {
        Arc::make_mut(&mut self.backends).memory_io = factory;
        self
    }

    pub fn dream_state(&self, paths: &Paths) -> DreamStateHandle {
        (self.backends.dream_state)(paths)
    }

    pub fn with_dream_state_factory(mut self, factory: DreamStateFactory) -> Self {
        Arc::make_mut(&mut self.backends).dream_state = factory;
        self
    }

    pub fn agent_definition_catalog(
        &self,
        paths: &Paths,
    ) -> blockcell_core::Result<AgentDefinitionCatalogHandle> {
        (self.backends.agent_definition_catalog)(paths)
    }

    pub fn with_agent_definition_catalog_factory(
        mut self,
        factory: AgentDefinitionCatalogFactory,
    ) -> Self {
        Arc::make_mut(&mut self.backends).agent_definition_catalog = factory;
        self
    }

    pub fn toggle_settings(&self, paths: &Paths) -> ToggleSettingsHandle {
        (self.backends.toggle_settings)(paths)
    }

    pub fn with_toggle_settings_factory(mut self, factory: ToggleSettingsFactory) -> Self {
        Arc::make_mut(&mut self.backends).toggle_settings = factory;
        self
    }

    pub fn host_resources(&self, paths: &Paths, config: &Config) -> HostResourcesHandle {
        (self.backends.host_resources)(paths, config)
    }

    pub fn with_host_resources_factory(mut self, factory: HostResourcesFactory) -> Self {
        Arc::make_mut(&mut self.backends).host_resources = factory;
        self
    }

    pub fn hook_manager(&self, paths: &Paths) -> crate::hooks::HookManager {
        (self.backends.hook_manager)(paths)
    }

    pub fn with_hook_manager_factory(mut self, factory: HookManagerFactory) -> Self {
        Arc::make_mut(&mut self.backends).hook_manager = factory;
        self
    }

    pub fn tool_file_observation(
        &self,
    ) -> blockcell_tool_api::file_observation::ToolFileObservationHandle {
        self.backends.tool_file_observation.clone()
    }

    pub fn with_tool_file_observation(
        mut self,
        observation: blockcell_tool_api::file_observation::ToolFileObservationHandle,
    ) -> Self {
        Arc::make_mut(&mut self.backends).tool_file_observation = observation;
        self
    }

    pub fn workspace_isolation(
        &self,
    ) -> blockcell_runtime_api::workspace_isolation::WorkspaceIsolationHandle {
        self.backends.workspace_isolation.clone()
    }

    pub fn with_workspace_isolation(
        mut self,
        isolation: blockcell_runtime_api::workspace_isolation::WorkspaceIsolationHandle,
    ) -> Self {
        Arc::make_mut(&mut self.backends).workspace_isolation = isolation;
        self
    }

    pub fn task_record_store(
        &self,
        paths: &Paths,
    ) -> blockcell_core::Result<TaskRecordStoreHandle> {
        (self.backends.task_record_store)(paths)
    }

    pub fn with_task_record_store_factory(mut self, factory: TaskRecordStoreFactory) -> Self {
        Arc::make_mut(&mut self.backends).task_record_store = factory;
        self
    }

    /// Unit-test fixture only. Production assembly lives in blockcell-host-services.
    #[cfg(test)]
    pub fn local_filesystem() -> Self {
        Self::new(
            Arc::new(|paths| Arc::new(blockcell_storage::SessionStore::new(paths.clone()))),
            Arc::new(local_audit_sink),
            Arc::new(|paths, config| Ok(ContextBuilder::new(paths.clone(), config.clone()))),
            AgentServiceBackends::local_filesystem(),
        )
    }
}

/// Compatibility backend for standalone runtimes and observed forks.
#[cfg(test)]
pub(crate) fn local_audit_sink(paths: &Paths) -> AuditSinkHandle {
    Arc::new(std::sync::Mutex::new(Box::new(
        blockcell_storage::AuditLogger::new(paths.clone()),
    )))
}

/// Local JSONL compatibility backend for callers without an explicit event log.
#[cfg(test)]
pub(crate) fn local_session_event_log(paths: &Paths) -> SessionEventLogHandle {
    Arc::new(blockcell_storage::JsonlSessionEventLog::new(paths.clone()))
}

#[test]
fn source_selection_is_validated_before_context_assembly() {
    let root = tempfile::tempdir().unwrap();
    let paths = Paths::with_base(root.path().to_owned());
    let mut config = Config::default();
    config.memory.knowledge_system.sources = Some(vec!["missing-source".into()]);
    let services = AgentServices::local_filesystem();
    assert!(matches!(
        services.context_builder(&paths, &config, false),
        Err(blockcell_core::Error::Config(_))
    ));
    assert!(!paths.knowledge_index_db().exists());
}

#[test]
fn ghost_and_review_prefetch_use_only_the_selected_index() {
    use blockcell_learning::review_services::ReviewServices;
    use std::sync::atomic::{AtomicUsize, Ordering};

    let root = tempfile::tempdir().unwrap();
    let paths = Paths::with_base(root.path().to_owned());
    paths.ensure_dirs().unwrap();
    let mut config = Config::default();
    config.agents.ghost.learning.recall_enabled = Some(true);
    let calls = Arc::new(AtomicUsize::new(0));
    let observed = calls.clone();
    let services =
        AgentServices::local_filesystem().with_knowledge_index_factory(Arc::new(move |_| {
            observed.fetch_add(1, Ordering::SeqCst);
            Err(blockcell_core::Error::Storage(
                "selected index unavailable".into(),
            ))
        }));
    let review =
        services.review_services(blockcell_tool_api::ToolCatalog::bind(()), Arc::default());
    let foreground = services
        .ghost_memory_provider(&paths, &config)
        .unwrap()
        .unwrap();
    let background = review
        .ghost_memory_provider(&paths, &config)
        .unwrap()
        .unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    for (count, manager) in [foreground, background].into_iter().enumerate() {
        assert!(manager
            .prefetch_all("project details", "session", 3)
            .is_empty());
        assert_eq!(calls.load(Ordering::SeqCst), count + 1);
        assert!(!paths.knowledge_index_db().exists());
    }
}

#[cfg(test)]
impl AgentServiceBackends {
    pub fn local_filesystem() -> Self {
        Self {
            checkpoint_store: Arc::new(|paths| {
                Ok(Arc::new(
                    blockcell_storage::checkpoint::CheckpointManager::new(&paths.workspace()),
                ))
            }),
            system_event_store: Arc::new(|paths| {
                Ok(Arc::new(blockcell_storage::system_event_store::PersistentSystemEventStore::with_persistence(
                    paths.workspace().join(".system_events.json"),
                )?))
            }),
            tool_results: Arc::new(|paths| {
                Ok(Arc::new(
                    blockcell_storage::tool_results::LocalToolResultStore::new(paths.workspace()),
                ))
            }),
            summary_queue_persistence: Arc::new(|paths| {
                Ok(Arc::new(
                    blockcell_storage::summary_queue::JsonSummaryQueuePersistence::new(
                        paths.workspace().join(".system_summary_queue.json"),
                    ),
                ))
            }),
            memory_io: Arc::new(|paths| {
                Ok(Arc::new(
                    blockcell_storage::memory_io::LocalMemoryIo::from_paths(paths),
                ))
            }),
            dream_state: Arc::new(|paths| {
                Arc::new(blockcell_storage::dream_state::LocalDreamState::new(
                    paths.base.clone(),
                ))
            }),
            agent_definition_catalog: Arc::new(|paths| {
                let workspace = paths.workspace();
                Ok(Arc::new(
                    blockcell_skills::agent_catalog::LocalAgentDefinitionCatalog::new(
                        &paths.base,
                        Some(&workspace),
                        Some(&workspace),
                    ),
                ))
            }),
            toggle_settings: Arc::new(|paths| {
                Arc::new(blockcell_storage::toggle_settings::JsonToggleSettings::new(
                    paths.toggles_file(),
                ))
            }),
            host_resources: Arc::new(|paths, config| {
                Arc::new(blockcell_host_services::resources::LocalHostResources::new(
                    paths.clone(),
                    config.clone(),
                ))
            }),
            hook_manager: Arc::new(|paths| {
                crate::hooks::HookManager::load(&paths.base.join("hooks.yaml"))
            }),
            tool_file_observation: Arc::new(
                blockcell_tools::file_observation::LocalToolFileObservation,
            ),
            workspace_isolation: Arc::new(
                blockcell_tools::workspace_isolation::GitWorkspaceIsolation,
            ),
            task_record_store: Arc::new(|paths| {
                Ok(Arc::new(
                    blockcell_storage::task_record::LocalTaskRecordStore::from_paths(paths),
                ))
            }),
            file_memory_access: Arc::new(|paths, factory| {
                Ok(Arc::new(
                    blockcell_storage::file_memory_access::LocalFileMemoryAccess::new(
                        paths.clone(),
                        factory,
                    ),
                ))
            }),
            canonical_memory_file_store: Arc::new(|paths, factory, guard| {
                let mut store = blockcell_storage::memory_file_store::MemoryFileStore::open(paths)?;
                let index = factory(paths)?;
                index.rebuild_from_files(paths)?;
                store.set_knowledge_index(index, "USER.md", "memory/MEMORY.md");
                store.set_write_guard(guard);
                Ok(Arc::new(store))
            }),
            review_memory_file_store: Arc::new(|paths, key, write, factory, guard| {
                let mut store = blockcell_storage::memory_file_store::MemoryFileStoreRouter::open_with_index_factory(paths, key, write, factory.as_ref())?;
                if let Some(guard) = guard {
                    store.set_write_guard(guard);
                }
                Ok(Arc::new(store))
            }),
            skill_file_store: Arc::new(|paths, catalog, guard| {
                let mut store = blockcell_storage::skill_file_store::SkillFileStore::open(paths)?;
                store.set_skill_catalog(catalog);
                if let Some(guard) = guard {
                    store.set_write_guard(guard);
                }
                Ok(Arc::new(store))
            }),
            tool_runtime: Arc::new(blockcell_tools::runtime_adapter::LocalToolRuntime),
            fork_tool_executor: Arc::new(blockcell_tools::fork_executor::LocalForkToolExecutor),
            session_event_log: Arc::new(local_session_event_log),
            channel_contacts: Arc::new(|paths| {
                Arc::new(blockcell_storage::ChannelContacts::new(paths.clone()))
            }),
            ghost_memory_provider: Arc::new(|paths, config, index_factory| {
                if !config.ghost_memory_provider_enabled() {
                    return Ok(None);
                }
                Ok(Some(Arc::new(GhostMemoryProviderManager::new().with_provider(Arc::new(blockcell_storage::local_ghost_memory_provider::LocalFileGhostMemoryProvider::new(paths.clone(), index_factory))))))
            }),
            ghost_ledger: Arc::new(|paths| {
                Ok(Arc::new(blockcell_storage::GhostLedger::open(
                    &paths.ghost_ledger_db(),
                )?))
            }),
            knowledge_index: Arc::new(|paths| {
                Ok(Arc::new(blockcell_storage::KnowledgeIndex::open(
                    &paths.knowledge_index_db(),
                )?))
            }),
            knowledge_graph: Arc::new(blockcell_storage::knowledge_graph::open_default),
            memory_engine: Arc::new(blockcell_memory::engine::LayeredMemoryEngine),
        }
    }
}
