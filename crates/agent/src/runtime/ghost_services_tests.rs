//! Host assembly regressions: no private-field provider installation.
use super::*;
use blockcell_core::types::{ChatMessage, LLMResponse};
use blockcell_memory::ghost_memory_provider::GhostMemoryProviderManager;
use blockcell_runtime_api::ghost_memory::GhostMemoryProvider;
use blockcell_runtime_api::tool_execution::{PreparedToolCall, ToolExecutor};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicUsize, Ordering};

const TOOL: &str = "external_memory_lookup";
const MARKER: &str = "host-ghost-service-marker";

#[derive(Default)]
struct Trace {
    factories: AtomicUsize,
    initialized: Mutex<Vec<(String, String)>>,
    shutdowns: AtomicUsize,
    prefetch_calls: Mutex<Vec<(String, String, usize)>>,
    provider_calls: Mutex<Vec<Value>>,
    executor_calls: Mutex<Vec<String>>,
    model_messages: Mutex<Vec<Vec<ChatMessage>>>,
    model_tools: Mutex<Vec<Vec<Value>>>,
}

struct ExternalMemory(Arc<Trace>);

impl GhostMemoryProvider for ExternalMemory {
    fn name(&self) -> &'static str {
        "host-memory"
    }

    fn initialize(&self, session: &str, context: &str) -> Result<()> {
        self.0
            .initialized
            .lock()
            .unwrap()
            .push((session.into(), context.into()));
        Ok(())
    }

    fn shutdown(&self) -> Result<()> {
        self.0.shutdowns.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }

    fn build_system_prompt(&self) -> Result<String> {
        Ok(MARKER.into())
    }

    fn prefetch(&self, query: &str, session_id: &str, max_items: usize) -> Result<String> {
        self.0
            .prefetch_calls
            .lock()
            .unwrap()
            .push((query.into(), session_id.into(), max_items));
        Ok(MARKER.into())
    }

    fn get_tool_schemas(&self) -> Vec<Value> {
        vec![
            json!({"name": TOOL, "description": "Look up fixture memory", "parameters": {
                "type": "object", "properties": {"query": {"type": "string"}}, "required": ["query"]
            }}),
        ]
    }

    fn handle_tool_call(&self, name: &str, args: Value) -> Result<Value> {
        assert_eq!(name, TOOL);
        self.0.provider_calls.lock().unwrap().push(args.clone());
        Ok(json!({"memory": MARKER, "query": args["query"]}))
    }
}

struct Executor(Arc<Trace>);

#[async_trait::async_trait]
impl ToolExecutor for Executor {
    async fn execute(&self, call: PreparedToolCall) -> Result<Value> {
        self.0
            .executor_calls
            .lock()
            .unwrap()
            .push(call.context().session_key.clone());
        call.execute().await
    }
}

struct Model(Arc<Trace>);

#[async_trait::async_trait]
impl blockcell_model_api::Provider for Model {
    async fn chat(&self, messages: &[ChatMessage], tools: &[Value]) -> Result<LLMResponse> {
        self.0
            .model_messages
            .lock()
            .unwrap()
            .push(messages.to_vec());
        self.0.model_tools.lock().unwrap().push(tools.to_vec());
        let result = messages.iter().rev().find(|msg| msg.role == "tool");
        Ok(LLMResponse {
            content: result.map(|msg| msg.content.to_string()),
            reasoning_content: None,
            tool_calls: if result.is_some() {
                vec![]
            } else {
                vec![request()]
            },
            finish_reason: if result.is_some() {
                "stop"
            } else {
                "tool_calls"
            }
            .into(),
            usage: Value::Null,
        })
    }
}

fn request() -> ToolCallRequest {
    ToolCallRequest {
        id: "host-ghost-service-call".into(),
        name: TOOL.into(),
        arguments: json!({"query": "canary rollout"}),
        thought_signature: None,
    }
}

fn message(chat: &str) -> InboundMessage {
    let mut msg = InboundMessage::cli("look up my rollout preference");
    msg.chat_id = chat.into();
    msg
}

struct Fixture {
    _root: tempfile::TempDir,
    runtime: AgentRuntime,
    trace: Arc<Trace>,
}

impl Fixture {
    fn new(enabled: bool) -> Self {
        let root = tempfile::tempdir().unwrap();
        let paths = Paths::with_base(root.path().to_path_buf());
        paths.ensure_dirs().unwrap();
        let mut config = Config::default();
        config.agents.defaults.model = "test/mock".into();
        config.agents.defaults.provider = Some("test".into());
        config.agents.ghost.learning.capture_enabled = Some(false);
        // Existing runtime prompt injection uses recall/prefetch, independently
        // of capture and the compatibility build_system_prompt API.
        config.agents.ghost.learning.recall_enabled = Some(true);
        config.agents.ghost.learning.recall_max_items = 4;
        config.agents.ghost.learning.recall_token_budget = 1200;
        config.memory.knowledge_system.memory_recall.chat = true;
        config.memory.knowledge_system.memory_recall.general = true;
        config.memory.knowledge_system.memory_recall.skill = true;
        config.security.path_access.policy_file = paths.path_access_file().display().to_string();
        let trace = Arc::new(Trace::default());
        let injected = trace.clone();
        let expected_base = paths.base.clone();
        let services = AgentServices::local_filesystem()
            .with_tool_executor(Arc::new(Executor(trace.clone())))
            .with_ghost_memory_provider_factory(Arc::new(move |paths, config, _| {
                assert_eq!(paths.base, expected_base);
                assert_eq!(config.agents.defaults.model, "test/mock");
                injected.factories.fetch_add(1, Ordering::SeqCst);
                Ok(enabled.then(|| {
                    Arc::new(
                        GhostMemoryProviderManager::new()
                            .with_provider(Arc::new(ExternalMemory(injected.clone()))),
                    )
                }))
            }));
        let pool =
            ProviderPool::from_single_provider("test/mock", "test", Arc::new(Model(trace.clone())));
        let mut runtime = AgentRuntime::with_services(
            config,
            paths,
            pool,
            blockcell_tools::ToolRegistry::new(),
            services,
        )
        .unwrap();
        runtime.set_agent_id(Some("default".into()));
        runtime.set_background_tasks_enabled(false);
        Self {
            _root: root,
            runtime,
            trace,
        }
    }
}

#[tokio::test]
async fn injected_ghost_prompt_schema_and_tool_reach_real_model_pipeline() {
    let mut fixture = Fixture::new(true);
    let msg = message("host-ghost-model");
    let result = fixture.runtime.process_message(msg.clone()).await.unwrap();
    assert!(result.contains(MARKER), "{result}");
    assert_eq!(
        *fixture.trace.prefetch_calls.lock().unwrap(),
        vec![(msg.content.clone(), msg.session_key(), 4)],
        "recall must query the injected provider for this session"
    );
    // This compatibility API is available, but is not the runtime's model
    // prompt injection path. Do not infer model delivery from this assertion.
    assert!(fixture
        .runtime
        .ghost_memory_lifecycle
        .as_ref()
        .unwrap()
        .build_system_prompt()
        .contains(MARKER));
    assert!(
        fixture
            .trace
            .model_messages
            .lock()
            .unwrap()
            .first()
            .is_some_and(|messages| {
                messages.iter().any(|msg| {
                    msg.role == "user"
                        && msg.content.to_string().contains("<memory-context>")
                        && msg.content.to_string().contains(MARKER)
                })
            }),
        "injected recall must reach the first model request before any tool result"
    );
    assert!(
        fixture
            .trace
            .model_tools
            .lock()
            .unwrap()
            .iter()
            .any(|tools| {
                tools
                    .iter()
                    .any(|schema| schema["function"]["name"] == TOOL)
            }),
        "injected tool schema must reach the model"
    );
    assert_eq!(
        *fixture.trace.provider_calls.lock().unwrap(),
        vec![request().arguments]
    );
    assert_eq!(
        *fixture.trace.executor_calls.lock().unwrap(),
        vec![msg.session_key()]
    );
}

#[test]
fn injected_ghost_factory_and_initialization_run_once_at_construction() {
    let fixture = Fixture::new(true);
    assert_eq!(fixture.trace.factories.load(Ordering::SeqCst), 1);
    assert_eq!(
        *fixture.trace.initialized.lock().unwrap(),
        vec![("runtime".into(), "primary".into())]
    );
    assert_eq!(
        fixture
            .runtime
            .ghost_memory_lifecycle
            .as_ref()
            .unwrap()
            .provider_count(),
        1
    );
}

fn assert_required_factory_error_precedes_ghost_initialization(fail_catalog: bool) {
    let root = tempfile::tempdir().unwrap();
    let paths = Paths::with_base(root.path().to_path_buf());
    paths.ensure_dirs().unwrap();
    let mut config = Config::default();
    config.security.path_access.policy_file = paths.path_access_file().display().to_string();
    let trace = Arc::new(Trace::default());
    let injected = trace.clone();
    let expected_base = paths.base.clone();
    let services = AgentServices::local_filesystem().with_ghost_memory_provider_factory(Arc::new(
        move |paths, _config, _| {
            assert_eq!(paths.base, expected_base);
            injected.factories.fetch_add(1, Ordering::SeqCst);
            Ok(Some(Arc::new(
                GhostMemoryProviderManager::new()
                    .with_provider(Arc::new(ExternalMemory(injected.clone()))),
            )))
        },
    ));
    let failed_factory_calls = Arc::new(AtomicUsize::new(0));
    let calls = failed_factory_calls.clone();
    let marker = if fail_catalog {
        "selected agent catalog factory failed"
    } else {
        "selected task record factory failed"
    };
    let services = if fail_catalog {
        services.with_agent_definition_catalog_factory(Arc::new(move |_| {
            calls.fetch_add(1, Ordering::SeqCst);
            Err(blockcell_core::Error::Storage(marker.into()))
        }))
    } else {
        services.with_task_record_store_factory(Arc::new(move |_| {
            calls.fetch_add(1, Ordering::SeqCst);
            Err(blockcell_core::Error::Storage(marker.into()))
        }))
    };
    let outcome = AgentRuntime::with_services(
        config,
        paths,
        ProviderPool::from_entries(vec![]),
        blockcell_tools::ToolRegistry::new(),
        services,
    );
    let error = match outcome {
        Err(error) => error,
        Ok(_) => panic!("a required factory error must not fall back to a local backend"),
    };
    assert!(
        matches!(&error, blockcell_core::Error::Storage(reason) if reason == marker),
        "the selected factory error must propagate unchanged: {error}"
    );
    assert_eq!(failed_factory_calls.load(Ordering::SeqCst), 1);
    assert_eq!(
        trace.factories.load(Ordering::SeqCst),
        1,
        "the selected Ghost factory must actually construct its provider"
    );
    assert!(
        trace.initialized.lock().unwrap().is_empty(),
        "Ghost initialization must wait until all required factories succeed"
    );
    assert_eq!(
        trace.shutdowns.load(Ordering::SeqCst),
        0,
        "an uninitialized provider must not receive compensating shutdown"
    );
}

#[test]
fn required_catalog_factory_error_does_not_initialize_ghost() {
    assert_required_factory_error_precedes_ghost_initialization(true);
}

#[test]
fn required_task_record_factory_error_does_not_initialize_ghost() {
    assert_required_factory_error_precedes_ghost_initialization(false);
}

#[tokio::test]
async fn message_fork_shares_injected_ghost_without_factory_or_initialization_repeat() {
    let mut fixture = Fixture::new(true);
    let (steering, sender) = SteeringChannel::new(4);
    let mut fork = fixture.runtime.fork_for_message_task(
        steering,
        sender,
        fixture.runtime.abort_token.child(),
    );
    for (runtime, chat) in [
        (&mut fixture.runtime, "host-ghost-parent"),
        (&mut fork, "host-ghost-fork"),
    ] {
        let output = runtime
            .execute_tool_call(&request(), &message(chat), None)
            .await;
        assert_eq!(output.outcome, ToolOutcome::Succeeded, "{}", output.text);
        assert!(output.text.contains(MARKER));
    }
    assert_eq!(fixture.trace.factories.load(Ordering::SeqCst), 1);
    assert_eq!(fixture.trace.initialized.lock().unwrap().len(), 1);
    assert_eq!(fixture.trace.provider_calls.lock().unwrap().len(), 2);
    assert_eq!(
        *fixture.trace.executor_calls.lock().unwrap(),
        vec![
            message("host-ghost-parent").session_key(),
            message("host-ghost-fork").session_key()
        ]
    );
    assert!(Arc::ptr_eq(
        fixture.runtime.ghost_memory_lifecycle.as_ref().unwrap(),
        fork.ghost_memory_lifecycle.as_ref().unwrap()
    ));
}

#[tokio::test]
async fn explicit_none_has_no_local_fallback_in_parent_or_message_fork() {
    let mut fixture = Fixture::new(false);
    assert!(
        fixture.runtime.ghost_memory_lifecycle.is_none(),
        "None explicitly disables providers"
    );
    let (steering, sender) = SteeringChannel::new(4);
    let fork = fixture.runtime.fork_for_message_task(
        steering,
        sender,
        fixture.runtime.abort_token.child(),
    );
    assert!(fork.ghost_memory_lifecycle.is_none());
    let output = fixture
        .runtime
        .execute_tool_call(&request(), &message("host-ghost-none"), None)
        .await;
    assert_ne!(output.outcome, ToolOutcome::Succeeded);
    assert_eq!(fixture.trace.factories.load(Ordering::SeqCst), 1);
    assert!(fixture.trace.initialized.lock().unwrap().is_empty());
    assert!(fixture.trace.provider_calls.lock().unwrap().is_empty());
    assert!(fixture.trace.executor_calls.lock().unwrap().is_empty());
}

#[tokio::test]
async fn spawned_independent_runtime_inherits_ghost_factory() {
    let fixture = Fixture::new(true);
    let origin = message("host-ghost-spawn-origin");
    let context = fixture.runtime.build_tool_context(&origin, None);
    let spawned = context
        .runtime_handle
        .unwrap()
        .subagents()
        .spawn(
            blockcell_runtime_api::subagent::SubagentRequest::independent(
                "look up my rollout preference".to_string(),
                "ghost service child".into(),
            ),
        )
        .await
        .unwrap();
    let id = spawned.id();
    let task = tokio::time::timeout(std::time::Duration::from_secs(30), async {
        loop {
            if let Some(task) = fixture.runtime.task_manager.get_task(id).await {
                if matches!(
                    task.status,
                    crate::task_manager::TaskStatus::Failed
                        | crate::task_manager::TaskStatus::Cancelled
                ) {
                    break task;
                }
                // Completed is published before delegation hooks and delivery.
                // Wait for delivery as well, so fixture IO is finished.
                let delivered = fixture
                    .runtime
                    .session_store
                    .load(&origin.session_key())
                    .unwrap()
                    .iter()
                    .any(|msg| msg.id.as_deref() == Some(format!("subagent-result:{id}").as_str()));
                if task.status == crate::task_manager::TaskStatus::Completed && delivered {
                    break task;
                }
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("spawned child must terminate before fixture is dropped");
    assert_eq!(
        task.status,
        crate::task_manager::TaskStatus::Completed,
        "{task:?}"
    );
    assert_eq!(fixture.trace.factories.load(Ordering::SeqCst), 2);
    assert_eq!(fixture.trace.initialized.lock().unwrap().len(), 2);
    assert_eq!(fixture.trace.provider_calls.lock().unwrap().len(), 1);
    assert_eq!(fixture.trace.executor_calls.lock().unwrap().len(), 1);
}

#[test]
fn enabled_ghost_keeps_one_builtin_and_trait_identity() {
    let root = tempfile::tempdir().unwrap();
    let paths = Paths::with_base(root.path().to_path_buf());
    paths.ensure_dirs().unwrap();
    let mut config = Config::default();
    config.agents.ghost.learning.capture_enabled = Some(true);
    config.security.path_access.policy_file = paths.path_access_file().display().to_string();
    let runtime = AgentRuntime::with_services(
        config,
        paths,
        ProviderPool::from_entries(vec![]),
        blockcell_tools::ToolRegistry::new(),
        AgentServices::local_filesystem(),
    )
    .unwrap();
    assert_eq!(
        runtime
            .ghost_memory_lifecycle
            .as_ref()
            .unwrap()
            .provider_count(),
        1
    );
    let api_provider: Arc<dyn GhostMemoryProvider> = Arc::new(ExternalMemory(Arc::default()));
    let manager = GhostMemoryProviderManager::new()
        .with_provider(api_provider)
        .with_provider(Arc::new(ExternalMemory(Arc::default())));
    assert_eq!(
        manager.provider_count(),
        1,
        "second external provider is still rejected"
    );
}
