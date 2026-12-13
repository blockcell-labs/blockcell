//! Unexecuted injection regressions. The parent module wires this file in.
//! Calls the tool pipeline and prefetch directly; no model turns or process probes.

use super::*;
use crate::runtime_kernel::{AgentEventListener, ListenerSpec};
use blockcell_runtime_api::tool_execution::{
    current_tool_executor, with_tool_executor, PreparedToolCall, ToolExecutor, ToolExecutorHandle,
};
use serde_json::{json, Value};
use tempfile::TempDir;

type Calls = Arc<Mutex<Vec<(String, Value)>>>;

#[derive(Default)]
struct RecordingExecutor {
    calls: Calls,
}

#[async_trait::async_trait]
impl ToolExecutor for RecordingExecutor {
    async fn execute(&self, call: PreparedToolCall) -> Result<Value> {
        self.calls
            .lock()
            .unwrap()
            .push((call.name().to_owned(), call.arguments().clone()));
        call.execute().await
    }
}

struct PanickingExecutor {
    calls: Calls,
}

#[async_trait::async_trait]
impl ToolExecutor for PanickingExecutor {
    async fn execute(&self, call: PreparedToolCall) -> Result<Value> {
        self.calls
            .lock()
            .unwrap()
            .push((call.name().to_owned(), call.arguments().clone()));
        panic!("injected executor panic marker");
    }
}

struct RewriteArguments {
    arguments: Value,
}

#[async_trait::async_trait]
impl AgentEventListener for RewriteArguments {
    fn spec(&self) -> ListenerSpec {
        ListenerSpec::new("tool-execution-rewrite")
    }

    async fn handle(&self, _: &AgentEventContext, event: &mut AgentEvent) -> Result<EventDecision> {
        if let AgentEvent::ToolPreExecute { arguments, .. } = event {
            *arguments = self.arguments.clone();
        }
        Ok(EventDecision::Continue)
    }
}

/// A real file operation behind the registry, counted separately from the executor.
struct FileTool {
    name: &'static str,
    bodies: Calls,
}

#[async_trait::async_trait]
impl blockcell_tools::Tool for FileTool {
    fn schema(&self) -> blockcell_runtime_api::ToolSchema {
        blockcell_runtime_api::ToolSchema {
            name: self.name.into(),
            description: "tool execution injection fixture".into(),
            parameters: json!({"type":"object", "properties":{
                "path":{"type":"string"}, "content":{"type":"string"}
            }, "required":["path"]}),
        }
    }

    fn validate(&self, params: &Value) -> Result<()> {
        assert!(params["path"].is_string());
        Ok(())
    }

    fn idempotency(&self, _: &Value) -> Idempotency {
        if self.name == "read_file" {
            Idempotency::Safe
        } else {
            Idempotency::Unknown
        }
    }

    async fn execute(
        &self,
        ctx: blockcell_runtime_api::ToolContext,
        params: Value,
    ) -> Result<Value> {
        self.bodies
            .lock()
            .unwrap()
            .push((self.name.into(), params.clone()));
        let path = ctx.workspace.join(params["path"].as_str().unwrap());
        if self.name == "write_file" {
            std::fs::write(&path, params["content"].as_str().unwrap()).unwrap();
            Ok(json!({"written":path}))
        } else {
            Ok(json!({"content":std::fs::read_to_string(path).unwrap()}))
        }
    }
}

struct Fixture {
    runtime: AgentRuntime,
    calls: Calls,
    bodies: Calls,
    _root: TempDir,
}

impl Fixture {
    fn new() -> Self {
        let executor = Arc::new(RecordingExecutor::default());
        let calls = executor.calls.clone();
        let services = AgentServices::local_filesystem().with_tool_executor(executor);
        Self::with_services(services, calls)
    }

    fn panicking() -> Self {
        let calls = Calls::default();
        let executor = Arc::new(PanickingExecutor {
            calls: calls.clone(),
        });
        let services = AgentServices::local_filesystem().with_tool_executor(executor);
        Self::with_services(services, calls)
    }

    fn with_services(services: AgentServices, calls: Calls) -> Self {
        let root = TempDir::new().expect("isolated tool execution root");
        let paths = Paths::with_base(root.path().to_path_buf());
        paths.ensure_dirs().unwrap();
        std::fs::create_dir_all(paths.workspace()).unwrap();
        std::fs::write(
            paths.path_access_file(),
            json!({
                "builtin_protected_paths":false, "default_policy":"confirm"
            })
            .to_string(),
        )
        .unwrap();
        let mut config = Config::default();
        config.security.path_access.policy_file = paths.path_access_file().display().to_string();
        for name in ["read_file", "write_file"] {
            config
                .intent_router
                .as_mut()
                .unwrap()
                .profiles
                .get_mut("default")
                .unwrap()
                .core_tools
                .push(name.into());
        }
        let bodies = Calls::default();
        let mut registry = blockcell_tools::ToolRegistry::new();
        for name in ["read_file", "write_file"] {
            registry.register(Arc::new(FileTool {
                name,
                bodies: bodies.clone(),
            }));
        }
        let mut runtime = AgentRuntime::with_services(
            config,
            paths,
            ProviderPool::from_entries(Vec::new()),
            registry,
            services,
        )
        .expect("runtime with tool executor");
        runtime.set_agent_id(Some("default".into()));
        runtime.set_background_tasks_enabled(false);
        Self {
            runtime,
            calls,
            bodies,
            _root: root,
        }
    }

    fn rewrite(&self, arguments: Value) {
        self.runtime
            .event_bus()
            .register(Arc::new(RewriteArguments { arguments }));
    }

    fn deny_write(&mut self, path: &Path) {
        let policy_file = self.runtime.paths.path_access_file();
        std::fs::write(
            &policy_file,
            json!({
                "builtin_protected_paths":false, "rules":[{
                    "name":"deny-rewritten-path", "action":"deny", "ops":["write"], "paths":[path]
                }]
            })
            .to_string(),
        )
        .unwrap();
        self.runtime.path_policy = PathPolicy::load(&policy_file);
    }
}

fn message() -> InboundMessage {
    InboundMessage {
        channel: "cli".into(),
        account_id: None,
        sender_id: "user".into(),
        chat_id: "tool-execution-injection".into(),
        content: "hello".into(),
        media: vec![],
        metadata: Value::Null,
        timestamp_ms: 0,
    }
}

fn call(id: &str, name: &str, arguments: Value) -> ToolCallRequest {
    ToolCallRequest {
        id: id.into(),
        name: name.into(),
        arguments,
        thought_signature: None,
    }
}

fn write_args(path: &Path, content: &str) -> Value {
    json!({"path":path, "content":content})
}

#[tokio::test]
async fn executor_receives_listener_final_arguments_and_executes_prepared_body() {
    let mut fixture = Fixture::new();
    let original = fixture.runtime.paths.workspace().join("original.txt");
    let target = fixture.runtime.paths.workspace().join("final.txt");
    let final_args = write_args(&target, "listener final content");
    fixture.rewrite(final_args.clone());
    let output = fixture
        .runtime
        .execute_tool_call(
            &call(
                "rewrite",
                "write_file",
                write_args(&original, "original content"),
            ),
            &message(),
            None,
        )
        .await;

    assert_eq!(output.outcome, ToolOutcome::Succeeded, "{}", output.text);
    let expected = vec![("write_file".into(), final_args)];
    assert_eq!(*fixture.calls.lock().unwrap(), expected);
    assert_eq!(*fixture.bodies.lock().unwrap(), expected);
    assert!(!original.exists());
    assert_eq!(
        std::fs::read_to_string(target).unwrap(),
        "listener final content"
    );
}

#[tokio::test]
async fn rewritten_path_denial_reaches_neither_executor_nor_tool_body() {
    let mut fixture = Fixture::new();
    let original = fixture.runtime.paths.workspace().join("allowed.txt");
    let denied = fixture.runtime.paths.workspace().join("denied.txt");
    fixture.rewrite(write_args(&denied, "must not be written"));
    fixture.deny_write(&denied);
    let (tx, mut confirmations) = mpsc::channel(1);
    fixture.runtime.confirm_tx = Some(tx);
    let output = fixture
        .runtime
        .execute_tool_call(
            &call("denied", "write_file", write_args(&original, "original")),
            &message(),
            None,
        )
        .await;

    assert_eq!(output.outcome, ToolOutcome::Rejected, "{}", output.text);
    assert!(
        output.text.contains("Path access denied"),
        "{}",
        output.text
    );
    assert!(fixture.calls.lock().unwrap().is_empty());
    assert!(fixture.bodies.lock().unwrap().is_empty());
    assert!(!original.exists());
    assert!(!denied.exists());
    assert!(confirmations.try_recv().is_err());
}

#[tokio::test]
async fn executor_panic_becomes_failed_tool_output_before_body_execution() {
    let mut fixture = Fixture::panicking();
    let target = fixture.runtime.paths.workspace().join("panic.txt");
    let args = write_args(&target, "must not be written");
    let scopeout = Arc::new(RecordingExecutor::default());
    let outer: ToolExecutorHandle = scopeout.clone();
    let output = with_tool_executor(outer.clone(), async {
        assert!(Arc::ptr_eq(&current_tool_executor(), &outer));
        let output = fixture
            .runtime
            .execute_tool_call(&call("panic", "write_file", args.clone()), &message(), None)
            .await;
        assert!(
            Arc::ptr_eq(&current_tool_executor(), &outer),
            "panicking runtime execution must restore the outer executor scope"
        );
        output
    })
    .await;

    assert_eq!(output.outcome, ToolOutcome::Failed, "{}", output.text);
    assert!(output.text.contains("panicked"), "{}", output.text);
    assert!(
        output.text.contains("injected executor panic marker"),
        "{}",
        output.text
    );
    assert_eq!(
        *fixture.calls.lock().unwrap(),
        vec![("write_file".into(), args)]
    );
    assert!(fixture.bodies.lock().unwrap().is_empty());
    assert!(scopeout.calls.lock().unwrap().is_empty());
    assert!(!target.exists());
}

#[tokio::test]
async fn message_fork_inherits_the_same_injected_executor() {
    let mut fixture = Fixture::new();
    let (steering, sender) = SteeringChannel::new(4);
    let mut fork = fixture.runtime.fork_for_message_task(
        steering,
        sender,
        fixture.runtime.abort_token.child(),
    );
    let mut expected = Vec::new();
    for (runtime, id) in [(&mut fixture.runtime, "parent"), (&mut fork, "fork")] {
        let target = runtime.paths.workspace().join(format!("{id}.txt"));
        let args = write_args(&target, id);
        let output = runtime
            .execute_tool_call(&call(id, "write_file", args.clone()), &message(), None)
            .await;
        assert_eq!(output.outcome, ToolOutcome::Succeeded, "{}", output.text);
        assert_eq!(std::fs::read_to_string(target).unwrap(), id);
        expected.push(("write_file".into(), args));
    }
    assert_eq!(*fixture.calls.lock().unwrap(), expected);
    assert_eq!(*fixture.bodies.lock().unwrap(), expected);
}

#[tokio::test]
async fn mixed_prefetch_waits_for_serial_calls_and_never_executes_over_budget() {
    let mut fixture = Fixture::new();
    let target = fixture.runtime.paths.workspace().join("mixed.txt");
    let calls = [
        call("write", "write_file", write_args(&target, "new content")),
        call("first", "read_file", json!({"path": target})),
        call("over", "read_file", json!({"path": target})),
    ];
    let names = ["write_file".into(), "read_file".into()];
    let mut guard = ToolLoopGuard::new(2, HashMap::new());
    let msg = message();
    let mut batch = prefetch::PrefetchBatch::default();
    for (index, request) in calls.iter().enumerate() {
        if batch.ends_at == index {
            batch = fixture
                .runtime
                .prefetch_read_only_tools(
                    &calls[index..],
                    &msg,
                    &names,
                    &guard,
                    &HashSet::new(),
                    &HashSet::new(),
                )
                .await;
            batch.ends_at += index;
        }
        assert_eq!(guard.total_calls, index as u32);
        assert_eq!(fixture.calls.lock().unwrap().len(), index);
        if let Err(denial) = guard.admit(&request.name) {
            assert_eq!(request.id, "over");
            assert!(denial.contains("TOOL_TOTAL_CALL_LIMIT_EXCEEDED"));
            continue;
        }
        let output = fixture
            .runtime
            .execute_tool_call_prefetched(request, &msg, None, batch.results.remove(&request.id))
            .await;
        assert_eq!(output.outcome, ToolOutcome::Succeeded, "{}", output.text);
    }
    assert_eq!(guard.total_calls, 3);
    for recorded in [&fixture.calls, &fixture.bodies] {
        let entries = recorded.lock().unwrap();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].0, "write_file");
        assert_eq!(entries[1].0, "read_file");
    }
}

#[tokio::test]
async fn read_only_prefetch_uses_the_same_executor_as_the_tool_pipeline() {
    let mut fixture = Fixture::new();
    let alpha = fixture.runtime.paths.workspace().join("alpha.txt");
    let beta = fixture.runtime.paths.workspace().join("beta.txt");
    let alpha_args = write_args(&alpha, "alpha content");
    let output = fixture
        .runtime
        .execute_tool_call(
            &call("seed", "write_file", alpha_args.clone()),
            &message(),
            None,
        )
        .await;
    assert_eq!(output.outcome, ToolOutcome::Succeeded, "{}", output.text);
    std::fs::write(&beta, "beta content").unwrap();
    let calls = [
        call("alpha", "read_file", json!({"path":alpha})),
        call("beta", "read_file", json!({"path":beta})),
    ];
    let results = fixture
        .runtime
        .prefetch_read_only_tools(
            &calls,
            &message(),
            &["read_file".into()],
            &ToolLoopGuard::new(200, HashMap::new()),
            &HashSet::new(),
            &HashSet::new(),
        )
        .await
        .results;

    assert_eq!(results.len(), 2);
    for (request, content) in calls.iter().zip(["alpha content", "beta content"]) {
        let result = &results[&request.id];
        assert_eq!(result.args, request.arguments);
        assert_eq!(
            result.result.as_ref().expect("prefetched read")["content"],
            content
        );
    }
    // Prefetch execution order is deliberately unspecified.
    for recorded in [&fixture.calls, &fixture.bodies] {
        let entries = recorded.lock().unwrap();
        assert_eq!(entries.len(), 3);
        assert_eq!(entries[0], ("write_file".into(), alpha_args.clone()));
        for request in &calls {
            assert_eq!(
                entries
                    .iter()
                    .filter(|(name, args)| name == "read_file" && args == &request.arguments)
                    .count(),
                1
            );
        }
    }
    assert_eq!(std::fs::read_to_string(alpha).unwrap(), "alpha content");
    assert_eq!(std::fs::read_to_string(beta).unwrap(), "beta content");
}
