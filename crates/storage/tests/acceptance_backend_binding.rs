//! A5: real backend reopen, selected-root identity, and physical error boundaries.
//! Runtime recovery decisions and best-effort callers are deliberately not emulated.
use blockcell_core::{session_file_stem, Paths};
use blockcell_runtime_api::{
    extraction_cursor::{CursorRecord, CursorSnapshot},
    file_memory::MemoryType,
    memory_io::{ExtractionJournal, ExtractionKey, MemoryIoOps, SessionMemoryProgress},
    task_record::{TaskInfo, TaskRecordStoreOps, TaskStatus},
    tool_results::ToolResultStoreOps,
};
use blockcell_storage::{
    memory_io::LocalMemoryIo, task_record::LocalTaskRecordStore, tool_results::LocalToolResultStore,
};
use serde_json::json;
use std::{collections::HashMap, fs};

fn task(id: &str, owner: &str) -> TaskInfo {
    serde_json::from_value(json!({
        "id": id,
        "label": "persisted task",
        "task_description": "original🦀\r\n",
        "status": "running",
        "created_at": "2026-12-11T00:00:00Z",
        "origin_channel": "telegram",
        "origin_chat_id": "same-chat",
        "origin_account_id": owner,
        "origin_session_key": format!("telegram:{owner}:same-chat"),
        "agent_id": owner,
        "notified": true,
        "result_injected": true,
        "restored_after_restart": false
    }))
    .unwrap()
}

#[test]
fn task_records_reopen_the_selected_root_without_changing_wire_identity_or_recovery_state() {
    let fixture = tempfile::tempdir().unwrap();
    let selected_paths = Paths::with_base_and_workspace(
        fixture.path().join("selected-base"),
        fixture.path().join("selected-workspace"),
    );
    let decoy_root = fixture.path().join("runtime-workspace");
    let selected = LocalTaskRecordStore::from_paths(&selected_paths);
    let decoy = LocalTaskRecordStore::new(&decoy_root);
    assert!(
        !selected_paths.workspace().exists(),
        "constructors must remain lazy"
    );
    let original = task("same-id", "owner-a");
    let expected = serde_json::to_value(&original).unwrap();
    selected.save(&original).unwrap();
    decoy.save(&task("same-id", "owner-b")).unwrap();
    let file = selected_paths
        .workspace()
        .join(".blockcell/tasks/same-id.json");
    assert_eq!(
        fs::read(&file).unwrap(),
        serde_json::to_vec_pretty(&original).unwrap()
    );
    assert!(
        !selected_paths.base.exists(),
        "task records belong to the selected workspace, not base"
    );

    let reopened = LocalTaskRecordStore::from_paths(&selected_paths);
    let records = reopened
        .list()
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].record_id, "same-id");
    assert_eq!(serde_json::to_value(&records[0].task).unwrap(), expected);
    assert_eq!(
        records[0].task.status,
        TaskStatus::Running,
        "the physical backend must not replay or invent runtime recovery transitions"
    );
    reopened.remove("same-id").unwrap();
    assert!(!file.exists());
    assert_eq!(
        decoy
            .list()
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .task
            .agent_id
            .as_deref(),
        Some("owner-b")
    );
    reopened.remove("same-id").unwrap();
}

#[test]
fn task_records_keep_filename_identity_and_skip_only_invalid_individual_records() {
    let fixture = tempfile::tempdir().unwrap();
    let store = LocalTaskRecordStore::new(fixture.path());
    store.save(&task("embedded-id", "owner-a")).unwrap();
    let directory = fixture.path().join(".blockcell/tasks");
    fs::rename(
        directory.join("embedded-id.json"),
        directory.join("resource-id.json"),
    )
    .unwrap();
    fs::write(directory.join("broken.json"), "not valid JSON").unwrap();
    fs::write(directory.join("ignored.tmp"), "temporary write").unwrap();
    let records = store
        .list()
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].record_id, "resource-id");
    assert_eq!(
        records[0].task.id, "embedded-id",
        "the coordinator must see both identities to enforce its own fail-closed check"
    );
    for id in [
        "../escape",
        "nested/escape",
        "nested\\escape",
        "",
        ".",
        "..",
    ] {
        assert!(store.save(&task(id, "owner-a")).is_err());
        assert!(store.remove(id).is_err());
    }
    assert!(!fixture.path().join(".blockcell/escape.json").exists());
}

#[test]
fn task_record_root_errors_propagate_without_an_alternate_store() {
    let fixture = tempfile::tempdir().unwrap();
    fs::create_dir(fixture.path().join(".blockcell")).unwrap();
    fs::write(
        fixture.path().join(".blockcell/tasks"),
        "blocked selected directory",
    )
    .unwrap();
    let store = LocalTaskRecordStore::new(fixture.path());
    assert!(store.save(&task("same-id", "owner-a")).is_err());
    assert!(
        store.list().is_err(),
        "an unreadable root is not an empty task list"
    );
    assert_eq!(
        fs::read_to_string(fixture.path().join(".blockcell/tasks")).unwrap(),
        "blocked selected directory"
    );
    let removal_root = fixture.path().join("removal-error");
    fs::create_dir_all(removal_root.join(".blockcell/tasks/same-id.json")).unwrap();
    assert!(LocalTaskRecordStore::new(&removal_root)
        .remove("same-id")
        .is_err());
}

#[test]
fn memory_io_reopens_split_roots_and_binds_its_cursor_to_the_selected_config() {
    let fixture = tempfile::tempdir().unwrap();
    let workspace = fixture.path().join("selected-sessions");
    let config = fixture.path().join("selected-config");
    let decoy = fixture.path().join("runtime-decoy");
    let io = LocalMemoryIo::new(workspace.clone(), config.clone());
    assert!(!workspace.exists());
    assert!(!config.exists());
    let id = "ws:a:b";
    assert_eq!(
        io.ensure_session_summary(id, "initial template").unwrap(),
        "initial template"
    );
    io.write_session_summary(id, "selected🦀\r\n").unwrap();
    io.backup_session_summary(id, "original backup").unwrap();
    let progress = SessionMemoryProgress {
        tokens_at_last_extraction: 1234,
        initialized: true,
        last_memory_message_id: Some("message-id".into()),
        last_memory_message_index: Some(12),
    };
    io.save_session_progress(id, &progress).unwrap();
    let template = config.join("session-memory/config/template.md");
    fs::create_dir_all(template.parent().unwrap()).unwrap();
    fs::write(template, "selected config template").unwrap();
    let session_dir = workspace.join("sessions").join(session_file_stem(id));
    let location = io.session_edit_location(id).unwrap();
    assert_eq!(location.file, session_dir.join("memory.md"));
    assert_eq!(location.directory, session_dir);
    assert_eq!(
        fs::read_to_string(location.file.with_extension("md.bak")).unwrap(),
        "original backup"
    );

    let mut cursor = CursorRecord::new(MemoryType::Project);
    cursor.last_message_count = 30;
    cursor.extraction_count = 2;
    let snapshot = CursorSnapshot {
        cursors: HashMap::new(),
        cursor_file_path: decoy.join("forged.json"),
    };
    io.cursor_store().merge_and_save(&snapshot, cursor).unwrap();
    let reopened = LocalMemoryIo::new(workspace.clone(), config.clone());
    assert_eq!(
        reopened.read_session_summary(id).unwrap().as_deref(),
        Some("selected🦀\r\n")
    );
    assert_eq!(
        reopened
            .ensure_session_summary(id, "must not overwrite")
            .unwrap(),
        "selected🦀\r\n"
    );
    assert_eq!(
        serde_json::to_value(reopened.load_session_progress(id).unwrap().unwrap()).unwrap(),
        serde_json::to_value(progress).unwrap()
    );
    assert_eq!(
        reopened.read_session_template().unwrap().as_deref(),
        Some("selected config template")
    );
    let restored = reopened.cursor_store().load().unwrap();
    assert_eq!(
        restored.cursor_file_path,
        config.join("memory/.cursors.json")
    );
    assert_eq!(restored.cursors["project"].last_message_count, 30);
    assert_eq!(restored.cursors["project"].extraction_count, 2);
    assert!(!workspace.join("memory/.cursors.json").exists());
    assert!(
        !decoy.exists(),
        "a snapshot must never choose the backend's write path"
    );
}

#[test]
fn memory_io_marker_and_journal_identity_survive_reopen_without_session_collisions() {
    let fixture = tempfile::tempdir().unwrap();
    let io = LocalMemoryIo::from_paths(&Paths::with_base(fixture.path().to_path_buf()));
    let first = ExtractionKey::Session("ws:a:b".into());
    let second = ExtractionKey::Session("ws:a_b".into());
    assert_ne!(session_file_stem("ws:a:b"), session_file_stem("ws:a_b"));
    assert!(io.claim_extraction(&first, Some(1234)).unwrap());
    assert!(io.claim_extraction(&second, Some(5678)).unwrap());
    let journal = ExtractionJournal {
        task_type: "session".into(),
        session_id: Some("ws:a:b".into()),
        memory_type: None,
        message_count: 30,
        started_at: "2026-12-11T00:00:00Z".into(),
        owner_pid: Some(std::process::id() as u64),
    };
    io.write_extraction_journal(&first, &journal).unwrap();
    let reopened = LocalMemoryIo::from_paths(&Paths::with_base(fixture.path().to_path_buf()));
    assert!(!reopened.claim_extraction(&first, Some(9999)).unwrap());
    assert_eq!(
        reopened
            .extraction_marker(&first)
            .unwrap()
            .unwrap()
            .timestamp_ms,
        Some(1234)
    );
    assert_eq!(
        reopened
            .extraction_marker(&second)
            .unwrap()
            .unwrap()
            .timestamp_ms,
        Some(5678)
    );
    assert_eq!(
        serde_json::to_value(reopened.read_extraction_journal(&first).unwrap().unwrap()).unwrap(),
        serde_json::to_value(journal).unwrap()
    );
    assert!(reopened.read_extraction_journal(&second).unwrap().is_none());
    reopened.clear_extraction_marker(&first).unwrap();
    reopened.clear_extraction_journal(&first).unwrap();
    assert!(!reopened.extraction_marker_exists(&first).unwrap());
    assert!(reopened.extraction_marker_exists(&second).unwrap());
    assert!(reopened.claim_extraction(&first, Some(9999)).unwrap());
}

#[test]
fn memory_io_returns_physical_read_and_commit_errors_without_destroying_other_sessions() {
    let fixture = tempfile::tempdir().unwrap();
    let io = LocalMemoryIo::from_paths(&Paths::with_base(fixture.path().to_path_buf()));
    io.ensure_session_summary("safe", "untouched").unwrap();
    let broken = io.session_edit_location("broken").unwrap();
    fs::create_dir_all(&broken.file).unwrap();
    assert!(io.read_session_summary("broken").is_err());
    assert!(io.write_session_summary("broken", "must fail").is_err());
    assert!(io.ensure_session_summary("broken", "must fail").is_err());
    let progress_path = broken.directory.join(".session_memory_state.json");
    fs::create_dir(&progress_path).unwrap();
    let progress = SessionMemoryProgress {
        tokens_at_last_extraction: 1,
        initialized: true,
        last_memory_message_id: None,
        last_memory_message_index: None,
    };
    assert!(io.load_session_progress("broken").is_err());
    let blocked = io.session_edit_location("blocked").unwrap();
    fs::write(&blocked.directory, "blocked selected session directory").unwrap();
    assert!(io.save_session_progress("blocked", &progress).is_err());
    assert_eq!(
        fs::read_to_string(&blocked.directory).unwrap(),
        "blocked selected session directory"
    );
    assert_eq!(
        io.read_session_summary("safe").unwrap().as_deref(),
        Some("untouched")
    );
    assert_eq!(io.read_session_summary("missing").unwrap(), None);
}

#[tokio::test]
async fn tool_result_reopen_keeps_selected_root_and_propagates_read_errors_without_uuid_fallback() {
    let fixture = tempfile::tempdir().unwrap();
    let selected_root = fixture.path().join("selected");
    let selected = LocalToolResultStore::new(selected_root.clone());
    let decoy = LocalToolResultStore::new(fixture.path().join("runtime"));
    let original = selected
        .persist("original🦀\r\n", "session_a", "call", "first")
        .await
        .unwrap();
    selected
        .persist("new invocation", "session_a", "call", "second")
        .await
        .unwrap();
    decoy
        .persist("wrong local result", "session_a", "call", "first")
        .await
        .unwrap();
    let reopened = LocalToolResultStore::new(selected_root);
    assert_eq!(
        reopened
            .recall("session_a", "call", Some("first"))
            .await
            .unwrap()
            .as_deref(),
        Some("original🦀\r\n")
    );
    assert!(reopened
        .recall("session_b", "call", Some("first"))
        .await
        .unwrap()
        .is_none());
    assert!(reopened
        .recall("session_a", "call", Some("missing"))
        .await
        .unwrap()
        .is_none());
    fs::remove_file(&original).unwrap();
    fs::create_dir(&original).unwrap();
    assert!(
        reopened
            .recall("session_a", "call", Some("first"))
            .await
            .is_err(),
        "a read failure must not return another invocation or root"
    );
    assert_eq!(
        reopened
            .recall("session_a", "call", Some("second"))
            .await
            .unwrap()
            .as_deref(),
        Some("new invocation")
    );
    assert_eq!(
        decoy
            .recall("session_a", "call", Some("first"))
            .await
            .unwrap()
            .as_deref(),
        Some("wrong local result")
    );
}
