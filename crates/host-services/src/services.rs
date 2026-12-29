//! Local implementations selected explicitly by the executable host.
use blockcell_agent::runtime::services::{AgentServiceBackends, GhostMemoryProviderFactory};
use blockcell_agent::{AgentRuntime, AgentServices, ContextBuilder};
use blockcell_core::{Config, Paths, Result};
use blockcell_model_api::ProviderPool;
use blockcell_runtime_api::audit::AuditSinkHandle;
use blockcell_runtime_api::file_memory::FileMemoryAccessHandle;
use blockcell_runtime_api::fork_tools::ForkToolExecutorHandle;
use blockcell_runtime_api::knowledge_index::KnowledgeIndexFactory;
use blockcell_runtime_api::session_event::SessionEventLogHandle;
use blockcell_runtime_api::skills::SkillCatalogHandle;
use blockcell_runtime_api::write_guard::WriteGuard;
use blockcell_runtime_api::{MemoryFileStoreHandle, SkillFileStoreHandle};
use blockcell_tools::ToolRegistry;
use std::sync::Arc;

/// Keep the learning gate before the business constructor. An explicit absent
/// result from an enabled factory remains absent, without a local fallback.
pub fn optional_ghost_memory_provider_factory(
    create: GhostMemoryProviderFactory,
) -> GhostMemoryProviderFactory {
    Arc::new(move |paths, config, index_factory| {
        if !config.ghost_memory_provider_enabled() {
            return Ok(None);
        }
        create(paths, config, index_factory)
    })
}

/// Host-selected fork backend; this does not grant tool permissions.
pub fn fork_tool_executor() -> ForkToolExecutorHandle {
    Arc::new(blockcell_tools::fork_executor::LocalForkToolExecutor)
}

/// Each observed fork needs an independent audit logger with its own session
/// binding and hash recovery state. Do not share one sink across invocations.
pub fn audit_sink(paths: &Paths) -> AuditSinkHandle {
    Arc::new(std::sync::Mutex::new(Box::new(
        blockcell_storage::AuditLogger::new(paths.clone()),
    )))
}

/// Select the local event backend explicitly for standalone observed forks.
pub fn session_event_log(paths: &Paths) -> SessionEventLogHandle {
    Arc::new(blockcell_storage::JsonlSessionEventLog::new(paths.clone()))
}

/// Explicit local task records for a host-owned shared TaskManager. No IO runs
/// until the manager's persistence or restore operation uses this handle.
pub fn task_record_store(
    paths: &Paths,
) -> blockcell_runtime_api::task_record::TaskRecordStoreHandle {
    Arc::new(blockcell_storage::task_record::LocalTaskRecordStore::from_paths(paths))
}

/// Bind spill writes and recall reads to the same explicit host workspace.
pub fn tool_result_store(
    paths: &Paths,
) -> blockcell_runtime_api::tool_results::ToolResultStoreHandle {
    Arc::new(blockcell_storage::tool_results::LocalToolResultStore::new(
        paths.workspace(),
    ))
}

/// Build the legacy local skill context using the original loading policy.
/// The skill implementation bridge is supplied by the host, never the runtime.
pub fn context_builder(paths: &Paths, config: &Config) -> Result<ContextBuilder> {
    crate::skills::context_builder(paths, config)
}

pub(crate) fn local_knowledge_index(
    paths: &Paths,
) -> Result<blockcell_runtime_api::knowledge_index::KnowledgeIndexHandle> {
    Ok(Arc::new(blockcell_storage::KnowledgeIndex::open(
        &paths.knowledge_index_db(),
    )?))
}

fn local_ghost_memory_provider_factory() -> GhostMemoryProviderFactory {
    optional_ghost_memory_provider_factory(Arc::new(|paths, _config, index_factory| {
        Ok(Some(Arc::new(
            blockcell_memory::ghost_memory_provider::GhostMemoryProviderManager::new()
                .with_provider(Arc::new(
                blockcell_storage::local_ghost_memory_provider::LocalFileGhostMemoryProvider::new(
                    paths.clone(),
                    index_factory,
                ),
            )),
        )))
    }))
}

fn canonical_memory_file_store(
    paths: &Paths,
    index_factory: KnowledgeIndexFactory,
    guard: Arc<WriteGuard>,
) -> Result<MemoryFileStoreHandle> {
    let mut store = blockcell_storage::memory_file_store::MemoryFileStore::open(paths)?;
    let index = index_factory(paths)?;
    index.rebuild_from_files(paths)?;
    store.set_knowledge_index(index, "USER.md", "memory/MEMORY.md");
    store.set_write_guard(guard);
    Ok(Arc::new(store))
}

fn review_memory_file_store(
    paths: &Paths,
    session_key: Option<&str>,
    write_enabled: bool,
    index_factory: KnowledgeIndexFactory,
    guard: Option<Arc<WriteGuard>>,
) -> Result<MemoryFileStoreHandle> {
    let mut store =
        blockcell_storage::memory_file_store::MemoryFileStoreRouter::open_with_index_factory(
            paths,
            session_key,
            write_enabled,
            index_factory.as_ref(),
        )?;
    if let Some(guard) = guard {
        store.set_write_guard(guard);
    }
    Ok(Arc::new(store))
}

fn skill_file_store(
    paths: &Paths,
    catalog: Option<SkillCatalogHandle>,
    guard: Option<Arc<WriteGuard>>,
) -> Result<SkillFileStoreHandle> {
    let mut store = blockcell_storage::skill_file_store::SkillFileStore::open(paths)?;
    store.set_skill_catalog(catalog);
    if let Some(guard) = guard {
        store.set_write_guard(guard);
    }
    Ok(Arc::new(store))
}

pub(crate) fn file_memory_access(
    paths: &Paths,
    index_factory: KnowledgeIndexFactory,
) -> Result<FileMemoryAccessHandle> {
    Ok(Arc::new(
        blockcell_storage::file_memory_access::LocalFileMemoryAccess::new(
            paths.clone(),
            index_factory,
        ),
    ))
}

/// Assemble all required backends. Factories receive the runtime's resolved
/// Agent paths; audit loggers and Ghost managers remain independently owned.
pub fn local_filesystem_services() -> AgentServices {
    AgentServices::new(
        Arc::new(|paths| Arc::new(blockcell_storage::SessionStore::new(paths.clone()))),
        Arc::new(audit_sink),
        Arc::new(context_builder),
        AgentServiceBackends {
            tool_runtime: Arc::new(blockcell_tools::runtime_adapter::LocalToolRuntime),
            fork_tool_executor: fork_tool_executor(),
            session_event_log: Arc::new(session_event_log),
            channel_contacts: Arc::new(|paths| {
                Arc::new(blockcell_storage::ChannelContacts::new(paths.clone()))
            }),
            ghost_memory_provider: local_ghost_memory_provider_factory(),
            ghost_ledger: Arc::new(|paths| {
                Ok(Arc::new(blockcell_storage::GhostLedger::open(
                    &paths.ghost_ledger_db(),
                )?))
            }),
            knowledge_index: Arc::new(local_knowledge_index),
            knowledge_graph: Arc::new(blockcell_storage::knowledge_graph::open_default),
            memory_engine: Arc::new(blockcell_memory::engine::LayeredMemoryEngine),
            canonical_memory_file_store: Arc::new(canonical_memory_file_store),
            review_memory_file_store: Arc::new(review_memory_file_store),
            skill_file_store: Arc::new(skill_file_store),
            file_memory_access: Arc::new(file_memory_access),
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
            tool_results: Arc::new(|paths| Ok(tool_result_store(paths))),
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
                Arc::new(blockcell_storage::toggle_settings::JsonToggleSettings::for_paths(paths))
            }),
            host_resources: Arc::new(|paths, config| {
                Arc::new(crate::resources::LocalHostResources::new(
                    paths.clone(),
                    config.clone(),
                ))
            }),
            hook_manager: Arc::new(crate::resources::hook_manager),
            tool_file_observation: Arc::new(
                blockcell_tools::file_observation::LocalToolFileObservation,
            ),
            workspace_isolation: Arc::new(
                blockcell_tools::workspace_isolation::GitWorkspaceIsolation,
            ),
            task_record_store: Arc::new(|paths| Ok(task_record_store(paths))),
        },
    )
}

/// Standalone compatibility assembly lives at the host boundary. This does not
/// resolve plugin selection or synthesize an Agent identity for the caller.
pub fn new_runtime(
    config: Config,
    paths: Paths,
    provider_pool: Arc<ProviderPool>,
    registry: ToolRegistry,
) -> Result<AgentRuntime> {
    AgentRuntime::with_services(
        config,
        paths,
        provider_pool,
        registry,
        local_filesystem_services(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use blockcell_runtime_api::ghost_memory::GhostMemoryProvider;
    use blockcell_storage::local_ghost_memory_provider::LocalFileGhostMemoryProvider;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn default_system_event_factory_preserves_corrupt_file_error_without_fallback() {
        let directory = tempfile::tempdir().unwrap();
        let paths = Paths::with_base(directory.path().to_owned());
        paths.ensure_dirs().unwrap();
        let event_file = paths.workspace().join(".system_events.json");
        let corrupt = b"not system event JSON";
        std::fs::write(&event_file, corrupt).unwrap();

        let Err(error) = local_filesystem_services().system_event_store(&paths) else {
            panic!("a corrupt persistent event store must not become an in-memory store");
        };
        assert!(matches!(error, blockcell_core::Error::Io(ref error)
            if error.kind() == std::io::ErrorKind::InvalidData));
        assert_eq!(std::fs::read(&event_file).unwrap(), corrupt);
    }

    #[tokio::test]
    async fn runtime_preserves_custom_system_event_factory_error_without_default_fallback() {
        let directory = tempfile::tempdir().unwrap();
        let paths = Paths::with_base(directory.path().to_owned());
        paths.ensure_dirs().unwrap();
        let calls = Arc::new(AtomicUsize::new(0));
        let observed = calls.clone();
        let services =
            local_filesystem_services().with_system_event_store_factory(Arc::new(move |_| {
                observed.fetch_add(1, Ordering::SeqCst);
                Err(blockcell_core::Error::Storage(
                    "selected event factory failed".into(),
                ))
            }));
        let Err(error) = AgentRuntime::with_services(
            Config::default(),
            paths.clone(),
            ProviderPool::from_entries(Vec::new()),
            ToolRegistry::new(),
            services,
        ) else {
            panic!("runtime must propagate its selected event factory error");
        };
        assert!(matches!(error, blockcell_core::Error::Storage(ref message)
            if message == "selected event factory failed"));
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert!(!paths.workspace().join(".system_events.json").exists());
    }

    #[test]
    fn host_ghost_prefetch_does_not_fall_back_to_a_local_index() {
        let directory = tempfile::tempdir().unwrap();
        let paths = Paths::with_base(directory.path().to_owned());
        let calls = Arc::new(AtomicUsize::new(0));
        let observed = calls.clone();
        let selected: KnowledgeIndexFactory = Arc::new(move |_| {
            observed.fetch_add(1, Ordering::SeqCst);
            Err(blockcell_core::Error::Storage("index unavailable".into()))
        });
        let mut config = Config::default();
        config.agents.ghost.learning.recall_enabled = Some(true);
        let manager = local_ghost_memory_provider_factory()(&paths, &config, selected)
            .unwrap()
            .unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        assert!(manager
            .prefetch_all("project details", "session", 3)
            .is_empty());
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert!(!paths.knowledge_index_db().exists());
    }

    #[test]
    fn corrupt_knowledge_index_does_not_block_host_ghost_construction_or_initialize() {
        let directory = tempfile::tempdir().unwrap();
        let paths = Paths::with_base(directory.path().to_owned());
        let database = paths.knowledge_index_db();
        std::fs::create_dir_all(database.parent().unwrap()).unwrap();
        let corrupt = b"not a sqlite database";
        std::fs::write(&database, corrupt).unwrap();
        let mut config = Config::default();
        config.memory.learning_system.enabled = Some(true);

        let manager =
            local_ghost_memory_provider_factory()(&paths, &config, Arc::new(local_knowledge_index))
                .expect("Ghost construction must defer opening the knowledge index")
                .expect("enabled learning must retain the local provider");
        assert_eq!(manager.provider_count(), 1);
        manager.initialize_all("session", "agent");
        assert_eq!(std::fs::read(&database).unwrap(), corrupt);
        assert!(blockcell_storage::KnowledgeIndex::open(&database).is_err());
    }

    #[test]
    fn local_ghost_defers_index_factory_until_prefetch_and_preserves_storage_error() {
        let directory = tempfile::tempdir().unwrap();
        let paths = Paths::with_base(directory.path().to_owned());
        let database = paths.knowledge_index_db();
        std::fs::create_dir_all(database.parent().unwrap()).unwrap();
        let corrupt = b"not a sqlite database";
        std::fs::write(&database, corrupt).unwrap();
        let opens = Arc::new(AtomicUsize::new(0));
        let observed = opens.clone();
        let index_factory: KnowledgeIndexFactory = Arc::new(move |paths| {
            observed.fetch_add(1, Ordering::SeqCst);
            Ok(Arc::new(blockcell_storage::KnowledgeIndex::open(
                &paths.knowledge_index_db(),
            )?))
        });
        let provider = LocalFileGhostMemoryProvider::new(paths, index_factory);
        assert_eq!(opens.load(Ordering::SeqCst), 0);
        provider.initialize("session", "agent").unwrap();
        assert_eq!(opens.load(Ordering::SeqCst), 0);

        let error = provider
            .prefetch("remember project", "session", 3)
            .unwrap_err();
        assert_eq!(opens.load(Ordering::SeqCst), 1);
        assert!(matches!(&error, blockcell_core::Error::Storage(_)));
        let original = blockcell_storage::KnowledgeIndex::open(&database).unwrap_err();
        assert_eq!(error.to_string(), original.to_string());
        assert_eq!(std::fs::read(&database).unwrap(), corrupt);
    }
}
