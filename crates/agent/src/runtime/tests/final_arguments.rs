use super::*;
use crate::runtime_kernel::{AgentEventListener, ListenerSpec};
use blockcell_core::path_policy::{PathOp, PathPolicy};
use blockcell_core::tool_policy::{
    ToolPolicy, ToolPolicyCondition, ToolPolicyConfig, ToolPolicyDecision,
};
use blockcell_core::ToolOutcome;
use serde_json::{json, Value};
use std::time::Duration;

struct RewriteAndRecord {
    arguments: Arc<Mutex<Value>>,
    events: Arc<Mutex<Vec<AgentEvent>>>,
}

#[async_trait::async_trait]
impl AgentEventListener for RewriteAndRecord {
    fn spec(&self) -> ListenerSpec {
        ListenerSpec::new("final-arguments-fixture")
    }

    async fn handle(&self, _: &AgentEventContext, event: &mut AgentEvent) -> Result<EventDecision> {
        if let AgentEvent::ToolPreExecute { arguments, .. } = event {
            *arguments = self.arguments.lock().unwrap().clone();
        }
        self.events.lock().unwrap().push(event.clone());
        Ok(EventDecision::Continue)
    }
}

struct CountingFileTool {
    name: &'static str,
    executions: Arc<Mutex<Vec<Value>>>,
}

#[async_trait::async_trait]
impl blockcell_tools::Tool for CountingFileTool {
    fn schema(&self) -> blockcell_runtime_api::ToolSchema {
        blockcell_runtime_api::ToolSchema {
            name: self.name.into(),
            description: "final argument file fixture".into(),
            parameters: json!({"type":"object", "properties":{
                "path":{"type":"string"}, "content":{"type":"string"}
            }, "required":["path"]}),
        }
    }

    fn validate(&self, params: &Value) -> Result<()> {
        assert!(params["path"].is_string());
        Ok(())
    }

    async fn execute(
        &self,
        ctx: blockcell_runtime_api::ToolContext,
        params: Value,
    ) -> Result<Value> {
        self.executions.lock().unwrap().push(params.clone());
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
    arguments: Arc<Mutex<Value>>,
    events: Arc<Mutex<Vec<AgentEvent>>>,
    executions: Arc<Mutex<Vec<Value>>>,
}

impl Fixture {
    fn new(final_args: Value) -> Self {
        let mut runtime = test_runtime();
        std::fs::create_dir_all(runtime.paths.workspace()).unwrap();
        let policy_file = runtime.paths.path_access_file();
        std::fs::write(
            &policy_file,
            json!({
                "builtin_protected_paths":false, "default_policy":"confirm"
            })
            .to_string(),
        )
        .unwrap();
        runtime.path_policy = PathPolicy::load(&policy_file);
        let executions = Arc::new(Mutex::new(Vec::new()));
        for name in ["write_file", "read_file"] {
            allow_test_tool(&mut runtime, name);
            runtime.tool_registry.register(Arc::new(CountingFileTool {
                name,
                executions: executions.clone(),
            }));
        }
        let arguments = Arc::new(Mutex::new(final_args));
        let events = Arc::new(Mutex::new(Vec::new()));
        runtime.event_bus().register(Arc::new(RewriteAndRecord {
            arguments: arguments.clone(),
            events: events.clone(),
        }));
        Self {
            runtime,
            arguments,
            events,
            executions,
        }
    }

    fn policy(&mut self, final_path: &Path, decision: ToolPolicyDecision) {
        let mut rule = tool_policy_rule("final-path", "write_file", decision);
        rule.when = Some(ToolPolicyCondition {
            path_glob: Some(final_path.to_string_lossy().into_owned()),
            ..Default::default()
        });
        self.runtime.tool_policy = ToolPolicy::from_config(ToolPolicyConfig {
            rules: vec![rule],
            ..Default::default()
        });
    }

    fn confirm_channel(&mut self) -> mpsc::Receiver<ConfirmRequest> {
        let (tx, rx) = mpsc::channel(4);
        self.runtime.confirm_tx = Some(tx);
        rx
    }

    fn assert_events(&self, id: &str, expected: ToolOutcome, final_args: &Value) {
        let events = self.events.lock().unwrap();
        let calls: Vec<_> = events
            .iter()
            .filter_map(|event| match event {
                AgentEvent::ToolCall {
                    call_id, arguments, ..
                } if call_id == id => Some(arguments),
                _ => None,
            })
            .collect();
        assert_eq!(calls, vec![final_args]);
        let results: Vec<_> = events
            .iter()
            .filter_map(|event| match event {
                AgentEvent::ToolResult {
                    call_id, outcome, ..
                } if call_id == id => Some(*outcome),
                _ => None,
            })
            .collect();
        assert_eq!(results, vec![expected]);
        let attempt_names: Vec<_> = events
            .iter()
            .filter_map(|event| match event {
                AgentEvent::ToolCall {
                    call_id, tool_name, ..
                } if call_id == id => Some(tool_name),
                _ => None,
            })
            .collect();
        let result_names: Vec<_> = events
            .iter()
            .filter_map(|event| match event {
                AgentEvent::ToolResult {
                    call_id,
                    tool_name,
                    result,
                    ..
                } if call_id == id => {
                    if expected == ToolOutcome::Succeeded {
                        assert_eq!(result["written"], final_args["path"]);
                    } else {
                        assert!(result["error"].is_string(), "{result}");
                    }
                    Some(tool_name)
                }
                _ => None,
            })
            .collect();
        assert_eq!(attempt_names, result_names);
        let post = events
            .iter()
            .filter(|event| {
                matches!(event,
                    AgentEvent::ToolPostExecute { call_id, .. } if call_id == id
                )
            })
            .count();
        assert_eq!(post, usize::from(expected == ToolOutcome::Succeeded));
    }
}

fn write_args(path: &Path) -> Value {
    json!({"path":path, "content":"final argument marker"})
}

async fn request(rx: &mut mpsc::Receiver<ConfirmRequest>) -> ConfirmRequest {
    tokio::time::timeout(Duration::from_secs(2), rx.recv())
        .await
        .expect("confirmation request timed out")
        .expect("confirmation channel closed")
}

#[tokio::test]
async fn listener_rewrite_from_allowed_to_denied_path_has_zero_execution_or_writes() {
    let mut fixture = Fixture::new(Value::Null);
    let original = fixture.runtime.paths.workspace().join("allowed.txt");
    let denied = fixture.runtime.paths.workspace().join("denied.txt");
    let final_args = write_args(&denied);
    *fixture.arguments.lock().unwrap() = final_args.clone();
    let policy_file = fixture.runtime.paths.path_access_file();
    std::fs::write(
        &policy_file,
        json!({"builtin_protected_paths":false, "rules":[{
            "name":"blocked-final-path", "action":"deny", "ops":["write"], "paths":[denied]
        }]})
        .to_string(),
    )
    .unwrap();
    fixture.runtime.path_policy = PathPolicy::load(&policy_file);
    let mut confirmations = fixture.confirm_channel();
    let call = tool_call_with_id("path-denied", "write_file", write_args(&original));
    let output = fixture
        .runtime
        .execute_tool_call(
            &call,
            &test_main_session_inbound("cli", "rewritten-path"),
            None,
        )
        .await;
    assert_eq!(output.outcome, ToolOutcome::Rejected);
    assert!(
        output.text.contains("Path access denied"),
        "{}",
        output.text
    );
    assert!(fixture.executions.lock().unwrap().is_empty());
    assert!(!original.exists() && !denied.exists());
    assert!(confirmations.try_recv().is_err());
    fixture.assert_events("path-denied", ToolOutcome::Rejected, &final_args);
}

#[tokio::test]
async fn listener_final_arguments_trigger_conditional_tool_policy_deny() {
    let mut fixture = Fixture::new(Value::Null);
    let original = fixture.runtime.paths.workspace().join("allowed.txt");
    let target = fixture.runtime.paths.workspace().join("restricted.txt");
    let final_args = write_args(&target);
    *fixture.arguments.lock().unwrap() = final_args.clone();
    fixture.policy(&target, ToolPolicyDecision::Deny);
    let mut confirmations = fixture.confirm_channel();
    let output = fixture
        .runtime
        .execute_tool_call(
            &tool_call_with_id("policy-denied", "write_file", write_args(&original)),
            &test_main_session_inbound("cli", "rewritten-policy"),
            None,
        )
        .await;
    assert_eq!(output.outcome, ToolOutcome::Rejected);
    assert!(output.text.contains("tool_policy"), "{}", output.text);
    assert!(fixture.executions.lock().unwrap().is_empty());
    assert!(!original.exists() && !target.exists());
    assert!(confirmations.try_recv().is_err());
    fixture.assert_events("policy-denied", ToolOutcome::Rejected, &final_args);
}

#[tokio::test]
async fn approved_policy_ask_cannot_override_a_listener_rewritten_path_deny() {
    let mut fixture = Fixture::new(Value::Null);
    let original = fixture.runtime.paths.workspace().join("allowed.txt");
    let denied = fixture.runtime.paths.workspace().join("denied.txt");
    let final_args = write_args(&denied);
    *fixture.arguments.lock().unwrap() = final_args.clone();
    fixture.policy(&denied, ToolPolicyDecision::Ask);
    let policy_file = fixture.runtime.paths.path_access_file();
    std::fs::write(
        &policy_file,
        json!({"builtin_protected_paths":false, "rules":[{
            "name":"blocked-final-path", "action":"deny", "ops":["write"], "paths":[denied]
        }]})
        .to_string(),
    )
    .unwrap();
    fixture.runtime.path_policy = PathPolicy::load(&policy_file);
    let mut confirmations = fixture.confirm_channel();
    let call = tool_call_with_id("approved-but-denied", "write_file", write_args(&original));
    let work = tokio::spawn(async move {
        let output = fixture
            .runtime
            .execute_tool_call(&call, &test_main_session_inbound("cli", "hard-deny"), None)
            .await;
        (fixture, output)
    });
    request(&mut confirmations)
        .await
        .response_tx
        .send(true)
        .unwrap();
    let (fixture, output) = tokio::time::timeout(Duration::from_secs(2), work)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(output.outcome, ToolOutcome::Rejected);
    assert!(
        output.text.contains("Path access denied"),
        "{}",
        output.text
    );
    assert!(fixture.executions.lock().unwrap().is_empty());
    assert!(!original.exists() && !denied.exists());
    assert!(confirmations.try_recv().is_err());
    fixture.assert_events("approved-but-denied", ToolOutcome::Rejected, &final_args);
}

#[tokio::test]
async fn listener_final_arguments_are_the_policy_ask_and_execution_arguments() {
    for approved in [false, true] {
        let mut fixture = Fixture::new(Value::Null);
        let original = fixture.runtime.paths.workspace().join("original.txt");
        let target = fixture.runtime.paths.workspace().join("restricted.txt");
        let final_args = write_args(&target);
        *fixture.arguments.lock().unwrap() = final_args.clone();
        fixture.policy(&target, ToolPolicyDecision::Ask);
        let mut confirmations = fixture.confirm_channel();
        let call = tool_call_with_id("policy-ask", "write_file", write_args(&original));
        let mut msg = test_main_session_inbound("ws", "ask-owner");
        msg.account_id = Some("account-a".into());
        msg.sender_id = "sender-a".into();
        msg.metadata = json!({"ws_connection_id":"connection-a"});
        let work = tokio::spawn(async move {
            let output = fixture.runtime.execute_tool_call(&call, &msg, None).await;
            (fixture, output)
        });
        let approval = request(&mut confirmations).await;
        assert_eq!(approval.tool_name, "write_file");
        assert_eq!(approval.agent_id.as_deref(), Some("default"));
        assert_eq!(approval.channel, "ws");
        assert_eq!(approval.account_id.as_deref(), Some("account-a"));
        assert_eq!(approval.sender_id, "sender-a");
        assert_eq!(approval.chat_id, "ask-owner");
        assert_eq!(approval.ws_connection_id.as_deref(), Some("connection-a"));
        assert!(approval.paths.join(" ").contains("restricted.txt"));
        assert!(!approval.paths.join(" ").contains("original.txt"));
        approval.response_tx.send(approved).unwrap();
        let (fixture, output) = tokio::time::timeout(Duration::from_secs(2), work)
            .await
            .unwrap()
            .unwrap();
        let expected = if approved {
            ToolOutcome::Succeeded
        } else {
            ToolOutcome::Rejected
        };
        assert_eq!(output.outcome, expected, "{}", output.text);
        assert_eq!(
            fixture.executions.lock().unwrap().len(),
            usize::from(approved)
        );
        assert_eq!(target.exists(), approved);
        assert!(!original.exists());
        if approved {
            assert_eq!(fixture.executions.lock().unwrap()[0], final_args);
            assert_eq!(
                std::fs::read_to_string(&target).unwrap(),
                "final argument marker"
            );
        }
        assert!(confirmations.try_recv().is_err());
        fixture.assert_events("policy-ask", expected, &final_args);
    }
}

#[tokio::test]
async fn abandoned_policy_approval_fails_closed_before_execution() {
    let mut fixture = Fixture::new(Value::Null);
    let target = fixture.runtime.paths.workspace().join("restricted.txt");
    let final_args = write_args(&target);
    *fixture.arguments.lock().unwrap() = final_args.clone();
    fixture.policy(&target, ToolPolicyDecision::Ask);
    let mut confirmations = fixture.confirm_channel();
    let work = tokio::spawn(async move {
        let output = fixture
            .runtime
            .execute_tool_call(
                &tool_call_with_id(
                    "abandoned",
                    "write_file",
                    json!({"path":"original.txt", "content":"original"}),
                ),
                &test_main_session_inbound("cli", "abandoned"),
                None,
            )
            .await;
        (fixture, output)
    });
    drop(request(&mut confirmations).await.response_tx);
    let (fixture, output) = tokio::time::timeout(Duration::from_secs(2), work)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(output.outcome, ToolOutcome::Rejected);
    assert!(fixture.executions.lock().unwrap().is_empty());
    assert!(!target.exists());
    fixture.assert_events("abandoned", ToolOutcome::Rejected, &final_args);
}

#[tokio::test]
async fn websocket_confirmation_does_not_cache_directory_access() {
    let outside = tempfile::tempdir_in(crate::test_support::fixture_root()).unwrap();
    let target = outside.path().join("approved.txt");
    let mut fixture = Fixture::new(write_args(&target));
    let mut confirmations = fixture.confirm_channel();
    let mut owner = test_main_session_inbound("ws", "owner");
    owner.metadata = json!({"ws_connection_id":"connection-a"});
    let owner_key = persist_session_key_for(&owner);
    let call = tool_call_with_id("ws-path-approved", "write_file", write_args(&target));
    let work = tokio::spawn(async move {
        let output = fixture.runtime.execute_tool_call(&call, &owner, None).await;
        (fixture, output)
    });
    request(&mut confirmations)
        .await
        .response_tx
        .send(true)
        .unwrap();
    let (fixture, output) = tokio::time::timeout(Duration::from_secs(2), work)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(output.outcome, ToolOutcome::Succeeded, "{}", output.text);
    assert!(!fixture
        .runtime
        .is_path_authorized(&target, PathOp::Write, &owner_key));
}

#[tokio::test]
async fn path_approval_grants_remain_bound_to_session_directory_and_operation() {
    let outside = tempfile::tempdir_in(crate::test_support::fixture_root()).unwrap();
    let target = outside.path().join("approved.txt");
    let final_args = write_args(&target);
    let mut fixture = Fixture::new(final_args.clone());
    let mut confirmations = fixture.confirm_channel();
    let owner = test_main_session_inbound("cli", "owner");
    let owner_key = persist_session_key_for(&owner);
    let original = fixture.runtime.paths.workspace().join("original.txt");
    let call = tool_call_with_id("path-approved", "write_file", write_args(&original));
    let work = tokio::spawn(async move {
        let output = fixture.runtime.execute_tool_call(&call, &owner, None).await;
        (fixture, output)
    });
    let approval = request(&mut confirmations).await;
    assert_eq!(approval.paths, vec![target.to_string_lossy().into_owned()]);
    assert_eq!(approval.chat_id, "owner");
    approval.response_tx.send(true).unwrap();
    let (mut fixture, output) = tokio::time::timeout(Duration::from_secs(2), work)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(output.outcome, ToolOutcome::Succeeded, "{}", output.text);
    assert_eq!(fixture.executions.lock().unwrap().len(), 1);
    assert_eq!(fixture.executions.lock().unwrap()[0], final_args);
    fixture.assert_events("path-approved", ToolOutcome::Succeeded, &final_args);
    assert!(fixture
        .runtime
        .is_path_authorized(&target, PathOp::Write, &owner_key));
    assert!(!fixture
        .runtime
        .is_path_authorized(&target, PathOp::Read, &owner_key));
    assert!(!fixture.runtime.is_path_authorized(
        &target,
        PathOp::Write,
        &persist_session_key_for(&test_main_session_inbound("cli", "other")),
    ));
    let other_directory = tempfile::tempdir_in(crate::test_support::fixture_root()).unwrap();
    for (index, name, path, chat) in [
        (
            0,
            "write_file",
            outside.path().join("other-session.txt"),
            "other",
        ),
        (1, "read_file", target.clone(), "owner"),
        (
            2,
            "write_file",
            other_directory.path().join("other-directory.txt"),
            "owner",
        ),
    ] {
        let args = write_args(&path);
        *fixture.arguments.lock().unwrap() = args.clone();
        let id = format!("scope-denied-{index}");
        let call = tool_call_with_id(&id, name, write_args(&original));
        let work = tokio::spawn(async move {
            let output = fixture
                .runtime
                .execute_tool_call(&call, &test_main_session_inbound("cli", chat), None)
                .await;
            (fixture, output)
        });
        let approval = request(&mut confirmations).await;
        assert_eq!(approval.tool_name, name);
        assert_eq!(approval.chat_id, chat);
        assert_eq!(approval.paths, vec![path.to_string_lossy().into_owned()]);
        approval.response_tx.send(false).unwrap();
        let (returned, output) = tokio::time::timeout(Duration::from_secs(2), work)
            .await
            .unwrap()
            .unwrap();
        fixture = returned;
        assert_eq!(output.outcome, ToolOutcome::Rejected);
        assert_eq!(fixture.executions.lock().unwrap().len(), 1);
        fixture.assert_events(&id, ToolOutcome::Rejected, &args);
        if name == "write_file" {
            assert!(!path.exists());
        }
    }
    assert!(!original.exists());
    assert_eq!(
        std::fs::read_to_string(&target).unwrap(),
        "final argument marker"
    );
}

#[tokio::test]
async fn text_approval_matches_final_arguments_and_cannot_be_replayed() {
    let mut fixture = Fixture::new(Value::Null);
    let original = fixture.runtime.paths.workspace().join("original.txt");
    let target = fixture.runtime.paths.workspace().join("restricted.txt");
    let original_args = write_args(&original);
    let final_args = write_args(&target);
    *fixture.arguments.lock().unwrap() = final_args.clone();
    fixture.policy(&target, ToolPolicyDecision::Ask);
    let mut msg = test_main_session_inbound("cli", "text-owner");
    msg.content = format!("确认执行 write_file {original_args}");
    let first = fixture
        .runtime
        .execute_tool_call(
            &tool_call_with_id("text-original", "write_file", original_args.clone()),
            &msg,
            None,
        )
        .await;
    assert_eq!(first.outcome, ToolOutcome::Rejected);
    assert!(fixture.executions.lock().unwrap().is_empty());
    fixture.assert_events("text-original", ToolOutcome::Rejected, &final_args);
    msg.content = format!("确认执行 write_file {final_args}");
    let second = fixture
        .runtime
        .execute_tool_call(
            &tool_call_with_id("text-final", "write_file", original_args.clone()),
            &msg,
            None,
        )
        .await;
    assert_eq!(second.outcome, ToolOutcome::Succeeded, "{}", second.text);
    assert_eq!(fixture.executions.lock().unwrap().len(), 1);
    assert_eq!(fixture.executions.lock().unwrap()[0], final_args);
    fixture.assert_events("text-final", ToolOutcome::Succeeded, &final_args);
    let third = fixture
        .runtime
        .execute_tool_call(
            &tool_call_with_id("text-replay", "write_file", original_args),
            &msg,
            None,
        )
        .await;
    assert_eq!(third.outcome, ToolOutcome::Rejected);
    assert!(third.text.contains("tool_policy"), "{}", third.text);
    assert_eq!(fixture.executions.lock().unwrap().len(), 1);
    assert!(!original.exists());
    assert_eq!(
        std::fs::read_to_string(target).unwrap(),
        "final argument marker"
    );
    fixture.assert_events("text-replay", ToolOutcome::Rejected, &final_args);
}
