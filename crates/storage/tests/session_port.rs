use blockcell_core::{types::ChatMessage, Paths};
use blockcell_runtime_api::session::{SessionStoreHandle, SessionStoreOps};
use blockcell_storage::SessionStore;
use serde_json::json;
use std::sync::Arc;
use tempfile::TempDir;

fn store() -> (TempDir, Paths, Arc<SessionStore>, SessionStoreHandle) {
    let dir = TempDir::new().expect("temporary session directory");
    let paths = Paths::with_base(dir.path().to_path_buf());
    let concrete = Arc::new(SessionStore::new(paths.clone()));
    let port: SessionStoreHandle = concrete.clone();
    (dir, paths, concrete, port)
}

#[test]
fn session_key_enumeration_preserves_lossless_encoded_identity() {
    let (_directory, paths, concrete, port) = store();
    assert!(port.list_session_keys().unwrap().is_empty());
    let mut keys = vec![
        "cli:plain".to_string(),
        "ws:account_one:chat_原始/part".to_string(),
    ];
    for key in &keys {
        concrete
            .save(key, &[ChatMessage::user("persisted")])
            .unwrap();
    }
    std::fs::write(paths.sessions_dir().join("invalid.jsonl"), "{}").unwrap();
    std::fs::write(paths.sessions_dir().join("ignored.json"), "{}").unwrap();
    keys.sort();
    assert_eq!(port.list_session_keys().unwrap(), keys);
    for key in port.list_session_keys().unwrap() {
        assert_eq!(port.load(&key).unwrap()[0].content, json!("persisted"));
    }
}

#[test]
fn port_and_inherent_calls_share_history_metadata_and_timestamps() {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<SessionStoreHandle>();
    let (_dir, _paths, concrete, port) = store();
    let key = "cli:session-port";
    let borrowed: &dyn SessionStoreOps = concrete.as_ref();
    assert!(borrowed.load(key).unwrap().is_empty());
    assert_eq!(port.load_metadata(key).unwrap(), json!({}));
    assert_eq!(port.load_timestamps(key).unwrap(), (None, None));

    let metadata = json!({"skill_state": {"mode": "chat"}});
    port.save_with_metadata(key, &[ChatMessage::user("initial")], &metadata)
        .unwrap();
    let created = concrete.load_timestamps(key).unwrap().0;
    assert!(created.is_some());
    port.save(key, &[ChatMessage::user("replacement")]).unwrap();
    assert_eq!(concrete.load_metadata(key).unwrap(), metadata);
    concrete
        .append(key, &ChatMessage::assistant("reply"))
        .unwrap();

    let loaded = port.load(key).unwrap();
    assert_eq!(loaded.len(), 2);
    assert_eq!(loaded[0].content, json!("replacement"));
    assert_eq!(loaded[1].content, json!("reply"));
    let timestamps = port.load_timestamps(key).unwrap();
    assert_eq!(timestamps.0, created);
    assert!(timestamps.1.is_some());
    assert_eq!(port.load_metadata(key).unwrap(), metadata);
}

#[test]
fn port_save_with_metadata_keeps_messages_appended_after_snapshot() {
    let (_dir, _paths, concrete, port) = store();
    let key = "cli:port-merge";
    port.save(key, &[ChatMessage::user("anchor")]).unwrap();
    let mut snapshot = port.load(key).unwrap();
    let mut delivery = ChatMessage::assistant("delivery");
    delivery.id = Some("subagent:port-delivery".into());
    port.append(key, &delivery).unwrap();
    snapshot.push(ChatMessage::assistant("response"));
    port.save_with_metadata(key, &snapshot, &json!({"turn": 1}))
        .unwrap();

    let loaded = concrete.load(key).unwrap();
    let contents: Vec<_> = loaded
        .iter()
        .map(|message| message.content.clone())
        .collect();
    assert_eq!(
        contents,
        vec![json!("anchor"), json!("response"), json!("delivery")]
    );
    assert_eq!(port.load_metadata(key).unwrap(), json!({"turn": 1}));
}

#[test]
fn port_preserves_legacy_markers_clear_lifecycle_and_existing_names() {
    let (_dir, paths, concrete, port) = store();
    let key = "cli:port-lifecycle";
    port.save_with_metadata(key, &[], &json!({"dream_counted": true}))
        .unwrap();
    let marker = paths.session_file(key).with_extension("dream_counted");
    assert!(!port.mark_dream_counted(key));
    assert!(marker.exists());
    port.clear_dream_counted_marker(key);
    assert!(!marker.exists());

    port.save_with_metadata(key, &[], &json!({})).unwrap();
    assert!(port.mark_dream_counted(key));
    assert!(!concrete.mark_dream_counted(key));
    assert_eq!(
        port.set_session_name_if_new(key, "first title"),
        Some("first title".into())
    );
    assert_eq!(concrete.set_session_name_if_new(key, "replacement"), None);

    let events = paths.session_events_file(key);
    std::fs::create_dir_all(events.parent().unwrap()).unwrap();
    std::fs::write(&events, "event sentinel\n").unwrap();
    assert!(port.clear(key).unwrap());
    assert!(!marker.exists());
    assert!(!events.exists());
    assert!(concrete.load(key).unwrap().is_empty());
    assert!(!port.clear(key).unwrap());
    assert!(port.mark_dream_counted(key));
    port.clear_dream_counted_marker(key);
    assert!(!marker.exists());
}

#[test]
fn port_append_obeys_the_existing_session_file_lock() {
    use fs2::FileExt;
    use std::fs::OpenOptions;
    use std::sync::mpsc;
    use std::time::Duration;

    let (_dir, paths, _concrete, port) = store();
    let key = "cli:port-locked";
    port.save(key, &[]).unwrap();
    let path = paths.session_file(key);
    let lock_path = path.with_file_name(format!(
        ".{}.lock",
        path.file_name().unwrap().to_string_lossy()
    ));
    let lock = OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .truncate(false)
        .open(&lock_path)
        .unwrap();
    lock.lock_exclusive().unwrap();
    let (started_tx, started_rx) = mpsc::channel();
    let (done_tx, done_rx) = mpsc::channel();
    let worker_port = port.clone();
    let worker = std::thread::spawn(move || {
        started_tx.send(()).unwrap();
        done_tx
            .send(worker_port.append(key, &ChatMessage::user("serialized")))
            .unwrap();
    });
    started_rx.recv_timeout(Duration::from_secs(2)).unwrap();
    let blocked = done_rx.recv_timeout(Duration::from_millis(100));
    FileExt::unlock(&lock).unwrap();
    assert!(matches!(blocked, Err(mpsc::RecvTimeoutError::Timeout)));
    done_rx
        .recv_timeout(Duration::from_secs(2))
        .unwrap()
        .unwrap();
    worker.join().unwrap();
    assert_eq!(port.load(key).unwrap()[0].content, json!("serialized"));
    assert!(port.clear(key).unwrap());
    assert!(lock_path.exists());
}
