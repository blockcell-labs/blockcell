//! Persisted-format/restart evidence, using only temporary fixture data.
use blockcell_core::{types::ChatMessage, Paths};
use blockcell_storage::ghost_ledger::{NewGhostEpisode, NewGhostReviewRun, ReviewFailureKind};
use blockcell_storage::{
    GhostLedger, JsonlSessionEventLog, NewSessionEvent, SessionEventKind, SessionEventReader,
    SessionEventWriter, SessionStore,
};
use serde_json::json;

#[test]
fn legacy_jsonl_survives_independent_concurrent_append_and_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let paths = Paths::with_base(dir.path().to_path_buf());
    paths.ensure_dirs().unwrap();
    let key = "cli:legacy-concurrent";
    let path = paths.session_file(key);
    // Pre-plugin message-only JSONL, without a metadata envelope or message ids.
    std::fs::write(&path, "{\"role\":\"user\",\"content\":\"legacy anchor\"}\n").unwrap();
    assert_eq!(
        SessionStore::new(paths.clone()).load(key).unwrap()[0].content,
        json!("legacy anchor")
    );
    let gate = std::sync::Arc::new(std::sync::Barrier::new(4));
    let workers: Vec<_> = (0..4)
        .map(|writer| {
            let paths = paths.clone();
            let gate = gate.clone();
            std::thread::spawn(move || {
                let store = SessionStore::new(paths);
                gate.wait();
                for index in 0..8 {
                    store
                        .append(
                            key,
                            &ChatMessage::assistant(&format!("writer-{writer}-{index}")),
                        )
                        .unwrap();
                }
            })
        })
        .collect();
    for worker in workers {
        worker.join().unwrap();
    }
    let history = SessionStore::new(paths).load(key).unwrap();
    assert_eq!(history.len(), 33);
    assert_eq!(history[0].content, json!("legacy anchor"));
    let unique: std::collections::HashSet<_> = history[1..]
        .iter()
        .map(|m| m.content.as_str().unwrap())
        .collect();
    assert_eq!(unique.len(), 32);
    for writer in 0..4 {
        for index in 0..8 {
            assert!(unique.contains(format!("writer-{writer}-{index}").as_str()));
        }
    }
}

#[test]
fn event_sequence_is_contiguous_across_independent_writers_and_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let paths = Paths::with_base(dir.path().to_path_buf());
    let key = "cli:event-recovery";
    let gate = std::sync::Arc::new(std::sync::Barrier::new(4));
    let workers: Vec<_> = (0..4)
        .map(|writer| {
            let paths = paths.clone();
            let gate = gate.clone();
            std::thread::spawn(move || {
                let log = JsonlSessionEventLog::new(paths);
                gate.wait();
                for index in 0..8 {
                    log.append(
                        key,
                        NewSessionEvent {
                            turn_id: Some(format!("turn-{writer}-{index}")),
                            step: Some(index),
                            kind: SessionEventKind::UserMessage,
                            payload: json!({"writer":writer,"index":index}),
                        },
                    )
                    .unwrap();
                }
            })
        })
        .collect();
    for worker in workers {
        worker.join().unwrap();
    }
    let log = JsonlSessionEventLog::new(paths.clone());
    let events = log.read(key).unwrap();
    assert_eq!(events.len(), 32);
    assert_eq!(
        events.iter().map(|e| e.seq).collect::<Vec<_>>(),
        (1..=32).collect::<Vec<_>>()
    );
    assert!(events.iter().all(|e| e.session_id == key));
    let ids: std::collections::HashSet<_> =
        events.iter().map(|e| e.turn_id.as_ref().unwrap()).collect();
    assert_eq!(ids.len(), 32);
    let next = JsonlSessionEventLog::new(paths)
        .append(
            key,
            NewSessionEvent {
                turn_id: Some("after-restart".into()),
                step: None,
                kind: SessionEventKind::UserMessage,
                payload: json!({}),
            },
        )
        .unwrap();
    assert_eq!(next.seq, 33);
}

#[test]
fn legacy_sqlite_migrates_without_losing_episode_and_retry_limit_survives_restarts() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("legacy.sqlite");
    let conn = rusqlite::Connection::open(&db).unwrap();
    conn.execute_batch("CREATE TABLE episodes(id TEXT PRIMARY KEY, boundary_kind TEXT NOT NULL, subject_key TEXT, status TEXT NOT NULL, summary TEXT NOT NULL, metadata_json TEXT NOT NULL, created_at TEXT NOT NULL, updated_at TEXT NOT NULL);
        INSERT INTO episodes VALUES('legacy','pre_compress','cli:old','pending_review','old snapshot','{\"original\":true}','2025-01-01T00:00:00Z','2025-01-01T00:00:00Z');").unwrap();
    drop(conn);
    for attempt in 1..=3 {
        let ledger = GhostLedger::open(&db).unwrap();
        let record = ledger.get_episode("legacy").unwrap().unwrap();
        assert_eq!(record.summary, "old snapshot");
        assert_eq!(record.metadata, json!({"original": true}));
        let claimed = ledger.claim_reviewable_episodes(1, "worker", 600).unwrap();
        assert_eq!(claimed.len(), 1);
        assert_eq!(claimed[0].id, "legacy");
        let outcome = ledger
            .record_failed_review_if_owned(
                NewGhostReviewRun {
                    episode_id: "legacy".into(),
                    reviewer: "fixture".into(),
                    status: "failed".into(),
                    result: json!({"attempt":attempt}),
                },
                Some("worker"),
                ReviewFailureKind::Retryable,
            )
            .unwrap()
            .unwrap();
        assert_eq!(outcome.dead_lettered, attempt == 3);
        assert_eq!(ledger.review_run_count().unwrap(), attempt);
        drop(ledger);
        let reopened = GhostLedger::open(&db).unwrap();
        assert!(reopened
            .claim_reviewable_episodes(1, "early", 600)
            .unwrap()
            .is_empty());
        drop(reopened);
        // Simulate the retry deadline passing; production claim/backoff remains intact.
        let conn = rusqlite::Connection::open(&db).unwrap();
        conn.execute(
            "UPDATE episodes SET review_retry_at=0 WHERE id='legacy'",
            [],
        )
        .unwrap();
    }
    let ledger = GhostLedger::open(&db).unwrap();
    assert_eq!(ledger.dead_letter_count().unwrap(), 1);
    assert_eq!(ledger.review_run_count().unwrap(), 3);
    assert!(ledger
        .claim_reviewable_episodes(10, "later", 600)
        .unwrap()
        .is_empty());
    let healthy = ledger
        .insert_episode(NewGhostEpisode {
            boundary_kind: "turn_end".into(),
            subject_key: None,
            status: "pending_review".into(),
            summary: "new healthy episode".into(),
            metadata: json!({}),
            sources: vec![],
        })
        .unwrap();
    assert_eq!(
        ledger.claim_reviewable_episodes(10, "later", 600).unwrap()[0].id,
        healthy
    );
}
