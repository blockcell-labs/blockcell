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
async fn coding_frontends_share_auto_team_but_respect_explicit_choices() {
    for (channel, mode, expected) in [
        ("cli", "", true),
        ("ws", "", true),
        ("ws", "auto", true),
        ("ws", "solo", false),
        ("ws", "selected", false),
    ] {
        let probe = Arc::new(ScopeSchemaProvider::default());
        let mut runtime = coding_runtime(probe.clone());
        runtime.set_one_shot_cli_auto_coding(false);
        let mut msg = test_main_session_inbound(channel, &format!("coding-{mode}"));
        msg.content = "Implement the API and update its callers.".into();
        if !mode.is_empty() {
            let ids = if mode == "selected" {
                vec!["developer"]
            } else {
                vec![]
            };
            let roles = runtime
                .config
                .agents
                .team
                .select(json!({"mode":mode,"ids":ids}))
                .unwrap();
            msg.metadata = json!({"team_mode":mode,"team_roles":roles});
        }
        runtime.process_message(msg).await.unwrap();
        let schemas = probe.schemas.lock().unwrap();
        let names = crate::forked::tool_names_from_schemas(&schemas[0]);
        for tool in ["spawn_agent", "send_message", "list_agents", "wait_agent"] {
            assert_eq!(
                names.iter().any(|name| name == tool),
                expected,
                "{channel} {mode} {tool}"
            );
        }
        assert_eq!(names.iter().any(|name| name == "agent"), mode == "selected");
        assert!(!names.iter().any(|name| name == "spawn"));
    }
}

#[tokio::test]
async fn coding_gateway_members_keep_project_scope_review_and_progress_on_resume() {
    #[derive(Default)]
    struct GatewayProbe {
        lead: AtomicUsize,
        member: AtomicUsize,
    }

    #[async_trait::async_trait]
    impl Provider for GatewayProbe {
        async fn chat(&self, messages: &[ChatMessage], tools: &[Value]) -> Result<LLMResponse> {
            let transcript = messages
                .iter()
                .map(chat_message_text)
                .collect::<Vec<_>>()
                .join("\n");
            let has = |name: &str| tools.iter().any(|tool| tool["function"]["name"] == name);
            assert!(!transcript.contains("Wait via list_tasks"));
            assert_eq!(transcript.matches("## Workspace snapshot").count(), 1);
            assert!(transcript.contains("- src/entry.rs"));
            assert!(!transcript.contains("outside-grant.rs"));
            assert!(!transcript.contains("PROJECT_BODY_742"));
            assert!(!transcript.contains("- api.rs\n"));
            let calls = if transcript.contains("<team-task>") {
                assert!(has("read_file") && has("write_file") && has("send_message"));
                assert!(!has("spawn_agent") && !has("exec_command") && !has("agent"));
                match self.member.fetch_add(1, Ordering::SeqCst) {
                    0 => vec![
                        tool_call_with_id(
                            "allowed",
                            "write_file",
                            json!({"path":"api.rs","content":"first"}),
                        ),
                        tool_call_with_id(
                            "sibling",
                            "write_file",
                            json!({"path":"other.rs","content":"blocked"}),
                        ),
                    ],
                    2 => {
                        assert!(transcript.contains("follow_up") && transcript.contains("api.rs"));
                        vec![tool_call_with_id(
                            "second",
                            "write_file",
                            json!({"path":"model.rs","content":"second"}),
                        )]
                    }
                    _ => vec![],
                }
            } else {
                assert!(has("spawn_agent") && !has("agent"));
                match self.lead.fetch_add(1, Ordering::SeqCst) {
                    0 => vec![
                        tool_call_with_id(
                            "start",
                            "spawn_agent",
                            json!({"name":"api","task":"private assignment","workspace_scope":["api.rs","model.rs"]}),
                        ),
                        tool_call_with_id("wait1", "wait_agent", json!({})),
                    ],
                    1 => vec![
                        tool_call_with_id(
                            "more",
                            "send_message",
                            json!({"agent":"api","message":"private followup"}),
                        ),
                        tool_call_with_id("wait2", "wait_agent", json!({})),
                    ],
                    _ => {
                        assert!(
                            transcript.contains("Integration check:"),
                            "missing integration check"
                        );
                        vec![]
                    }
                }
            };
            Ok(LLMResponse {
                content: calls.is_empty().then(|| "delivered".into()),
                finish_reason: if calls.is_empty() {
                    "stop"
                } else {
                    "tool_calls"
                }
                .into(),
                tool_calls: calls,
                usage: json!({"prompt_tokens":12,"completion_tokens":3}),
                ..Default::default()
            })
        }
    }

    for desktop in [false, true] {
        let mut runtime = coding_runtime(Arc::new(GatewayProbe::default()));
        runtime.set_one_shot_cli_auto_coding(false);
        runtime.set_forced_interaction_mode(None);
        let (sender, mut events) = tokio::sync::broadcast::channel(128);
        runtime.set_event_tx(sender);
        let project = tempfile::tempdir_in(runtime.paths.workspace()).unwrap();
        let archive = tempfile::tempdir().unwrap();
        let root = project.path().canonicalize().unwrap();
        std::fs::write(runtime.paths.workspace().join("outside-grant.rs"), "").unwrap();
        std::fs::create_dir(root.join("src")).unwrap();
        std::fs::write(root.join("src/entry.rs"), "PROJECT_BODY_742").unwrap();
        let grant = crate::desktop_project::WebProject::open(&root, "default").unwrap();
        let mut msg = test_main_session_inbound("ws", "coding-project");
        msg.content = "Implement an API and its model.".into();
        let ticket = grant
            .issue("default", &msg.chat_id, archive.path(), "review")
            .unwrap();
        msg.metadata = json!({"project_ticket":ticket,"ws_connection_id":"owner"});
        if desktop {
            msg.metadata["team_mode"] = json!("auto");
            msg.metadata["team_roles"] = json!(runtime.config.agents.team);
        }
        tokio::time::timeout(
            std::time::Duration::from_secs(20),
            Box::pin(runtime.process_message(msg)),
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(
            std::fs::read_to_string(root.join("api.rs")).unwrap(),
            "first"
        );
        assert_eq!(
            std::fs::read_to_string(root.join("model.rs")).unwrap(),
            "second"
        );
        assert!(!root.join("other.rs").exists());
        assert!(!runtime.paths.workspace().join("api.rs").exists());
        assert_eq!(
            grant
                .changes(
                    archive.path(),
                    &runtime.path_policy,
                    "coding-project",
                    "review",
                    None
                )
                .unwrap()
                .len(),
            2
        );
        let mut snapshots = Vec::new();
        while let Ok(raw) = events.try_recv() {
            let event: Value = serde_json::from_str(&raw).unwrap();
            assert!(!raw.contains("private assignment") && !raw.contains("private followup"));
            assert!(!event["chat_id"]
                .as_str()
                .is_some_and(|id| id.starts_with("team-")));
            if event["type"] == "coding_team" {
                assert_eq!(event["chat_id"], "coding-project");
                assert_eq!(event["ws_connection_id"], "owner");
                snapshots.push(event["coding_team"].clone());
            }
        }
        assert!(snapshots
            .iter()
            .any(|snapshot| snapshot["members"][0]["status"] == "running"));
        let last = snapshots.last().unwrap();
        assert_eq!(last["stage"], "reviewing");
        let member = &last["members"][0];
        assert_eq!(member["round"], 2);
        assert_eq!(member["tokens"], 60);
        assert_eq!(member["tools"], 3);
        assert_eq!(member["files"], 2);
        use blockcell_runtime_api::session_event::SessionEventKind;
        let rows = runtime.session_event_log.read("ws:coding-project").unwrap();
        let spawns: Vec<_> = rows
            .iter()
            .filter(|row| row.kind == SessionEventKind::SubagentSpawn)
            .collect();
        assert_eq!(spawns.len(), 2);
        let task = spawns[0].payload["task_id"].as_str().unwrap();
        assert_eq!(spawns[1].payload["task_id"], task);
        let child = runtime
            .session_event_log
            .read(&format!("coding_member:{task}"))
            .unwrap();
        assert_eq!(
            child
                .iter()
                .filter(|event| event.kind == SessionEventKind::TurnEnd)
                .count(),
            2
        );
        assert!(child
            .iter()
            .any(|event| event.kind == SessionEventKind::ModelRequest
                && event.payload["context"].is_object()));
    }
}

#[tokio::test]
async fn coding_frontends_recognize_explicit_edits_without_forcing_chat_into_coding() {
    for channel in ["cli", "ws"] {
        for (request, coding) in [
            (
                "修复 crates/agent/src/runtime.rs 中的 bug，然后运行 cargo test",
                true,
            ),
            ("你好", false),
        ] {
            let probe = Arc::new(ScopeSchemaProvider::default());
            let mut runtime = coding_runtime(probe.clone());
            runtime.set_forced_interaction_mode(None);
            runtime.set_one_shot_cli_auto_coding(false);
            let mut msg = test_main_session_inbound(channel, "coding-mode");
            msg.content = request.into();
            runtime.process_message(msg).await.unwrap();
            let names = crate::forked::tool_names_from_schemas(&probe.schemas.lock().unwrap()[0]);
            assert_eq!(
                names.iter().any(|name| name == "spawn_agent"),
                coding,
                "{channel} {request}"
            );
        }
    }
}

#[tokio::test]
async fn coding_gateway_read_only_member_cannot_grant_itself_files_or_commands() {
    #[derive(Default)]
    struct ReadProbe {
        lead: AtomicUsize,
        member: AtomicUsize,
    }

    #[async_trait::async_trait]
    impl Provider for ReadProbe {
        async fn chat(&self, messages: &[ChatMessage], tools: &[Value]) -> Result<LLMResponse> {
            let transcript = messages
                .iter()
                .map(chat_message_text)
                .collect::<Vec<_>>()
                .join("\n");
            let names = crate::forked::tool_names_from_schemas(tools);
            let calls = if transcript.contains("<team-task>") {
                assert!(names.iter().any(|name| name == "read_file"));
                assert!(!names.iter().any(|name| matches!(
                    name.as_str(),
                    "write_file" | "apply_patch" | "shell_run" | "exec_command" | "spawn_agent"
                )));
                if self.member.fetch_add(1, Ordering::SeqCst) == 0 {
                    vec![
                        tool_call_with_id(
                            "write",
                            "write_file",
                            json!({"path":"blocked.txt","content":"not allowed"}),
                        ),
                        tool_call_with_id(
                            "shell",
                            "shell",
                            json!({"command":"echo blocked > shell.txt"}),
                        ),
                        tool_call_with_id("read", "read_file", json!({"path":"existing.txt"})),
                    ]
                } else {
                    assert!(messages.iter().any(|message| message.role == "tool"
                        && chat_message_text(message).contains("authorized input")));
                    vec![]
                }
            } else if self.lead.fetch_add(1, Ordering::SeqCst) == 0 {
                let schema = tools
                    .iter()
                    .find(|schema| schema["function"]["name"] == "spawn_agent")
                    .unwrap();
                assert!(schema["function"]["parameters"]["properties"]
                    .get("workspace_scope")
                    .is_none());
                vec![
                    tool_call_with_id(
                        "bad",
                        "spawn_agent",
                        json!({"name":"reader","task":"Check sources","workspace_scope":["blocked.txt"]}),
                    ),
                    tool_call_with_id(
                        "start",
                        "spawn_agent",
                        json!({"name":"reader","task":"Check sources"}),
                    ),
                    tool_call_with_id("wait", "wait_agent", json!({})),
                ]
            } else {
                assert!(transcript.contains("read-only without an authorized writable project"));
                assert!(transcript.contains("no_confirmed_edits"));
                vec![]
            };
            Ok(LLMResponse {
                content: calls.is_empty().then(|| "inspected".into()),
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

    let probe = Arc::new(ReadProbe::default());
    let mut runtime = coding_runtime(probe.clone());
    runtime.set_one_shot_cli_auto_coding(false);
    let root = runtime.paths.workspace();
    std::fs::write(root.join("existing.txt"), "authorized input").unwrap();
    let mut msg = test_main_session_inbound("ws", "no-project");
    msg.content = "Inspect the code and report findings only".into();
    runtime.process_message(msg).await.unwrap();
    assert_eq!(probe.member.load(Ordering::SeqCst), 2);
    assert!(!root.join("blocked.txt").exists() && !root.join("shell.txt").exists());
}

#[tokio::test]
async fn coding_gateway_review_and_disabled_roles_do_not_dispatch() {
    for (request, disabled) in [
        ("/review current diff", false),
        ("Implement API changes", true),
    ] {
        let probe = Arc::new(ScopeSchemaProvider::default());
        let mut runtime = coding_runtime(probe.clone());
        runtime.set_one_shot_cli_auto_coding(false);
        let mut msg = test_main_session_inbound("ws", "restricted");
        msg.content = request.into();
        if disabled {
            runtime.config.agents.team.members.clear();
        }
        msg.metadata = json!({"team_mode":"auto","team_roles":runtime.config.agents.team});
        runtime.process_message(msg).await.unwrap();
        let names = crate::forked::tool_names_from_schemas(&probe.schemas.lock().unwrap()[0]);
        assert!(!names
            .iter()
            .any(|name| matches!(name.as_str(), "agent" | "spawn_agent" | "spawn")));
        if !disabled {
            assert!(!names.iter().any(|name| name == "write_file"));
        }
    }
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
    let (sender, mut events) = tokio::sync::broadcast::channel(256);
    runtime.set_event_tx(sender);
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
    assert!(std::iter::from_fn(|| events.try_recv().ok()).any(|raw| {
        let event: Value = serde_json::from_str(&raw).unwrap();
        event["channel"] == "cli" && event["coding_team"]["stage"] == "reviewing"
    }));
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

#[tokio::test]
async fn agent_team_blocked_lead_checkpoints_unreported_edits_until_explicit_resume() {
    #[derive(Default)]
    struct Probe {
        lead: AtomicUsize,
        member: AtomicUsize,
        written: tokio::sync::Notify,
    }

    #[async_trait::async_trait]
    impl Provider for Probe {
        async fn chat(&self, messages: &[ChatMessage], _: &[Value]) -> Result<LLMResponse> {
            let texts = messages.iter().map(chat_message_text).collect::<Vec<_>>();
            let call = if texts.iter().any(|text| text.starts_with("<team-task>")) {
                if self.member.fetch_add(1, Ordering::SeqCst) != 0 {
                    self.written.notify_one();
                    return std::future::pending().await;
                }
                tool_call_with_id(
                    "edit",
                    "write_file",
                    json!({"path":"partial.rs","content":"partial"}),
                )
            } else {
                match self.lead.fetch_add(1, Ordering::SeqCst) {
                    0 => tool_call_with_id(
                        "start",
                        "spawn_agent",
                        json!({"name":"parser","task":"Implement the parser in partial.rs"}),
                    ),
                    1 => {
                        self.written.notified().await;
                        return Err(blockcell_core::Error::Provider(
                            "HTTP_STATUS=400 invalid_request_error: Request blocked.".into(),
                        ));
                    }
                    _ => {
                        assert!(texts
                            .iter()
                            .any(|text| text.contains("<previous-coding-progress>")
                                && text.contains("partial.rs")
                                && text.contains("cancelled")));
                        return Ok(LLMResponse {
                            content: Some("review pending".into()),
                            finish_reason: "stop".into(),
                            ..Default::default()
                        });
                    }
                }
            };
            Ok(LLMResponse {
                tool_calls: vec![call],
                finish_reason: "tool_calls".into(),
                ..Default::default()
            })
        }
    }

    let probe = Arc::new(Probe::default());
    let mut runtime = coding_runtime(probe.clone());
    let mut msg = test_main_session_inbound("cli", "team-blocked");
    msg.content = "Implement the parser in partial.rs".into();
    msg.metadata = json!({"task_contract":{"verification":"deferred"}});
    let key = persist_session_key_for(&msg);
    let result = tokio::time::timeout(
        std::time::Duration::from_secs(15),
        runtime.process_message(msg.clone()),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(probe.lead.load(Ordering::SeqCst), 2);
    assert!(result.contains("上游拒绝"), "{result}");
    let root = runtime.paths.workspace();
    assert_eq!(
        std::fs::read_to_string(root.join("partial.rs")).unwrap(),
        "partial"
    );
    let (_, metadata) = runtime.session_store.load_turn(&key).unwrap();
    let saved = coding_workflow::resume(&metadata, &root).unwrap();
    assert_eq!(saved["interruption"]["reason"], "request_blocked");
    assert_eq!(saved["interruption"]["members"][0]["status"], "cancelled");
    assert_eq!(
        saved["interruption"]["members"][0]["files"],
        json!(["partial.rs"])
    );
    assert!(coding_workflow::resume(&metadata, &root.join("another")).is_none());
    use blockcell_runtime_api::session_event::SessionEventKind;
    let rows = runtime.session_event_log.read(&key).unwrap();
    let spawned = rows
        .iter()
        .find(|row| row.kind == SessionEventKind::SubagentSpawn)
        .unwrap();
    let completed = rows
        .iter()
        .filter(|row| row.kind == SessionEventKind::SubagentCompleted)
        .collect::<Vec<_>>();
    assert_eq!(completed.len(), 1);
    assert_eq!(completed[0].payload["task_id"], spawned.payload["task_id"]);
    assert_eq!(completed[0].payload["success"], false);
    msg.content = "继续".into();
    runtime.process_message(msg).await.unwrap();
    assert!(probe.lead.load(Ordering::SeqCst) > 2);
    let (_, metadata) = runtime.session_store.load_turn(&key).unwrap();
    assert!(metadata["coding_progress_v1"].get("interruption").is_none());
}
