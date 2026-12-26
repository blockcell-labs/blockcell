use std::sync::Arc;

use crate::runtime::services::review::ReviewResources;
use crate::AgentServices;
use blockcell_core::types::{ChatMessage, ToolCallRequest};
use blockcell_core::{Config, Error, Paths, Result};
use blockcell_learning::ghost_background_review::{
    review_allowed_tools, run_background_review_for_episode, run_pending_background_reviews,
    run_restricted_review_tool_loop, spawn_pending_background_reviews,
    GhostBackgroundReviewOutcome,
};
use blockcell_learning::ghost_learning::GhostEpisodeSnapshot;
use blockcell_model_api::ProviderPool;
use blockcell_tool_api::ToolCatalog;

fn review_resources(services: &AgentServices) -> Arc<ReviewResources> {
    services.review_services(
        ToolCatalog::bind(blockcell_tools::BuiltinToolCatalog::default()),
        Arc::default(),
    )
}

#[path = "ghost_background_review_services_tests.rs"]
mod services_tests;

mod tests {
    use super::*;
    use std::collections::HashSet;
    use std::sync::{
        atomic::{AtomicUsize, Ordering},
        Arc, Mutex,
    };
    use std::time::Duration;

    use blockcell_core::types::{ChatMessage, LLMResponse};
    use blockcell_core::{Config, InboundMessage, Paths};
    use blockcell_providers::{Provider, ProviderPool};
    use blockcell_storage::ghost_ledger::{GhostEpisodeSource, NewGhostEpisode};
    use blockcell_storage::memory_file_store::MemoryFileStore;
    use blockcell_storage::GhostLedger;
    use blockcell_tools::ToolRegistry;

    use crate::{
        context::{ContextBuilder, InteractionMode},
        runtime::AgentRuntime,
    };

    #[derive(Debug, Clone, Copy)]
    enum ToolLoopMode {
        WriteFiles,
        SearchThenWrite,
        Noop,
        Fail,
        InvalidToolArgs,
        DisallowedTool,
        NeverStop,
        StopOnEighthRound,
    }

    struct ToolLoopReviewProvider {
        seen_tools: Mutex<Vec<Vec<String>>>,
        review_calls: AtomicUsize,
        mode: ToolLoopMode,
    }

    impl ToolLoopReviewProvider {
        fn new(mode: ToolLoopMode) -> Self {
            Self {
                seen_tools: Mutex::new(Vec::new()),
                review_calls: AtomicUsize::new(0),
                mode,
            }
        }
    }

    #[async_trait::async_trait]
    impl Provider for ToolLoopReviewProvider {
        async fn chat(
            &self,
            messages: &[ChatMessage],
            tools: &[serde_json::Value],
        ) -> blockcell_core::Result<LLMResponse> {
            // Normal turns may expose skill activation even with an empty
            // registry. Identify reviewer calls by their actual prompt contract.
            let is_review = messages
                .first()
                .and_then(|m| m.content.as_str())
                .is_some_and(|system| system.contains("quiet Ghost learning reviewer"));
            if !is_review {
                return Ok(LLMResponse {
                    content: Some("mock answer: learn my preferred deploy style".to_string()),
                    reasoning_content: None,
                    tool_calls: Vec::new(),
                    finish_reason: "stop".to_string(),
                    usage: serde_json::Value::Null,
                });
            }

            let tool_names = tools
                .iter()
                .filter_map(|tool| {
                    tool.get("function")
                        .and_then(|function| function.get("name"))
                        .and_then(|name| name.as_str())
                        .map(str::to_string)
                })
                .collect::<Vec<_>>();
            self.seen_tools.lock().unwrap().push(tool_names);
            let call_idx = self.review_calls.fetch_add(1, Ordering::SeqCst);

            match self.mode {
                ToolLoopMode::Fail => Err(Error::Provider("review tool loop failed".to_string())),
                ToolLoopMode::Noop => Ok(LLMResponse {
                    content: Some("no durable learning".to_string()),
                    reasoning_content: None,
                    tool_calls: Vec::new(),
                    finish_reason: "stop".to_string(),
                    usage: serde_json::Value::Null,
                }),
                ToolLoopMode::InvalidToolArgs if call_idx == 0 => Ok(LLMResponse {
                    content: None,
                    reasoning_content: None,
                    tool_calls: vec![ToolCallRequest {
                        id: "review-invalid-memory".to_string(),
                        name: "memory_manage".to_string(),
                        arguments: serde_json::json!({
                            "action": "add",
                            "target": "user"
                        }),
                        thought_signature: None,
                    }],
                    finish_reason: "tool_calls".to_string(),
                    usage: serde_json::Value::Null,
                }),
                ToolLoopMode::InvalidToolArgs => Ok(LLMResponse {
                    content: Some("invalid action acknowledged".to_string()),
                    reasoning_content: None,
                    tool_calls: Vec::new(),
                    finish_reason: "stop".to_string(),
                    usage: serde_json::Value::Null,
                }),
                ToolLoopMode::DisallowedTool if call_idx == 0 => Ok(LLMResponse {
                    content: None,
                    reasoning_content: None,
                    tool_calls: vec![ToolCallRequest {
                        id: "review-disallowed".to_string(),
                        name: "write_file".to_string(),
                        arguments: serde_json::json!({
                            "path": "USER.md",
                            "content": "unsafe"
                        }),
                        thought_signature: None,
                    }],
                    finish_reason: "tool_calls".to_string(),
                    usage: serde_json::Value::Null,
                }),
                ToolLoopMode::DisallowedTool => Ok(LLMResponse {
                    content: Some("disallowed action acknowledged".to_string()),
                    reasoning_content: None,
                    tool_calls: Vec::new(),
                    finish_reason: "stop".to_string(),
                    usage: serde_json::Value::Null,
                }),
                ToolLoopMode::NeverStop => Ok(LLMResponse {
                    content: None,
                    reasoning_content: None,
                    tool_calls: vec![ToolCallRequest {
                        id: format!("review-loop-{call_idx}"),
                        name: "skill_view".to_string(),
                        arguments: serde_json::json!({
                            "name": "release_verification"
                        }),
                        thought_signature: None,
                    }],
                    finish_reason: "tool_calls".to_string(),
                    usage: serde_json::Value::Null,
                }),
                ToolLoopMode::StopOnEighthRound if call_idx < 7 => Ok(LLMResponse {
                    content: None,
                    reasoning_content: None,
                    tool_calls: vec![ToolCallRequest {
                        id: format!("review-search-{call_idx}"),
                        name: "session_search".to_string(),
                        arguments: serde_json::json!({
                            "query": "rollback order",
                            "limit": 1
                        }),
                        thought_signature: None,
                    }],
                    finish_reason: "tool_calls".to_string(),
                    usage: serde_json::Value::Null,
                }),
                ToolLoopMode::StopOnEighthRound => Ok(LLMResponse {
                    content: Some("review complete".to_string()),
                    reasoning_content: None,
                    tool_calls: Vec::new(),
                    finish_reason: "stop".to_string(),
                    usage: serde_json::Value::Null,
                }),
                ToolLoopMode::WriteFiles if call_idx == 0 => {
                    let system = match &messages[0].content {
                        serde_json::Value::String(text) => text.clone(),
                        other => other.to_string(),
                    };
                    assert!(system.contains("quiet Ghost learning reviewer"));
                    Ok(LLMResponse {
                        content: None,
                        reasoning_content: None,
                        tool_calls: vec![ToolCallRequest {
                            id: "review-memory".to_string(),
                            name: "memory_manage".to_string(),
                            arguments: serde_json::json!({
                                "action": "add",
                                "target": "user",
                                "scope": "user",
                                "content": "User prefers canary-first rollout."
                            }),
                            thought_signature: None,
                        }],
                        finish_reason: "tool_calls".to_string(),
                        usage: serde_json::Value::Null,
                    })
                }
                ToolLoopMode::WriteFiles => Ok(LLMResponse {
                    content: Some("review complete".to_string()),
                    reasoning_content: None,
                    tool_calls: Vec::new(),
                    finish_reason: "stop".to_string(),
                    usage: serde_json::Value::Null,
                }),
                ToolLoopMode::SearchThenWrite if call_idx == 0 => Ok(LLMResponse {
                    content: None,
                    reasoning_content: None,
                    tool_calls: vec![ToolCallRequest {
                        id: "review-session-search".to_string(),
                        name: "session_search".to_string(),
                        arguments: serde_json::json!({
                            "query": "rollback order",
                            "limit": 3
                        }),
                        thought_signature: None,
                    }],
                    finish_reason: "tool_calls".to_string(),
                    usage: serde_json::Value::Null,
                }),
                ToolLoopMode::SearchThenWrite if call_idx == 1 => Ok(LLMResponse {
                    content: None,
                    reasoning_content: None,
                    tool_calls: vec![ToolCallRequest {
                        id: "review-memory-after-search".to_string(),
                        name: "memory_manage".to_string(),
                        arguments: serde_json::json!({
                            "action": "add",
                            "target": "memory",
                            "content": "Check rollback order before release verification."
                        }),
                        thought_signature: None,
                    }],
                    finish_reason: "tool_calls".to_string(),
                    usage: serde_json::Value::Null,
                }),
                ToolLoopMode::SearchThenWrite => Ok(LLMResponse {
                    content: Some("review complete".to_string()),
                    reasoning_content: None,
                    tool_calls: Vec::new(),
                    finish_reason: "stop".to_string(),
                    usage: serde_json::Value::Null,
                }),
            }
        }
    }

    fn temp_paths(label: &str) -> Paths {
        let base = std::env::temp_dir().join(format!(
            "blockcell-ghost-background-review-{}-{}",
            label,
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&base).expect("create temp ghost background review dir");
        Paths::with_base(base)
    }

    fn insert_sample_episode(paths: &Paths) -> String {
        let ledger = GhostLedger::open(&paths.ghost_ledger_db()).expect("open ghost ledger");
        ledger
            .insert_episode(NewGhostEpisode {
                boundary_kind: "turn_end".to_string(),
                subject_key: Some("chat:ghost-review".to_string()),
                status: "pending_review".to_string(),
                summary: "learn deploy preference => prefer canary-first rollout".to_string(),
                metadata: serde_json::json!({
                    "boundaryKind": "turn_end",
                    "sessionKey": "cli:ghost-review",
                    "subjectKey": "chat:ghost-review",
                    "userIntentSummary": "learn deploy preference",
                    "assistantOutcomeSummary": "prefer canary-first rollout",
                    "toolCallCount": 0,
                    "memoryWriteCount": 0,
                    "correctionCount": 1,
                    "preferenceCorrectionCount": 1,
                    "complexityScore": 5,
                    "reusableLesson": "Prefer canary-first rollout",
                    "decision": "review_after_response"
                }),
                sources: vec![GhostEpisodeSource {
                    source_type: "session".to_string(),
                    source_key: "cli:ghost-review".to_string(),
                    role: "primary".to_string(),
                }],
            })
            .expect("insert ghost episode")
    }

    #[tokio::test]
    async fn ghost_review_stops_after_lease_loss_before_memory_write() {
        let paths = temp_paths("lease-loss");
        let snapshot = GhostEpisodeSnapshot {
            boundary_kind: blockcell_learning::ghost_learning::GhostLearningBoundaryKind::TurnEnd,
            session_key: Some("cli:lease-loss".to_string()),
            subject_key: Some("chat:lease-loss".to_string()),
            user_intent_summary: "learn deploy preference".to_string(),
            assistant_outcome_summary: "prefer canary-first rollout".to_string(),
            tool_call_count: 0,
            memory_write_count: 0,
            correction_count: 1,
            preference_correction_count: 1,
            complexity_score: 5,
            reusable_lesson: Some("Prefer canary-first rollout".to_string()),
            decision: blockcell_learning::ghost_learning::LearningDecision::ReviewAfterResponse,
            turn_facts: None,
        };
        let provider = ToolLoopReviewProvider::new(ToolLoopMode::WriteFiles);
        let lease_abort = blockcell_core::AbortToken::new();
        lease_abort.cancel();

        let error = run_restricted_review_tool_loop(
            &paths,
            &provider,
            &snapshot,
            &Config::default(),
            None,
            Some(lease_abort),
            review_resources(&AgentServices::local_filesystem()).as_ref(),
        )
        .await
        .expect_err("lost lease must stop review");

        assert!(error.to_string().contains("Lost review lease"));
        let scoped = MemoryFileStore::open_for_session(&paths, "cli:lease-loss").unwrap();
        assert!(scoped.load_snapshot().unwrap().user_block.is_none());
    }

    fn test_runtime_with_background_review(
        paths: Paths,
        provider: Arc<dyn Provider>,
    ) -> AgentRuntime {
        let mut config = Config::default();
        config.agents.defaults.model = "test/mock".to_string();
        config.agents.defaults.provider = Some("test".to_string());
        config.agents.ghost.learning.enabled = true;
        config.agents.ghost.learning.capture_enabled = Some(true);
        config.agents.ghost.learning.write_enabled = Some(false);
        config.agents.ghost.learning.recall_enabled = Some(false);

        let provider_pool = ProviderPool::from_single_provider("test/mock", "test", provider);
        let mut runtime = AgentRuntime::new(config, paths, provider_pool, ToolRegistry::new())
            .expect("create runtime");
        runtime.set_agent_id(Some("default".to_string()));
        runtime
    }

    async fn wait_for_review_runs(paths: &Paths, expected: usize) {
        for _ in 0..50 {
            let ledger = GhostLedger::open(&paths.ghost_ledger_db()).expect("open ghost ledger");
            if ledger.review_run_count().expect("count review runs") >= expected {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("timed out waiting for ghost review runs");
    }

    #[tokio::test]
    async fn ghost_invalid_snapshot_is_dead_lettered_without_provider_call() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::with_base(dir.path().to_path_buf());
        let id = insert_sample_episode(&paths);
        let ledger = GhostLedger::open(&paths.ghost_ledger_db()).unwrap();
        ledger
            .merge_episode_metadata(&id, &serde_json::json!({"boundaryKind": "invalid"}))
            .unwrap();
        let provider = Arc::new(ToolLoopReviewProvider::new(ToolLoopMode::Noop));
        let pool = ProviderPool::from_single_provider("test/mock", "test", provider.clone());
        run_pending_background_reviews(
            &paths,
            pool,
            1,
            &Config::default(),
            review_resources(&AgentServices::local_filesystem()),
        )
        .await
        .unwrap();
        assert_eq!(ledger.dead_letter_count().unwrap(), 1);
        assert_eq!(
            ledger.get_episode(&id).unwrap().unwrap().status,
            "dead_letter"
        );
        assert!(ledger
            .claim_reviewable_episodes(1, "next", 600)
            .unwrap()
            .is_empty());
        assert_eq!(provider.review_calls.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn background_review_runs_after_turn_response() {
        let paths = temp_paths("after-turn");
        let provider = Arc::new(ToolLoopReviewProvider::new(ToolLoopMode::WriteFiles));
        let mut runtime = test_runtime_with_background_review(paths.clone(), provider);

        runtime
            .process_message(InboundMessage {
                channel: "cli".to_string(),
                account_id: None,
                sender_id: "user".to_string(),
                chat_id: "ghost-review".to_string(),
                content: "learn my preferred deploy style".to_string(),
                media: vec![],
                metadata: serde_json::Value::Null,
                timestamp_ms: chrono::Utc::now().timestamp_millis(),
            })
            .await
            .unwrap();

        wait_for_review_runs(&paths, 1).await;

        let ledger = GhostLedger::open(&paths.ghost_ledger_db()).expect("open ghost ledger");
        assert_eq!(ledger.review_run_count().unwrap(), 1);
    }

    #[tokio::test]
    async fn background_review_uses_restricted_tool_loop_only() {
        let paths = temp_paths("tool-loop");
        let episode_id = insert_sample_episode(&paths);
        let provider = Arc::new(ToolLoopReviewProvider::new(ToolLoopMode::WriteFiles));
        let provider_pool =
            ProviderPool::from_single_provider("test/mock", "test", provider.clone());

        let outcome = run_background_review_for_episode(
            &paths,
            provider_pool,
            &episode_id,
            &Config::default(),
            &GhostLedger::open(&paths.ghost_ledger_db()).expect("open ledger"),
            None,
            None,
            review_resources(&AgentServices::local_filesystem()).as_ref(),
        )
        .await
        .expect("run background review");

        assert_eq!(outcome.status, "completed");
        let mut first_seen = provider.seen_tools.lock().unwrap()[0].clone();
        first_seen.sort();
        assert_eq!(
            first_seen,
            vec![
                "memory_manage".to_string(),
                "session_search".to_string(),
                "skill_view".to_string(),
            ]
        );

        assert!(!paths.user_md().exists());
        let normal_scoped = MemoryFileStore::open_for_session(&paths, "cli:ghost-review")
            .expect("open normal scoped memory")
            .load_snapshot()
            .expect("load normal scoped memory");
        assert!(normal_scoped.user_block.is_none());
        let shadow_user_path = paths.memory_dir().join("shadow").join("USER.md");
        let user_memory = std::fs::read_to_string(shadow_user_path).expect("shadow USER memory");
        assert!(user_memory.contains("canary-first rollout"));
        assert!(!paths
            .skills_dir()
            .join("release_verification")
            .join("SKILL.md")
            .exists());

        let ledger = GhostLedger::open(&paths.ghost_ledger_db()).expect("open ghost ledger");
        assert_eq!(ledger.review_run_count().unwrap(), 1);
        let run = ledger
            .get_review_run(&outcome.run_id)
            .expect("review run query")
            .expect("review run exists");
        assert_eq!(
            run.result["mode"],
            serde_json::json!("restricted_tool_loop")
        );
        assert_eq!(run.result["actionCount"], serde_json::json!(1));
        assert_eq!(run.result["classifierCallCount"], serde_json::json!(1));
        assert!(run.result["providerCallCount"].as_u64().unwrap_or_default() <= 2);
        assert_eq!(run.result["skillDeepeningCallCount"], serde_json::json!(0));
        assert!(run.result["dispatchedTargets"].is_array());
        assert!(run.result["failures"].is_array());
        assert!(run.result["output"].is_object());
        assert_eq!(
            run.result["learningFeedback"],
            serde_json::json!(["User profile suggestion saved"])
        );
    }

    #[tokio::test]
    async fn user_scoped_review_stays_in_shadow_even_with_legacy_writes_enabled() {
        let paths = temp_paths("user-scope-recall");
        let episode_id = insert_sample_episode(&paths);
        let provider = Arc::new(ToolLoopReviewProvider::new(ToolLoopMode::WriteFiles));
        let provider_pool = ProviderPool::from_single_provider("test/mock", "test", provider);
        let mut config = Config::default();
        config.agents.ghost.learning.write_enabled = Some(true);
        config.agents.ghost.learning.recall_enabled = Some(true);

        run_background_review_for_episode(
            &paths,
            provider_pool,
            &episode_id,
            &config,
            &GhostLedger::open(&paths.ghost_ledger_db()).expect("open ledger"),
            None,
            None,
            review_resources(&AgentServices::local_filesystem()).as_ref(),
        )
        .await
        .expect("run user scoped review");

        assert!(!paths.user_md().exists());
        let durable_user = std::fs::read_to_string(paths.memory_dir().join("shadow/USER.md"))
            .expect("shadow USER.md");
        assert!(durable_user.contains("canary-first rollout"));
        let index = blockcell_storage::KnowledgeIndex::open(&paths.knowledge_index_db())
            .expect("open knowledge index");
        assert!(index.search("canary-first", 10).unwrap().is_empty());
        let old_session = MemoryFileStore::open_for_session(&paths, "cli:ghost-review")
            .expect("open original session store")
            .load_snapshot()
            .expect("load original session store");
        assert!(old_session.user_block.is_none());

        let builder = ContextBuilder::new(paths, config);
        let messages = builder.build_messages_for_session_mode_with_channel(
            "cli:new-session",
            &[],
            "canary-first",
            &[],
            InteractionMode::General,
            None,
            &HashSet::new(),
            &HashSet::new(),
            "cli",
            false,
            &[],
            &[],
        );
        let runtime_context = messages[messages.len() - 2]
            .content
            .as_str()
            .expect("runtime context");
        assert!(!runtime_context.contains("canary-first rollout"));
    }

    #[tokio::test]
    async fn background_review_noop_does_not_fallback_to_json() {
        let paths = temp_paths("noop");
        let episode_id = insert_sample_episode(&paths);
        let provider = Arc::new(ToolLoopReviewProvider::new(ToolLoopMode::Noop));
        let provider_pool =
            ProviderPool::from_single_provider("test/mock", "test", provider.clone());

        let outcome = run_background_review_for_episode(
            &paths,
            provider_pool,
            &episode_id,
            &Config::default(),
            &GhostLedger::open(&paths.ghost_ledger_db()).expect("open ledger"),
            None,
            None,
            review_resources(&AgentServices::local_filesystem()).as_ref(),
        )
        .await
        .expect("run background review");

        assert_eq!(outcome.status, "completed");
        assert_eq!(provider.review_calls.load(Ordering::SeqCst), 1);
        let ledger = GhostLedger::open(&paths.ghost_ledger_db()).expect("open ghost ledger");
        let run = ledger
            .get_review_run(&outcome.run_id)
            .expect("review run query")
            .expect("review run exists");
        assert_eq!(
            run.result["mode"],
            serde_json::json!("restricted_tool_loop")
        );
        assert_eq!(run.result["actionCount"], serde_json::json!(0));
        assert_eq!(run.result["learningFeedback"], serde_json::json!([]));
    }

    #[tokio::test]
    async fn background_review_can_search_session_before_writing_memory() {
        let paths = temp_paths("session-search");
        let episode_id = insert_sample_episode(&paths);
        let provider = Arc::new(ToolLoopReviewProvider::new(ToolLoopMode::SearchThenWrite));
        let provider_pool =
            ProviderPool::from_single_provider("test/mock", "test", provider.clone());

        let outcome = run_background_review_for_episode(
            &paths,
            provider_pool,
            &episode_id,
            &Config::default(),
            &GhostLedger::open(&paths.ghost_ledger_db()).expect("open ledger"),
            None,
            None,
            review_resources(&AgentServices::local_filesystem()).as_ref(),
        )
        .await
        .expect("run background review");

        assert_eq!(outcome.status, "completed");
        assert!(!paths.memory_md().exists());
        let shadow_memory_path = paths
            .memory_dir()
            .join("shadow")
            .join("sessions")
            .join(blockcell_core::stable_hash_session_key("cli:ghost-review"))
            .join("MEMORY.md");
        let durable_memory =
            std::fs::read_to_string(shadow_memory_path).expect("shadow MEMORY memory");
        assert!(durable_memory.contains("Check rollback order before release verification"));
        let ledger = GhostLedger::open(&paths.ghost_ledger_db()).expect("open ghost ledger");
        let run = ledger
            .get_review_run(&outcome.run_id)
            .expect("review run query")
            .expect("review run exists");
        assert_eq!(run.result["actionCount"], serde_json::json!(2));
        assert_eq!(
            run.result["learningFeedback"],
            serde_json::json!(["Memory suggestion saved"])
        );
        assert_eq!(
            run.result["actions"][0]["tool"],
            serde_json::json!("session_search")
        );
        assert_eq!(run.result["actions"][0]["success"], serde_json::json!(true));
    }

    #[tokio::test]
    async fn background_review_failure_is_recorded_without_json_fallback() {
        let paths = temp_paths("failure");
        let episode_id = insert_sample_episode(&paths);
        let provider = Arc::new(ToolLoopReviewProvider::new(ToolLoopMode::Fail));
        let provider_pool =
            ProviderPool::from_single_provider("test/mock", "test", provider.clone());

        let outcome = run_background_review_for_episode(
            &paths,
            provider_pool,
            &episode_id,
            &Config::default(),
            &GhostLedger::open(&paths.ghost_ledger_db()).expect("open ledger"),
            None,
            None,
            review_resources(&AgentServices::local_filesystem()).as_ref(),
        )
        .await
        .expect("record failed review");

        assert_eq!(outcome.status, "failed");
        assert_eq!(provider.review_calls.load(Ordering::SeqCst), 1);
        let ledger = GhostLedger::open(&paths.ghost_ledger_db()).expect("open ghost ledger");
        let episode = ledger
            .get_episode(&episode_id)
            .expect("get episode")
            .expect("episode exists");
        assert_eq!(episode.status, "review_failed");
        let run = ledger
            .get_review_run(&outcome.run_id)
            .expect("review run query")
            .expect("review run exists");
        assert_eq!(run.status, "failed");
    }

    #[tokio::test]
    async fn background_review_failed_tool_action_marks_review_failed() {
        let paths = temp_paths("failed-tool-action");
        let episode_id = insert_sample_episode(&paths);
        let provider = Arc::new(ToolLoopReviewProvider::new(ToolLoopMode::InvalidToolArgs));
        let provider_pool =
            ProviderPool::from_single_provider("test/mock", "test", provider.clone());

        let outcome = run_background_review_for_episode(
            &paths,
            provider_pool,
            &episode_id,
            &Config::default(),
            &GhostLedger::open(&paths.ghost_ledger_db()).expect("open ledger"),
            None,
            None,
            review_resources(&AgentServices::local_filesystem()).as_ref(),
        )
        .await
        .expect("record failed review");

        assert_eq!(outcome.status, "failed");
        let ledger = GhostLedger::open(&paths.ghost_ledger_db()).expect("open ghost ledger");
        let episode = ledger
            .get_episode(&episode_id)
            .expect("get episode")
            .expect("episode exists");
        assert_eq!(episode.status, "review_failed");
        let run = ledger
            .get_review_run(&outcome.run_id)
            .expect("review run query")
            .expect("review run exists");
        assert_eq!(
            run.result["error"],
            serde_json::json!("Restricted ghost review tool loop had failed tool actions")
        );
        assert_eq!(run.result["details"]["actionCount"], serde_json::json!(1));
        assert!(run.result["details"]["actions"]
            .as_array()
            .expect("actions array")
            .iter()
            .all(|action| action["success"] == serde_json::json!(false)));
    }

    #[tokio::test]
    async fn background_review_disallowed_tool_is_not_executed_and_marks_failed() {
        let paths = temp_paths("disallowed-tool");
        let episode_id = insert_sample_episode(&paths);
        let provider = Arc::new(ToolLoopReviewProvider::new(ToolLoopMode::DisallowedTool));
        let provider_pool =
            ProviderPool::from_single_provider("test/mock", "test", provider.clone());

        let outcome = run_background_review_for_episode(
            &paths,
            provider_pool,
            &episode_id,
            &Config::default(),
            &GhostLedger::open(&paths.ghost_ledger_db()).expect("open ledger"),
            None,
            None,
            review_resources(&AgentServices::local_filesystem()).as_ref(),
        )
        .await
        .expect("record failed review");

        assert_eq!(outcome.status, "failed");
        assert!(!paths.user_md().exists());
        let ledger = GhostLedger::open(&paths.ghost_ledger_db()).expect("open ghost ledger");
        let run = ledger
            .get_review_run(&outcome.run_id)
            .expect("review run query")
            .expect("review run exists");
        let actions = run.result["details"]["actions"]
            .as_array()
            .expect("actions array");
        assert_eq!(actions.len(), 1);
        assert!(actions.iter().all(|action| action["tool"] == "write_file"));
        assert!(actions.iter().all(|action| action["success"] == false));
    }

    #[tokio::test]
    async fn background_review_max_round_exhaustion_marks_failed() {
        let paths = temp_paths("max-rounds");
        let episode_id = insert_sample_episode(&paths);
        let provider = Arc::new(ToolLoopReviewProvider::new(ToolLoopMode::NeverStop));
        let provider_pool =
            ProviderPool::from_single_provider("test/mock", "test", provider.clone());

        let outcome = run_background_review_for_episode(
            &paths,
            provider_pool,
            &episode_id,
            &Config::default(),
            &GhostLedger::open(&paths.ghost_ledger_db()).expect("open ledger"),
            None,
            None,
            review_resources(&AgentServices::local_filesystem()).as_ref(),
        )
        .await
        .expect("record failed review");

        assert_eq!(outcome.status, "failed");
        assert_eq!(provider.review_calls.load(Ordering::SeqCst), 2);
        let ledger = GhostLedger::open(&paths.ghost_ledger_db()).expect("open ghost ledger");
        let run = ledger
            .get_review_run(&outcome.run_id)
            .expect("review run query")
            .expect("review run exists");
        assert_eq!(
            run.result["error"],
            serde_json::json!("Restricted ghost review tool loop exceeded max rounds")
        );
        assert_eq!(run.result["details"]["maxRounds"], serde_json::json!(2));
        assert_eq!(run.result["details"]["roundsUsed"], serde_json::json!(2));
        assert_eq!(
            run.result["details"]["stopReason"],
            serde_json::json!("max_rounds")
        );
        assert_eq!(run.result["details"]["actionCount"], serde_json::json!(2));
    }

    #[tokio::test]
    async fn background_review_call_budget_prevents_long_followup_loop() {
        let paths = temp_paths("stop-on-eighth");
        let episode_id = insert_sample_episode(&paths);
        let provider = Arc::new(ToolLoopReviewProvider::new(ToolLoopMode::StopOnEighthRound));
        let provider_pool =
            ProviderPool::from_single_provider("test/mock", "test", provider.clone());

        let outcome = run_background_review_for_episode(
            &paths,
            provider_pool,
            &episode_id,
            &Config::default(),
            &GhostLedger::open(&paths.ghost_ledger_db()).expect("open ledger"),
            None,
            None,
            review_resources(&AgentServices::local_filesystem()).as_ref(),
        )
        .await
        .expect("run background review");

        assert_eq!(outcome.status, "failed");
        assert_eq!(provider.review_calls.load(Ordering::SeqCst), 2);
        let ledger = GhostLedger::open(&paths.ghost_ledger_db()).expect("open ghost ledger");
        let run = ledger
            .get_review_run(&outcome.run_id)
            .expect("review run query")
            .expect("review run exists");
        assert_eq!(run.result["details"]["maxRounds"], serde_json::json!(2));
        assert_eq!(run.result["details"]["roundsUsed"], serde_json::json!(2));
        assert_eq!(
            run.result["details"]["stopReason"],
            serde_json::json!("max_rounds")
        );
        assert_eq!(run.result["details"]["actionCount"], serde_json::json!(2));
    }
}
