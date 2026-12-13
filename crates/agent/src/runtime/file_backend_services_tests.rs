//! Host-selected file backends must retain their roots, handles and shared guard.
use super::{AgentRuntime, AgentServices};
use crate::steering::SteeringChannel;
use blockcell_core::{Config, Error, Paths};
use blockcell_model_api::ProviderPool;
use blockcell_runtime_api::write_guard::{WriteGuard, WriteTarget};
use std::sync::{Arc, Mutex};

fn paths(root: &std::path::Path) -> Paths {
    let paths = Paths::with_base(root.to_path_buf());
    paths.ensure_dirs().unwrap();
    std::fs::create_dir_all(paths.managed_builtin_skills_dir()).unwrap();
    paths
}

fn runtime(paths: Paths, services: AgentServices) -> AgentRuntime {
    AgentRuntime::with_services(
        Config::default(),
        paths,
        ProviderPool::from_entries(Vec::new()),
        blockcell_tools::ToolRegistry::new(),
        services,
    )
    .unwrap()
}

#[test]
fn injected_file_backends_share_guard_and_survive_message_fork_without_reopening() {
    let root = tempfile::tempdir().unwrap();
    let runtime_paths = paths(&root.path().join("runtime"));
    let backend_paths = paths(&root.path().join("selected-backend"));
    let memory_root = backend_paths.clone();
    let skills_root = backend_paths.clone();
    let observed: Arc<Mutex<Vec<Arc<WriteGuard>>>> = Arc::new(Mutex::new(Vec::new()));
    let memory_observed = observed.clone();
    let skill_observed = observed.clone();
    let services = AgentServices::local_filesystem()
        .with_canonical_memory_file_store_factory(Arc::new(move |_, index_factory, guard| {
            memory_observed.lock().unwrap().push(guard.clone());
            let mut store =
                blockcell_storage::memory_file_store::MemoryFileStore::open(&memory_root)?;
            store.set_knowledge_index(index_factory(&memory_root)?, "USER.md", "memory/MEMORY.md");
            store.set_write_guard(guard);
            Ok(Arc::new(store))
        }))
        .with_skill_file_store_factory(Arc::new(move |_, catalog, guard| {
            let guard = guard.expect("runtime must supply its shared guard");
            skill_observed.lock().unwrap().push(guard.clone());
            let mut store =
                blockcell_storage::skill_file_store::SkillFileStore::open(&skills_root)?;
            store.set_skill_catalog(catalog);
            store.set_write_guard(guard);
            Ok(Arc::new(store))
        }));
    let mut parent = runtime(runtime_paths.clone(), services);
    parent.init_memory_file_store().unwrap();
    parent.init_skill_file_store().unwrap();
    let supplied = observed.lock().unwrap();
    assert_eq!(supplied.len(), 2);
    assert!(supplied
        .iter()
        .all(|guard| Arc::ptr_eq(guard, &parent.write_guard)));
    drop(supplied);

    let (steering, sender) = SteeringChannel::new(4);
    let child = parent.fork_for_message_task(steering, sender, parent.abort_token.child());
    assert_eq!(
        observed.lock().unwrap().len(),
        2,
        "message fork must reuse selected handles"
    );
    assert!(Arc::ptr_eq(
        parent.memory_file_store.as_ref().unwrap(),
        child.memory_file_store.as_ref().unwrap()
    ));
    assert!(Arc::ptr_eq(
        parent.skill_file_store.as_ref().unwrap(),
        child.skill_file_store.as_ref().unwrap()
    ));
    let memory = child.memory_file_store.as_ref().unwrap();
    let held = parent.write_guard.acquire(WriteTarget::MemoryMd).unwrap();
    assert!(memory
        .add_file_memory_json("memory", "selected backend marker")
        .is_err());
    drop(held);
    memory
        .add_file_memory_json("memory", "selected backend marker")
        .unwrap();
    assert!(std::fs::read_to_string(backend_paths.memory_md())
        .unwrap()
        .contains("selected backend marker"));
    assert!(!runtime_paths.memory_md().exists());

    let skills = child.skill_file_store.as_ref().unwrap();
    let held = parent
        .write_guard
        .acquire(WriteTarget::skill("injected_skill"))
        .unwrap();
    assert!(skills
        .create_skill_json(
            "injected_skill",
            "injected fixture",
            "# Safe fixture guidance"
        )
        .is_err());
    drop(held);
    skills
        .create_skill_json(
            "injected_skill",
            "injected fixture",
            "# Safe fixture guidance",
        )
        .unwrap();
    assert!(backend_paths
        .skills_dir()
        .join("injected_skill/SKILL.md")
        .is_file());
    assert!(!runtime_paths.skills_dir().join("injected_skill").exists());
}

#[test]
fn file_backend_factory_errors_propagate_without_constructing_local_stores() {
    let root = tempfile::tempdir().unwrap();
    let runtime_paths = paths(&root.path().join("runtime"));
    let services = AgentServices::local_filesystem()
        .with_canonical_memory_file_store_factory(Arc::new(|_, _, _| {
            Err(Error::Storage("selected memory backend failed".into()))
        }))
        .with_skill_file_store_factory(Arc::new(|_, _, _| {
            Err(Error::Skill("selected skill backend failed".into()))
        }));
    let mut runtime = runtime(runtime_paths.clone(), services);
    assert!(runtime
        .init_memory_file_store()
        .unwrap_err()
        .to_string()
        .contains("selected memory backend failed"));
    assert!(runtime
        .init_skill_file_store()
        .unwrap_err()
        .to_string()
        .contains("selected skill backend failed"));
    assert!(runtime.memory_file_store.is_none());
    assert!(runtime.skill_file_store.is_none());
    assert!(!runtime_paths.memory_md().exists());
    assert!(!runtime_paths.skills_dir().join(".snapshots").exists());
}

#[tokio::test]
async fn memory_injector_reads_selected_backend_instead_of_runtime_files() {
    let root = tempfile::tempdir().unwrap();
    let runtime_paths = paths(&root.path().join("runtime"));
    let backend_paths = paths(&root.path().join("selected-reader"));
    std::fs::write(runtime_paths.user_md(), "runtime-root decoy profile").unwrap();
    std::fs::write(backend_paths.user_md(), "selected reader profile marker").unwrap();
    let expected_request_root = runtime_paths.base.clone();
    let services = AgentServices::local_filesystem().with_file_memory_access_factory(Arc::new(
        move |requested, index_factory| {
            assert_eq!(requested.base, expected_request_root);
            Ok(Arc::new(
                blockcell_storage::file_memory_access::LocalFileMemoryAccess::new(
                    backend_paths.clone(),
                    index_factory,
                ),
            ))
        },
    ));
    let mut runtime = runtime(runtime_paths.clone(), services);
    runtime.init_memory_injector().await.unwrap();
    let content = runtime
        .context_builder
        .memory_injector()
        .unwrap()
        .get_memory(blockcell_runtime_api::file_memory::MemoryType::User)
        .unwrap();
    assert!(
        content.contains("selected reader profile marker"),
        "{content}"
    );
    assert!(!content.contains("runtime-root decoy"), "{content}");
    assert_eq!(
        std::fs::read_to_string(runtime_paths.user_md()).unwrap(),
        "runtime-root decoy profile"
    );
}
