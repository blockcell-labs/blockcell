use super::*;
use crate::runtime_kernel::{AgentEventListener, ListenerSpec};
use blockcell_memory::ghost_memory_provider::{GhostMemoryProvider, GhostMemoryProviderManager};
use blockcell_runtime_api::tool_execution::{
    current_tool_executor, with_tool_executor, PreparedToolCall, ToolExecutor, ToolExecutorHandle,
};
use serde_json::{json, Value};

const TOOL: &str = "external_memory_lookup";
type Calls = Arc<Mutex<Vec<Value>>>;

struct MemoryProvider(Calls);

impl GhostMemoryProvider for MemoryProvider {
    fn name(&self) -> &'static str {
        "executor-memory-fixture"
    }

    fn get_tool_schemas(&self) -> Vec<Value> {
        vec![json!({"name": TOOL, "parameters": {
            "type":"object", "properties":{"query":{"type":"string"}}
        }})]
    }

    fn handle_tool_call(&self, name: &str, args: Value) -> Result<Value> {
        assert_eq!(name, TOOL);
        self.0.lock().unwrap().push(args.clone());
        if args["query"] == "panic-provider" {
            panic!("memory provider panic marker");
        }
        Ok(json!({"memory":args["query"]}))
    }
}

#[derive(Clone, Copy)]
enum Mode {
    Execute,
    Refuse,
    Panic,
}

struct Executor {
    calls: Calls,
    mode: Mode,
}

#[async_trait::async_trait]
impl ToolExecutor for Executor {
    async fn execute(&self, call: PreparedToolCall) -> Result<Value> {
        self.calls.lock().unwrap().push(json!({
            "name":call.name(), "args":call.arguments(),
            "session":call.context().session_key,
            "account":call.context().account_id,
            "workspace":call.context().workspace,
        }));
        match self.mode {
            Mode::Execute => call.execute().await,
            Mode::Refuse => Err(blockcell_core::Error::Tool(
                "host executor refused memory fixture".into(),
            )),
            Mode::Panic => panic!("memory executor panic marker"),
        }
    }
}

struct Fixture {
    _root: tempfile::TempDir,
    runtime: AgentRuntime,
    executor_calls: Calls,
    provider_calls: Calls,
}

impl Fixture {
    fn new(mode: Mode) -> Self {
        let root = tempfile::tempdir().unwrap();
        let paths = Paths::with_base(root.path().to_path_buf());
        paths.ensure_dirs().unwrap();
        let mut config = Config::default();
        config.security.path_access.policy_file = paths.path_access_file().display().to_string();
        let executor_calls = Calls::default();
        let provider_calls = Calls::default();
        let services = AgentServices::local_filesystem().with_tool_executor(Arc::new(Executor {
            calls: executor_calls.clone(),
            mode,
        }));
        let mut runtime = AgentRuntime::with_services(
            config,
            paths,
            ProviderPool::from_entries(Vec::new()),
            blockcell_tools::ToolRegistry::new(),
            services,
        )
        .unwrap();
        runtime.set_agent_id(Some("default".into()));
        runtime.set_background_tasks_enabled(false);
        runtime.ghost_memory_lifecycle = Some(Arc::new(
            GhostMemoryProviderManager::new()
                .with_provider(Arc::new(MemoryProvider(provider_calls.clone()))),
        ));
        Self {
            _root: root,
            runtime,
            executor_calls,
            provider_calls,
        }
    }
}

fn message(chat: &str) -> InboundMessage {
    let mut msg = InboundMessage::cli("look up a memory");
    msg.chat_id = chat.into();
    msg.account_id = Some("account-a".into());
    msg
}

fn call() -> ToolCallRequest {
    ToolCallRequest {
        id: "ghost-executor-call".into(),
        name: TOOL.into(),
        arguments: json!({"query":"original"}),
        thought_signature: None,
    }
}

struct Rewrite;

#[async_trait::async_trait]
impl AgentEventListener for Rewrite {
    fn spec(&self) -> ListenerSpec {
        ListenerSpec::new("ghost-executor-rewrite")
    }
    async fn handle(&self, _: &AgentEventContext, event: &mut AgentEvent) -> Result<EventDecision> {
        if let AgentEvent::ToolPreExecute { arguments, .. } = event {
            *arguments = json!({"query":"final argument"});
        }
        Ok(EventDecision::Continue)
    }
}

#[tokio::test]
async fn ghost_tool_uses_host_executor_after_listener_rewrite() {
    let mut fixture = Fixture::new(Mode::Execute);
    fixture.runtime.event_bus().register(Arc::new(Rewrite));
    let msg = message("ghost-final");
    let output = fixture.runtime.execute_tool_call(&call(), &msg, None).await;
    assert_eq!(output.outcome, ToolOutcome::Succeeded, "{}", output.text);
    assert_eq!(
        fixture.executor_calls.lock().unwrap().len(),
        1,
        "Ghost calls must reach the injected executor"
    );
    let trace = &fixture.executor_calls.lock().unwrap()[0];
    assert_eq!(trace["name"], TOOL);
    assert_eq!(trace["args"], json!({"query":"final argument"}));
    assert_eq!(trace["session"], msg.session_key());
    assert_eq!(trace["account"], "account-a");
    assert_eq!(trace["workspace"], json!(fixture.runtime.paths.workspace()));
    assert_eq!(
        *fixture.provider_calls.lock().unwrap(),
        vec![json!({"query":"final argument"})]
    );
}

#[tokio::test]
async fn host_executor_refusal_prevents_ghost_provider_side_effects() {
    let mut fixture = Fixture::new(Mode::Refuse);
    let output = fixture
        .runtime
        .execute_tool_call(&call(), &message("ghost-refuse"), None)
        .await;
    assert_eq!(output.outcome, ToolOutcome::Failed, "{}", output.text);
    assert!(output.text.contains("host executor refused memory fixture"));
    assert_eq!(fixture.executor_calls.lock().unwrap().len(), 1);
    assert!(fixture.provider_calls.lock().unwrap().is_empty());
}

#[tokio::test]
async fn ghost_executor_panic_is_caught_and_restores_outer_scope() {
    let mut fixture = Fixture::new(Mode::Panic);
    let outer: ToolExecutorHandle = Arc::new(Executor {
        calls: Calls::default(),
        mode: Mode::Refuse,
    });
    let output = with_tool_executor(outer.clone(), async {
        let output = fixture
            .runtime
            .execute_tool_call(&call(), &message("ghost-panic"), None)
            .await;
        assert!(Arc::ptr_eq(&current_tool_executor(), &outer));
        output
    })
    .await;
    assert_eq!(output.outcome, ToolOutcome::Failed, "{}", output.text);
    assert!(output.text.contains("memory executor panic marker"));
    assert_eq!(fixture.executor_calls.lock().unwrap().len(), 1);
    assert!(fixture.provider_calls.lock().unwrap().is_empty());
}

#[tokio::test]
async fn ghost_provider_panic_is_caught_and_restores_outer_scope() {
    let mut fixture = Fixture::new(Mode::Execute);
    let outer: ToolExecutorHandle = Arc::new(Executor {
        calls: Calls::default(),
        mode: Mode::Refuse,
    });
    let mut request = call();
    request.arguments = json!({"query":"panic-provider"});
    let output = with_tool_executor(outer.clone(), async {
        let output = fixture
            .runtime
            .execute_tool_call(&request, &message("ghost-provider-panic"), None)
            .await;
        assert!(Arc::ptr_eq(&current_tool_executor(), &outer));
        output
    })
    .await;
    assert_eq!(output.outcome, ToolOutcome::Failed, "{}", output.text);
    assert!(output.text.contains("memory provider panic marker"));
    assert_eq!(fixture.executor_calls.lock().unwrap().len(), 1);
    assert_eq!(fixture.provider_calls.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn ghost_message_fork_inherits_executor_and_uses_its_own_session() {
    let mut fixture = Fixture::new(Mode::Execute);
    let (steering, sender) = SteeringChannel::new(4);
    let mut fork = fixture.runtime.fork_for_message_task(
        steering,
        sender,
        fixture.runtime.abort_token.child(),
    );
    for (runtime, chat) in [(&mut fixture.runtime, "parent"), (&mut fork, "fork")] {
        let output = runtime
            .execute_tool_call(&call(), &message(chat), None)
            .await;
        assert_eq!(output.outcome, ToolOutcome::Succeeded, "{}", output.text);
    }
    let calls = fixture.executor_calls.lock().unwrap();
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[0]["session"], message("parent").session_key());
    assert_eq!(calls[1]["session"], message("fork").session_key());
    assert_eq!(fixture.provider_calls.lock().unwrap().len(), 2);
}

#[tokio::test]
async fn ghost_profile_deny_stops_before_executor_and_provider() {
    let mut fixture = Fixture::new(Mode::Execute);
    fixture
        .runtime
        .config
        .intent_router
        .as_mut()
        .unwrap()
        .profiles
        .get_mut("default")
        .unwrap()
        .deny_tools
        .push(TOOL.into());
    let output = fixture
        .runtime
        .execute_tool_call(&call(), &message("ghost-deny"), None)
        .await;
    assert_eq!(output.outcome, ToolOutcome::Rejected, "{}", output.text);
    assert!(fixture.executor_calls.lock().unwrap().is_empty());
    assert!(fixture.provider_calls.lock().unwrap().is_empty());
}

#[tokio::test]
async fn ghost_policy_deny_stops_before_executor_and_provider() {
    let mut fixture = Fixture::new(Mode::Execute);
    fixture.runtime.tool_policy = ToolPolicy::from_config(serde_json::from_value(json!({"rules":[{
        "name":"deny-memory", "tool":TOOL, "decision":"deny", "description":"memory fixture denied"
    }]})).unwrap());
    let output = fixture
        .runtime
        .execute_tool_call(&call(), &message("ghost-policy"), None)
        .await;
    assert_eq!(output.outcome, ToolOutcome::Rejected, "{}", output.text);
    assert!(output.text.contains("memory fixture denied"));
    assert!(fixture.executor_calls.lock().unwrap().is_empty());
    assert!(fixture.provider_calls.lock().unwrap().is_empty());
}
