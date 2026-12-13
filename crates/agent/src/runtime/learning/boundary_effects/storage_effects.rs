use super::*;
use crate::memory_file_store::{MemoryFileStore, MemoryFileStoreRouter};
use crate::skill_file_store::SkillFileStore;
use crate::write_guard::{WriteGuard, WriteTarget};
use blockcell_runtime_api::MemoryFileStoreOps;
use blockcell_storage::ghost_ledger::{NewGhostReviewRun, ReviewFailureKind};

fn episode(runtime: &AgentRuntime) -> String {
    crate::runtime::capture_delegation_end_learning_boundary_with_config(
        &blockcell_learning::DefaultLearningPolicy,
        &runtime.config,
        &runtime.paths,
        "cli:recovery",
        "chat",
        Some("task"),
        "check rollout",
        "verified rollback order",
        true,
        runtime.services.ghost_ledger_factory(),
    )
    .unwrap()
    .unwrap()
}

fn review(id: &str, status: &str) -> NewGhostReviewRun {
    NewGhostReviewRun {
        episode_id: id.into(),
        reviewer: "local-test-reviewer".into(),
        status: status.into(),
        result: serde_json::json!({"error": "local retryable failure"}),
    }
}

#[test]
fn expired_lease_reopens_and_stale_owner_cannot_commit_a_review() {
    let (_dir, runtime, _) = fixture();
    let id = episode(&runtime);
    let ledger = GhostLedger::open(&runtime.paths.ghost_ledger_db()).unwrap();
    assert_eq!(
        ledger
            .claim_reviewable_episodes(1, "old-worker", -1)
            .unwrap()
            .len(),
        1
    );
    ledger
        .save_checkpoint(&id, "tool-step", serde_json::json!({"completed": 1}))
        .unwrap();
    drop(ledger);

    let reopened = GhostLedger::open(&runtime.paths.ghost_ledger_db()).unwrap();
    assert_eq!(reopened.cleanup_expired_leases().unwrap(), 1);
    assert_eq!(
        reopened
            .claim_reviewable_episodes(1, "new-worker", 600)
            .unwrap()[0]
            .id,
        id
    );
    assert!(!reopened
        .heartbeat_review_lease(&id, "old-worker", 600)
        .unwrap());
    assert!(reopened
        .insert_review_run_if_review_owned(review(&id, "completed"), Some("old-worker"), "reviewed")
        .unwrap()
        .is_none());
    assert_eq!(reopened.review_run_count().unwrap(), 0);
    assert_eq!(
        reopened.load_checkpoint(&id, "tool-step").unwrap(),
        Some(serde_json::json!({"completed": 1}))
    );
    assert!(reopened
        .insert_review_run_if_review_owned(review(&id, "completed"), Some("new-worker"), "reviewed")
        .unwrap()
        .is_some());
    assert_eq!(
        reopened.get_episode(&id).unwrap().unwrap().status,
        "reviewed"
    );
    assert_eq!(reopened.review_run_count().unwrap(), 1);
}

#[test]
fn failed_review_survives_reopen_obeys_backoff_and_supports_explicit_requeue() {
    let (_dir, runtime, _) = fixture();
    let id = episode(&runtime);
    let ledger = GhostLedger::open(&runtime.paths.ghost_ledger_db()).unwrap();
    ledger.claim_reviewable_episodes(1, "worker", 600).unwrap();
    ledger
        .save_checkpoint(
            &id,
            "memory-dispatch",
            serde_json::json!({"scope": "session"}),
        )
        .unwrap();
    let recorded = ledger
        .record_failed_review_if_owned(
            review(&id, "failed"),
            Some("worker"),
            ReviewFailureKind::Retryable,
        )
        .unwrap()
        .unwrap();
    assert!(!recorded.dead_lettered);
    drop(ledger);

    let reopened = GhostLedger::open(&runtime.paths.ghost_ledger_db()).unwrap();
    assert_eq!(
        reopened.get_episode(&id).unwrap().unwrap().status,
        "review_failed"
    );
    assert_eq!(reopened.review_run_count().unwrap(), 1);
    assert!(reopened
        .claim_reviewable_episodes(1, "too-early", 600)
        .unwrap()
        .is_empty());
    assert_eq!(
        reopened.load_checkpoint(&id, "memory-dispatch").unwrap(),
        Some(serde_json::json!({"scope": "session"}))
    );
    reopened
        .update_episode_status(&id, "pending_review")
        .unwrap();
    assert_eq!(
        reopened
            .claim_reviewable_episodes(1, "retry-worker", 600)
            .unwrap()[0]
            .id,
        id
    );
    assert!(reopened
        .insert_review_run_if_review_owned(
            review(&id, "completed"),
            Some("retry-worker"),
            "reviewed"
        )
        .unwrap()
        .is_some());
    assert_eq!(reopened.review_run_count().unwrap(), 2);
    assert_eq!(reopened.dead_letter_count().unwrap(), 0);
}

#[test]
fn shared_write_guard_blocks_memory_routes_until_release_then_writes_real_files() {
    let (_dir, runtime, _) = fixture();
    let guard = Arc::new(WriteGuard::new(runtime.paths.base.clone()));
    let mut router = MemoryFileStoreRouter::open_with_index_factory(
        &runtime.paths,
        Some("cli:write-owner"),
        true,
        &|paths| runtime.services.knowledge_index(paths),
    )
    .unwrap();
    router.set_write_guard(guard.clone());
    let held = guard.acquire(WriteTarget::MemoryMd).unwrap();
    for scope in ["session", "workspace"] {
        assert!(router
            .add_scoped_file_memory_json(scope, "memory", "Prefer verified rollback order.")
            .is_err());
    }
    let session = MemoryFileStore::open_for_session(&runtime.paths, "cli:write-owner").unwrap();
    assert!(session.load_snapshot().unwrap().memory_block.is_none());
    drop(held);
    router
        .add_scoped_file_memory_json("session", "memory", "Session rollback order verified.")
        .unwrap();
    router
        .add_scoped_file_memory_json("workspace", "memory", "Durable rollback order verified.")
        .unwrap();
    assert!(session
        .load_snapshot()
        .unwrap()
        .memory_block
        .unwrap()
        .contains("Session rollback order"));
    assert!(std::fs::read_to_string(runtime.paths.memory_md())
        .unwrap()
        .contains("Durable rollback order"));
    assert!(!guard.is_active(&WriteTarget::MemoryMd));
}

#[test]
fn shadow_review_writes_do_not_mutate_canonical_memory() {
    let (_dir, runtime, _) = fixture();
    let guard = Arc::new(WriteGuard::new(runtime.paths.base.clone()));
    let mut router = MemoryFileStoreRouter::open_with_index_factory(
        &runtime.paths,
        Some("cli:shadow-owner"),
        false,
        &|paths| runtime.services.knowledge_index(paths),
    )
    .unwrap();
    router.set_write_guard(guard);
    router
        .add_scoped_file_memory_json("session", "user", "Prefer concise responses.")
        .unwrap();
    router
        .add_scoped_file_memory_json(
            "workspace",
            "memory",
            "Verify rollback order before deploy.",
        )
        .unwrap();
    assert!(
        MemoryFileStore::open_shadow_for_session(&runtime.paths, "cli:shadow-owner")
            .unwrap()
            .load_snapshot()
            .unwrap()
            .user_block
            .unwrap()
            .contains("concise responses")
    );
    assert!(MemoryFileStore::open_shadow(&runtime.paths)
        .unwrap()
        .load_snapshot()
        .unwrap()
        .memory_block
        .unwrap()
        .contains("rollback order"));
    assert!(MemoryFileStore::open(&runtime.paths)
        .unwrap()
        .load_snapshot()
        .unwrap()
        .memory_block
        .is_none());
    assert!(
        MemoryFileStore::open_for_session(&runtime.paths, "cli:shadow-owner")
            .unwrap()
            .load_snapshot()
            .unwrap()
            .user_block
            .is_none()
    );
}

#[test]
fn categorized_skill_write_uses_same_leaf_guard_and_recovers_after_release() {
    let (_dir, runtime, _) = fixture();
    let guard = Arc::new(WriteGuard::new(runtime.paths.base.clone()));
    let mut store = SkillFileStore::open(&runtime.paths).unwrap();
    store.set_write_guard(guard.clone());
    let held = guard.acquire(WriteTarget::skill("local-learning")).unwrap();
    assert!(store
        .create(
            "coding/local-learning",
            "local learning fixture",
            "# Local Learning\n\nCheck rollback order."
        )
        .is_err());
    let path = runtime
        .paths
        .skills_dir()
        .join("coding/local-learning/SKILL.md");
    assert!(!path.exists());
    drop(held);
    store
        .create(
            "coding/local-learning",
            "local learning fixture",
            "# Local Learning\n\nCheck rollback order.",
        )
        .unwrap();
    assert!(std::fs::read_to_string(&path)
        .unwrap()
        .contains("rollback order"));
    let held = guard
        .acquire(WriteTarget::skill("coding/local-learning"))
        .unwrap();
    assert!(store
        .patch(
            "coding/local-learning",
            "Check rollback order.",
            "Check canary rollout."
        )
        .is_err());
    assert!(!std::fs::read_to_string(&path)
        .unwrap()
        .contains("canary rollout"));
    drop(held);
    store
        .patch(
            "coding/local-learning",
            "Check rollback order.",
            "Check canary rollout.",
        )
        .unwrap();
    assert!(std::fs::read_to_string(&path)
        .unwrap()
        .contains("canary rollout"));
}
