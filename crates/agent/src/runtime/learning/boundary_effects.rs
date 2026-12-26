use super::*;
use crate::runtime::{AgentRuntime, MainSessionTarget, ReviewMode};
use blockcell_core::types::LLMResponse;
use blockcell_core::{Config, Paths};
use blockcell_learning::ghost_learning::LearningDecision;
use blockcell_learning::learning_coordinator::LearningReviewReservationGuard;
use blockcell_providers::{Provider, ProviderPool};
use blockcell_storage::{GhostLedger, SessionStore};
use std::sync::atomic::{AtomicUsize, Ordering};

mod storage_effects;

#[derive(Default)]
struct LocalProvider {
    calls: AtomicUsize,
}

#[async_trait::async_trait]
impl Provider for LocalProvider {
    async fn chat(&self, _: &[ChatMessage], _: &[serde_json::Value]) -> Result<LLMResponse> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Ok(LLMResponse {
            content: Some("Use concise answers and verify rollback order.".into()),
            reasoning_content: None,
            tool_calls: Vec::new(),
            finish_reason: "stop".into(),
            usage: serde_json::json!({"prompt_tokens": 1, "completion_tokens": 1}),
        })
    }
}

fn fixture() -> (tempfile::TempDir, AgentRuntime, Arc<LocalProvider>) {
    let dir = tempfile::tempdir().unwrap();
    let paths = Paths::with_base(dir.path().to_path_buf());
    paths.ensure_dirs().unwrap();
    let mut config = Config::default();
    config.memory.learning_system.enabled = Some(true);
    config.agents.ghost.learning.capture_enabled = Some(true);
    config.agents.ghost.learning.write_enabled = Some(false);
    config.agents.ghost.learning.recall_enabled = Some(false);
    config.agents.defaults.model = "test/local".into();
    config.agents.defaults.provider = Some("test".into());
    let provider = Arc::new(LocalProvider::default());
    let pool = ProviderPool::from_single_provider("test/local", "test", provider.clone());
    let runtime =
        AgentRuntime::new(config, paths, pool, blockcell_tools::ToolRegistry::new()).unwrap();
    (dir, runtime, provider)
}

fn history() -> Vec<ChatMessage> {
    vec![
        ChatMessage::user("Prefer concise answers."),
        ChatMessage::assistant("I will answer concisely."),
    ]
}

fn target(key: &str) -> MainSessionTarget {
    MainSessionTarget {
        channel: "cli".into(),
        account_id: None,
        chat_id: "learning-fixture".into(),
        session_key: key.into(),
        agent_id: None,
    }
}

#[tokio::test]
async fn nudge_review_is_registered_for_background_drain() {
    let (_dir, mut runtime, provider) = fixture();
    runtime.learning_coordinator.review_started();
    let reservation = LearningReviewReservationGuard::new(runtime.learning_coordinator.clone());
    runtime.spawn_review(
        ReviewMode::Memory,
        "cli:review-owner",
        history(),
        Vec::new(),
        None,
        None,
        reservation,
    );
    assert_eq!(runtime.background_task_handles.len(), 1);
    runtime.wait_for_background_tasks().await;
    assert!(runtime.background_task_handles.is_empty());
    assert!(provider.calls.load(Ordering::SeqCst) > 0);
}

#[tokio::test]
async fn master_disabled_prevents_boundary_ledger_and_nudge_review_side_effects() {
    let (_dir, mut runtime, provider) = fixture();
    runtime.config.memory.learning_system.enabled = Some(false);
    let shadow_existed = runtime.paths.memory_dir().join("shadow").exists();
    let session = "cli:learning-disabled";
    runtime.main_session_target = Some(target(session));
    runtime.session_store.save(session, &history()).unwrap();
    assert!(runtime
        .capture_pre_compress_learning_boundary(session, &history())
        .await
        .unwrap()
        .is_none());
    assert!(runtime
        .capture_main_session_end_learning_boundary()
        .await
        .unwrap()
        .is_none());
    assert!(runtime
        .capture_session_rotate_learning_boundary(&target(session), &InboundMessage::cli("next"))
        .await
        .unwrap()
        .is_none());
    assert!(
        crate::runtime::capture_delegation_end_learning_boundary_with_config(
            &blockcell_learning::DefaultLearningPolicy,
            &runtime.config,
            &runtime.paths,
            session,
            "chat",
            Some("task"),
            "goal",
            "done",
            true,
            runtime.services.ghost_ledger_factory(),
        )
        .unwrap()
        .is_none()
    );
    if let Some(callback) = crate::runtime::create_evolution_deploy_callback(
        &runtime.config,
        &runtime.paths,
        crate::AgentServices::local_filesystem(),
    ) {
        callback("local-skill");
    }
    runtime.learning_coordinator.review_started();
    let reservation = LearningReviewReservationGuard::new(runtime.learning_coordinator.clone());
    runtime.spawn_review(
        ReviewMode::Memory,
        session,
        history(),
        Vec::new(),
        None,
        None,
        reservation,
    );
    tokio::task::yield_now().await;
    assert_eq!(provider.calls.load(Ordering::SeqCst), 0);
    assert!(!runtime.paths.ghost_ledger_db().exists());
    assert_eq!(
        runtime.paths.memory_dir().join("shadow").exists(),
        shadow_existed
    );
}

#[tokio::test]
async fn precompress_and_session_end_persist_one_coordinated_job_each_without_classifier_call() {
    let (_dir, mut runtime, provider) = fixture();
    let session = "cli:coordinated-boundary";
    runtime.main_session_target = Some(target(session));
    runtime.session_store.save(session, &history()).unwrap();
    let pre = runtime
        .capture_pre_compress_learning_boundary(session, &history())
        .await
        .unwrap()
        .unwrap();
    let end = runtime
        .capture_main_session_end_learning_boundary()
        .await
        .unwrap()
        .unwrap();
    let ledger = GhostLedger::open(&runtime.paths.ghost_ledger_db()).unwrap();
    assert_eq!(ledger.episode_count().unwrap(), 2);
    for (id, kind) in [(pre, "pre_compress"), (end, "session_end")] {
        let episode = ledger.get_episode(&id).unwrap().unwrap();
        assert_eq!(episode.boundary_kind, kind);
        assert_eq!(episode.status, "pending_review");
        assert_eq!(episode.metadata["learningJob"]["boundary"], kind);
        assert_eq!(episode.metadata["learningJob"]["sessionKey"], session);
        assert_eq!(
            episode.metadata["learningJob"]["historySnapshot"]
                .as_array()
                .unwrap()
                .len(),
            2
        );
        assert_eq!(
            episode.metadata["requestedOutputs"]
                .as_array()
                .unwrap()
                .len(),
            4
        );
        assert_eq!(episode.metadata["classifierCallCount"], 0);
        assert!(ledger
            .list_episode_sources(&id)
            .unwrap()
            .iter()
            .any(|source| source.source_type == "session" && source.source_key == session));
    }
    assert_eq!(provider.calls.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn child_session_boundaries_and_nudge_do_not_recursively_capture() {
    let (_dir, mut runtime, provider) = fixture();
    let session = "subagent:child-task";
    runtime.main_session_target = Some(target(session));
    runtime.session_store.save(session, &history()).unwrap();
    assert!(runtime
        .capture_pre_compress_learning_boundary(session, &history())
        .await
        .unwrap()
        .is_none());
    assert!(runtime
        .capture_main_session_end_learning_boundary()
        .await
        .unwrap()
        .is_none());
    assert!(runtime
        .capture_session_rotate_learning_boundary(&target(session), &InboundMessage::cli("next"))
        .await
        .unwrap()
        .is_none());
    assert!(
        crate::runtime::capture_delegation_end_learning_boundary_with_config(
            &blockcell_learning::DefaultLearningPolicy,
            &runtime.config,
            &runtime.paths,
            session,
            "chat",
            Some("nested"),
            "goal",
            "done",
            true,
            runtime.services.ghost_ledger_factory(),
        )
        .unwrap()
        .is_none()
    );
    runtime.learning_coordinator.review_started();
    let reservation = LearningReviewReservationGuard::new(runtime.learning_coordinator.clone());
    runtime.spawn_review(
        ReviewMode::Combined,
        session,
        history(),
        Vec::new(),
        None,
        None,
        reservation,
    );
    tokio::task::yield_now().await;
    assert_eq!(provider.calls.load(Ordering::SeqCst), 0);
    assert!(!runtime.paths.ghost_ledger_db().exists());
}

#[test]
fn deployment_and_delegation_write_real_parent_boundary_episodes() {
    let (_dir, runtime, _) = fixture();
    let callback = crate::runtime::create_evolution_deploy_callback(
        &runtime.config,
        &runtime.paths,
        crate::AgentServices::local_filesystem(),
    )
    .unwrap();
    callback("local-skill");
    let id = crate::runtime::capture_delegation_end_learning_boundary_with_config(
        &blockcell_learning::DefaultLearningPolicy,
        &runtime.config,
        &runtime.paths,
        "cli:parent",
        "parent-chat",
        Some("child"),
        "check rollout",
        "rollback order verified",
        false,
        runtime.services.ghost_ledger_factory(),
    )
    .unwrap()
    .unwrap();
    let ledger = GhostLedger::open(&runtime.paths.ghost_ledger_db()).unwrap();
    assert_eq!(
        ledger
            .episode_count_by_boundary_kind("evolution_success")
            .unwrap(),
        1
    );
    assert_eq!(
        ledger
            .episode_count_by_boundary_kind("delegation_end")
            .unwrap(),
        1
    );
    let episode = ledger.get_episode(&id).unwrap().unwrap();
    assert_eq!(episode.metadata["sessionKey"], "cli:parent");
    assert_eq!(episode.metadata["decision"], "review_after_response");
    assert!(ledger
        .list_episode_sources(&id)
        .unwrap()
        .iter()
        .any(|source| source.source_type == "task" && source.source_key == "child"));
}

#[tokio::test]
async fn prompt_skill_execution_keeps_its_real_turn_end_ledger_boundary() {
    let (_dir, mut runtime, provider) = fixture();
    let mut msg = InboundMessage::cli("以后优先简洁回答，不要长篇解释。");
    msg.metadata = serde_json::json!({});
    let key = crate::runtime::persist_session_key_for(&msg);
    let skill_dir = runtime.paths.skills_dir().join("local-learning");
    std::fs::create_dir_all(&skill_dir).unwrap();
    let skill = crate::context::ActiveSkillContext {
        name: "local-learning".into(),
        skill_dir,
        prompt_md: "Answer concisely using the supplied context.".into(),
        inject_prompt_md: true,
        tools: Vec::new(),
        fallback_message: None,
        source: blockcell_skills::manager::SkillSource::BlockCell,
        learned: false,
    };
    let result = runtime
        .execute_skill_for_user(&skill, &msg, &key, None)
        .await
        .unwrap();
    assert!(!result.final_response.is_empty());
    for handle in runtime.background_task_handles.drain(..) {
        handle.abort();
        let _ = handle.await;
    }
    let ledger = GhostLedger::open(&runtime.paths.ghost_ledger_db()).unwrap();
    assert_eq!(
        ledger.episode_count_by_boundary_kind("turn_end").unwrap(),
        1
    );
    let episode = ledger
        .latest_episode_by_boundary_kind("turn_end")
        .unwrap()
        .unwrap();
    assert_eq!(episode.metadata["sessionKey"], msg.session_key());
    let persisted = SessionStore::new(runtime.paths.clone()).load(&key).unwrap();
    assert!(persisted.iter().any(|message| message.role == "assistant"));
    assert!(provider.calls.load(Ordering::SeqCst) >= 1);
}

#[test]
fn explicit_decision_cannot_bypass_master_or_child_capture_gate() {
    let (_dir, mut runtime, _) = fixture();
    let mut boundary = GhostLearningBoundary {
        kind: GhostLearningBoundaryKind::DelegationEnd,
        session_key: Some("subagent:nested".into()),
        subject_key: None,
        user_intent_summary: "goal".into(),
        assistant_outcome_summary: "done".into(),
        tool_call_count: 0,
        memory_write_count: 0,
        correction_count: 0,
        preference_correction_count: 0,
        success: true,
        complexity_score: 0,
        reusable_lesson: None,
        turn_facts: None,
    };
    assert_eq!(
        runtime.learning_coordinator.ghost_decide(&boundary),
        LearningDecision::Ignore
    );
    assert!(persist_ghost_learning_boundary_with_decision(
        &runtime.config,
        &runtime.paths,
        boundary.clone(),
        Vec::new(),
        LearningDecision::ForceBoundaryReview,
        runtime.services.ghost_ledger_factory(),
    )
    .unwrap()
    .is_none());
    boundary.session_key = Some("cli:parent".into());
    runtime.config.memory.learning_system.enabled = Some(false);
    assert!(persist_ghost_learning_boundary_with_decision(
        &runtime.config,
        &runtime.paths,
        boundary,
        Vec::new(),
        LearningDecision::ForceBoundaryReview,
        runtime.services.ghost_ledger_factory(),
    )
    .unwrap()
    .is_none());
    assert!(!runtime.paths.ghost_ledger_db().exists());
}

struct GuardedWriteProvider;

#[async_trait::async_trait]
impl Provider for GuardedWriteProvider {
    async fn chat(&self, messages: &[ChatMessage], _: &[serde_json::Value]) -> Result<LLMResponse> {
        let replied = messages.iter().any(|message| message.role == "tool");
        Ok(LLMResponse {
            content: replied.then(|| "Review complete.".into()),
            reasoning_content: None,
            tool_calls: if replied {
                Vec::new()
            } else {
                vec![blockcell_core::types::ToolCallRequest {
                    id: "guarded-review-write".into(),
                    name: "memory_manage".into(),
                    arguments: serde_json::json!({
                        "action": "add", "target": "user", "scope": "user",
                        "content": "User prefers canary-first rollout."
                    }),
                    thought_signature: None,
                }]
            },
            finish_reason: if replied { "stop" } else { "tool_calls" }.into(),
            usage: serde_json::Value::Null,
        })
    }
}

#[tokio::test]
async fn runtime_pending_review_uses_its_held_write_guard_through_lease_and_tool_dispatch() {
    let (_dir, mut runtime, _) = fixture();
    runtime.config.agents.ghost.learning.write_enabled = Some(true);
    runtime.provider_pool =
        ProviderPool::from_single_provider("test/local", "test", Arc::new(GuardedWriteProvider));
    std::fs::write(runtime.paths.user_md(), "Baseline user preference.").unwrap();
    let id = crate::runtime::capture_delegation_end_learning_boundary_with_config(
        &blockcell_learning::DefaultLearningPolicy,
        &runtime.config,
        &runtime.paths,
        "cli:guarded-parent",
        "chat",
        Some("task"),
        "verify rollout preference",
        "Prefer canary-first rollout.",
        true,
        runtime.services.ghost_ledger_factory(),
    )
    .unwrap()
    .unwrap();
    let held = runtime
        .write_guard
        .acquire(crate::write_guard::WriteTarget::UserMd)
        .unwrap();
    runtime.spawn_pending_ghost_background_reviews();
    assert_eq!(runtime.background_task_handles.len(), 1);
    while let Some(handle) = runtime.background_task_handles.pop() {
        handle.await.unwrap();
    }
    assert_eq!(
        std::fs::read_to_string(runtime.paths.user_md()).unwrap(),
        "Baseline user preference."
    );
    let ledger = GhostLedger::open(&runtime.paths.ghost_ledger_db()).unwrap();
    assert_eq!(
        ledger.get_episode(&id).unwrap().unwrap().status,
        "review_failed"
    );
    assert_eq!(ledger.review_run_count().unwrap(), 1);
    assert_eq!(
        ledger.latest_review_run_status().unwrap().as_deref(),
        Some("failed")
    );

    drop(held);
    ledger.update_episode_status(&id, "pending_review").unwrap();
    runtime.spawn_pending_ghost_background_reviews();
    while let Some(handle) = runtime.background_task_handles.pop() {
        handle.await.unwrap();
    }
    assert_eq!(
        std::fs::read_to_string(runtime.paths.user_md()).unwrap(),
        "Baseline user preference."
    );
    assert!(
        std::fs::read_to_string(runtime.paths.memory_dir().join("shadow/USER.md"))
            .unwrap()
            .contains("canary-first rollout")
    );
    assert_eq!(ledger.get_episode(&id).unwrap().unwrap().status, "reviewed");
    assert_eq!(ledger.review_run_count().unwrap(), 2);
}

#[tokio::test]
async fn explicitly_parented_legacy_runtime_does_not_scan_parent_channel_pending_reviews() {
    let (_dir, mut runtime, provider) = fixture();
    let id = crate::runtime::capture_delegation_end_learning_boundary_with_config(
        &blockcell_learning::DefaultLearningPolicy,
        &runtime.config,
        &runtime.paths,
        "cli:parent-channel",
        "chat",
        Some("task"),
        "parent task",
        "parent result",
        true,
        runtime.services.ghost_ledger_factory(),
    )
    .unwrap()
    .unwrap();
    let parent = Arc::new(blockcell_core::BudgetTracker::with_parent(
        &runtime.config.budget,
        None,
    ));
    runtime.set_parent_budget(Some(parent));
    runtime.spawn_pending_ghost_background_reviews();
    assert!(runtime.background_task_handles.is_empty());
    assert!(runtime
        .capture_pre_compress_learning_boundary("cli:parent-channel", &history())
        .await
        .unwrap()
        .is_none());
    runtime.learning_coordinator.review_started();
    let reservation = LearningReviewReservationGuard::new(runtime.learning_coordinator.clone());
    runtime.spawn_review(
        ReviewMode::Memory,
        "cli:parent-channel",
        history(),
        Vec::new(),
        None,
        None,
        reservation,
    );
    tokio::task::yield_now().await;
    let ledger = GhostLedger::open(&runtime.paths.ghost_ledger_db()).unwrap();
    assert_eq!(ledger.episode_count().unwrap(), 1);
    assert_eq!(
        ledger.get_episode(&id).unwrap().unwrap().status,
        "pending_review"
    );
    assert_eq!(provider.calls.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn explicit_child_identity_blocks_automatic_scan_but_unidentified_runtime_is_not_inferred_child(
) {
    let (_dir, mut runtime, _) = fixture();
    for identity in [
        blockcell_core::AgentIdentity::fork_child("fork".into(), "cli:parent".into()),
        blockcell_core::AgentIdentity::typed("typed".into(), "explore".into(), "cli:parent".into()),
    ] {
        blockcell_core::scope_agent_context(identity, async {
            runtime.spawn_pending_ghost_background_reviews();
            assert!(runtime.background_task_handles.is_empty());
        })
        .await;
    }
    runtime.spawn_pending_ghost_background_reviews();
    assert_eq!(runtime.background_task_handles.len(), 1);
    while let Some(handle) = runtime.background_task_handles.pop() {
        handle.await.unwrap();
    }
}
