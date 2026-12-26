//! Whole-acceptance regressions: optional learning must not own the transcript.
use super::*;

#[tokio::test]
async fn disabled_learning_keeps_real_turn_history_across_runtime_reconstruction() {
    let dir = tempfile::tempdir().unwrap();
    let paths = Paths::with_base(dir.path().to_path_buf());
    paths.ensure_dirs().unwrap();
    let mut config = Config::default();
    config.agents.defaults.model = "test/mock".into();
    config.agents.defaults.provider = Some("test".into());
    config.memory.learning_system.enabled = Some(false);
    config.agents.ghost.learning.capture_enabled = Some(true);
    config.agents.ghost.learning.recall_enabled = Some(false);
    config.agents.ghost.learning.write_enabled = Some(false);
    let mut runtime =
        test_runtime_with_provider_and_paths(paths.clone(), Arc::new(TestProvider), config.clone());
    let mut msg = InboundMessage::cli("remember this ordinary conversation");
    msg.metadata = serde_json::json!({});
    let key = persist_session_key_for(&msg);
    let answer = runtime.process_message(msg.clone()).await.unwrap();
    runtime.test_trigger_pre_compress().await.unwrap();
    runtime.test_trigger_session_end().await.unwrap();
    assert!(runtime
        .test_complete_delegated_task("goal", "done")
        .await
        .unwrap()
        .is_none());
    assert_eq!(runtime.test_ghost_ledger().episode_count().unwrap(), 0);
    tokio::time::timeout(
        std::time::Duration::from_secs(5),
        runtime.wait_for_background_tasks(),
    )
    .await
    .unwrap();
    drop(runtime);

    let persisted = SessionStore::new(paths.clone()).load(&key).unwrap();
    assert!(persisted
        .iter()
        .any(|m| m.role == "user" && chat_message_text(m) == msg.content));
    assert!(persisted
        .iter()
        .any(|m| m.role == "assistant" && chat_message_text(m) == answer));
    let mut restarted =
        test_runtime_with_provider_and_paths(paths.clone(), Arc::new(TestProvider), config);
    msg.content = "continue the same conversation".into();
    restarted.process_message(msg).await.unwrap();
    tokio::time::timeout(
        std::time::Duration::from_secs(5),
        restarted.wait_for_background_tasks(),
    )
    .await
    .unwrap();
    let history = SessionStore::new(paths).load(&key).unwrap();
    assert!(history.len() > persisted.len());
    for (before, after) in persisted.iter().zip(&history) {
        assert_eq!(before.role, after.role);
        assert_eq!(before.content, after.content);
    }
    assert_eq!(restarted.test_ghost_ledger().episode_count().unwrap(), 0);
}

#[tokio::test]
async fn precompress_job_keeps_owned_full_history_after_caller_mutates_it() {
    let runtime = test_runtime_with_embedded_ghost_learning();
    let mut original = vec![
        ChatMessage::user("unaltered snapshot marker"),
        ChatMessage::assistant("full answer"),
    ];
    let id = runtime
        .capture_pre_compress_learning_boundary("cli:acceptance-snapshot", &original)
        .await
        .unwrap()
        .unwrap();
    original.clear();
    original.push(ChatMessage::user("compacted replacement"));
    let ledger = runtime.test_ghost_ledger();
    let episode = ledger.get_episode(&id).unwrap().unwrap();
    let snapshot = episode.metadata["learningJob"]["historySnapshot"]
        .as_array()
        .unwrap();
    assert_eq!(snapshot.len(), 2);
    assert!(snapshot[0]
        .as_str()
        .unwrap()
        .contains("unaltered snapshot marker"));
    assert!(snapshot[1].as_str().unwrap().contains("full answer"));
    assert!(!episode
        .metadata
        .to_string()
        .contains("compacted replacement"));
    assert_eq!(
        ledger
            .episode_count_by_boundary_kind("pre_compress")
            .unwrap(),
        1
    );
}

#[tokio::test]
async fn actual_compaction_captures_full_snapshot_then_persists_recovery_history() {
    let mut runtime = test_runtime_with_embedded_ghost_learning();
    runtime.set_context_compactor(Arc::new(crate::compact::ExtractiveCompactor));
    let msg = test_main_session_inbound("cli", "acceptance-compaction");
    let key = persist_session_key_for(&msg);
    runtime.init_memory_system(key.clone()).await.unwrap();
    let memory = runtime.memory_system.as_mut().unwrap();
    memory.record_file_read(
        runtime.paths.workspace().join("recovery-marker.rs"),
        "fn preserved_recovery_marker() {} # acceptance-file",
    );
    memory.record_skill_load("acceptance-skill", "Use the preserved recovery marker.");
    let mut messages: Vec<_> = (0..20)
        .flat_map(|i| {
            [
                ChatMessage::user(&format!("full-history-question-{i}")),
                ChatMessage::assistant(&format!("full-history-answer-{i}")),
            ]
        })
        .collect();
    let mut history = messages.clone();
    let before = messages.iter().map(chat_message_text).collect::<Vec<_>>();
    assert!(
        runtime
            .apply_layer4_compact_in_loop(&mut messages, &mut history, &msg, &key, "acceptance")
            .await
    );
    let ledger = runtime.test_ghost_ledger();
    let episode = ledger
        .latest_episode_by_boundary_kind("pre_compress")
        .unwrap()
        .unwrap();
    let snapshot: Vec<_> = episode.metadata["learningJob"]["historySnapshot"]
        .as_array()
        .unwrap()
        .iter()
        .map(|value| value.as_str().unwrap().to_string())
        .collect();
    assert_eq!(snapshot, before);
    assert_eq!(
        ledger
            .episode_count_by_boundary_kind("pre_compress")
            .unwrap(),
        1
    );
    let reopened = SessionStore::new(runtime.paths.clone()).load(&key).unwrap();
    assert_eq!(
        reopened.iter().map(chat_message_text).collect::<Vec<_>>(),
        history.iter().map(chat_message_text).collect::<Vec<_>>()
    );
    let text = reopened
        .iter()
        .map(chat_message_text)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(text.contains("acceptance-file"));
    assert!(text.contains("acceptance-skill"));
    assert!(text.contains("full-history-question-19"));
}
