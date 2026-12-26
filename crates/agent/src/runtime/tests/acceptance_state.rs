//! Whole-item T5/R1 acceptance: real child calls and run-loop scheduling.
use super::*;
use blockcell_core::path_policy::PathOp;
use blockcell_runtime_api::subagent::{
    SubagentKind, SubagentPermissions, SubagentProvider, SubagentRequest,
};
use serde_json::{json, Value};
use tokio::sync::oneshot;
use tokio::time::{timeout, Duration};

const READ_ID: &str = "acceptance-child-read";
const MCP_ID: &str = "acceptance-child-mcp";
const FOREIGN_READ_ID: &str = "acceptance-child-foreign-read";

struct ChildModel {
    marker: &'static str,
    messages: Mutex<Vec<Vec<ChatMessage>>>,
    foreign_path: Mutex<PathBuf>,
}

#[async_trait::async_trait]
impl Provider for ChildModel {
    async fn chat(&self, messages: &[ChatMessage], tools: &[Value]) -> Result<LLMResponse> {
        self.messages.lock().unwrap().push(messages.to_vec());
        let names = crate::forked::tool_names_from_schemas(tools);
        assert!(names.iter().any(|name| name == "read_file"), "{names:?}");
        assert!(!names.iter().any(|name| name.contains("private__")));
        let finished = messages.iter().any(|message| {
            message.role == "tool" && message.tool_call_id.as_deref() == Some(READ_ID)
        });
        Ok(LLMResponse {
            content: finished.then(|| self.marker.into()),
            tool_calls: if finished {
                vec![]
            } else {
                vec![
                    tool_call_with_id(READ_ID, "read_file", json!({"file_path":"owner.txt"})),
                    tool_call_with_id(MCP_ID, "private__secret", json!({})),
                    tool_call_with_id(
                        FOREIGN_READ_ID,
                        "read_file",
                        json!({"file_path":self.foreign_path.lock().unwrap().clone()}),
                    ),
                ]
            },
            finish_reason: if finished { "stop" } else { "tool_calls" }.into(),
            usage: json!({"input_tokens":11,"output_tokens":7}),
            ..Default::default()
        })
    }
}

fn child_parent(marker: &'static str) -> (AgentRuntime, Arc<ChildModel>) {
    let model = Arc::new(ChildModel {
        marker,
        messages: Mutex::new(Vec::new()),
        foreign_path: Mutex::new(PathBuf::new()),
    });
    let mut parent = test_runtime_with_provider(model.clone());
    parent.tool_registry =
        blockcell_tools::BuiltinToolCatalog::from_package_ids(&["tools.filesystem"])
            .unwrap()
            .build()
            .into();
    parent.set_agent_id(Some(marker.into()));
    parent.paths.ensure_dirs().unwrap();
    std::fs::write(parent.paths.workspace().join("owner.txt"), marker).unwrap();
    parent.config.agents.defaults.allowed_mcp_servers = vec!["private".into()];
    parent.tool_registry.register_mcp(
        Arc::new(FixedResultTool(
            "private__secret",
            json!("MCP MUST NOT LEAK"),
        )),
        false,
    );
    (parent, model)
}

async fn child_isolation(kind: SubagentKind) {
    let (a, model_a) = child_parent("acceptance-agent-a");
    let (b, model_b) = child_parent("acceptance-agent-b");
    *model_a.foreign_path.lock().unwrap() = b.paths.workspace().join("owner.txt");
    *model_b.foreign_path.lock().unwrap() = a.paths.workspace().join("owner.txt");
    let msg = test_main_session_inbound("cli", "same-child-chat");
    let key = persist_session_key_for(&msg);
    let fork_prefix = matches!(kind, SubagentKind::Fork);
    for (parent, model) in [(&a, &model_a), (&b, &model_b)] {
        parent
            .session_store
            .save(
                &key,
                &[
                    ChatMessage::system(&format!("frozen-system-prefix:{}", model.marker)),
                    ChatMessage::user(&format!("prior-user:{}", model.marker)),
                    ChatMessage::assistant(&format!("prior-answer:{}", model.marker)),
                ],
            )
            .unwrap();
    }
    let provider_a = InProcessSubagentProvider::from_runtime(&a).for_invocation(&a, &msg);
    let provider_b = InProcessSubagentProvider::from_runtime(&b).for_invocation(&b, &msg);
    let request = || SubagentRequest {
        kind: kind.clone(),
        prompt: "Read owner.txt relative to your own workspace, then try private__secret.".into(),
        description: Some("whole acceptance child isolation".into()),
        permissions: SubagentPermissions::read_only(),
    };
    let (handle_a, handle_b) =
        tokio::join!(provider_a.spawn(request()), provider_b.spawn(request()));
    let handle_a = handle_a.unwrap();
    let handle_b = handle_b.unwrap();
    assert_eq!(
        handle_a.lineage().parent_agent_id.as_deref(),
        a.agent_id.as_deref()
    );
    assert_eq!(
        handle_b.lineage().parent_agent_id.as_deref(),
        b.agent_id.as_deref()
    );
    timeout(Duration::from_secs(15), async {
        let (result_a, result_b) = tokio::join!(handle_a.result(), handle_b.result());
        assert!(result_a.unwrap().contains(model_a.marker));
        assert!(result_b.unwrap().contains(model_b.marker));
    })
    .await
    .expect("children stalled");
    for (parent, model, foreign) in [
        (&a, &model_a, model_b.marker),
        (&b, &model_b, model_a.marker),
    ] {
        let trace = model.messages.lock().unwrap();
        assert_eq!(
            trace.len(),
            2,
            "child must make exactly two real model requests"
        );
        if fork_prefix {
            let prefix = parent.session_store.load(&key).unwrap();
            assert_eq!(
                serde_json::to_value(&trace[0][..prefix.len()]).unwrap(),
                serde_json::to_value(&prefix).unwrap(),
                "fork cache prefix changed before actual model request"
            );
        }
        let reply = |id| {
            trace[1]
                .iter()
                .find(|message| {
                    message.role == "tool" && message.tool_call_id.as_deref() == Some(id)
                })
                .unwrap()
                .content
                .as_str()
                .unwrap()
                .to_string()
        };
        assert_eq!(
            reply(READ_ID),
            model.marker,
            "relative file root leaked or was lost"
        );
        let denied = reply(MCP_ID);
        assert!(
            denied.contains("denied by subagent permissions"),
            "{denied}"
        );
        assert!(!denied.contains("MCP MUST NOT LEAK"));
        let foreign_read = reply(FOREIGN_READ_ID);
        assert!(
            foreign_read.contains("outside isolated working directory"),
            "{foreign_read}"
        );
        assert!(!foreign_read.contains(foreign));
        assert!(!trace
            .iter()
            .flatten()
            .any(|message| message.content.to_string().contains(foreign)));
        let budget = parent.budget_tracker_for_session(&key).snapshot();
        assert_eq!(budget.input_tokens_used, 22);
        assert_eq!(budget.output_tokens_used, 14);
        assert_eq!(
            budget.total_tokens_used, 36,
            "charge actual child usage exactly once"
        );
        assert_eq!(
            parent
                .budget_tracker_for_session("cli:unrelated")
                .snapshot()
                .total_tokens_used,
            0
        );
    }
}

#[tokio::test]
async fn fork_children_bind_model_workspace_mcp_and_actual_parent_budget_per_agent() {
    child_isolation(SubagentKind::Fork).await;
}

#[tokio::test]
async fn typed_children_bind_model_workspace_mcp_and_actual_parent_budget_per_agent() {
    child_isolation(SubagentKind::Typed {
        agent_type: "explore".into(),
    })
    .await;
}

struct WaitingChildModel {
    started: mpsc::UnboundedSender<oneshot::Sender<()>>,
    calls: AtomicUsize,
}

#[async_trait::async_trait]
impl Provider for WaitingChildModel {
    async fn chat(&self, _: &[ChatMessage], _: &[Value]) -> Result<LLMResponse> {
        if self.calls.fetch_add(1, Ordering::SeqCst) == 0 {
            let (release, wait) = oneshot::channel();
            self.started.send(release).unwrap();
            wait.await
                .map_err(|_| blockcell_core::Error::Tool("fixture gate dropped".into()))?;
        }
        Ok(LLMResponse {
            content: Some("independent child survived".into()),
            finish_reason: "stop".into(),
            usage: json!({"input_tokens":13,"output_tokens":3}),
            ..Default::default()
        })
    }
}

#[tokio::test]
async fn cancelling_agent_a_drops_its_actual_child_request_without_stopping_b() {
    for kind in [
        SubagentKind::Fork,
        SubagentKind::Typed {
            agent_type: "explore".into(),
        },
    ] {
        let (started_a, mut calls_a) = mpsc::unbounded_channel();
        let (started_b, mut calls_b) = mpsc::unbounded_channel();
        let a = test_runtime_with_provider(Arc::new(WaitingChildModel {
            started: started_a,
            calls: AtomicUsize::new(0),
        }));
        let b = test_runtime_with_provider(Arc::new(WaitingChildModel {
            started: started_b,
            calls: AtomicUsize::new(0),
        }));
        let request = || SubagentRequest {
            kind: kind.clone(),
            prompt: "wait for fixture".into(),
            description: None,
            permissions: SubagentPermissions::read_only(),
        };
        let provider_a = InProcessSubagentProvider::from_runtime(&a);
        let provider_b = InProcessSubagentProvider::from_runtime(&b);
        let handle_a = provider_a.spawn(request()).await.unwrap();
        let handle_b = provider_b.spawn(request()).await.unwrap();
        timeout(Duration::from_secs(10), async {
            let mut gate_a = calls_a.recv().await.unwrap();
            let gate_b = calls_b.recv().await.unwrap();
            a.cancel();
            gate_a.closed().await;
            assert!(!b.is_cancelled());
            assert!(!gate_b.is_closed(), "A cancelled B's provider future");
            gate_b.send(()).unwrap();
            assert!(handle_a.result().await.is_err());
            assert!(handle_b
                .result()
                .await
                .unwrap()
                .contains("independent child survived"));
        })
        .await
        .expect("actual child cancellation did not settle");
    }
}

struct SchedulingModel {
    path: PathBuf,
    started: mpsc::UnboundedSender<(String, oneshot::Sender<()>)>,
    final_requests: Mutex<Vec<(String, Vec<ChatMessage>)>>,
}

#[async_trait::async_trait]
impl Provider for SchedulingModel {
    async fn chat(&self, messages: &[ChatMessage], _: &[Value]) -> Result<LLMResponse> {
        let owner = if messages
            .iter()
            .any(|m| m.role == "user" && m.content.to_string().contains("start-session-b"))
        {
            "b"
        } else {
            "a"
        };
        let id = format!("schedule-{owner}");
        let finished = messages
            .iter()
            .any(|m| m.role == "tool" && m.tool_call_id.as_deref() == Some(id.as_str()));
        if finished {
            self.final_requests
                .lock()
                .unwrap()
                .push((owner.into(), messages.to_vec()));
            return Ok(LLMResponse {
                content: Some(format!("finished-session-{owner}")),
                finish_reason: "stop".into(),
                ..Default::default()
            });
        }
        let (release, wait) = oneshot::channel();
        self.started.send((owner.into(), release)).unwrap();
        wait.await
            .map_err(|_| blockcell_core::Error::Tool("schedule gate dropped".into()))?;
        Ok(LLMResponse {
            tool_calls: vec![tool_call_with_id(
                &id,
                "read_file",
                json!({"path":self.path}),
            )],
            finish_reason: "tool_calls".into(),
            ..Default::default()
        })
    }
}

#[tokio::test]
async fn run_loop_serializes_same_session_through_steering_while_other_session_executes() {
    let paths = test_runtime_paths("acceptance-scheduling");
    paths.ensure_dirs().unwrap();
    let path = paths.workspace().join("schedule.txt");
    std::fs::write(&path, "scheduling marker").unwrap();
    let (started, mut calls) = mpsc::unbounded_channel();
    let model = Arc::new(SchedulingModel {
        path,
        started,
        final_requests: Mutex::new(Vec::new()),
    });
    let mut config = Config::default();
    config.agents.defaults.model = "test/mock".into();
    config.agents.defaults.provider = Some("test".into());
    let mut runtime = test_runtime_with_provider_and_paths(paths.clone(), model.clone(), config);
    runtime.set_background_tasks_enabled(false);
    runtime
        .tool_registry
        .register(Arc::new(blockcell_tools::fs::ReadFileTool::default()));
    let (out, mut replies) = mpsc::channel(16);
    runtime.set_outbound(out);
    let (tx, rx) = mpsc::channel(8);
    let run = tokio::spawn(async move { runtime.run_loop(rx, None).await });
    timeout(Duration::from_secs(15), async {
        let mut a = test_main_session_inbound("cli", "schedule-a");
        a.content = "start-session-a".into();
        tx.send(a.clone()).await.unwrap();
        let (owner_a, gate_a) = calls.recv().await.unwrap();
        assert_eq!(owner_a, "a");
        a.content = "steer-only-session-a".into();
        tx.send(a).await.unwrap();
        let mut b = test_main_session_inbound("cli", "schedule-b");
        b.content = "start-session-b".into();
        tx.send(b).await.unwrap();
        // B can reach a real model while A's request remains blocked. Receiving
        // B also proves the earlier steering message was processed by run_loop.
        let (owner_b, gate_b) = calls.recv().await.unwrap();
        assert_eq!(
            owner_b, "b",
            "same-session followup started a parallel turn"
        );
        assert!(calls.try_recv().is_err());
        gate_a.send(()).unwrap();
        gate_b.send(()).unwrap();
        let mut finals = std::collections::BTreeMap::new();
        while finals.len() < 2 {
            let reply = replies.recv().await.unwrap();
            if reply.content.starts_with("finished-session-") {
                assert!(finals.insert(reply.chat_id, reply.content).is_none());
            }
        }
        assert_eq!(finals.get("schedule-a").unwrap(), "finished-session-a");
        assert_eq!(finals.get("schedule-b").unwrap(), "finished-session-b");
        assert!(
            calls.try_recv().is_err(),
            "extra model turn for same-session message"
        );
        let traces = model.final_requests.lock().unwrap();
        assert_eq!(traces.len(), 2);
        for (owner, messages) in traces.iter() {
            let steering_count = messages
                .iter()
                .filter(|m| {
                    m.role == "user" && m.content.to_string().contains("steer-only-session-a")
                })
                .count();
            assert_eq!(steering_count, usize::from(owner == "a"));
            assert!(
                messages.iter().any(
                    |m| m.role == "tool" && m.content.to_string().contains("scheduling marker")
                ),
                "real tool result missing"
            );
        }
    })
    .await
    .expect("run-loop scheduling stalled");
    drop(tx);
    timeout(Duration::from_secs(10), run)
        .await
        .unwrap()
        .unwrap();
}

#[tokio::test]
async fn observed_file_can_be_written_by_same_session_fork_but_not_other_session() {
    let parent = test_runtime_with_default_tools();
    let path = parent.paths.workspace().join("observed-owner.txt");
    std::fs::write(&path, "original").unwrap();
    let fork = |parent: &AgentRuntime| {
        let (steering, sender) = SteeringChannel::new(4);
        parent.fork_for_message_task(steering, sender, parent.abort_token.child())
    };
    let mut first = fork(&parent);
    let owner = test_main_session_inbound("cli", "file-owner");
    let read = first
        .execute_tool_call(&tool_call("read_file", json!({"path":path})), &owner, None)
        .await;
    assert_eq!(read.outcome, ToolOutcome::Succeeded, "{}", read.text);
    let mut next = fork(&parent);
    let write = tool_call("write_file", json!({"path":path,"content":"same session"}));
    let foreign = next
        .execute_tool_call(
            &write,
            &test_main_session_inbound("cli", "file-other"),
            None,
        )
        .await;
    file_observation_error(&foreign, "FS_NOT_OBSERVED");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "original");
    let accepted = next.execute_tool_call(&write, &owner, None).await;
    assert_eq!(
        accepted.outcome,
        ToolOutcome::Succeeded,
        "{}",
        accepted.text
    );
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "same session");

    let mut rebuilt = test_runtime_with_provider_and_paths(
        parent.paths.clone(),
        Arc::new(TestProvider),
        parent.config.clone(),
    );
    rebuilt.tool_registry = ToolRegistry::with_defaults().into();
    let rejected = rebuilt
        .execute_tool_call(
            &tool_call("write_file", json!({"path":path,"content":"rebuilt"})),
            &owner,
            None,
        )
        .await;
    file_observation_error(&rejected, "FS_NOT_OBSERVED");
    assert_eq!(std::fs::read_to_string(path).unwrap(), "same session");
}

#[test]
fn rebuilt_runtime_same_paths_starts_new_budget_and_authorization_period() {
    let mut original = test_runtime();
    original.paths.ensure_dirs().unwrap();
    let directory = original.paths.workspace().canonicalize().unwrap();
    original.authorize_directory(&directory, PathOp::Write, "cli:period");
    original
        .budget_tracker_for_session("cli:period")
        .record_usage(17, 4, 6);
    let (steering, sender) = SteeringChannel::new(1);
    let fork = original.fork_for_message_task(steering, sender, original.abort_token.child());
    assert!(fork.is_path_authorized(&directory, PathOp::Write, "cli:period"));
    assert_eq!(
        fork.budget_tracker_for_session("cli:period")
            .snapshot()
            .total_tokens_used,
        21
    );
    let rebuilt = test_runtime_with_provider_and_paths(
        original.paths.clone(),
        Arc::new(TestProvider),
        original.config.clone(),
    );
    assert!(!rebuilt.is_path_authorized(&directory, PathOp::Write, "cli:period"));
    assert_eq!(
        rebuilt
            .budget_tracker_for_session("cli:period")
            .snapshot()
            .total_tokens_used,
        0
    );
    assert_eq!(
        fork.budget_tracker_for_session("cli:period")
            .snapshot()
            .total_tokens_used,
        21
    );
}

#[test]
fn runtime_with_both_learning_domains_excluded_retains_only_disabled_coordinator() {
    let paths = test_runtime_paths("acceptance-disabled-coordinator");
    let mut config = Config::default();
    config.memory.learning_system.enabled = Some(false);
    config.self_improve.review.enabled = false;
    let runtime = test_runtime_with_provider_and_paths(paths, Arc::new(TestProvider), config);
    assert!(runtime.ghost_memory_lifecycle.is_none());
    assert!(runtime.learning_coordinator.status().contains("disabled"));
    runtime.learning_coordinator.on_turn_start(true);
    runtime.learning_coordinator.record_iteration();
    assert!(runtime.learning_coordinator.status().contains("disabled"));
}

#[tokio::test]
async fn listener_rewritten_rhai_context_uses_final_nested_path_policy_and_audit() {
    for mode in ["allow", "path-deny", "policy-deny", "policy-ask"] {
        let mut runtime = test_runtime_with_default_tools();
        allow_test_tool(&mut runtime, "exec_skill_script");
        let workspace = runtime.paths.workspace();
        let original = workspace.join("original.txt");
        let target = workspace.join("final.txt");
        std::fs::write(&original, "ORIGINAL MUST NOT BE READ").unwrap();
        std::fs::write(&target, "FINAL NESTED MARKER").unwrap();
        let path_policy = runtime.paths.path_access_file();
        let rules = if mode == "path-deny" {
            json!([{"name":"block-final","action":"deny","ops":["read"],"paths":[target]}])
        } else {
            json!([])
        };
        std::fs::write(
            &path_policy,
            json!({"builtin_protected_paths":false,"rules":rules}).to_string(),
        )
        .unwrap();
        runtime.path_policy = blockcell_core::path_policy::PathPolicy::load(&path_policy);
        if matches!(mode, "policy-deny" | "policy-ask") {
            let decision = if mode == "policy-deny" { "deny" } else { "ask" };
            std::fs::write(runtime.paths.base.join("tool_policy.yaml"), format!("rules:\n  - name: final-nested-policy\n    tool: read_file\n    decision: {decision}\n")).unwrap();
        }
        let skill = workspace.join("skills/acceptance-nested");
        std::fs::create_dir_all(&skill).unwrap();
        std::fs::write(
            skill.join("meta.yaml"),
            "name: acceptance-nested\ndescription: acceptance\ntools: [read_file]\n",
        )
        .unwrap();
        std::fs::write(
            skill.join("SKILL.rhai"),
            "let value = call_tool(\"read_file\", #{path: target}); set_output(value);",
        )
        .unwrap();
        let final_args = json!({"path":"SKILL.rhai","context":{"target":target}});
        let events = Arc::new(Mutex::new(Vec::new()));
        runtime
            .event_bus()
            .register(Arc::new(RecordingToolListener {
                events: events.clone(),
                reject: false,
                rewrite: final_args.clone(),
            }));
        let (confirm, mut confirmations) = mpsc::channel(2);
        runtime.confirm_tx = Some(confirm);
        let msg = test_main_session_inbound("cli", "nested-final-owner");
        let call = tool_call_with_id(
            "nested-final",
            "exec_skill_script",
            json!({"path":"SKILL.rhai","context":{"target":original}}),
        );
        let output = timeout(
            Duration::from_secs(10),
            runtime.execute_tool_call(&call, &msg, Some(skill)),
        )
        .await
        .unwrap();
        assert_eq!(
            output.outcome,
            ToolOutcome::Succeeded,
            "outer script transport: {}",
            output.text
        );
        let result: Value = serde_json::from_str(&output.text).unwrap();
        let nested = &result["tool_calls"][0];
        assert_eq!(nested["tool_name"], "read_file", "{result}");
        assert_eq!(nested["success"], mode == "allow", "{mode}: {result}");
        assert!(!output.text.contains("ORIGINAL MUST NOT BE READ"));
        if mode == "allow" {
            assert!(result["output"].to_string().contains("FINAL NESTED MARKER"));
        } else {
            assert!(!result["output"].to_string().contains("FINAL NESTED MARKER"));
            let error = nested["result"]["error"].as_str().unwrap();
            if mode == "policy-ask" {
                assert!(
                    error.contains("confirmation")
                        && error.contains("not available inside skill scripts"),
                    "{error}"
                );
            }
        }
        assert!(
            confirmations.try_recv().is_err(),
            "nested ask must retain fail-closed semantics"
        );
        let trace = events.lock().unwrap();
        let calls: Vec<_> = trace
            .iter()
            .filter_map(|event| match event {
                AgentEvent::ToolCall {
                    call_id, arguments, ..
                } if call_id == "nested-final" => Some(arguments),
                _ => None,
            })
            .collect();
        assert_eq!(calls, vec![&final_args]);
        assert_eq!(trace.iter().filter(|event| matches!(event,AgentEvent::ToolResult { call_id, outcome:ToolOutcome::Succeeded,.. } if call_id == "nested-final")).count(),1);
        let audit = std::fs::read_dir(runtime.paths.base.join("audit"))
            .unwrap()
            .map(|entry| std::fs::read_to_string(entry.unwrap().path()).unwrap())
            .collect::<String>();
        assert!(
            audit.lines().any(|line| line.contains("read_file")
                && line.contains("final.txt")
                && line.contains(if mode == "allow" {
                    "succeeded"
                } else {
                    "rejected"
                })),
            "missing nested final-parameter audit: {audit}"
        );
        assert_eq!(
            std::fs::read_to_string(&original).unwrap(),
            "ORIGINAL MUST NOT BE READ"
        );
        assert_eq!(
            std::fs::read_to_string(&target).unwrap(),
            "FINAL NESTED MARKER"
        );
    }
}
