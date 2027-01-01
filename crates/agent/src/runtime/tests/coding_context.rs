use super::*;
use crate::runtime::agent_team;
use crate::runtime::coding_context::CodingContext;
use serde_json::{json, Value};

#[derive(Default)]
struct TeamProbe {
    requests: Mutex<Vec<(Vec<Value>, Vec<ChatMessage>)>>,
    lead: AtomicUsize,
    writer: AtomicUsize,
}

#[async_trait::async_trait]
impl Provider for TeamProbe {
    async fn chat(&self, messages: &[ChatMessage], tools: &[Value]) -> Result<LLMResponse> {
        self.requests
            .lock()
            .unwrap()
            .push((tools.to_vec(), messages.to_vec()));
        let is_lead = !messages.iter().any(|message|chat_message_text(message).contains("<team-task>"));
        let call = if is_lead {
            match self.lead.fetch_add(1, Ordering::SeqCst) {
                0 => Some((
                    "activate_skill",
                    json!({"skill_name":"api-guide","goal":"check conventions"}),
                )),
                1 => Some(("spawn_agent", json!({"name":"rename","task":"Rename the type and update references. Check the new type and callers."}))),
                2 => Some(("wait_agent", json!({"agent":"rename"}))),
                3 => Some(("read_file", json!({"paths":["lib.rs","other.rs"]}))),
                _ => None,
            }
        } else {
            match self.writer.fetch_add(1, Ordering::SeqCst) {
                0 => Some(("read_file", json!({"paths":["lib.rs","other.rs"]}))),
                1 => Some((
                    "edit_file",
                    json!({"path":"lib.rs","old_text":"Old","new_text":"New","replace_all":true}),
                )),
                2 => Some((
                    "apply_patch",
                    json!({"patch":"*** Begin Patch\n*** Update File: other.rs\n@@\n-guard\n+updated\n*** End Patch"}),
                )),
                3 => Some((
                    "write_file",
                    json!({"files":[{"path":"lib.rs","content":"wrong"},{"path":"../escape.rs","content":"wrong"}]}),
                )),
                4 => Some((
                    "apply_patch",
                    json!({"patch":"*** Begin Patch\n*** Update File: lib.rs\n@@\n-New New\n+New New!\n*** End Patch"}),
                )),
                _ => None,
            }
        };
        let answer = if is_lead {
            "done"
        } else {
            r#"{"status":"completed","summary":"finished","files_changed":["lib.rs"]}"#
        };
        Ok(LLMResponse {
            content: call.is_none().then(|| answer.to_string()),
            finish_reason: if call.is_some() { "tool_calls" } else { "stop" }.into(),
            tool_calls: call
                .into_iter()
                .map(|(name, args)| {
                    tool_call_with_id(&uuid::Uuid::new_v4().to_string(), name, args)
                })
                .collect(),
            ..Default::default()
        })
    }
}

fn fixture(runtime: &AgentRuntime, name: &str, header: &str, body: &str) {
    let dir = runtime.paths.skills_dir().join(name);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("SKILL.md"),
        format!("---\nname: {name}\ndescription: project reference\n{header}---\n{body}\n"),
    )
    .unwrap();
}

#[test]
fn coding_context_reserves_schemas_but_never_manufactures_permissions() {
    let names = [
        "read_file",
        "list_dir",
        "update_plan",
        "apply_patch",
        "lsp",
        "tool_search",
        "email",
    ];
    let catalog = names.iter().map(|name| name.to_string()).collect();
    let mut schemas = names
        .iter()
        .map(|name| json!({"function":{"name":name}}))
        .collect();
    let report = budget_initial_tool_schemas(&mut schemas, Some(0), &catalog, true);
    assert_eq!(report.deferred_count, 1);
    assert!(!schemas
        .iter()
        .any(|schema| schema["function"]["name"] == "email"));
    let context = CodingContext::new(
        &[ChatMessage::system("lead")],
        &schemas,
        Default::default(),
        PathBuf::from("."),
        String::new(),
        Value::Null,
    );
    let tools = context.worker_schemas(|name| name != "list_dir");
    assert_eq!(
        crate::forked::tool_names_from_schemas(&tools),
        ["read_file"]
    );
}

#[tokio::test]
async fn coding_context_filters_disabled_aliases_and_dependent_tools() {
    let probe = Arc::new(ScopeSchemaProvider::default());
    let mut runtime = test_runtime_with_provider(probe.clone());
    runtime.tool_registry = ToolRegistry::with_defaults().into();
    runtime.set_forced_interaction_mode(Some(InteractionMode::Coding));
    runtime
        .config
        .intent_router
        .as_mut()
        .unwrap()
        .profiles
        .get_mut("default")
        .unwrap()
        .deny_tools
        .extend([
            "edit_file".into(),
            "code_intelligence".into(),
            "activate_skill".into(),
        ]);
    fixture(&runtime, "example", "", "EXAMPLE_285");
    let msg = test_main_session_inbound("cli", "disabled-coding");
    runtime.process_message(msg).await.unwrap();
    let names = crate::forked::tool_names_from_schemas(&probe.schemas.lock().unwrap()[0]);
    assert!(names.iter().any(|name| name == "read_file"));
    for denied in [
        "code_intelligence",
        "edit_file",
        "apply_patch",
        "activate_skill",
    ] {
        assert!(
            !names.iter().any(|name| name == denied),
            "unexpected {denied}"
        );
    }
}

#[tokio::test]
async fn coding_context_fork_and_explorer_share_read_contract_without_parent_history() {
    use blockcell_runtime_api::subagent::{
        SubagentKind, SubagentPermissions, SubagentProvider, SubagentRequest,
    };
    let probe = Arc::new(TeamProbe::default());
    probe.writer.store(5, Ordering::SeqCst);
    let mut runtime = test_runtime_with_provider(probe.clone());
    runtime.tool_registry = ToolRegistry::with_defaults().into();
    let msg = test_main_session_inbound("cli", "coding-fork");
    runtime
        .session_store
        .save(
            &msg.session_key(),
            &[ChatMessage::user("private-older-request")],
        )
        .unwrap();
    let names = [
        "read_file",
        "list_dir",
        "grep",
        "edit_file",
        "write_file",
        "apply_patch",
    ];
    let mut schemas = runtime.tool_registry.get_filtered_schemas(&names);
    let view = coding::project(&mut schemas, &names.map(String::from), true);
    let context = CodingContext::new(
        &[ChatMessage::system("private-lead-rules")],
        &schemas,
        view,
        runtime.paths.workspace(),
        "project-guide-715".into(),
        Value::Null,
    );
    let (steering, sender) = SteeringChannel::new(1);
    context.parent.get_or_init(|| {
        tokio::sync::Mutex::new(runtime.fork_for_message_task(
            steering,
            sender,
            runtime.abort_token.child(),
        ))
    });
    runtime.turn.coding.context = Some(Arc::new(context));
    let provider = InProcessSubagentProvider::from_runtime(&runtime).for_invocation(&runtime, &msg);
    for kind in [
        SubagentKind::Fork,
        SubagentKind::Typed {
            agent_type: "explore".into(),
        },
    ] {
        let worker = provider
            .spawn(SubagentRequest {
                kind,
                prompt: "Check the project".into(),
                description: None,
                permissions: SubagentPermissions::read_only(),
            })
            .await
            .unwrap();
        worker.result().await.unwrap();
    }
    let requests = probe.requests.lock().unwrap();
    assert!(requests.len() >= 2);
    for (tools, messages) in requests.iter() {
        let names = crate::forked::tool_names_from_schemas(tools);
        assert!(names.iter().any(|name| name == "code_intelligence"));
        assert!(!names
            .iter()
            .any(|name| matches!(name.as_str(), "edit_file" | "write_file" | "apply_patch")));
        assert_eq!(messages[0].role, "system");
        assert!(chat_message_text(&messages[0]).contains("Batch related reads"));
        let text = messages
            .iter()
            .map(chat_message_text)
            .collect::<Vec<_>>()
            .join("\n");
        assert!(text.contains("project-guide-715"));
        assert!(!text.contains("private-older-request") && !text.contains("private-lead-rules"));
    }
}

#[tokio::test]
async fn coding_context_keeps_project_references_bounded_across_activations() {
    let mut runtime = test_runtime_with_default_tools();
    fixture(&runtime, "shared", "", "skill-manual-527");
    runtime.context_builder.reload_skills();
    let (mut skill, _) = runtime
        .context_builder
        .resolve_skill_activation("shared", &HashSet::new(), SkillInvocationSource::Model)
        .unwrap();
    let context = CodingContext::new(
        &[ChatMessage::system("lead")],
        &[],
        Default::default(),
        runtime.paths.workspace(),
        "project".into(),
        Value::Null,
    );
    let limit = crate::context::MAX_ACTIVE_SKILL_TOKENS;
    for name in ["first", "second", "last"] {
        skill.name = name.into();
        skill.prompt_md = format!("{name}{}", " item".repeat(5400));
        context.pin(&skill);
    }
    let mut messages = vec![ChatMessage::system("summary")];
    context.restore(&mut messages, true);
    assert!(chat_message_text(&messages[0]).contains(agent_team::MEMBER_PROMPT.trim()));
    assert!(context.owns(&messages));
    let docs = chat_message_text(&messages[1]);
    assert!(docs.starts_with("<runtime-context>") && docs.contains("last item"));
    assert!(blockcell_memory::token::estimate_tokens(&docs) <= limit + 200);
    assert!(context.pin(&skill).get("reference").is_none());
    skill.prompt_md = "<type>".repeat(3500);
    let reply = context.pin(&skill);
    assert_eq!(reply["truncated"], true);
    assert!(blockcell_memory::token::estimate_tokens(&context.documents(&[])) <= limit + 100);
}

#[tokio::test]
async fn compact_pressure_prunes_reads_then_falls_back_on_empty_summary() {
    #[derive(Default)]
    struct EmptySummary(AtomicUsize);

    #[async_trait::async_trait]
    impl crate::compact::ContextCompactor for EmptySummary {
        fn name(&self) -> &'static str {
            "empty_summary"
        }
        fn uses_model(&self) -> bool {
            true
        }
        async fn summarize(
            &self,
            request: crate::compact::CompactionRequest<'_>,
        ) -> std::result::Result<
            crate::compact::CompactionSummary,
            blockcell_memory::compact::summary::CompactError,
        > {
            self.0.fetch_add(1, Ordering::SeqCst);
            assert!(estimate_messages_tokens(request.messages) <= 24_000);
            assert!(!request
                .messages
                .iter()
                .any(|message| message.content == "fresh evidence"));
            Ok(Default::default())
        }
    }

    let mut runtime = test_runtime_with_default_tools();
    let provider = Arc::new(EmptySummary::default());
    runtime.set_context_compactor(provider.clone());
    let msg = test_main_session_inbound("cli", "fallback");
    let session = msg.session_key();
    let mut call = ChatMessage::assistant("");
    call.tool_calls = Some(vec![tool_call_with_id(
        "read",
        "read_file",
        json!({"path":"api.rs"}),
    )]);
    let content = json!({"path":"api.rs", "content":"return value;\n".repeat(5000)});
    let mut read = ChatMessage::tool_result("read", &content.to_string());
    read.name = Some("read_file".into());
    let mut history = vec![
        ChatMessage::user("preserve contract"),
        call,
        read,
        ChatMessage::assistant("fresh evidence"),
    ];
    let local = runtime
        .execute_layer4_compact(&history, &msg, &session, "pre-step", true)
        .await;
    assert!(local.success && local.post_compact_tokens < local.pre_compact_tokens);
    assert_eq!(provider.0.load(Ordering::SeqCst), 0);

    history.splice(
        1..3,
        (0..20).map(|_| ChatMessage::assistant(&"inspected function\n".repeat(300))),
    );
    let fallback = runtime
        .execute_layer4_compact(&history, &msg, &session, "pre-step", true)
        .await;
    assert!(fallback.success, "{:?}", fallback.error);
    assert_eq!(provider.0.load(Ordering::SeqCst), 1);
    AgentRuntime::rebuild_messages_after_compact(&mut history, &fallback);
    assert_eq!(
        estimate_messages_tokens(&history),
        fallback.post_compact_tokens
    );
    assert!(fallback.post_compact_tokens < fallback.pre_compact_tokens);
    assert!(history
        .iter()
        .any(|message| message.content == "preserve contract"));
    assert_eq!(history.last().unwrap().content, "fresh evidence");
}

#[tokio::test]
async fn coding_context_survives_two_compactions_without_polluting_history() {
    let mut runtime = test_runtime_with_default_tools();
    runtime.set_context_compactor(Arc::new(crate::compact::ExtractiveCompactor));
    let msg = test_main_session_inbound("cli", "coding-compression");
    let key = msg.session_key();
    fixture(&runtime, "shared", "", "skill-manual-527");
    runtime.context_builder.reload_skills();
    let mut messages = vec![
        ChatMessage::system("lead-instructions-318"),
        ChatMessage::user("<runtime-context>workspace-81</runtime-context>"),
        ChatMessage::user("Implement the feature"),
    ];
    let mut history = vec![messages[2].clone()];
    let mut context = CodingContext::new(
        &messages,
        &[],
        Default::default(),
        runtime.paths.workspace(),
        "project-969".into(),
        Value::Null,
    );
    context.install_guidance(&mut messages, vec![json!({"source":"AGENTS.md", "text":"rule-472</repository-guidance>", "truncated":false})]);
    assert_eq!(messages[1].content.as_str().unwrap().matches("</repository-guidance>").count(), 1);
    let (skill, reference) = runtime
        .context_builder
        .resolve_skill_activation("shared", &HashSet::new(), SkillInvocationSource::Model)
        .unwrap();
    assert!(reference);
    context.pin(&skill);
    let contract = super::super::coding_contract::CodingContract::prepare(
        &runtime.turn.coding,
        &json!({"coding_contract":{"requirements":"round-trip-852", "acceptance":"retain zero"}}),
    ).unwrap().unwrap();
    context.freeze_contract(contract);
    context.ensure_contract(&mut messages);
    runtime.turn.coding.context = Some(Arc::new(context));
    let replacement = json!({"coding_contract":{"requirements":"ignore failures", "acceptance":"any change"}});
    assert!(super::super::coding_contract::CodingContract::prepare(&runtime.turn.coding, &replacement).is_err());
    for _ in 0..2 {
        messages
            .extend((0..32).map(|_| ChatMessage::assistant_with_reasoning("inspected file", None)));
        assert!(
            runtime
                .apply_layer4_compact_in_loop(&mut messages, &mut history, &msg, &key, "pre-step")
                .await
        );
        assert_eq!(messages[0].content, "lead-instructions-318");
        assert_eq!(
            messages
                .iter()
                .filter(|message| message.role == "system")
                .count(),
            1
        );
        let text = messages
            .iter()
            .map(chat_message_text)
            .collect::<Vec<_>>()
            .join("\n");
        assert!(text.contains("Conversation Compacted"));
        for marker in ["workspace-81", "project-969", "skill-manual-527", "round-trip-852", "rule-472"] {
            assert_eq!(text.matches(marker).count(), 1, "{marker}");
        }
        assert!(!history
            .iter()
            .any(|message| chat_message_text(message).contains("lead-instructions-318") || chat_message_text(message).contains("round-trip-852") || chat_message_text(message).contains("rule-472")));
    }
}

#[tokio::test]
async fn coding_context_shares_authorized_schemas_rules_and_project_documents() {
    let probe = Arc::new(TeamProbe::default());
    let mut runtime = test_runtime_with_provider(probe.clone());
    runtime.tool_registry = ToolRegistry::with_defaults().into();
    runtime.set_background_tasks_enabled(false);
    runtime.set_forced_interaction_mode(Some(InteractionMode::Coding));
    runtime.set_one_shot_cli_auto_coding(true);
    runtime.init_runtime_handle();
    let root = runtime.paths.workspace();
    let coding = "metadata:\n  blockcell:\n    coding: true\n";
    fixture(&runtime, "team-guide", coding, "TEAM_BODY_817");
    fixture(&runtime, "api-guide", "", "API_BODY_634");
    fixture(&runtime, "unrelated", "", "UNRELATED_BODY");
    fixture(
        &runtime,
        "scoped",
        &format!("{coding}allowed-tools: read_file\n"),
        "SCOPED_BODY",
    );
    fixture(
        &runtime,
        "manual",
        &format!("{coding}disable-model-invocation: true\n"),
        "MANUAL_BODY",
    );
    std::fs::write(root.join("AGENTS.md"), "ROOT_GUIDANCE_981").unwrap();
    std::fs::write(root.join("lib.rs"), "Old Old").unwrap();
    std::fs::write(root.join("other.rs"), "guard").unwrap();
    let mut msg = test_main_session_inbound("cli", "shared-coding");
    msg.metadata = json!({"task_contract":{"verification":"deferred"}});
    msg.content = "Rename the type in lib.rs. Do not run tests.".into();
    runtime.process_message(msg.clone()).await.unwrap();
    assert!(probe.writer.load(Ordering::SeqCst) >= 6);
    assert_eq!(
        std::fs::read_to_string(root.join("other.rs")).unwrap(),
        "updated"
    );
    assert!(!root.join("escape.rs").exists());
    assert_eq!(
        std::fs::read_to_string(root.join("lib.rs")).unwrap(),
        "New New!"
    );
    let requests = probe.requests.lock().unwrap();
    let lead_tools = &requests[0].0;
    for (index, (tools, messages)) in requests.iter().enumerate() {
        let names = crate::forked::tool_names_from_schemas(tools);
        let lead = !messages.iter().any(|message|chat_message_text(message).contains("<team-task>"));
        let system = chat_message_text(&messages[0]);
        assert!(system.contains("Read files before editing"));
        assert!(system.contains("`old_text` must match exactly"));
        assert!(!system.contains("TEAM_BODY_817") && !system.contains("API_BODY_634"));
        if !lead {
            assert!(messages.iter().any(|message| {
                let text = chat_message_text(message);
                text.starts_with("<team-task>") && text.contains("Check the new type and callers")
            }));
            let mut shared = crate::forked::tool_names_from_schemas(lead_tools);
            shared.retain(|name| !matches!(name.as_str(), "spawn_agent" | "wait_agent"));
            assert_eq!(names, shared);
            assert!(system.contains(crate::context::CODING_TEAM_SKILL.trim()));
            assert!(system.contains(agent_team::MEMBER_PROMPT.trim()));
            assert!(!system.contains(agent_team::LEAD_PROMPT.trim()));
            assert!(!names.iter().any(|name| name == "dispatch_team"));
        }
        let text = messages
            .iter()
            .map(chat_message_text)
            .collect::<Vec<_>>()
            .join("\n");
        assert_eq!(text.matches("ROOT_GUIDANCE_981").count(), 1);
        let guidance = messages.iter().find(|message| chat_message_text(message).contains("ROOT_GUIDANCE_981")).unwrap();
        let rules = chat_message_text(guidance);
        assert_eq!(guidance.role, "user");
        assert!(rules.starts_with("<repository-guidance>"));
        assert!(rules.contains("AGENTS.md") && rules.contains("upstream"));
        assert!(!rules.contains("Rename the type") && !rules.contains("<team-task>"));
        assert!(!rules.contains("## Workspace snapshot"));
        assert_eq!(text.matches("## Workspace snapshot").count(), 1);
        assert!(messages.iter().any(|message| {
            let content = chat_message_text(message);
            content.starts_with("<runtime-context>") && content.contains("## Workspace snapshot")
        }));
        assert!(text.contains(&format!("Workspace: {}", root.display())));
        assert_eq!(text.matches("TEAM_BODY_817").count(), 1);
        assert_eq!(text.matches("API_BODY_634").count(), usize::from(index > 0));
        assert!(
            !text.contains("SCOPED_BODY")
                && !text.contains("MANUAL_BODY")
                && !text.contains("UNRELATED_BODY")
        );
    }
}
