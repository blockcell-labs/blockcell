use super::*;
use blockcell_tools::ToolRegistry;

const SKILL: &str = "skill_data_fixture";
const PROMPT: &str = "skill-data-prompt-loaded";
const ACTIVATE_ID: &str = "skill-data-activate";
const QUERY_ID: &str = "skill-data-query";
const WRITE_ID: &str = "skill-data-write";
const READ_ID: &str = "skill-data-read";
const MARKER: &str = "skill-data-read-marker";

#[derive(Default)]
struct CodingSkillProvider {
    requests: Mutex<Vec<(Vec<String>, Vec<ChatMessage>)>>,
}

#[async_trait::async_trait]
impl Provider for CodingSkillProvider {
    async fn chat(
        &self,
        messages: &[ChatMessage],
        tools: &[serde_json::Value],
    ) -> Result<LLMResponse> {
        let names = crate::forked::tool_names_from_schemas(tools);
        let lead = names.iter().any(|name| name == "update_plan");
        self.requests
            .lock()
            .unwrap()
            .push((names, messages.to_vec()));
        let replied = |id: &str| {
            messages.iter().any(|message| {
                message.role == "tool" && message.tool_call_id.as_deref() == Some(id)
            })
        };
        let call = if !lead {
            None
        } else if !replied(ACTIVATE_ID) {
            Some(tool_call_with_id(
                ACTIVATE_ID,
                ACTIVATE_SKILL_TOOL_NAME,
                serde_json::json!({"skill_name":"project-guide", "goal":"inspect conventions"}),
            ))
        } else if !replied(WRITE_ID) {
            Some(tool_call_with_id(
                WRITE_ID,
                "write_file",
                serde_json::json!({"path":"result.txt", "content":"implemented"}),
            ))
        } else {
            None
        };
        let answer = if lead {
            "lead finished"
        } else {
            "scoped findings"
        };
        Ok(LLMResponse {
            content: call.is_none().then(|| answer.into()),
            finish_reason: if call.is_some() { "tool_calls" } else { "stop" }.into(),
            tool_calls: call.into_iter().collect(),
            ..Default::default()
        })
    }
}

async fn check_coding_skill_handoff(declaration: &str, scoped: bool) {
    let provider = Arc::new(CodingSkillProvider::default());
    let mut runtime = test_runtime_with_provider(provider.clone());
    runtime.tool_registry = ToolRegistry::with_defaults().into();
    runtime.set_background_tasks_enabled(false);
    runtime.set_forced_interaction_mode(Some(InteractionMode::Coding));
    runtime.set_one_shot_cli_auto_coding(true);
    runtime.init_runtime_handle();
    let dir = runtime.paths.skills_dir().join("project-guide");
    std::fs::create_dir_all(&dir).unwrap();
    let manual = format!(
        "---\nname: project-guide\ndescription: Project conventions\n{declaration}---\n{PROMPT}\n"
    );
    std::fs::write(dir.join("SKILL.md"), manual).unwrap();
    runtime.context_builder.reload_skills();
    let mut msg = test_main_session_inbound("cli", "coding-skill");
    msg.metadata = serde_json::json!({"task_contract":{"verification":"deferred"}});
    msg.content = "Use the project conventions to implement result.txt without shell.".into();
    let result = runtime.process_message(msg.clone()).await.unwrap();
    assert_eq!(result, "lead finished");
    let requests = provider.requests.lock().unwrap();
    assert!(requests[0]
        .0
        .iter()
        .any(|name| name == ACTIVATE_SKILL_TOOL_NAME));
    if scoped {
        assert_eq!(requests[1].0, ["read_file"]);
    }
    let (tools, messages) = &requests[1 + usize::from(scoped)];
    for name in [
        "edit_file",
        "apply_patch",
        "write_file",
        "grep",
        "update_plan",
    ] {
        assert!(
            tools.iter().any(|tool| tool == name),
            "missing {name}: {tools:?}"
        );
    }
    assert!(tools.iter().all(|tool| requests[0].0.contains(tool)));
    assert_eq!(messages[0].content, requests[0].1[0].content);
    let expected = if scoped { "scoped findings" } else { PROMPT };
    assert!(skill_data_reply(messages, ACTIVATE_ID).contains(expected));
    let history = runtime.session_store.load(&msg.session_key()).unwrap();
    assert!(skill_data_reply(&history, ACTIVATE_ID).contains(expected));
    assert!(!history
        .iter()
        .any(|message| message.role == "assistant"
            && chat_message_text(message) == "scoped findings"));
    assert_eq!(
        std::fs::read_to_string(runtime.paths.workspace().join("result.txt")).unwrap(),
        "implemented"
    );
}

#[tokio::test]
async fn coding_skill_reference_preserves_lead_tools() {
    check_coding_skill_handoff("", false).await;
}

#[tokio::test]
async fn coding_skill_explicit_scope_returns_to_lead() {
    check_coding_skill_handoff("allowed-tools: read_file\n", true).await;
}

#[tokio::test]
async fn coding_skill_script_is_not_a_reference() {
    let mut runtime = test_runtime_with_default_tools();
    let dir = runtime.paths.skills_dir().join("project-script");
    std::fs::create_dir_all(dir.join("scripts")).unwrap();
    std::fs::write(
        dir.join("SKILL.md"),
        "---\nname: project-script\ndescription: Tool example\n---\nSee scripts/example.py.",
    )
    .unwrap();
    std::fs::write(dir.join("scripts/example.py"), "pass").unwrap();
    runtime.context_builder.reload_skills();
    let (_, reference) = runtime
        .context_builder
        .resolve_skill_activation(
            "project-script",
            &HashSet::new(),
            SkillInvocationSource::Model,
        )
        .unwrap();
    assert!(!reference);
}

struct SkillDataRequest {
    active: bool,
    schemas: Vec<serde_json::Value>,
    messages: Vec<ChatMessage>,
    requested: Option<ToolCallRequest>,
}

struct SkillDataProvider {
    goal: String,
    csv: PathBuf,
    marker: PathBuf,
    requests: Mutex<Vec<SkillDataRequest>>,
}

#[async_trait::async_trait]
impl Provider for SkillDataProvider {
    async fn chat(
        &self,
        messages: &[ChatMessage],
        tools: &[serde_json::Value],
    ) -> Result<LLMResponse> {
        let system = messages.first().map(chat_message_text).unwrap_or_default();
        let active = extract_active_skill_name(&system).as_deref() == Some(SKILL);
        let names = crate::forked::tool_names_from_schemas(tools);
        let entry = names.iter().any(|name| name == ACTIVATE_SKILL_TOOL_NAME)
            && messages.iter().any(|message| {
                message.role == "user" && chat_message_text(message).contains(&self.goal)
            });
        if tools.is_empty() || (!active && !entry) {
            return Ok(LLMResponse {
                content: Some("{}".into()),
                finish_reason: "stop".into(),
                ..Default::default()
            });
        }

        let replied = |id: &str| {
            messages.iter().any(|message| {
                message.role == "tool" && message.tool_call_id.as_deref() == Some(id)
            })
        };
        let requested = if !active {
            Some(tool_call_with_id(
                ACTIVATE_ID,
                ACTIVATE_SKILL_TOOL_NAME,
                serde_json::json!({"skill_name": SKILL, "goal": self.goal}),
            ))
        } else if !replied(QUERY_ID) {
            Some(tool_call_with_id(
                QUERY_ID,
                "data_process",
                serde_json::json!({"action": "query", "data": [{"fixture": 18}]}),
            ))
        } else if !replied(WRITE_ID) {
            Some(tool_call_with_id(
                WRITE_ID,
                "data_process",
                serde_json::json!({
                    "action": "write_csv", "path": self.csv,
                    "data": [{"fixture": 18}]
                }),
            ))
        } else if !replied(READ_ID) {
            Some(tool_call_with_id(
                READ_ID,
                "read_file",
                serde_json::json!({"path": self.marker}),
            ))
        } else {
            None
        };
        self.requests.lock().unwrap().push(SkillDataRequest {
            active,
            schemas: tools.to_vec(),
            messages: messages.to_vec(),
            requested: requested.clone(),
        });
        Ok(match requested {
            Some(call) => LLMResponse {
                tool_calls: vec![call],
                finish_reason: "tool_calls".into(),
                ..Default::default()
            },
            None => LLMResponse {
                content: Some("skill data fixture completed".into()),
                finish_reason: "stop".into(),
                ..Default::default()
            },
        })
    }
}

fn skill_data_json(text: &str) -> serde_json::Value {
    serde_json::Deserializer::from_str(text)
        .into_iter::<serde_json::Value>()
        .next()
        .expect("tool JSON payload")
        .expect("valid tool JSON")
}

fn skill_data_reply(messages: &[ChatMessage], id: &str) -> String {
    let replies = messages
        .iter()
        .filter(|message| message.role == "tool" && message.tool_call_id.as_deref() == Some(id))
        .collect::<Vec<_>>();
    assert_eq!(replies.len(), 1, "expected one real reply for {id}");
    chat_message_text(replies[0])
}

async fn run_skill_data_case(data: bool, forced: bool) {
    let fixture = tempfile::tempdir_in(crate::test_support::fixture_root()).unwrap();
    let csv = fixture.path().join("output.csv");
    let marker = fixture.path().join("marker.txt");
    std::fs::write(&marker, MARKER).unwrap();
    let provider = Arc::new(SkillDataProvider {
        goal: format!("skill_data_goal_{}", uuid::Uuid::new_v4()),
        csv: csv.clone(),
        marker,
        requests: Mutex::new(Vec::new()),
    });
    let paths = Paths::with_base(fixture.path().join("runtime"));
    let mut config = Config::default();
    config.agents.defaults.model = "test/mock".into();
    config.agents.defaults.provider = Some("test".into());
    let policy = fixture.path().join("path_access.json5");
    std::fs::write(
        &policy,
        serde_json::json!({
            "default_policy": "confirm",
            "builtin_protected_paths": false,
            "rules": [{
                "name": "skill-data-fixture", "action": "allow",
                "ops": ["read", "write"], "paths": [fixture.path()]
            }]
        })
        .to_string(),
    )
    .unwrap();
    config.security.path_access.policy_file = policy.display().to_string();
    let mut runtime = test_runtime_with_provider_and_paths(paths, provider.clone(), config);
    let host = ToolRegistry::with_defaults();
    runtime.tool_registry = match data {
        true => host.into(),
        false => host.evaluation_without(&["tools.data"]).into(),
    };
    allow_test_tool(&mut runtime, "data_process");
    let skill_dir = runtime.paths.skills_dir().join(SKILL);
    std::fs::create_dir_all(&skill_dir).unwrap();
    std::fs::write(
        skill_dir.join("meta.yaml"),
        format!(
            "name: {SKILL}\ndescription: isolated data package fixture\ntools: [data_process, read_file]\n"
        ),
    )
    .unwrap();
    std::fs::write(
        skill_dir.join("SKILL.md"),
        format!(
            "# Data Fixture\n\n## Shared {{#shared}}\nData package fixture.\n\n## Prompt {{#prompt}}\n{PROMPT}\nQuery data_process, attempt write_csv even after rejection, then read_file the marker.\n"
        ),
    )
    .unwrap();
    runtime.context_builder.reload_skills();
    let msg = InboundMessage {
        channel: "cli".into(),
        account_id: None,
        sender_id: "user".into(),
        chat_id: "skill-data-chat".into(),
        content: provider.goal.clone(),
        media: vec![],
        metadata: if forced {
            serde_json::json!({"forced_skill_name": SKILL})
        } else {
            serde_json::Value::Null
        },
        timestamp_ms: chrono::Utc::now().timestamp_millis(),
    };
    if !forced {
        assert!(msg.metadata.get("forced_skill_name").is_none());
    }
    tokio::time::timeout(
        std::time::Duration::from_secs(30),
        runtime.process_message(msg),
    )
    .await
    .expect("skill data runtime timed out")
    .expect("process skill data message");

    let session_key = blockcell_core::build_session_key("cli", "skill-data-chat");
    let history = runtime.session_store.load(&session_key).unwrap();
    let requests = provider.requests.lock().unwrap();
    let entries = requests
        .iter()
        .filter(|request| !request.active)
        .collect::<Vec<_>>();
    assert_eq!(
        entries.len(),
        usize::from(!forced),
        "{data:?}, forced={forced}"
    );
    if !forced {
        let entry = entries[0];
        let activation = entry.requested.as_ref().unwrap();
        assert_eq!(activation.id, ACTIVATE_ID);
        assert_eq!(activation.name, ACTIVATE_SKILL_TOOL_NAME);
        assert_eq!(activation.arguments["skill_name"], SKILL);
        let names = crate::forked::tool_names_from_schemas(&entry.schemas);
        assert!(names.iter().any(|name| name == ACTIVATE_SKILL_TOOL_NAME));
        if !data {
            assert!(!names.iter().any(|name| name == "data_process"));
        }
        let activation_reply = skill_data_json(&skill_data_reply(&history, ACTIVATE_ID));
        assert_eq!(activation_reply["skill_name"], SKILL);
        assert_eq!(activation_reply["status"], "completed");
    }
    let active = requests
        .iter()
        .filter(|request| request.active)
        .collect::<Vec<_>>();
    assert!(
        active.len() >= 4,
        "{data:?}: expected query/write/read/replies"
    );
    let calls = active
        .iter()
        .filter_map(|request| request.requested.as_ref())
        .collect::<Vec<_>>();
    assert_eq!(
        calls
            .iter()
            .map(|call| call.id.as_str())
            .collect::<Vec<_>>(),
        [QUERY_ID, WRITE_ID, READ_ID]
    );
    for request in &active {
        assert!(chat_message_text(&request.messages[0]).contains(PROMPT));
        let names = crate::forked::tool_names_from_schemas(&request.schemas);
        assert!(names.iter().any(|name| name == "read_file"), "{names:?}");
        assert_eq!(
            names.iter().any(|name| name == "data_process"),
            data,
            "{names:?}"
        );
    }
    let last = &active.last().unwrap().messages;
    for id in [QUERY_ID, WRITE_ID, READ_ID] {
        assert_eq!(skill_data_reply(last, id), skill_data_reply(&history, id));
        let persisted = history
            .iter()
            .filter_map(|message| message.tool_calls.as_ref())
            .flatten()
            .filter(|call| call.id == id)
            .collect::<Vec<_>>();
        assert_eq!(persisted.len(), 1, "{id}: persisted real tool call");
        let expected = calls.iter().find(|call| call.id == id).unwrap();
        assert_eq!(persisted[0].name, expected.name);
        assert_eq!(persisted[0].arguments, expected.arguments);
    }
    assert_eq!(
        skill_data_json(&skill_data_reply(last, READ_ID))["content"],
        MARKER
    );
    if data {
        let query = skill_data_json(&skill_data_reply(last, QUERY_ID));
        assert_eq!(query["total_rows"], 1, "{query}");
        assert_eq!(query["data"], serde_json::json!([{"fixture": 18}]));
        let written = skill_data_json(&skill_data_reply(last, WRITE_ID));
        assert_eq!(written["status"], "written", "{written}");
        assert_eq!(written["rows"], 1);
        assert_eq!(
            std::fs::read_to_string(&csv)
                .unwrap()
                .lines()
                .collect::<Vec<_>>(),
            ["fixture", "18"]
        );
    } else {
        for id in [QUERY_ID, WRITE_ID] {
            let reply = skill_data_json(&skill_data_reply(last, id));
            assert_eq!(reply["tool"], "data_process", "{id}: {reply}");
            assert!(
                reply["error"]
                    .as_str()
                    .unwrap()
                    .contains("not available inside prompt skill scope"),
                "{id}: {reply}"
            );
            for key in ["data", "total_rows", "filtered_rows", "rows", "status"] {
                assert!(reply.get(key).is_none(), "{id}: {reply}");
            }
        }
        assert!(!csv.exists(), "excluded data tool wrote {}", csv.display());
    }
    let enter = history
        .iter()
        .filter_map(|message| message.tool_calls.as_ref())
        .flatten()
        .find(|call| call.name == "skill_enter")
        .expect("runtime entered prompt skill");
    assert_eq!(enter.arguments["skill_name"], SKILL);
    let allowed = enter.arguments["allowed_tools"].as_array().unwrap();
    assert!(allowed.iter().any(|name| name == "read_file"));
    assert_eq!(allowed.iter().any(|name| name == "data_process"), data);
    let activation_calls = history
        .iter()
        .filter_map(|message| message.tool_calls.as_ref())
        .flatten()
        .filter(|call| call.name == ACTIVATE_SKILL_TOOL_NAME)
        .count();
    assert_eq!(activation_calls, usize::from(!forced));
    let events = blockcell_storage::SessionEventReader::read(
        &blockcell_storage::JsonlSessionEventLog::new(runtime.paths.clone()),
        &session_key,
    )
    .unwrap();
    use blockcell_storage::SessionEventKind;
    let loads = events
        .iter()
        .enumerate()
        .filter(|(_, event)| event.kind == SessionEventKind::SkillLoad)
        .collect::<Vec<_>>();
    assert_eq!(loads.len(), 1);
    let (index, load) = loads[0];
    assert_eq!(load.payload["name"], SKILL);
    if !forced {
        assert!(events[..index]
            .iter()
            .any(|event| event.kind == SessionEventKind::ModelResponse));
        assert_eq!(events[index + 1].kind, SessionEventKind::StepStart);
    }
    assert_steps_balanced(&events);
}

#[tokio::test]
async fn model_activated_prompt_skill_enforces_data_package_on_real_calls() {
    for data in [true, false] {
        run_skill_data_case(data, false).await;
    }
}

#[tokio::test]
async fn forced_prompt_skill_cannot_restore_excluded_data_package() {
    for data in [true, false] {
        run_skill_data_case(data, true).await;
    }
}
