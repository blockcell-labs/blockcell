use blockcell_core::Paths;
use blockcell_memory::auto_memory::{ExtractionCursor, MemoryType};
use blockcell_memory::memory_system::{MemorySystem, MemorySystemConfig};
use blockcell_memory::response_cache::{build_large_tool_result_message, persist_tool_result};
use blockcell_runtime_api::file_memory::MemoryFileTarget;
use blockcell_runtime_api::write_guard::{WriteGuard, WriteTarget};
use blockcell_runtime_api::MemoryFileStoreOps;
use blockcell_storage::memory_file_store::{MemoryFileStore, MemoryFileStoreRouter};
use std::path::PathBuf;
use std::sync::Arc;

fn local_memory_system(
    config: MemorySystemConfig,
    workspace_dir: PathBuf,
    config_dir: PathBuf,
    session_id: String,
) -> MemorySystem {
    let memory_io = std::sync::Arc::new(blockcell_storage::memory_io::LocalMemoryIo::new(
        workspace_dir.clone(),
        config_dir.clone(),
    ));
    MemorySystem::new(config, workspace_dir, config_dir, session_id, memory_io)
}

#[test]
fn scoped_file_memory_respects_shared_guard_and_reopens_without_cross_session_write() {
    let dir = tempfile::tempdir().unwrap();
    let paths = Paths::with_base(dir.path().to_path_buf());
    let guard = Arc::new(WriteGuard::new(dir.path().to_path_buf()));
    let mut store = MemoryFileStore::open_for_session(&paths, "cli:a").unwrap();
    store.set_write_guard(guard.clone());
    let held = guard.acquire(WriteTarget::MemoryMd).unwrap();
    assert!(store.add(MemoryFileTarget::Memory, "blocked note").is_err());
    assert!(store.load_snapshot().unwrap().memory_block.is_none());
    drop(held);
    store
        .add(MemoryFileTarget::Memory, "canary rollback note")
        .unwrap();
    drop(store);
    let snapshot = MemoryFileStore::open_for_session(&paths, "cli:a")
        .unwrap()
        .load_snapshot()
        .unwrap();
    assert!(snapshot
        .memory_block
        .unwrap()
        .contains("canary rollback note"));
    assert!(MemoryFileStore::open_for_session(&paths, "cli:b")
        .unwrap()
        .load_snapshot()
        .unwrap()
        .memory_block
        .is_none());
    let router = MemoryFileStoreRouter::open_with_index_factory(&paths, None, true, &|paths| {
        Ok(Arc::new(blockcell_storage::KnowledgeIndex::open(
            &paths.knowledge_index_db(),
        )?))
    })
    .unwrap();
    assert!(router
        .add_scoped_file_memory_json("session", "memory", "must fail")
        .is_err());
    assert!(router
        .add_file_memory_json("memory", "must also fail")
        .is_err());
    assert!(!paths.memory_md().exists());
}

#[tokio::test]
async fn extraction_state_and_cursor_reopen_at_last_completed_message() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = dir.path().join("workspace");
    let config_dir = dir.path().join("config");
    let create = || {
        local_memory_system(
            MemorySystemConfig::default(),
            workspace.clone(),
            config_dir.clone(),
            "cli:restart".into(),
        )
    };
    let mut system = create();
    system.initialize().await.unwrap();
    system.update_session_memory_state_with_id(Some("completed-message".into()), 17, 5400);
    system.save_session_memory_state_sync();
    let uuid = uuid::Uuid::new_v4();
    let mut cursor = ExtractionCursor::new(MemoryType::User);
    cursor.update(uuid, 18);
    system
        .cursor_manager_mut()
        .merge_and_save(cursor)
        .await
        .unwrap();
    drop(system);
    let mut restarted = create();
    restarted.initialize().await.unwrap();
    let state = restarted.session_memory_state();
    assert!(state.initialized);
    assert_eq!(
        state.last_memory_message_id.as_deref(),
        Some("completed-message")
    );
    assert_eq!(state.last_memory_message_index, Some(17));
    assert_eq!(state.tokens_at_last_extraction, 5400);
    let cursor = restarted.cursor_manager().get_cursor(MemoryType::User);
    assert_eq!(cursor.last_extracted_uuid, Some(uuid));
    assert_eq!(cursor.last_message_count, 18);
    assert!(!cursor.should_extract(18, 1));
    assert!(cursor.should_extract(19, 1));
}

#[tokio::test]
async fn reopened_journal_preserves_live_owner_and_cleans_only_stale_legacy_marker() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = dir.path().join("workspace");
    let config_dir = dir.path().join("config");
    let create = || {
        local_memory_system(
            MemorySystemConfig::default(),
            workspace.clone(),
            config_dir.clone(),
            "cli:journal".into(),
        )
    };
    let system = create();
    std::fs::create_dir_all(system.session_dir()).unwrap();
    let marker = system.session_dir().join(".extraction_pending");
    let journal = system.session_dir().join(".extraction_journal");
    std::fs::write(&marker, "1").unwrap();
    system.write_session_memory_journal(12);
    drop(system);
    let reopened = create();
    reopened.cleanup_orphaned_journals();
    assert!(marker.exists());
    assert!(journal.exists());
    // Legacy journal has no PID. Advance its recorded start well beyond 3x grace.
    std::fs::write(
        &journal,
        "{\"started_at\":\"2000-01-01T00:00:00Z\",\"message_count\":12}",
    )
    .unwrap();
    reopened.cleanup_orphaned_journals();
    assert!(!marker.exists());
    assert!(!journal.exists());
    // Cleanup allows a future extraction; it does not invent a completed cursor.
    assert!(!reopened.session_memory_state().initialized);
}

#[tokio::test]
async fn persisted_tool_output_keeps_raw_unicode_bytes_for_reused_call_ids() {
    let dir = tempfile::tempdir().unwrap();
    // macOS temp roots can use /var while canonical paths use /private/var.
    // Pass the same canonical workspace form used by production tool contexts.
    let workspace = dir.path().canonicalize().unwrap();
    let store = blockcell_storage::tool_results::LocalToolResultStore::new(workspace.clone());
    let raw = "原始工具结果\r\n\"quoted\"\t🦀\n".repeat(500);
    let first = persist_tool_result(&raw, "same-call", "cli:a", &store, 9)
        .await
        .unwrap();
    let second = persist_tool_result("replacement", "same-call", "cli:a", &store, 9)
        .await
        .unwrap();
    assert_ne!(first.filepath, second.filepath);
    assert_ne!(first.tool_ref, second.tool_ref);
    assert_eq!(std::fs::read(&first.filepath).unwrap(), raw.as_bytes());
    assert_eq!(std::fs::read(&second.filepath).unwrap(), b"replacement");
    assert_eq!(first.original_size_bytes, raw.len());
    let stub = build_large_tool_result_message(&first, 9);
    assert!(stub.contains(&first.tool_ref));
    assert!(!stub.contains(&second.tool_ref));
    assert!(stub.len() < raw.len());
}
