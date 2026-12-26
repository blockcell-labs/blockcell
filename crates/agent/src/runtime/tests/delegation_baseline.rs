use super::*;
use blockcell_runtime_api::subagent::{
    SubagentKind, SubagentPermissions, SubagentProvider, SubagentRequest,
};
use tokio::sync::{mpsc, oneshot};
use tokio::time::{timeout, Duration};

#[tokio::test]
async fn team_turn_is_scoped_and_does_not_elevate_outside_project() {
    let mut parent = test_runtime();
    let mut msg = test_main_session_inbound("ws", "team");
    let team = blockcell_core::config::TeamConfig::default();
    msg.metadata = serde_json::json!({"team_roles":team.select(serde_json::json!({"mode":"selected","ids":["developer"]})).unwrap(),"team_mode":"selected", "model_selection":{"provider":"custom","model":"chosen"}});
    parent.turn.team = team::Team::for_message(&msg).unwrap();
    assert!(parent.turn_registry().get("reviewer").is_none());
    let def = parent.turn_registry().get("developer").unwrap();
    assert_eq!(def.model.as_deref(), Some("chosen"));
    assert!(!def
        .tools
        .as_ref()
        .unwrap()
        .iter()
        .any(|name| name == "write_file"));
    let provider = InProcessSubagentProvider::from_runtime(&parent).for_invocation(&parent, &msg);
    assert!(provider
        .spawn(SubagentRequest {
            kind: SubagentKind::Typed {
                agent_type: "developer".into()
            },
            prompt: "test".into(),
            description: None,
            permissions: SubagentPermissions::agent_type(vec!["src/".into()])
        })
        .await
        .is_err());
    parent.turn = TurnState::default();
    assert!(parent.turn_registry().get("reviewer").is_some());
}

#[tokio::test]
async fn spawn_catalog_executes_data_but_not_parent_grants_or_delegation_tools() {
    let mut parent = test_runtime();
    parent.tool_registry = blockcell_tools::ToolRegistry::with_defaults().into();
    let marker = "host_catalog_probe";
    parent
        .tool_registry
        .register_host_granted(Arc::new(FixedResultTool(
            marker,
            serde_json::json!("parent"),
        )));
    let ctx = parent.build_tool_context(&test_main_session_inbound("cli", "catalog"), None);
    assert_eq!(
        parent
            .tool_registry
            .execute(marker, ctx.clone(), serde_json::json!({}))
            .await
            .unwrap(),
        "parent"
    );
    let catalog = parent
        .services
        .tool_runtime()
        .independent_child_registry_with_config(
            &parent.tool_registry.builtin_catalog(),
            &parent.tool_registry.tool_names().into_iter().collect(),
            &parent.config.tools.exec,
        )
        .unwrap();
    let result = catalog
        .execute(
            "data_process",
            ctx.clone(),
            serde_json::json!({"action":"query", "data":[{"fixture":1}]}),
        )
        .await
        .unwrap();
    assert_eq!(result["total_rows"], 1);
    for denied in [marker, "spawn", "agent", "message", "cron"] {
        let error = catalog
            .execute(denied, ctx.clone(), serde_json::json!({}))
            .await
            .unwrap_err();
        assert!(
            error
                .to_string()
                .contains(&format!("Unknown tool: {denied}")),
            "{error}"
        );
    }
}

struct GatedProvider(mpsc::UnboundedSender<(Vec<String>, oneshot::Sender<()>)>);

#[tokio::test]
async fn team_routes_pinned_model_and_cancels_waiters() {
    let (sender, mut calls) = mpsc::unbounded_channel();
    let mut runtime = test_runtime_with_provider(Arc::new(TestProvider));
    let pool =
        ProviderPool::from_single_provider("test/mock", "second", Arc::new(GatedProvider(sender)));
    let (_sender, receiver) = tokio::sync::watch::channel(Some(pool));
    runtime.bind_chat_pool(receiver);
    let mut msg = test_main_session_inbound("ws", "team-queue");
    let mut team = blockcell_core::config::TeamConfig::default();
    team.max_parallel = 2;
    team.members[0].model = "test/mock".into();
    team.members[0].provider = "second".into();
    msg.metadata = serde_json::json!({"team_roles":team,"team_mode":"auto"});
    runtime.turn.team = team::Team::for_message(&msg).unwrap();
    let provider = InProcessSubagentProvider::from_runtime(&runtime).for_invocation(&runtime, &msg);
    let request = || SubagentRequest {
        kind: SubagentKind::Typed {
            agent_type: "explore".into(),
        },
        prompt: "inspect".into(),
        description: None,
        permissions: SubagentPermissions::agent_type(vec![]),
    };
    timeout(Duration::from_secs(10), async {
        let first = provider.spawn(request()).await.unwrap();
        let second = provider.spawn(request()).await.unwrap();
        let (_, release_first) = calls.recv().await.unwrap();
        let (_, release_second) = calls.recv().await.unwrap();
        let queued = provider.spawn(request()).await.unwrap();
        assert!(timeout(Duration::from_millis(100), calls.recv())
            .await
            .is_err());
        queued.cancel().await;
        release_first.send(()).unwrap();
        release_second.send(()).unwrap();
        assert!(first.result().await.unwrap().contains("gate released"));
        assert!(second.result().await.unwrap().contains("gate released"));
        assert!(queued.result().await.is_err());
        assert!(calls.try_recv().is_err());
    })
    .await
    .expect("team queue stalled");
}

#[async_trait::async_trait]
impl Provider for GatedProvider {
    async fn chat(
        &self,
        messages: &[ChatMessage],
        tools: &[serde_json::Value],
    ) -> Result<LLMResponse> {
        if !messages.iter().any(|message| message.role == "assistant") {
            let (release, wait) = oneshot::channel();
            let names = crate::forked::tool_names_from_schemas(tools);
            self.0.send((names, release)).expect("fixture receiver");
            wait.await.expect("fixture release");
        }
        MockInterAgentProvider::new("gate released")
            .chat(messages, tools)
            .await
    }
}

#[tokio::test]
async fn dropping_a_fork_stops_its_call_but_typed_work_outlives_the_handle() {
    let (sender, mut calls) = mpsc::unbounded_channel();
    let mut runtime = test_runtime_with_provider(Arc::new(GatedProvider(sender)));
    runtime.tool_registry =
        blockcell_tools::BuiltinToolCatalog::from_package_ids(&["tools.filesystem"])
            .unwrap()
            .build()
            .into();
    let provider = InProcessSubagentProvider::from_runtime(&runtime);
    timeout(Duration::from_secs(10), async {
        for kind in [
            SubagentKind::Fork,
            SubagentKind::Typed {
                agent_type: "explore".into(),
            },
        ] {
            let foreground = matches!(kind, SubagentKind::Fork);
            let handle = provider
                .spawn(SubagentRequest {
                    kind,
                    prompt: "catalog fixture".into(),
                    description: None,
                    permissions: SubagentPermissions::read_only(),
                })
                .await
                .unwrap();
            let (names, mut release) = calls.recv().await.unwrap();
            assert!(names.iter().any(|name| name == "read_file"), "{names:?}");
            assert!(
                !names.iter().any(|name| matches!(
                    name.as_str(),
                    "write_file" | "file_write" | "spawn" | "agent"
                )),
                "{names:?}"
            );
            let id = handle.id().to_owned();
            drop(handle);
            if foreground {
                release.closed().await;
            } else {
                release.send(()).expect("typed call still running");
                loop {
                    let task = runtime.task_manager.get_task(&id).await.unwrap();
                    if task.status != TaskStatus::Running {
                        assert_eq!(task.status, TaskStatus::Completed);
                        assert!(task.result.unwrap().contains("gate released"));
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            }
        }
    })
    .await
    .expect("delegation stalled");
}

#[tokio::test]
async fn draining_a_message_fork_leaves_the_parent_background_task_owned_by_parent() {
    let mut parent = test_runtime();
    let (release, wait) = oneshot::channel::<()>();
    parent
        .background_task_handles
        .push(tokio::spawn(async move {
            wait.await.unwrap();
        }));
    let (steering, sender) = SteeringChannel::new(1);
    let mut fork = parent.fork_for_message_task(steering, sender, parent.abort_token.child());
    assert!(fork.background_task_handles.is_empty());
    let (done, completed) = oneshot::channel();
    fork.background_task_handles.push(tokio::spawn(async move {
        done.send(()).unwrap();
    }));
    timeout(Duration::from_secs(2), fork.wait_for_background_tasks())
        .await
        .unwrap();
    completed.await.unwrap();
    assert_eq!(parent.background_task_handles.len(), 1);
    assert!(!parent.background_task_handles[0].is_finished());
    release.send(()).unwrap();
    timeout(Duration::from_secs(2), parent.wait_for_background_tasks())
        .await
        .unwrap();
    assert!(parent.background_task_handles.is_empty());
}

struct DelegationDataProvider {
    calls: Vec<ToolCallRequest>,
    observations: Mutex<Vec<(Vec<serde_json::Value>, Vec<ChatMessage>)>>,
}

#[tokio::test]
async fn oversized_coding_batch_exposes_each_file_and_followup_offsets() {
    let paths = test_runtime_paths("coding-read-preview");
    std::fs::create_dir_all(paths.workspace()).unwrap();
    for path in ["first.rs", "second.rs"] {
        let body = format!("skip this line\nsource {path}\n{}", "中".repeat(32_000));
        std::fs::write(paths.workspace().join(path), body).unwrap();
    }
    let provider = Arc::new(DelegationDataProvider {
        calls: vec![tool_call_with_id("read-both", "read_file", serde_json::json!({
            "paths":["first.rs", "second.rs"], "offset":2
        }))],
        observations: Mutex::new(Vec::new()),
    });
    let mut runtime = delegation_data_parent(provider.clone(), paths, false);
    runtime.set_forced_interaction_mode(Some(InteractionMode::Coding));
    runtime.set_one_shot_cli_auto_coding(true);
    runtime.init_runtime_handle();
    let mut msg = test_main_session_inbound("cli", "preview-only");
    msg.content = "Inspect the two source files".into();
    runtime.process_message(msg).await.unwrap();
    let observations = provider.observations.lock().unwrap();
    let result = observations[1].1.iter().find(|msg| msg.role == "tool").unwrap();
    let text = chat_message_text(result);
    assert!(text.contains("<persisted-output>"));
    assert!(text.contains("source first.rs") && text.contains("source second.rs"));
    assert_eq!(text.matches("\"next_offset\":3").count(), 2);
    assert!(!text.contains("skip this line"));
}

#[tokio::test]
async fn coding_prompt_matches_exposed_tools_and_deferred_queue() {
    let paths = test_runtime_paths("coding-prompt");
    std::fs::create_dir_all(paths.workspace()).unwrap();
    std::fs::write(paths.workspace().join("go.mod"), "module demo\n").unwrap();
    let provider = Arc::new(DelegationDataProvider {
        calls: vec![tool_call_with_id("plan", "update_plan", serde_json::json!({
            "plan":[{"step":"inspect","target":""}],
            "task_contract":{"verification":"deferred"}
        }))],
        observations: Mutex::new(Vec::new()),
    });
    let mut parent = delegation_data_parent(provider.clone(), paths, false);
    parent.set_background_tasks_enabled(false);
    parent.set_forced_interaction_mode(Some(InteractionMode::Coding));
    parent.set_one_shot_cli_auto_coding(true);
    parent.init_runtime_handle();
    let mut msg = test_main_session_inbound("cli", "coding-prompt");
    msg.content = "Inspect the module. Tests run separately.".into();
    parent.process_message(msg.clone()).await.unwrap();
    let first_turn = provider.observations.lock().unwrap().len();
    msg.content = "继续".into();
    parent.process_message(msg).await.unwrap();
    let observations = provider.observations.lock().unwrap();
    assert!(first_turn >= 2);
    let shell = observations[0].0.iter().find(|tool| tool["function"]["name"] == "exec_command").unwrap();
    let guidance = shell["function"]["description"].as_str().unwrap();
    assert!(guidance.contains("cwd and environment persist"));
    assert!(guidance.contains("Prefer direct test/build/lint commands"));
    assert!(guidance.contains("executor-confirmed pipefail"));
    assert!(guidance.contains("nonzero exit code"));
    assert!(observations[first_turn].1.iter().any(|message| {
        let text = chat_message_text(message);
        text.contains("<task-context>") && text.contains("Inspect the module. Tests run separately.")
    }));
    for (tools, messages) in &observations[..first_turn] {
        let system = messages.iter().find(|msg| msg.role == "system").unwrap();
        let prompt = system.content.as_str().unwrap();
        assert!(prompt.contains(crate::context::CODING_MODE_PROMPT.trim()));
        assert!(prompt.contains("coding agent"));
        assert!(prompt.contains("team lead") && prompt.contains("pipeline"));
        assert!(prompt.contains("prefer delegating") && prompt.contains("before editing"));
        assert!(prompt.contains("`id`") && prompt.contains("`acceptance`"));
        assert!(!prompt.contains("Work directly by default"));
        assert!(!prompt.contains("When `dispatch_team` is available, split"));
        assert!(prompt.contains("update_plan") && prompt.contains("queue"));
        assert_eq!(prompt.matches("`old_text` must match exactly").count(), 1);
        assert!(!messages.iter().any(|message| chat_message_text(message).contains("<task-context>")));
        assert!(!prompt.contains("or delegated agents"));
        assert!(!prompt.contains("**Web content**"));
        assert!(!prompt.contains("independent documents"));
        assert!(!prompt.contains("process the original file with a script"));
        assert!(!messages.iter().any(|message| message.content.to_string().contains("Suggested test command:")));
        for name in ["cron", "community_hub", "agent_status", "session_recall"] {
            assert!(!tools.iter().any(|tool| tool["function"]["name"] == name));
            assert!(!prompt.contains(name), "unexpected rule for {name}");
        }
    }
    let (tools, messages) = &observations[1];
    assert!(!tools.iter().any(|tool| tool["function"]["name"] == "verify"));
    let shell = tools.iter().find(|tool| tool["function"]["name"] == "exec_command").unwrap();
    assert!(shell["function"]["description"].as_str().unwrap().contains("read-only"));
    assert!(!shell["function"]["description"].as_str().unwrap().contains("pipefail"));
    let plan = tools.iter().find(|tool| tool["function"]["name"] == "update_plan").unwrap();
    let description = plan["function"]["description"].as_str().unwrap();
    assert!(description.contains("starts the queue"));
    assert!(description.contains("status=pending") && description.contains("subagents"));
    let properties = &plan["function"]["parameters"]["properties"];
    assert!(properties["coding_contract"]["properties"]["invariants"].is_object());
    assert!(properties["plan"]["items"]["properties"]["review"]["properties"]["counterexample"].is_object());
    assert!(properties.get("handoff").is_none());
    assert!(!tools.iter().any(|tool|tool["function"]["name"]=="dispatch_team"));
    let item=&properties["plan"]["items"]["properties"];
    assert!(item["id"].is_object() && item["acceptance"].is_object() && item["depends_on"].is_object());
    let step = item["step"]["description"].as_str().unwrap_or_default();
    assert!(step.contains("id") && step.contains("acceptance"));
    assert!(item["status"]["description"].as_str().unwrap_or_default().contains("pending"));
    assert!(item.get("target").is_none());
    assert!(plan["function"]["parameters"]["properties"]["plan"]["items"]["properties"]["execution"]["enum"]
        .as_array().unwrap().iter().any(|mode| mode == "parallel"));
    assert_eq!(messages.iter().filter(|message| message.content.to_string().contains("## Current Plan")).count(), 1);
}

#[tokio::test]
async fn lead_can_complete_parallel_capable_work_without_dispatching() {
    use serde_json::json;
    let paths = test_runtime_paths("lead-direct");
    let root = paths.workspace();
    std::fs::create_dir_all(&root).unwrap();
    let provider = Arc::new(DelegationDataProvider {
        calls: vec![
            tool_call_with_id("plan", "update_plan", json!({"plan":[
                {"step":"create first","target":"one.txt","execution":"parallel"},
                {"step":"create second","target":"two.txt","execution":"parallel"}
            ]})),
            tool_call_with_id("first", "write_file", json!({"path":"one.txt","content":"first"})),
            tool_call_with_id("second", "write_file", json!({"path":"two.txt","content":"second"})),
        ],
        observations: Mutex::new(Vec::new()),
    });
    let mut parent = delegation_data_parent(provider.clone(), paths, false);
    parent.set_background_tasks_enabled(false);
    parent.set_forced_interaction_mode(Some(InteractionMode::Coding));
    parent.set_one_shot_cli_auto_coding(true);
    parent.init_runtime_handle();
    let mut msg = test_main_session_inbound("cli", "lead-direct");
    msg.metadata = json!({"task_contract":{"verification":"deferred"}});
    msg.content = "Create one.txt and two.txt with first and second respectively.".into();
    timeout(Duration::from_secs(15), parent.process_message(msg)).await.unwrap().unwrap();
    let observations = provider.observations.lock().unwrap();
    assert_eq!(observations.len(), 5);
    assert!(!observations[1].0.iter().any(|tool| tool["function"]["name"] == "dispatch_team"));
    assert!(observations.iter().all(|(tools, _)| tools.iter().any(|tool| tool["function"]["name"] == "update_plan")));
    assert!(!observations[4].0.iter().any(|tool| tool["function"]["name"] == "dispatch_team"));
    assert!(chat_message_text(observations[4].1.last().unwrap()).contains("Final acceptance"));
    assert_eq!(std::fs::read_to_string(root.join("one.txt")).unwrap(), "first");
    assert_eq!(std::fs::read_to_string(root.join("two.txt")).unwrap(), "second");
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HandoffCase {
    Inspection,
    SingleRead,
    Delegated,
    InvalidRegex,
    MissingRead,
}

struct HandoffProvider {
    case: HandoffCase,
    turns: AtomicUsize,
    messages: Mutex<Vec<Vec<ChatMessage>>>,
}

#[async_trait::async_trait]
impl Provider for HandoffProvider {
    async fn chat(&self, messages: &[ChatMessage], tools: &[serde_json::Value]) -> Result<LLMResponse> {
        use serde_json::json;
        let lead = !messages.iter().any(|message|chat_message_text(message).contains("<team-task>"));
        assert!(tools.iter().any(|tool|tool["function"]["name"]=="update_plan"));
        let mut content = None;
        let calls = if !lead {
            content = Some(json!({"status":"completed", "files_changed":["core.rs"], "summary":"done"}).to_string());
            vec![]
        } else {
            self.messages.lock().unwrap().push(messages.to_vec());
            match self.turns.fetch_add(1, Ordering::SeqCst) {
                0 if self.case == HandoffCase::SingleRead => vec![tool_call_with_id("source", "read_file", json!({"path":"core.rs"}))],
                _ if self.case == HandoffCase::SingleRead => {
                    content = Some("This needs coordinated changes. No files were changed.".into());
                    vec![]
                }
                0 if self.case == HandoffCase::Delegated => vec![tool_call_with_id("unit", "update_plan", json!({"plan":[
                    {"id":"core", "step":"change core.rs", "acceptance":"implements core"}
                ]}))],
                0 => vec![tool_call_with_id("plan", "update_plan", json!({
                    "plan":[{"step":"change core","target":""},{"step":"add tests","target":""}],
                    "task_contract":{"verification":"deferred"}
                }))],
                1 if self.case != HandoffCase::Delegated => vec![tool_call_with_id("read", "read_file", json!({"path":"core.rs"}))],
                2 if self.case == HandoffCase::InvalidRegex => vec![tool_call_with_id("bad", "grep", json!({"pattern":"test(t"}))],
                2 if self.case == HandoffCase::MissingRead => vec![tool_call_with_id("bad", "apply_patch", json!({"files":[
                    {"path":"core.rs","edits":[{"old_text":"before","new_text":"after"}]},
                    {"path":"other.rs","edits":[{"old_text":"missing","new_text":"changed"}]}
                ]}))],
                2 if self.case == HandoffCase::Inspection => vec![tool_call_with_id("write", "write_file", json!({"path":"test.rs","content":"test"}))],
                3 if self.case == HandoffCase::Inspection => vec![tool_call_with_id("git", "git_inspect", json!({"operation":"status"}))],
                _ => {
                    content = Some("Stopping now".into());
                    vec![]
                }
            }
        };
        Ok(LLMResponse {
            content,
            reasoning_content: None,
            finish_reason: if calls.is_empty() { "stop" } else { "tool_calls" }.into(),
            tool_calls: calls,
            usage: json!({"input_tokens":10,"output_tokens":10}),
        })
    }
}

struct DeniedInspection;

#[async_trait::async_trait]
impl blockcell_tools::Tool for DeniedInspection {
    fn schema(&self) -> blockcell_runtime_api::ToolSchema {
        blockcell_tools::Tool::schema(&VerificationGateShell)
    }

    fn validate(&self, _params: &serde_json::Value) -> Result<()> {
        Ok(())
    }

    async fn execute(
        &self,
        _ctx: blockcell_runtime_api::ToolContext,
        _params: serde_json::Value,
    ) -> Result<serde_json::Value> {
        Err(blockcell_core::Error::PermissionDenied("inspection denied".into()))
    }
}

#[tokio::test]
async fn lead_rechecks_an_unplanned_stop_after_one_source_read_once() {
    check_delivery_handoff(HandoffCase::SingleRead, 3, "No file edits").await;
}

#[tokio::test]
async fn delivery_handoff_keeps_file_work_after_denied_git_inspection() {
    check_delivery_handoff(HandoffCase::Inspection, 6, "inspected_only").await;
}

#[tokio::test]
async fn delivery_handoff_ignores_claimed_writes_without_receipts() {
    check_delivery_handoff(HandoffCase::Delegated, 4, "rework").await;
}

#[tokio::test]
async fn delivery_handoff_after_invalid_regex() {
    check_delivery_handoff(HandoffCase::InvalidRegex, 5, "No file edits").await;
}

#[tokio::test]
async fn delivery_handoff_after_unobserved_patch_does_not_replay_it() {
    check_delivery_handoff(HandoffCase::MissingRead, 5, "No file edits").await;
}

async fn check_delivery_handoff(case: HandoffCase, turns: usize, expected: &str) {
    let paths = test_runtime_paths("delivery-handoff");
    let root = paths.workspace();
    std::fs::create_dir_all(root.join(".git")).unwrap();
    std::fs::write(root.join("core.rs"), "before").unwrap();
    let other = "missing".repeat(2000);
    std::fs::write(root.join("other.rs"), &other).unwrap();
    let provider = Arc::new(HandoffProvider {
        case,
        turns: AtomicUsize::new(0),
        messages: Mutex::new(Vec::new()),
    });
    let mut parent = delegation_data_parent(provider.clone(), paths, false);
    parent.set_background_tasks_enabled(false);
    parent.tool_registry.register(Arc::new(DeniedInspection));
    parent.config.agents.defaults.verification.mode = blockcell_core::config::VerificationMode::Report;
    parent.set_forced_interaction_mode(Some(InteractionMode::Coding));
    parent.set_one_shot_cli_auto_coding(true);
    parent.init_runtime_handle();
    let mut msg = test_main_session_inbound("cli", &format!("handoff-{case:?}"));
    msg.content = "Change core.rs and add tests.".into();
    timeout(Duration::from_secs(15), parent.process_message(msg)).await.unwrap().unwrap();
    let messages = provider.messages.lock().unwrap();
    if case == HandoffCase::SingleRead {
        assert_eq!(messages.len(), turns);
        let resumed = messages.last().unwrap();
        let draft = &resumed[resumed.len() - 2];
        assert_eq!(draft.role, "assistant");
        assert!(chat_message_text(draft).contains("coordinated changes"));
        assert!(resumed.iter().any(|message| message.role == "tool" && chat_message_text(message).contains("before")));
    } else if case == HandoffCase::Inspection {
        assert!(messages[4].iter().any(|message| message.tool_call_id.as_deref() == Some("plan")
            && message.content.to_string().contains("steps")));
        assert!(messages[4].iter().any(|message| message.tool_call_id.as_deref() == Some("git")
            && message.content.to_string().contains("inspection denied")));
    } else if case == HandoffCase::Delegated {
        assert!(messages[1].iter().any(|message| message.tool_call_id.as_deref() == Some("unit")
            && message.content.to_string().contains("rework") && message.content.to_string().contains("confirmed_writes")));
    } else {
        let error = messages[3].iter().find(|message| message.tool_call_id.as_deref() == Some("bad")).unwrap();
        let reason = if case == HandoffCase::InvalidRegex { "Invalid regular expression" } else { "FS_NOT_OBSERVED" };
        assert!(error.content.to_string().contains(reason), "{error:?}");
        assert_eq!(std::fs::read_to_string(root.join("other.rs")).unwrap(), other);
    }
    assert_eq!(messages.len(), turns);
    let hint = messages.last().unwrap().last().unwrap();
    assert_eq!(hint.role, "user");
    assert!(hint.content.to_string().contains(expected), "{hint:?}");
    assert_eq!(std::fs::read_to_string(root.join("core.rs")).unwrap(), "before");
}

struct ResearchProvider {
    turns: AtomicUsize,
    readers: AtomicUsize,
    ready: tokio::sync::Barrier,
}

#[async_trait::async_trait]
impl Provider for ResearchProvider {
    async fn chat(&self, messages: &[ChatMessage], tools: &[serde_json::Value]) -> Result<LLMResponse> {
        use serde_json::json;
        assert!(tools.iter().any(|schema|schema["function"]["name"]=="edit_file"));
        let child=messages.iter().any(|message|chat_message_text(message).contains("<team-task>"));
        let content="entry point found in lib.rs";
        let calls=if child {
            assert!(messages.iter().any(|message| chat_message_text(message).contains("\"deliverable\":\"evidence-only\"")));
            if messages.iter().any(|message|message.role=="tool") {vec![]} else {
                self.readers.fetch_add(1,Ordering::SeqCst);
                self.ready.wait().await;
                vec![tool_call_with_id("inspect","read_file",json!({"path":"lib.rs"}))]
            }
        } else {
            let index=self.turns.fetch_add(1,Ordering::SeqCst);
            if index==0 {vec![tool_call_with_id("plan","update_plan",json!({"plan":[
                {"id":"entry","step":"Locate entry","execution":"parallel","acceptance":"entry point","finding":true},
                {"id":"usage","step":"Find callers","execution":"parallel","acceptance":"caller list","finding":true}
            ]}))]} else {vec![]}
        };
        Ok(LLMResponse {
            content: calls.is_empty().then(|| content.to_string()),
            reasoning_content: None,
            finish_reason: if calls.is_empty() { "stop" } else { "tool_calls" }.into(),
            tool_calls: calls,
            usage: json!({"input_tokens":10,"output_tokens":10}),
        })
    }
}

#[tokio::test]
async fn team_findings_run_in_parallel_without_read_only_roles() {
    let paths = test_runtime_paths("research");
    let root = paths.workspace();
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("lib.rs"), "fn entry() {}").unwrap();
    let provider = Arc::new(ResearchProvider {
        turns: AtomicUsize::new(0), readers: AtomicUsize::new(0), ready: tokio::sync::Barrier::new(2),
    });
    let mut parent = delegation_data_parent(provider.clone(), paths, false);
    parent.set_background_tasks_enabled(false);
    parent.set_forced_interaction_mode(Some(InteractionMode::Coding));
    parent.set_one_shot_cli_auto_coding(true);
    parent.init_runtime_handle();
    let mut msg = test_main_session_inbound("cli", "research");
    msg.metadata = serde_json::json!({"task_contract":{"verification":"deferred"}});
    msg.content = "Inspect the entry point and review its callers.".into();
    timeout(Duration::from_secs(30), parent.process_message(msg)).await.unwrap().unwrap();
    assert!(provider.turns.load(Ordering::SeqCst)>=2);
    assert_eq!(provider.readers.load(Ordering::SeqCst), 2);
    assert_eq!(std::fs::read_to_string(root.join("lib.rs")).unwrap(), "fn entry() {}");
    assert!(!parent.task_manager.workspace_busy(&root));
}

struct CodingBatchProvider {
    root: PathBuf,
    accept: bool,
    verification: &'static str,
    workers: usize,
    turns: AtomicUsize,
    active: AtomicUsize,
    peak: AtomicUsize,
    started: AtomicUsize,
    refilled: tokio::sync::Notify,
    ready: tokio::sync::Barrier,
}

#[async_trait::async_trait]
impl Provider for CodingBatchProvider {
    async fn chat(&self, messages: &[ChatMessage], tools: &[serde_json::Value]) -> Result<LLMResponse> {
        use serde_json::json;
        let names = crate::forked::tool_names_from_schemas(tools);
        let task = messages.iter().find(|msg|msg.role=="user" && chat_message_text(msg).contains("<team-task>"));
        assert!(names.iter().any(|name|name=="update_plan"));
        assert!(!names.iter().any(|name|matches!(name.as_str(),"dispatch_team"|"agent"|"spawn")));
        let last = messages.iter().rev().find(|msg| msg.role == "tool");
        let calls = if task.is_none() {
            let plan = |status:&str| (0..10).map(|index| json!({
                "id":format!("job-{index}"),"step":format!("Create file-{index}.txt"),"acceptance":"Every fixture contains just ok","execution":"parallel","status":status
            })).collect::<Vec<_>>();
            match self.turns.fetch_add(1,Ordering::SeqCst) {
                0 => vec![tool_call_with_id("queue","update_plan",json!({"plan":plan("pending")}))],
                1 => {
                    assert!(chat_message_text(last.unwrap()).contains("confirmed_writes"));
                    assert!(self.started.load(Ordering::SeqCst)<10);
                    vec![]
                },
                2 if self.accept => {
                    assert!(self.root.join("file-9.txt").exists());
                    vec![tool_call_with_id("read-results","read_file",json!({"paths":(0..10).map(|index|format!("file-{index}.txt")).collect::<Vec<_>>() }))]
                },
                3 if self.accept => {
                    let mut items = plan("completed");
                    for item in &mut items {
                        item["review"] = json!({
                            "evidence":"Read back the expected contents",
                            "counterexample":"An empty file would fail the exact match",
                            "compatibility":"Sibling outputs still match"
                        });
                    }
                    vec![tool_call_with_id("accept","update_plan",json!({"plan":items}))]
                }
                4 if self.accept => {assert!(chat_message_text(last.unwrap()).contains("accepted"));vec![]},
                2 if !self.accept => vec![tool_call_with_id("bypass","agent",json!({"prompt":"create extra1.txt"}))],
                3 if !self.accept => { assert!(chat_message_text(last.unwrap()).contains("Direct delegation is disabled"));vec![] },
                _ => vec![]
            }
        } else if last.is_some() {
            self.active.fetch_sub(1,Ordering::SeqCst);
            vec![]
        } else {
            let active = self.active.fetch_add(1, Ordering::SeqCst) + 1;
            self.peak.fetch_max(active, Ordering::SeqCst);
            let number = self.started.fetch_add(1, Ordering::SeqCst);
            if number < self.workers { self.ready.wait().await; }
            if self.workers > 1 && number == 0 { self.refilled.notified().await; }
            if number == self.workers { self.refilled.notify_one(); }
            assert!(messages.iter().any(|msg| msg.role == "user" && chat_message_text(msg).contains("Every fixture contains just ok")));
            let assignment = chat_message_text(task.unwrap());
            let goal: serde_json::Value = serde_json::from_str(
                assignment.strip_prefix("<team-task>").unwrap().split_once("</team-task>").unwrap().0,
            ).unwrap();
            let path = goal["objective"].as_str().unwrap().strip_prefix("Create ").unwrap();
            assert_eq!(path, format!("file-{}.txt", goal["id"].as_str().unwrap().strip_prefix("job-").unwrap()));
            assert!(goal["parallel_work"].as_array().is_none_or(|peers| peers.len() <= 3
                && peers.iter().all(|other| other["id"] != goal["id"])));
            vec![tool_call_with_id(path, "write_file", json!({"file_path":path,"content":"ok"}))]
        };
        Ok(LLMResponse {
            content: calls.is_empty().then(|| "finished".into()),
            reasoning_content: None,
            finish_reason: if calls.is_empty() { "stop" } else { "tool_calls" }.into(),
            tool_calls: calls,
            usage: json!({"input_tokens":10,"output_tokens":10}),
        })
    }
}

#[tokio::test]
async fn one_shot_dispatch_refills_two_workers_and_returns_ten_writes() {
    check_coding_batch(true, "allowed", None, 2).await;
}

#[tokio::test]
async fn one_shot_dispatch_refills_four_workers_and_caps_higher_settings() {
    check_coding_batch(true, "allowed", Some(4), 4).await;
    check_coding_batch(true, "allowed", Some(8), 4).await;
}

#[tokio::test]
async fn one_shot_dispatch_deferred_checks_still_allow_file_workers() {
    check_coding_batch(true, "deferred", Some(3), 3).await;
}

#[tokio::test]
async fn one_shot_dispatch_file_unit_exception_is_not_a_command_grant() {
    use blockcell_core::task_contract::VerificationPolicy::{Deferred, Forbidden};
    use serde_json::json;
    use tool_pipeline::InvocationPolicy::Direct;

    let mut parent = test_runtime_with_default_tools();
    parent.turn.workspace=Some(workspace_coordinator::WorkspaceCoordinator::new(Default::default()));
    let msg = test_main_session_inbound("cli", "queue-policy");
    let unit = tool_call(
        "agent",
        json!({
            "subagent_type":"coder", "prompt":"create one sample", "workspace_scope":["one.txt"]
        }),
    );
    let shell = tool_call("shell_run", json!({"command":"echo test"}));
    let reader = tool_call("agent", json!({"subagent_type":"explore","prompt":"inspect"}));
    let scoped = tool_call("agent", json!({"subagent_type":"reviewer","prompt":"inspect","workspace_scope":["one.txt"]}));
    for (call, policy, reason) in [
        (&unit, Direct(Deferred), "Direct delegation is disabled"),
        (&reader, Direct(Forbidden), "Direct delegation is disabled"),
        (&scoped, Direct(Deferred), "Direct delegation is disabled"),
        (
            &shell,
            Direct(Deferred),
            parent.services.tool_runtime().prohibited_execution_hint(),
        ),
    ] {
        let output = Box::pin(parent.run_tool_pipeline(call, &msg, None, None, Some(policy))).await;
        assert_eq!(output.outcome, ToolOutcome::Rejected);
        assert!(output.text.contains(reason), "{}", output.text);
    }
    let mut rewrite = unit.arguments.clone();
    rewrite["prompt"] = json!("replace assignment");
    parent.event_bus().register(Arc::new(RecordingToolListener {
        events: Arc::new(Mutex::new(Vec::new())),
        reject: false,
        rewrite,
    }));
    let changed = Box::pin(parent.run_tool_pipeline(&reader, &msg, None, None, Some(Direct(Deferred)))).await;
    assert_eq!(changed.outcome, ToolOutcome::Rejected);
    assert!(changed.text.contains("Direct delegation is disabled"));
    let output =
        Box::pin(parent.run_tool_pipeline(&unit, &msg, None, None, Some(Direct(Deferred)))).await;
    assert_eq!(output.outcome, ToolOutcome::Rejected);
    assert!(
        output.text.contains("Direct delegation is disabled"),
        "{}",
        output.text
    );
    assert!(parent.turn.delegations.snapshot().is_empty());
}

#[tokio::test]
async fn one_shot_dispatch_takeover_blocks_stale_plans_and_direct_calls() {
    check_coding_batch(false, "allowed", None, 2).await;
}

async fn check_coding_batch(accept: bool, verification: &'static str, configured: Option<usize>, workers: usize) {
    let paths = test_runtime_paths("dispatch-batch");
    let root = paths.workspace();
    std::fs::create_dir_all(&root).unwrap();
    let provider = Arc::new(CodingBatchProvider {
        root: root.clone(),
        accept,
        verification,
        workers,
        turns: AtomicUsize::new(0),
        active: AtomicUsize::new(0),
        peak: AtomicUsize::new(0),
        started: AtomicUsize::new(0),
        refilled: tokio::sync::Notify::new(),
        ready: tokio::sync::Barrier::new(workers),
    });
    let mut parent = delegation_data_parent(provider.clone(), paths, false);
    parent.set_background_tasks_enabled(false);
    parent.config.agents.defaults.max_tool_iterations = 12;
    if let Some(count) = configured {
        parent.config.agents.defaults.coding_workers = count;
    }
    parent.config.agents.defaults.verification.mode = blockcell_core::config::VerificationMode::Report;
    parent.set_forced_interaction_mode(Some(InteractionMode::Coding));
    parent.set_one_shot_cli_auto_coding(true);
    parent.init_runtime_handle();
    let mut msg = test_main_session_inbound("cli", &format!("dispatch-{accept}"));
    msg.metadata = serde_json::json!({"task_contract":{"verification":provider.verification}});
    msg.content = "Create ten independent text files.".into();
    timeout(Duration::from_secs(90), parent.process_message(msg)).await.unwrap().unwrap();
    assert_eq!(provider.peak.load(Ordering::SeqCst), workers);
    assert_eq!(provider.started.load(Ordering::SeqCst), 10);
    assert!(provider.turns.load(Ordering::SeqCst)>=5);
    assert!(!root.join("extra1.txt").exists());
    for index in 0..10 {
        assert_eq!(std::fs::read_to_string(root.join(format!("file-{index}.txt"))).unwrap(), "ok");
    }
    assert!(!parent.task_manager.workspace_busy(&root));
}

#[cfg(unix)]
#[tokio::test]
async fn team_project_writer_uses_parent_pipeline_and_rejects_sibling() {
    use std::os::unix::fs::MetadataExt;
    let paths = test_runtime_paths("team-project-writer");
    std::fs::create_dir_all(paths.workspace()).unwrap();
    let root = paths.workspace().canonicalize().unwrap();
    let meta = root.metadata().unwrap();
    let archive = tempfile::tempdir().unwrap();
    let grant = serde_json::from_value(serde_json::json!({"root":root,"id":"fixture","agent":"default","chat":"team-write","dev":meta.dev(),"ino":meta.ino(),
        "review":{"directory":archive.path(),"turn":"team-turn","head":""}})).unwrap();
    let model = Arc::new(DelegationDataProvider {
        calls: ["assigned.txt", "sibling.txt"]
            .into_iter()
            .map(|name| {
                tool_call_with_id(
                    name,
                    "write_file",
                    serde_json::json!({"file_path":name,"content":"team fixture"}),
                )
            })
            .collect(),
        observations: Mutex::new(Vec::new()),
    });
    let mut parent = delegation_data_parent(model.clone(), paths, false);
    let mut msg = test_main_session_inbound("ws", "team-write");
    msg.metadata = serde_json::json!({"team_roles":blockcell_core::config::TeamConfig::default(),"team_mode":"auto"});
    let lead = AgentIdentity::lead("default".into(), "lead".into());
    crate::desktop_project::scope(grant,scope_agent_context(lead, async {
        parent.turn.team = team::Team::for_message(&msg).unwrap();
        let output = parent.execute_tool_call(&tool_call("agent",serde_json::json!({"subagent_type":"developer","prompt":"write fixture","workspace_scope":["assigned.txt"]})),&msg,None).await;
        assert_eq!(output.outcome,ToolOutcome::Succeeded,"{}",output.text);
        let group = parent.turn.delegations.snapshot();
        assert_eq!(group.len(),1,"{}",output.text);
        timeout(Duration::from_secs(10),parent.task_manager.wait_for_group(&group)).await.unwrap();
        let task = parent.task_manager.get_task(group.iter().next().unwrap()).await.unwrap();
        let mut annotation = serde_json::json!({"outcome":"succeeded"});
        team::annotate_task(&mut annotation, &task);
        assert_eq!(annotation["collaboration_task"]["id"],task.id);
        assert_eq!(annotation["collaboration_task"]["task_description"],"");
        let trace = task.collaboration.unwrap();
        assert_eq!(trace.files, ["assigned.txt"]);
        assert!(trace.project.is_some());
        assert!(trace.steps.iter().any(|step| step.success == Some(true)));
        assert!(!serde_json::to_string(&trace).unwrap().contains("team fixture"));
        assert!(root.join("assigned.txt").is_file(),"{}",model.tool_result("assigned.txt"));
        let entries = blockcell_change_review::Journal::open(archive.path()).unwrap().list().unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].turn, "team-turn");
        assert_eq!(entries[0].path, "assigned.txt");
        assert_eq!(entries[0].before, None);
        assert_eq!(entries[0].after, "team fixture");
        assert!(!root.join("sibling.txt").exists());
        assert!(model.tool_result("sibling.txt").contains("workspace_scope"));
        assert!(!parent.task_manager.workspace_busy(&root));
    })).await;
}

#[async_trait::async_trait]
impl Provider for DelegationDataProvider {
    async fn chat(
        &self,
        messages: &[ChatMessage],
        tools: &[serde_json::Value],
    ) -> Result<LLMResponse> {
        self.observations
            .lock()
            .unwrap()
            .push((tools.to_vec(), messages.to_vec()));
        let next = self.calls.iter().find(|call| {
            !messages.iter().any(|message| {
                message.role == "tool" && message.tool_call_id.as_deref() == Some(call.id.as_str())
            })
        });
        Ok(LLMResponse {
            content: next
                .is_none()
                .then(|| "delegation data fixture complete".into()),
            reasoning_content: None,
            tool_calls: next.cloned().into_iter().collect(),
            finish_reason: if next.is_some() { "tool_calls" } else { "stop" }.into(),
            usage: serde_json::json!({"input_tokens": 10, "output_tokens": 10}),
        })
    }
}

impl DelegationDataProvider {
    fn new(
        marker: &std::path::Path,
        csv: &std::path::Path,
        message_fork: bool,
        excluded: bool,
    ) -> Self {
        let mut calls = vec![tool_call_with_id(
            "delegation-data-query",
            "data_process",
            serde_json::json!({"action": "query", "data": [{"fixture": 17}]}),
        )];
        if !message_fork || excluded {
            calls.push(tool_call_with_id(
                "delegation-data-write",
                "data_process",
                serde_json::json!({"action": "write_csv", "path": csv, "data": [{"fixture": 17}]}),
            ));
        }
        calls.push(tool_call_with_id(
            "delegation-marker-read",
            "read_file",
            if message_fork {
                serde_json::json!({"path": marker})
            } else {
                serde_json::json!({"file_path": marker})
            },
        ));
        Self {
            calls,
            observations: Mutex::new(Vec::new()),
        }
    }

    fn tool_result(&self, id: &str) -> String {
        let observations = self.observations.lock().unwrap();
        let message = observations
            .iter()
            .flat_map(|(_, messages)| messages)
            .find(|message| message.role == "tool" && message.tool_call_id.as_deref() == Some(id))
            .unwrap_or_else(|| panic!("model never received real tool result for {id}"));
        message.content.as_str().unwrap().to_string()
    }

    fn assert_schemas(&self, data_enabled: bool) {
        let observations = self.observations.lock().unwrap();
        assert!(!observations.is_empty(), "provider was never called");
        for (schemas, _) in observations.iter() {
            let names = crate::forked::tool_names_from_schemas(schemas);
            assert_eq!(
                names.iter().any(|name| name == "data_process"),
                data_enabled,
                "{names:?}"
            );
            assert!(names.iter().any(|name| name == "read_file"), "{names:?}");
        }
    }
}

fn delegation_data_parent(
    provider: Arc<dyn Provider>,
    paths: Paths,
    excluded: bool,
) -> AgentRuntime {
    let mut config = Config::default();
    config.agents.defaults.model = "test/mock".into();
    config.agents.defaults.provider = Some("test".into());
    let mut parent = test_runtime_with_provider_and_paths(paths, provider, config);
    let catalog = blockcell_tools::BuiltinToolCatalog::default();
    parent.tool_registry = if excluded {
        catalog.without_packages(&["tools.data"])
    } else {
        catalog
    }
    .build()
    .into();
    let names = crate::forked::tool_names_from_schemas(&parent.tool_registry.get_tool_schemas());
    assert_eq!(names.iter().any(|name| name == "data_process"), !excluded);
    assert!(names.iter().any(|name| name == "read_file"));
    assert_eq!(
        parent.tool_registry.is_excluded_builtin("data_process"),
        excluded
    );
    parent
}

async fn assert_subagent_provider_data_is_unsupported(kind: SubagentKind) {
    for excluded in [false, true] {
        let paths = test_runtime_paths("delegation-data-provider");
        std::fs::create_dir_all(paths.workspace()).unwrap();
        let marker = paths.workspace().join("delegation-marker.txt");
        let csv = paths.workspace().join("delegation-denied.csv");
        std::fs::write(&marker, "delegation-marker-17").unwrap();
        let model = Arc::new(DelegationDataProvider::new(&marker, &csv, false, excluded));
        let parent = delegation_data_parent(model.clone(), paths, excluded);
        let provider = InProcessSubagentProvider::from_runtime(&parent);
        let handle = provider
            .spawn(SubagentRequest {
                kind: kind.clone(),
                prompt:
                    "Use data_process to query fixture rows, then read_file to verify the marker."
                        .into(),
                description: Some("delegation data fixture".into()),
                permissions: SubagentPermissions::read_only(),
            })
            .await
            .unwrap();
        let result = timeout(Duration::from_secs(10), handle.result()).await;
        if result.is_err() {
            handle.cancel().await;
        }
        assert!(result
            .unwrap()
            .unwrap()
            .contains("delegation data fixture complete"));
        for id in ["delegation-data-query", "delegation-data-write"] {
            let output = model.tool_result(id);
            assert!(
                output.contains("Tool execution error (ToolError):")
                    && output.contains("Tool denied by subagent permissions"),
                "kind={kind:?}, excluded={excluded}, actual result: {output}"
            );
        }
        assert_eq!(
            model.tool_result("delegation-marker-read"),
            "delegation-marker-17"
        );
        assert!(
            !csv.exists(),
            "unsupported data_process wrote {}",
            csv.display()
        );
        model.assert_schemas(false);
    }
}

#[tokio::test]
async fn typed_provider_rejects_data_with_enabled_and_excluded_parent_catalogs() {
    assert_subagent_provider_data_is_unsupported(SubagentKind::Typed {
        agent_type: "explore".into(),
    })
    .await;
}

#[tokio::test]
async fn fork_provider_rejects_data_with_enabled_and_excluded_parent_catalogs() {
    assert_subagent_provider_data_is_unsupported(SubagentKind::Fork).await;
}

#[tokio::test]
async fn message_fork_preserves_data_exclusion_and_enabled_query_execution() {
    for excluded in [false, true] {
        let paths = test_runtime_paths("delegation-data-message-fork");
        std::fs::create_dir_all(paths.workspace()).unwrap();
        let marker = paths.workspace().join("delegation-marker.txt");
        let csv = paths.workspace().join("delegation-denied.csv");
        std::fs::write(&marker, "delegation-marker-17").unwrap();
        let model = Arc::new(DelegationDataProvider::new(&marker, &csv, true, excluded));
        let parent = delegation_data_parent(model.clone(), paths, excluded);
        let (steering, sender) = SteeringChannel::new(1);
        let mut fork = parent.fork_for_message_task(steering, sender, parent.abort_token.child());
        assert_eq!(
            fork.tool_registry.is_excluded_builtin("data_process"),
            excluded
        );
        let mut inbound = test_main_session_inbound("cli", "delegation-data-message-fork");
        inbound.content =
            "Use data_process to query fixture rows, then read_file to verify the marker.".into();
        let result = timeout(Duration::from_secs(10), fork.process_message(inbound))
            .await
            .unwrap()
            .unwrap();
        assert!(
            result.contains("delegation data fixture complete"),
            "{result}"
        );
        let query = model.tool_result("delegation-data-query");
        if excluded {
            for output in [query, model.tool_result("delegation-data-write")] {
                let denied: serde_json::Value = serde_json::from_str(&output).unwrap();
                assert_eq!(denied["tool"], "data_process");
                assert!(
                    denied["error"].as_str().unwrap().contains("not available"),
                    "{denied}"
                );
                assert!(denied.get("data").is_none());
            }
        } else {
            let query: serde_json::Value =
                serde_json::from_str(&query).expect("real data query result");
            assert_eq!(query["total_rows"], 1);
            assert_eq!(query["data"], serde_json::json!([{"fixture": 17}]));
        }
        let read = model.tool_result("delegation-marker-read");
        assert!(read.contains("delegation-marker-17"), "{read}");
        assert!(!read.starts_with("Error:"), "{read}");
        assert!(
            !csv.exists(),
            "unexpected data CSV write: {}",
            csv.display()
        );
        model.assert_schemas(!excluded);
    }
}
