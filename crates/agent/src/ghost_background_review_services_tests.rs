//! Host services must reach a separately owned background reviewer.
use super::*;
use blockcell_core::types::LLMResponse;
use blockcell_memory::ghost_memory_provider::{GhostMemoryProvider, GhostMemoryProviderManager};
use blockcell_runtime_api::tool_execution::{PreparedToolCall, ToolExecutor};
use blockcell_storage::ghost_ledger::NewGhostEpisode;
use blockcell_storage::GhostLedger;
use blockcell_tools::ToolRegistry;
use serde_json::{json, Value};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

const CONTENT: &str = "Batch35 prefers canary-first rollout";

#[derive(Default)]
struct Lifecycle {
    initialized: Mutex<Vec<(String, String)>>,
    writes: Mutex<Vec<(String, String, String)>>,
    shutdowns: AtomicUsize,
}

struct Memory(Arc<Lifecycle>);

impl GhostMemoryProvider for Memory {
    fn name(&self) -> &'static str {
        "background-host-memory"
    }

    fn initialize(&self, session: &str, context: &str) -> Result<()> {
        self.0
            .initialized
            .lock()
            .unwrap()
            .push((session.into(), context.into()));
        Ok(())
    }

    fn on_memory_write(&self, target: &str, action: &str, content: &str) -> Result<()> {
        self.0
            .writes
            .lock()
            .unwrap()
            .push((target.into(), action.into(), content.into()));
        Ok(())
    }

    fn shutdown(&self) -> Result<()> {
        self.0.shutdowns.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
}

#[derive(Default)]
struct Trace {
    factories: AtomicUsize,
    lifecycles: Mutex<Vec<Arc<Lifecycle>>>,
    calls: Mutex<Vec<(String, String, bool)>>,
    results: Mutex<Vec<Value>>,
}

struct Executor {
    trace: Arc<Trace>,
    fail: bool,
    expect_lifecycle: bool,
}

#[async_trait::async_trait]
impl ToolExecutor for Executor {
    async fn execute(&self, call: PreparedToolCall) -> Result<Value> {
        let context = call.context();
        let has_lifecycle = context.ghost_memory_lifecycle.is_some();
        self.trace.calls.lock().unwrap().push((
            call.name().into(),
            context.session_key.clone(),
            has_lifecycle,
        ));
        assert_eq!(context.channel, "ghost");
        assert_eq!(has_lifecycle, self.expect_lifecycle);
        assert!(context.channel_contacts.is_none());
        assert!(context.outbound_tx.is_none());
        if self.fail {
            return Err(Error::Tool("host review executor rejected call".into()));
        }
        let value = call.execute().await?;
        self.trace.results.lock().unwrap().push(value.clone());
        Ok(value)
    }
}

#[derive(Clone, Copy)]
enum Mode {
    Write,
    EmptyParent,
    EmptyParentNoop,
    ModelFailure,
    Disallowed,
    InvalidArguments,
}

struct Model {
    mode: Mode,
    calls: AtomicUsize,
}

#[async_trait::async_trait]
impl blockcell_model_api::Provider for Model {
    async fn chat(&self, messages: &[ChatMessage], tools: &[Value]) -> Result<LLMResponse> {
        let is_review = messages
            .first()
            .and_then(|message| message.content.as_str())
            .is_some_and(|text| text.contains("quiet Ghost learning reviewer"));
        if !is_review {
            return Ok(LLMResponse {
                content: Some("Hello.".into()),
                reasoning_content: None,
                tool_calls: vec![],
                finish_reason: "stop".into(),
                usage: Value::Null,
            });
        }
        self.calls.fetch_add(1, Ordering::SeqCst);
        let names = tools
            .iter()
            .map(|schema| schema["function"]["name"].as_str().unwrap())
            .collect::<Vec<_>>();
        let request: Value = serde_json::from_str(messages[1].content.as_str().unwrap()).unwrap();
        if matches!(self.mode, Mode::EmptyParent | Mode::EmptyParentNoop) {
            assert!(names.is_empty());
            assert_eq!(request["allowedTools"], json!([]));
            assert!(!messages[0]
                .content
                .as_str()
                .unwrap()
                .contains("memory_manage"));
        } else {
            assert_eq!(names.len(), review_allowed_tools().len());
            assert!(names
                .iter()
                .all(|name| review_allowed_tools().contains(name)));
            assert_eq!(request["allowedTools"], json!(review_allowed_tools()));
        }
        if matches!(self.mode, Mode::ModelFailure) {
            return Err(Error::Provider("background fixture model failure".into()));
        }
        let previous = messages.iter().rev().find(|msg| msg.role == "tool");
        if let Some(previous) = previous {
            let value: Value = serde_json::from_str(previous.content.as_str().unwrap()).unwrap();
            if matches!(self.mode, Mode::EmptyParent) {
                assert!(value["error"]
                    .as_str()
                    .unwrap()
                    .contains("not allowed in ghost review"));
            }
            if matches!(self.mode, Mode::Write) && value.get("error").is_none() {
                assert_eq!(value["success"], true);
                assert_eq!(value["target"], "user");
            }
        }
        let finished = previous.is_some() || matches!(self.mode, Mode::EmptyParentNoop);
        Ok(LLMResponse {
            content: finished.then(|| "review complete".into()),
            reasoning_content: None,
            tool_calls: if finished {
                vec![]
            } else {
                vec![ToolCallRequest {
                    id: "batch35-review-write".into(),
                    name: if matches!(self.mode, Mode::Disallowed) {
                        "message"
                    } else {
                        "memory_manage"
                    }
                    .into(),
                    arguments: if matches!(self.mode, Mode::InvalidArguments) {
                        json!({"action": "add", "target": "user"})
                    } else {
                        json!({"action": "add", "target": "user", "scope": "user", "content": CONTENT})
                    },
                    thought_signature: None,
                }]
            },
            finish_reason: if finished { "stop" } else { "tool_calls" }.into(),
            usage: Value::Null,
        })
    }
}

struct Fixture {
    _root: tempfile::TempDir,
    paths: Paths,
    config: Config,
    trace: Arc<Trace>,
    services: AgentServices,
    pool: Arc<ProviderPool>,
    model: Arc<Model>,
}

impl Fixture {
    fn new(enabled: bool, mode: Mode, executor_fails: bool) -> Self {
        let root = tempfile::tempdir().unwrap();
        let paths = Paths::with_base(root.path().to_path_buf());
        paths.ensure_dirs().unwrap();
        let mut config = Config::default();
        config.agents.defaults.model = "test/mock".into();
        config.agents.ghost.learning.write_enabled = Some(true);
        let trace = Arc::new(Trace::default());
        let factory_trace = trace.clone();
        let expected_base = paths.base.clone();
        let services = AgentServices::local_filesystem()
            .with_tool_executor(Arc::new(Executor {
                trace: trace.clone(),
                fail: executor_fails,
                expect_lifecycle: enabled,
            }))
            .with_ghost_memory_provider_factory(Arc::new(move |paths, config, _| {
                assert_eq!(paths.base, expected_base);
                assert_eq!(config.agents.defaults.model, "test/mock");
                factory_trace.factories.fetch_add(1, Ordering::SeqCst);
                Ok(enabled.then(|| {
                    let lifecycle = Arc::new(Lifecycle::default());
                    factory_trace
                        .lifecycles
                        .lock()
                        .unwrap()
                        .push(lifecycle.clone());
                    Arc::new(
                        GhostMemoryProviderManager::new()
                            .with_provider(Arc::new(Memory(lifecycle))),
                    )
                }))
            }));
        let model = Arc::new(Model {
            mode,
            calls: AtomicUsize::new(0),
        });
        let pool = ProviderPool::from_single_provider("test/mock", "test", model.clone());
        Self {
            _root: root,
            paths,
            config,
            trace,
            services,
            pool,
            model,
        }
    }

    fn insert_episode(&self) -> String {
        GhostLedger::open(&self.paths.ghost_ledger_db())
            .unwrap()
            .insert_episode(NewGhostEpisode {
                boundary_kind: "turn_end".into(),
                subject_key: Some("batch35-review".into()),
                status: "pending_review".into(),
                summary: CONTENT.into(),
                metadata: json!({
                    "boundaryKind": "turn_end", "sessionKey": "cli:batch35-review",
                    "subjectKey": "batch35-review", "userIntentSummary": CONTENT,
                    "assistantOutcomeSummary": CONTENT, "toolCallCount": 0,
                    "memoryWriteCount": 0, "correctionCount": 1,
                    "preferenceCorrectionCount": 1, "complexityScore": 5,
                    "reusableLesson": CONTENT, "decision": "review_after_response"
                }),
                sources: vec![],
            })
            .unwrap()
    }

    async fn run(&self, limit: usize) -> Vec<GhostBackgroundReviewOutcome> {
        run_pending_background_reviews(
            &self.paths,
            self.pool.clone(),
            limit,
            &self.config,
            review_resources(&self.services),
        )
        .await
        .unwrap()
    }

    fn assert_review_result(&self, outcome: &GhostBackgroundReviewOutcome, status: &str) -> Value {
        assert_eq!(outcome.status, status);
        let ledger = GhostLedger::open(&self.paths.ghost_ledger_db()).unwrap();
        let run = ledger.get_review_run(&outcome.run_id).unwrap().unwrap();
        assert_eq!(run.status, status);
        run.result
    }
}

fn assert_closed(lifecycle: &Lifecycle) {
    assert_eq!(
        *lifecycle.initialized.lock().unwrap(),
        vec![("ghost_background_review".into(), "reviewer".into())]
    );
    assert_eq!(lifecycle.shutdowns.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn each_review_owns_factory_instance_and_never_closes_main_manager() {
    let fixture = Fixture::new(true, Mode::Write, false);
    let main = fixture
        .services
        .ghost_memory_provider(&fixture.paths, &fixture.config)
        .unwrap()
        .unwrap();
    main.initialize_all("main-session", "main-agent");
    fixture.insert_episode();
    fixture.insert_episode();
    let outcomes = fixture.run(2).await;
    assert_eq!(outcomes.len(), 2);
    for outcome in &outcomes {
        let result = fixture.assert_review_result(outcome, "completed");
        assert_eq!(result["actions"][0]["result"]["success"], true);
    }
    assert_eq!(fixture.trace.factories.load(Ordering::SeqCst), 3);
    let lifecycles = fixture.trace.lifecycles.lock().unwrap();
    assert_eq!(lifecycles.len(), 3);
    assert_eq!(lifecycles[0].shutdowns.load(Ordering::SeqCst), 0);
    assert!(lifecycles[0].writes.lock().unwrap().is_empty());
    assert!(!Arc::ptr_eq(&lifecycles[1], &lifecycles[2]));
    for lifecycle in &lifecycles[1..] {
        assert_closed(lifecycle);
        assert_eq!(
            *lifecycle.writes.lock().unwrap(),
            vec![("user".into(), "add".into(), CONTENT.into())]
        );
    }
    assert!(!fixture.paths.user_md().exists());
    assert!(
        std::fs::read_to_string(fixture.paths.memory_dir().join("shadow/USER.md"))
            .unwrap()
            .contains(CONTENT)
    );
    main.shutdown_all();
    assert_eq!(lifecycles[0].shutdowns.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn none_selection_reaches_real_tool_context_without_local_manager_fallback() {
    let fixture = Fixture::new(false, Mode::Write, false);
    fixture.insert_episode();
    let outcomes = fixture.run(1).await;
    fixture.assert_review_result(&outcomes[0], "completed");
    assert_eq!(fixture.trace.factories.load(Ordering::SeqCst), 1);
    assert!(fixture.trace.lifecycles.lock().unwrap().is_empty());
    assert_eq!(
        *fixture.trace.calls.lock().unwrap(),
        vec![("memory_manage".into(), "cli:batch35-review".into(), false)]
    );
    assert!(
        std::fs::read_to_string(fixture.paths.memory_dir().join("shadow/USER.md"))
            .unwrap()
            .contains(CONTENT)
    );
}

#[tokio::test]
async fn spawned_review_releases_unrelated_session_factory_before_first_poll() {
    let fixture = Fixture::new(true, Mode::Write, false);
    let marker = Arc::new(());
    let retained = Arc::downgrade(&marker);
    let services = fixture
        .services
        .with_session_event_log_factory(Arc::new(move |_| {
            let _keep_alive = &marker;
            panic!("review should not open a session event log")
        }));
    let review = review_resources(&services);
    drop(services);
    let task =
        spawn_pending_background_reviews(fixture.paths, fixture.pool, 1, fixture.config, review);
    assert!(retained.upgrade().is_none());
    task.await.unwrap();
}

#[tokio::test]
async fn spawned_reviewer_passes_real_registry_operation_through_host_executor() {
    let fixture = Fixture::new(true, Mode::Write, false);
    fixture.insert_episode();
    spawn_pending_background_reviews(
        fixture.paths.clone(),
        fixture.pool.clone(),
        1,
        fixture.config.clone(),
        review_resources(&fixture.services),
    )
    .await
    .unwrap();
    assert_eq!(fixture.trace.calls.lock().unwrap().len(), 1);
    let results = fixture.trace.results.lock().unwrap();
    assert_eq!(results.len(), 1);
    assert_eq!(results[0]["success"], true);
    assert_eq!(fixture.model.calls.load(Ordering::SeqCst), 2);
    let ledger = GhostLedger::open(&fixture.paths.ghost_ledger_db()).unwrap();
    assert_eq!(
        ledger.latest_review_run_status().unwrap().as_deref(),
        Some("completed")
    );
    assert!(
        std::fs::read_to_string(fixture.paths.memory_dir().join("shadow/USER.md"))
            .unwrap()
            .contains(CONTENT)
    );
    assert_closed(&fixture.trace.lifecycles.lock().unwrap()[0]);
}

#[tokio::test]
async fn model_failure_records_failure_and_shuts_down_independent_manager() {
    let fixture = Fixture::new(true, Mode::ModelFailure, false);
    fixture.insert_episode();
    let outcomes = fixture.run(1).await;
    let result = fixture.assert_review_result(&outcomes[0], "failed");
    assert!(result["error"]
        .as_str()
        .unwrap()
        .contains("background fixture model failure"));
    assert_eq!(fixture.trace.factories.load(Ordering::SeqCst), 1);
    assert_closed(&fixture.trace.lifecycles.lock().unwrap()[0]);
    assert!(fixture.trace.calls.lock().unwrap().is_empty());
}

#[tokio::test]
async fn executor_failure_records_failure_and_shuts_down_without_inline_retry() {
    let fixture = Fixture::new(true, Mode::Write, true);
    fixture.insert_episode();
    let outcomes = fixture.run(1).await;
    let result = fixture.assert_review_result(&outcomes[0], "failed");
    assert!(result
        .to_string()
        .contains("host review executor rejected call"));
    assert_eq!(fixture.trace.calls.lock().unwrap().len(), 1);
    assert!(fixture.trace.results.lock().unwrap().is_empty());
    assert!(!fixture.paths.user_md().exists());
    let lifecycles = fixture.trace.lifecycles.lock().unwrap();
    assert_closed(&lifecycles[0]);
    assert!(lifecycles[0].writes.lock().unwrap().is_empty());
}

#[tokio::test]
async fn foreign_review_parent_fails_without_falling_back_to_default_tools() {
    let fixture = Fixture::new(true, Mode::Write, false);
    fixture.insert_episode();
    let outcomes = run_pending_background_reviews(
        &fixture.paths,
        fixture.pool.clone(),
        1,
        &fixture.config,
        fixture
            .services
            .review_services(ToolCatalog::bind(()), Arc::default()),
    )
    .await
    .unwrap();
    fixture.assert_review_result(&outcomes[0], "failed");
    assert_eq!(fixture.model.calls.load(Ordering::SeqCst), 0);
    assert!(fixture.trace.calls.lock().unwrap().is_empty());
    assert_closed(&fixture.trace.lifecycles.lock().unwrap()[0]);
}

#[tokio::test]
async fn disallowed_tool_never_reaches_host_executor() {
    let fixture = Fixture::new(true, Mode::Disallowed, false);
    fixture.insert_episode();
    let outcomes = fixture.run(1).await;
    let result = fixture.assert_review_result(&outcomes[0], "failed");
    assert!(result.to_string().contains("not allowed in ghost review"));
    assert!(fixture.trace.calls.lock().unwrap().is_empty());
    assert_eq!(fixture.trace.factories.load(Ordering::SeqCst), 1);
    assert_closed(&fixture.trace.lifecycles.lock().unwrap()[0]);
}

#[tokio::test]
async fn registry_rejects_invalid_arguments_before_host_executor() {
    let fixture = Fixture::new(true, Mode::InvalidArguments, false);
    fixture.insert_episode();
    let outcomes = fixture.run(1).await;
    let result = fixture.assert_review_result(&outcomes[0], "failed");
    assert_eq!(result["details"]["actions"][0]["success"], false);
    assert!(fixture.trace.calls.lock().unwrap().is_empty());
    assert_eq!(fixture.trace.factories.load(Ordering::SeqCst), 1);
    assert_closed(&fixture.trace.lifecycles.lock().unwrap()[0]);
}

async fn schedule_runtime_review(
    fixture: &Fixture,
    registry: ToolRegistry,
) -> (crate::AgentRuntime, String) {
    let mut config = fixture.config.clone();
    config.agents.defaults.provider = Some("test".into());
    config.agents.ghost.learning.enabled = true;
    config.agents.ghost.learning.capture_enabled = Some(true);
    config.agents.ghost.learning.recall_enabled = Some(false);
    config.security.path_access.policy_file =
        fixture.paths.path_access_file().display().to_string();
    let mut runtime = crate::AgentRuntime::with_services(
        config,
        fixture.paths.clone(),
        fixture.pool.clone(),
        registry,
        fixture.services.clone(),
    )
    .unwrap();
    runtime.set_agent_id(Some("default".into()));
    runtime.set_background_tasks_enabled(true);
    // Seed one eligible episode so the test measures real turn-end scheduling
    // independently of the classifier's decision for a harmless greeting.
    let episode = fixture.insert_episode();
    let reply = runtime
        .process_message(blockcell_core::InboundMessage::cli("Hello."))
        .await
        .unwrap();
    assert!(reply.contains("Hello."));
    runtime.wait_for_background_tasks().await;
    (runtime, episode)
}

#[tokio::test]
async fn runtime_pending_review_empty_parent_can_finish_without_tools() {
    let fixture = Fixture::new(true, Mode::EmptyParentNoop, false);
    let registry = blockcell_tools::BuiltinToolCatalog::from_package_ids(&[])
        .unwrap()
        .build();
    let (_runtime, episode) = schedule_runtime_review(&fixture, registry).await;
    assert_eq!(fixture.model.calls.load(Ordering::SeqCst), 1);
    assert!(fixture.trace.calls.lock().unwrap().is_empty());
    let ledger = GhostLedger::open(&fixture.paths.ghost_ledger_db()).unwrap();
    assert_eq!(
        ledger.get_episode(&episode).unwrap().unwrap().status,
        "reviewed"
    );
    assert_closed(&fixture.trace.lifecycles.lock().unwrap()[1]);
}

#[tokio::test]
async fn runtime_pending_review_empty_parent_rejects_unregistered_write() {
    let fixture = Fixture::new(true, Mode::EmptyParent, false);
    let registry = blockcell_tools::BuiltinToolCatalog::from_package_ids(&[])
        .unwrap()
        .build();
    let (_runtime, episode) = schedule_runtime_review(&fixture, registry).await;
    assert_eq!(fixture.model.calls.load(Ordering::SeqCst), 2);
    assert!(fixture.trace.calls.lock().unwrap().is_empty());
    let ledger = GhostLedger::open(&fixture.paths.ghost_ledger_db()).unwrap();
    assert_eq!(
        ledger.get_episode(&episode).unwrap().unwrap().status,
        "review_failed"
    );
    let lifecycles = fixture.trace.lifecycles.lock().unwrap();
    assert_eq!(lifecycles.len(), 2);
    assert_eq!(lifecycles[0].shutdowns.load(Ordering::SeqCst), 0);
    assert_closed(&lifecycles[1]);
    assert!(lifecycles[1].writes.lock().unwrap().is_empty());
}

#[tokio::test]
async fn runtime_learning_schedule_inherits_services_and_keeps_main_manager_alive() {
    let fixture = Fixture::new(true, Mode::Write, false);
    let (_runtime, episode) = schedule_runtime_review(&fixture, ToolRegistry::new()).await;
    let ledger = GhostLedger::open(&fixture.paths.ghost_ledger_db()).unwrap();
    assert_eq!(
        ledger.get_episode(&episode).unwrap().unwrap().status,
        "reviewed"
    );
    assert_eq!(
        ledger.latest_review_run_status().unwrap().as_deref(),
        Some("completed")
    );
    assert_eq!(fixture.trace.factories.load(Ordering::SeqCst), 2);
    assert_eq!(
        *fixture.trace.calls.lock().unwrap(),
        vec![("memory_manage".into(), "cli:batch35-review".into(), true)]
    );
    assert_eq!(fixture.trace.results.lock().unwrap()[0]["success"], true);
    assert!(
        std::fs::read_to_string(fixture.paths.memory_dir().join("shadow/USER.md"))
            .unwrap()
            .contains(CONTENT)
    );
    let lifecycles = fixture.trace.lifecycles.lock().unwrap();
    assert_eq!(lifecycles.len(), 2);
    assert_eq!(lifecycles[0].shutdowns.load(Ordering::SeqCst), 0);
    assert!(lifecycles[0].writes.lock().unwrap().is_empty());
    assert_closed(&lifecycles[1]);
    assert_eq!(lifecycles[1].writes.lock().unwrap().len(), 1);
}
