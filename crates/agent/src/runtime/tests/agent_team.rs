use super::*;
use serde_json::{json, Value};

fn coding_runtime(probe: Arc<dyn Provider>) -> AgentRuntime {
    let mut runtime = test_runtime_with_provider(probe);
    runtime.config.tools.exec.approval_policy = Some("workspace-auto".into());
    runtime.tool_registry = ToolRegistry::with_defaults().into();
    runtime.set_background_tasks_enabled(false);
    runtime.set_forced_interaction_mode(Some(InteractionMode::Coding));
    runtime.set_one_shot_cli_auto_coding(true);
    runtime.init_runtime_handle();
    std::fs::create_dir_all(runtime.paths.workspace()).unwrap();
    runtime
}

#[tokio::test]
async fn coding_path_refusals_do_not_end_authorized_team_work() {
    struct PathProbe;

    #[async_trait::async_trait]
    impl Provider for PathProbe {
        async fn chat(&self, messages: &[ChatMessage], tools: &[Value]) -> Result<LLMResponse> {
            let lead = tools
                .iter()
                .any(|tool| tool["function"]["name"] == "spawn_agent");
            let transcript = messages
                .iter()
                .map(chat_message_text)
                .collect::<Vec<_>>()
                .join("\n");
            let calls = match messages
                .iter()
                .filter(|message| message.role == "assistant")
                .count()
            {
                0 => ["first", "second"]
                    .map(|name| {
                        tool_call_with_id(
                            name,
                            "list_dir",
                            json!({"path":format!("/__blockcell_external_fixture__/{name}")}),
                        )
                    })
                    .to_vec(),
                1 => {
                    assert_eq!(transcript.matches("\"scope\":\"invocation\"").count(), 2);
                    assert!(!transcript.contains("现在用已经拿到的证据给出结论"));
                    assert!(!transcript.contains("以下工具连续失败"));
                    assert!(!transcript.contains("金融数据查询"));
                    let path = if lead { "api.rs" } else { "lib.rs" };
                    vec![tool_call_with_id(
                        "write",
                        "write_file",
                        json!({"path":path,"content":"ok"}),
                    )]
                }
                2 if lead => vec![tool_call_with_id(
                    "member",
                    "spawn_agent",
                    json!({"name":"lib","task":"Create lib.rs"}),
                )],
                3 if lead => vec![tool_call_with_id("wait", "wait_agent", json!({}))],
                _ => Vec::new(),
            };
            Ok(LLMResponse {
                content: calls.is_empty().then(|| "done".into()),
                finish_reason: if calls.is_empty() {
                    "stop"
                } else {
                    "tool_calls"
                }
                .into(),
                tool_calls: calls,
                ..Default::default()
            })
        }
    }

    let mut runtime = coding_runtime(Arc::new(PathProbe));
    let mut msg = test_main_session_inbound("cli", "path-refusals");
    msg.content = "Implement the API and library.".into();
    runtime.process_message(msg).await.unwrap();
    for path in ["api.rs", "lib.rs"] {
        assert_eq!(
            std::fs::read_to_string(runtime.paths.workspace().join(path)).unwrap(),
            "ok"
        );
    }
}

#[derive(Default)]
struct TeamProbe {
    lead: AtomicUsize,
    member: AtomicUsize,
    last_request: std::sync::Mutex<Vec<Value>>,
    last_tools: std::sync::Mutex<Vec<Value>>,
    lead_edited: tokio::sync::Notify,
    lead_stopped: tokio::sync::Notify,
}

#[async_trait::async_trait]
impl Provider for TeamProbe {
    async fn chat(&self, messages: &[ChatMessage], tools: &[Value]) -> Result<LLMResponse> {
        let texts = messages.iter().map(chat_message_text).collect::<Vec<_>>();
        let member = texts.iter().any(|text| text.starts_with("<team-task>"));
        assert!(texts
            .iter()
            .any(|text| text.contains("round trip") && text.contains("framework defaults")));
        assert!(texts
            .iter()
            .any(|text| text.contains("fallback") && text.contains("unsupported")));
        assert!(texts
            .iter()
            .any(|text| text.contains("overloads") && text.contains("omitted")));
        for text in &texts {
            if let Some((_, reminder)) = text
                .split_once("</team-updates>")
                .or_else(|| text.split_once("</team-task>"))
            {
                assert!(reminder.contains("original request"));
                assert!(reminder.contains("existing consumers"));
                assert!(reminder.contains("assumptions") && !reminder.contains("fallback"));
            }
        }
        let exposes = |name: &str| tools.iter().any(|tool| tool["function"]["name"] == name);
        assert_eq!(exposes("spawn_agent"), !member);
        assert_eq!(exposes("wait_agent"), !member);
        assert!(!exposes("lsp"));
        assert!(exposes("send_message") && exposes("list_agents") && exposes("write_file"));
        let sends: Vec<_> = tools
            .iter()
            .filter(|tool| tool["function"]["name"] == "send_message")
            .collect();
        assert_eq!(sends.len(), 1);
        assert!(sends[0]["function"]["parameters"]["properties"]["agent"].is_object());
        assert!(!exposes("agent") && !exposes("spawn"));
        let plan = tools
            .iter()
            .find(|tool| tool["function"]["name"] == "update_plan")
            .unwrap();
        let fields = &plan["function"]["parameters"]["properties"]["plan"]["items"]["properties"];
        assert_eq!(fields.as_object().unwrap().len(), 2);
        assert!(fields["status"].is_object() && fields["step"].is_object());
        let contains = |needle: &str| texts.iter().any(|text| text.contains(needle));
        let mut answer = "integrated";
        let calls = if member {
            assert!(contains("preserve the public interface"));
            assert!(!contains("Contract check:"));
            assert!(!contains("Integration check:"));
            assert!(!exposes("verify"));
            match self.member.fetch_add(1, Ordering::SeqCst) {
                0 => {
                    self.lead_edited.notified().await;
                    vec![(
                        "send_message",
                        json!({"agent":"lead","message":"using existing API"}),
                    )]
                }
                1 => vec![("write_file", json!({"path":"parser.rs","content":"first"}))],
                2 => {
                    *self.last_tools.lock().unwrap() = tools.to_vec();
                    *self.last_request.lock().unwrap() =
                        messages.iter().map(|message| json!(message)).collect();
                    answer = "first handoff";
                    vec![]
                }
                3 => {
                    assert_eq!(tools, self.last_tools.lock().unwrap().as_slice());
                    let prefix = self.last_request.lock().unwrap().clone();
                    assert_eq!(messages.len(), prefix.len() + 2);
                    for (index, previous) in prefix.iter().enumerate() {
                        assert_eq!(&json!(messages[index]), previous, "prefix at {index}");
                    }
                    assert_eq!(texts[prefix.len()], "first handoff");
                    assert_eq!(
                        messages[prefix.len()].reasoning_content.as_deref(),
                        Some("member rationale")
                    );
                    assert!(texts.last().unwrap().contains("handle zero too"));
                    assert!(
                        contains("first handoff") && contains("handle zero too"),
                        "{texts:?}"
                    );
                    self.lead_stopped.notified().await;
                    vec![("read_file", json!({"path":"parser.rs"}))]
                }
                4 => vec![(
                    "edit_file",
                    json!({"path":"parser.rs","old_text":"first","new_text":"revised"}),
                )],
                5 => {
                    answer = "second handoff";
                    vec![]
                }
                _ => panic!("unexpected member continuation"),
            }
        } else {
            match self.lead.fetch_add(1, Ordering::SeqCst) {
                0 => vec![(
                    "spawn_agent",
                    json!({"name":"parser","task":"Implement parser.rs"}),
                )],
                1 => vec![
                    (
                        "update_plan",
                        json!({"plan":[{"step":"integrate","status":"in_progress"}]}),
                    ),
                    ("write_file", json!({"path":"api.rs","content":"api"})),
                    ("list_agents", json!({})),
                ],
                2 => {
                    assert!(contains("running"));
                    self.lead_edited.notify_one();
                    vec![("wait_agent", json!({"agent":"parser"}))]
                }
                3 => {
                    assert!(contains("first handoff") && contains("using existing API"));
                    assert!(contains("Integration check:"));
                    vec![(
                        "send_message",
                        json!({"agent":"parser","message":"handle zero too"}),
                    )]
                }
                4 => {
                    self.lead_stopped.notify_one();
                    answer = "premature";
                    vec![]
                }
                5 => {
                    assert!(contains("second handoff") && contains("parser.rs"));
                    let handoff = texts
                        .iter()
                        .find(|text| text.contains("second handoff"))
                        .unwrap();
                    assert!(
                        handoff.contains("Integration check:")
                            && handoff.contains("test helpers")
                            && handoff.contains("bypass")
                            && handoff.contains("callback")
                            && handoff.contains("return types")
                            && handoff.contains("registration")
                            && !handoff.contains("Fix gaps yourself")
                    );
                    assert_eq!(
                        texts
                            .iter()
                            .filter(|text| text.contains("Integration check:"))
                            .count(),
                        2
                    );
                    vec![(
                        "update_plan",
                        json!({"plan":[{"step":"integrate","status":"completed"}]}),
                    )]
                }
                6 => {
                    assert_eq!(
                        texts
                            .iter()
                            .filter(|text| text.contains("Integration check:"))
                            .count(),
                        2
                    );
                    vec![]
                }
                _ => panic!("unexpected lead continuation"),
            }
        };
        Ok(LLMResponse {
            content: calls.is_empty().then(|| answer.to_string()),
            reasoning_content: (answer == "first handoff").then(|| "member rationale".into()),
            finish_reason: if calls.is_empty() {
                "stop"
            } else {
                "tool_calls"
            }
            .into(),
            tool_calls: calls
                .into_iter()
                .map(|(name, args)| {
                    tool_call_with_id(&uuid::Uuid::new_v4().to_string(), name, args)
                })
                .collect(),
            ..Default::default()
        })
    }
}

#[tokio::test]
async fn agent_team_delegates_before_planning_and_resumes_the_same_session() {
    let probe = Arc::new(TeamProbe::default());
    let mut runtime = coding_runtime(probe.clone());
    let root = runtime.paths.workspace();
    let mut msg = test_main_session_inbound("cli", "team-resume");
    msg.content = "Implement the parser and preserve the public interface.".into();
    msg.metadata = json!({"task_contract":{"verification":"deferred"}});
    let result = tokio::time::timeout(
        std::time::Duration::from_secs(20),
        runtime.process_message(msg),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(result, "integrated");
    assert_eq!(std::fs::read_to_string(root.join("api.rs")).unwrap(), "api");
    assert_eq!(
        std::fs::read_to_string(root.join("parser.rs")).unwrap(),
        "revised"
    );
    assert_eq!(probe.member.load(Ordering::SeqCst), 6);
}

struct ParallelProbe {
    ready: tokio::sync::Barrier,
    sent: tokio::sync::Notify,
    started: AtomicUsize,
}

#[async_trait::async_trait]
impl Provider for ParallelProbe {
    async fn chat(&self, messages: &[ChatMessage], _: &[Value]) -> Result<LLMResponse> {
        let task = messages
            .iter()
            .map(chat_message_text)
            .find(|text| text.starts_with("<team-task>"));
        let next = messages.iter().any(|message| message.role == "tool");
        let transcript = messages
            .iter()
            .map(chat_message_text)
            .collect::<Vec<_>>()
            .join("\n");
        let mut answer = "inspected";
        let mut calls = Vec::new();
        if let Some(task) = task {
            if !next {
                self.started.fetch_add(1, Ordering::SeqCst);
                self.ready.wait().await;
            }
            if task.contains("alpha") {
                if next {
                    self.sent.notify_one();
                } else {
                    calls.push(tool_call_with_id(
                        "notify",
                        "send_message",
                        json!({"agent":"beta","message":"shared decision"}),
                    ));
                }
            } else if task.contains("beta") {
                if next {
                    assert_eq!(transcript.matches("shared decision").count(), 1);
                    answer = "received decision";
                } else {
                    self.sent.notified().await;
                    calls.push(tool_call_with_id("list", "list_agents", json!({})));
                }
            } else {
                assert!(task.contains("gamma"));
            }
        } else if !next {
            calls.push(tool_call_with_id(
                "invalid",
                "update_plan",
                json!({"plan":[{"id":"bad","step":"x","status":"pending"}]}),
            ));
            for name in ["alpha", "beta", "gamma", "extra"] {
                calls.push(tool_call_with_id(
                    name,
                    "spawn_agent",
                    json!({"name":name,"task":"Check the existing API"}),
                ));
            }
            calls.push(tool_call_with_id("all", "wait_agent", json!({})));
        } else {
            assert!(transcript.contains("team full (3)"));
            assert!(transcript.contains("Use only"));
            assert!(transcript.contains("received decision"));
            assert!(!transcript.contains("Integration check:"));
            assert_eq!(transcript.matches("\"confirmed_files\":[]").count(), 3);
            answer = "reviewed";
        }
        Ok(LLMResponse {
            content: calls.is_empty().then(|| answer.into()),
            finish_reason: if calls.is_empty() {
                "stop"
            } else {
                "tool_calls"
            }
            .into(),
            tool_calls: calls,
            ..Default::default()
        })
    }
}

#[tokio::test]
async fn agent_team_runs_three_members_and_routes_live_peer_messages() {
    let probe = Arc::new(ParallelProbe {
        ready: tokio::sync::Barrier::new(3),
        sent: tokio::sync::Notify::new(),
        started: AtomicUsize::new(0),
    });
    let mut runtime = coding_runtime(probe.clone());
    let mut msg = test_main_session_inbound("cli", "team-parallel");
    msg.content = "Inspect the API and report compatibility risks.".into();
    let reply = tokio::time::timeout(
        std::time::Duration::from_secs(20),
        runtime.process_message(msg),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(reply, "reviewed");
    assert_eq!(probe.started.load(Ordering::SeqCst), 3);
}

#[tokio::test]
async fn default_coding_team_only_exposes_checklist_planning() {
    let probe = Arc::new(ScopeSchemaProvider::default());
    let mut runtime = coding_runtime(probe.clone());
    let msg = test_main_session_inbound("cli", "personal-planning");
    runtime.process_message(msg).await.unwrap();
    let schemas = probe.schemas.lock().unwrap();
    let tools = &schemas[0];
    let shell = tools
        .iter()
        .find(|tool| tool["function"]["name"] == "exec_command")
        .unwrap();
    let guidance = shell["function"]["description"].as_str().unwrap();
    assert!(guidance.contains("cwd and environment persist"));
    assert!(guidance.contains("Prefer direct test/build/lint commands"));
    assert!(guidance.contains("executor-confirmed pipefail"));
    assert!(guidance.contains("nonzero exit code"));
    assert!(tools
        .iter()
        .any(|tool| tool["function"]["name"] == "spawn_agent"));
    let plan = tools
        .iter()
        .find(|tool| tool["function"]["name"] == "update_plan")
        .unwrap();
    let fields = &plan["function"]["parameters"]["properties"];
    assert!(fields.get("action").is_none());
    assert!(fields["plan"]["items"]["properties"].get("id").is_none());
}

#[tokio::test]
async fn one_shot_coding_exposes_lsp_only_with_a_confirmation_path() {
    for (interactive, request, visible) in [
        (false, "Implement the API", false),
        (true, "Implement the API", true),
        (
            false,
            r#"确认执行 lsp {"action":"diagnostics","path":"api.rs"}"#,
            true,
        ),
    ] {
        let probe = Arc::new(ScopeSchemaProvider::default());
        let mut runtime = coding_runtime(probe.clone());
        let (sender, _receiver) = tokio::sync::mpsc::channel(1);
        if interactive {
            runtime.set_confirm(sender);
        }
        let mut msg = test_main_session_inbound("cli", "lsp-approval");
        msg.content = request.into();
        runtime.process_message(msg).await.unwrap();
        let names = crate::forked::tool_names_from_schemas(&probe.schemas.lock().unwrap()[0]);
        assert_eq!(names.iter().any(|name| name == "lsp"), visible);
        assert!(names.iter().any(|name| name == "read_file"));
    }
}

#[tokio::test]
async fn agent_team_respects_agent_and_individual_tool_denials() {
    for denied in ["agent", "dispatch_team", "send_message"] {
        let probe = Arc::new(ScopeSchemaProvider::default());
        let mut runtime = coding_runtime(probe.clone());
        runtime
            .config
            .intent_router
            .as_mut()
            .unwrap()
            .profiles
            .get_mut("default")
            .unwrap()
            .deny_tools
            .push(denied.into());
        let msg = test_main_session_inbound("cli", &format!("team-disabled-{denied}"));
        runtime.process_message(msg).await.unwrap();
        let names = crate::forked::tool_names_from_schemas(&probe.schemas.lock().unwrap()[0]);
        assert!(!names.iter().any(|name| name == "send_message"));
        assert_eq!(
            names.iter().any(|name| name == "spawn_agent"),
            denied == "send_message"
        );
    }
}

struct CancellationProbe {
    started: tokio::sync::Notify,
    lead: AtomicUsize,
    live: tokio::sync::Semaphore,
}

#[async_trait::async_trait]
impl Provider for CancellationProbe {
    async fn chat(&self, messages: &[ChatMessage], _: &[Value]) -> Result<LLMResponse> {
        if messages
            .iter()
            .any(|message| chat_message_text(message).starts_with("<team-task>"))
        {
            let _guard = self.live.acquire().await.unwrap();
            self.started.notify_one();
            return std::future::pending().await;
        }
        let first = self.lead.fetch_add(1, Ordering::SeqCst) == 0;
        Ok(LLMResponse {
            content: (!first).then(|| "finished early".into()),
            finish_reason: if first { "tool_calls" } else { "stop" }.into(),
            tool_calls: if first {
                vec![tool_call_with_id(
                    "start",
                    "spawn_agent",
                    json!({"name":"worker","task":"Check the API"}),
                )]
            } else {
                vec![]
            },
            ..Default::default()
        })
    }
}

#[tokio::test]
async fn agent_team_cancellation_stops_the_member_and_marks_incomplete() {
    let probe = Arc::new(CancellationProbe {
        started: tokio::sync::Notify::new(),
        lead: AtomicUsize::new(0),
        live: tokio::sync::Semaphore::new(1),
    });
    let mut runtime = coding_runtime(probe.clone());
    let token = runtime.abort_token.clone();
    let msg = test_main_session_inbound("cli", "team-cancel");
    let (result, _) = tokio::time::timeout(std::time::Duration::from_secs(15), async {
        tokio::join!(runtime.process_message(msg), async {
            probe.started.notified().await;
            token.cancel();
        })
    })
    .await
    .unwrap();
    assert!(result.unwrap().contains("Team incomplete"));
    assert_eq!(probe.live.available_permits(), 1);
}
