use super::*;
use serde_json::{json, Value};

#[derive(Default)]
struct EntryProbe {
    batches: Vec<Vec<ToolCallRequest>>,
    requests: Mutex<Vec<(Vec<ChatMessage>, Vec<String>)>>,
}

#[async_trait::async_trait]
impl Provider for EntryProbe {
    async fn chat(&self, messages: &[ChatMessage], tools: &[Value]) -> Result<LLMResponse> {
        let mut requests = self.requests.lock().unwrap();
        let calls = self
            .batches
            .get(requests.len())
            .cloned()
            .unwrap_or_default();
        requests.push((
            messages.to_vec(),
            crate::forked::tool_names_from_schemas(tools),
        ));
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

fn setup(batches: Vec<Vec<ToolCallRequest>>) -> (AgentRuntime, Arc<EntryProbe>, InboundMessage) {
    let probe = Arc::new(EntryProbe {
        batches,
        ..Default::default()
    });
    let mut runtime = test_runtime_with_provider(probe.clone());
    runtime.tool_registry = ToolRegistry::with_defaults().into();
    runtime.set_background_tasks_enabled(false);
    runtime.init_runtime_handle();
    std::fs::create_dir_all(runtime.paths.workspace()).unwrap();
    let mut msg = test_main_session_inbound("ws", "adaptive");
    msg.content = "给我做一个小程序".into();
    (runtime, probe, msg)
}

#[tokio::test]
async fn project_context_upgrades_in_place_and_does_not_stick_to_unrelated_chat() {
    let (mut runtime, probe, mut msg) = setup(vec![
        vec![tool_call_with_id("first", "list_dir", json!({"path":"."}))],
        vec![tool_call_with_id(
            "second",
            "project_context",
            json!({"path":".","purpose":"implement"}),
        )],
    ]);
    msg.metadata = json!({"chat_ui":1});
    runtime.process_message(msg.clone()).await.unwrap();
    assert!(runtime.turn.coding.context.is_some());
    assert!(runtime.turn.agent_team.is_some());
    msg.content = "帮我完善年度工作总结".into();
    runtime.process_message(msg).await.unwrap();
    let calls = probe.requests.lock().unwrap();
    assert!(calls[0].1.contains(&"project_context".into()));
    assert!(!calls[0].1.contains(&"plugin_project".into()));
    assert!(!calls[1].1.contains(&"code_intelligence".into()));
    assert!(calls[2].1.contains(&"code_intelligence".into()));
    assert!(calls[2].1.contains(&"spawn_agent".into()));
    assert!(calls[0]
        .0
        .iter()
        .any(|row| chat_message_text(row).contains("Desktop: honor")));
    assert!(!calls[2]
        .0
        .iter()
        .any(|row| chat_message_text(row).contains("Desktop: honor")));
    let ids = calls[2]
        .0
        .iter()
        .filter_map(|row| row.tool_call_id.as_deref())
        .collect::<Vec<_>>();
    assert_eq!(ids, ["first", "second"]);
    assert!(!calls
        .last()
        .unwrap()
        .1
        .contains(&"code_intelligence".into()));
}

#[tokio::test]
async fn upgrade_defers_batched_writes_until_project_rules_are_visible() {
    let (mut runtime, probe, msg) = setup(vec![vec![
        tool_call_with_id(
            "inspect",
            "project_context",
            json!({"path":".","purpose":"implement"}),
        ),
        tool_call_with_id(
            "write",
            "write_file",
            json!({"path":"bad.py","content":"wrong"}),
        ),
    ]]);
    let root = runtime.paths.workspace();
    std::fs::write(root.join("AGENTS.md"), "Example project rule").unwrap();
    runtime.process_message(msg).await.unwrap();
    assert!(!root.join("bad.py").exists());
    let calls = probe.requests.lock().unwrap();
    let messages = &calls[1].0;
    assert!(messages
        .iter()
        .any(|row| chat_message_text(row).contains("Example project rule")));
    let ids = messages
        .iter()
        .filter_map(|row| row.tool_call_id.as_deref())
        .collect::<Vec<_>>();
    assert_eq!(ids, ["inspect", "write"]);
    assert!(messages
        .iter()
        .any(|row| chat_message_text(row).contains("PROJECT_RULES_CHANGED")));
}

#[tokio::test]
async fn proposal_does_not_allow_a_batched_write_or_an_extra_request() {
    let (mut runtime, probe, mut msg) = setup(vec![vec![
        tool_call_with_id(
            "write",
            "write_file",
            json!({"path":"bad.js","content":"wrong"}),
        ),
        tool_call_with_id(
            "proposal",
            "plugin_project",
            json!({"action":"create","plugins":[{
                "name":"记账本", "description":"记录消费", "features":["新增消费"],
                "acceptance":["新增消费后显示金额"], "capabilities":["ui.workspace"]
            }]}),
        ),
    ]]);
    msg.metadata = json!({"plugin_projects":1});
    let reply = runtime.process_message(msg).await.unwrap();
    assert!(!runtime.paths.workspace().join("bad.js").exists());
    assert!(reply.contains("确认"));
    assert_eq!(probe.requests.lock().unwrap().len(), 1);
    assert!(!runtime.turn.coding.enabled);
}

#[tokio::test]
async fn plan_only_is_enforced_even_for_unsolicited_tool_calls() {
    let (mut runtime, probe, mut msg) = setup(vec![vec![
        tool_call_with_id(
            "write",
            "write_file",
            json!({"path":"bad.txt","content":"wrong"}),
        ),
        tool_call_with_id("discover", "tool_search", json!({"query":"mail"})),
    ]]);
    msg.metadata = json!({"execution_mode":"plan_only","plugin_projects":1});
    msg.content = "修改代码并提交插件计划".into();
    runtime.process_message(msg).await.unwrap();
    assert!(!runtime.paths.workspace().join("bad.txt").exists());
    assert!(probe
        .requests
        .lock()
        .unwrap()
        .iter()
        .all(|(_, tools)| tools.is_empty()));
    assert!(runtime.turn.agent_team.is_none());
}

#[tokio::test]
async fn source_writes_upgrade_but_documents_and_inspection_do_not() {
    for (name, args, expected) in [
        (
            "write_file",
            json!({"path":"hello.py","content":"print('hi')"}),
            true,
        ),
        (
            "write_file",
            json!({"path":"notes.csv","content":"hello"}),
            false,
        ),
        (
            "project_context",
            json!({"path":".","purpose":"inspect"}),
            false,
        ),
    ] {
        let (mut runtime, probe, msg) = setup(vec![vec![tool_call(name, args)]]);
        runtime.process_message(msg).await.unwrap();
        let requests = probe.requests.lock().unwrap();
        assert_eq!(
            requests[1].1.contains(&"code_intelligence".into()),
            expected
        );
        assert!(!chat_message_text(requests[1].0.last().unwrap()).contains("not allowed"));
    }
}

#[tokio::test]
async fn upgrade_respects_profile_denials_and_legacy_gate() {
    for denied in ["list_dir", "project_context", "write_file", "legacy_gate"] {
        let (mut runtime, probe, msg) = setup(vec![vec![tool_call(
            "project_context",
            json!({"path":".", "purpose":"implement"}),
        )]]);
        let router = runtime.config.intent_router.as_mut().unwrap();
        if denied == "legacy_gate" {
            router.tool_selection = blockcell_core::config::ToolSelection::Gate;
        } else {
            router
                .profiles
                .get_mut("default")
                .unwrap()
                .deny_tools
                .push(denied.into());
        }
        runtime.process_message(msg).await.unwrap();
        let calls = probe.requests.lock().unwrap();
        let allowed = denied == "write_file";
        assert_eq!(
            calls[0].1.contains(&"project_context".into()),
            allowed,
            "{denied}"
        );
        assert_eq!(runtime.turn.coding.enabled, allowed, "{denied}");
        if allowed {
            assert!(calls.iter().all(|(_, names)| !names
                .iter()
                .any(|name| { matches!(name.as_str(), "write_file" | "apply_patch") })));
        }
    }
}

#[tokio::test]
async fn verification_upgrades_without_requesting_implementation() {
    let (mut runtime, _, mut msg) = setup(vec![vec![tool_call(
        "shell_run",
        json!({"command":"cargo test"}),
    )]]);
    std::fs::write(
        runtime.paths.workspace().join("AGENTS.md"),
        "Ask before running checks",
    )
    .unwrap();
    msg.content = "检查一下这里的测试".into();
    runtime.process_message(msg).await.unwrap();
    assert!(runtime.turn.coding.enabled);
    assert!(!runtime.turn.coding.implementation_requested);
}
