use super::*;
use blockcell_tools::{knowledge_forget::KnowledgeForgetTool, Tool};
use serde_json::json;

fn fixture() -> (AgentRuntime, InboundMessage) {
    let paths = test_runtime_paths("memory-review");
    paths.ensure_dirs().unwrap();
    let mut config = Config::default();
    config.agents.ghost.learning.recall_enabled = Some(true);
    let mut runtime = test_runtime_with_provider_and_paths(paths, Arc::new(TestProvider), config);
    runtime.init_memory_file_store().unwrap();
    runtime
        .tool_registry
        .register(Arc::new(KnowledgeForgetTool));
    (runtime, test_main_session_inbound("cli", "review"))
}

async fn confirm(runtime: &AgentRuntime, msg: &InboundMessage, query: &str) -> serde_json::Value {
    let ctx = runtime.build_tool_context(msg, None);
    let preview = KnowledgeForgetTool
        .execute(ctx, json!({"action":"preview", "query":query}))
        .await
        .unwrap();
    assert_eq!(preview["matches"].as_array().unwrap().len(), 1, "{preview}");
    json!({"action":"confirm", "query":query, "preview_token":preview["preview_token"]})
}

#[tokio::test]
async fn ghost_turn_cannot_forget_canonical_knowledge() {
    let (mut runtime, mut message) = fixture();
    message.metadata = json!({"ghost": true});
    let output = runtime
        .execute_tool_call(
            &ToolCallRequest {
                id: "ghost-forget".into(),
                name: "knowledge_forget".into(),
                arguments: json!({"action":"preview", "query":"private"}),
                thought_signature: None,
            },
            &message,
            None,
        )
        .await;
    assert!(
        output.text.contains("不能直接修改正式记忆"),
        "{}",
        output.text
    );
}

#[tokio::test]
async fn session_forget_uses_the_previewed_store() {
    let (runtime, msg) = fixture();
    let target = crate::memory_file_store::MemoryFileTarget::Memory;
    let session = MemoryFileStore::open_for_session(&runtime.paths, &msg.session_key()).unwrap();
    let other = MemoryFileStore::open_for_session(&runtime.paths, "other").unwrap();
    for store in [&session, &other] {
        store.add(target, "private marker").unwrap();
    }
    let args = confirm(&runtime, &msg, "private marker").await;
    KnowledgeForgetTool
        .execute(runtime.build_tool_context(&msg, None), args)
        .await
        .unwrap();
    assert!(session.load_snapshot().unwrap().memory_block.is_none());
    assert!(other.load_snapshot().unwrap().memory_block.is_some());
}

#[tokio::test]
async fn indexed_forget_preserves_neighbor_and_blocks_restore() {
    let (runtime, msg) = fixture();
    let path = runtime.paths.memory_md();
    std::fs::write(
        &path,
        "## Notes\n\n- [id:first] first fact\n- [id:second] second fact\n",
    )
    .unwrap();
    let args = confirm(&runtime, &msg, "first").await;
    KnowledgeForgetTool
        .execute(runtime.build_tool_context(&msg, None), args)
        .await
        .unwrap();
    assert_eq!(
        std::fs::read_to_string(path).unwrap(),
        "## Notes\n\n- [id:second] second fact\n"
    );
    assert!(runtime
        .memory_file_store
        .as_ref()
        .unwrap()
        .restore_latest_file_memory_json("memory")
        .is_err());
}

#[tokio::test]
async fn indexed_forget_keeps_legacy_paragraphs_distinct() {
    let (runtime, msg) = fixture();
    let path = runtime.paths.memory_md();
    std::fs::write(
        &path,
        "部署说明\r\n- [id:obsolete] retireme\r\n回滚说明\r\n",
    )
    .unwrap();
    let args = confirm(&runtime, &msg, "obsolete").await;
    KnowledgeForgetTool
        .execute(runtime.build_tool_context(&msg, None), args)
        .await
        .unwrap();
    assert_eq!(
        std::fs::read_to_string(path).unwrap(),
        "部署说明\r\n\r\n回滚说明\r\n"
    );
}

#[tokio::test]
async fn confirmed_forget_invalidates_both_open_session_snapshots() {
    let (mut runtime, msg) = fixture();
    let render = |runtime: &AgentRuntime, key, query| {
        runtime
            .context_builder
            .build_messages_for_session_mode_with_channel(
                key,
                &[],
                query,
                &[],
                InteractionMode::General,
                None,
                &HashSet::new(),
                &HashSet::new(),
                "cli",
                false,
                &[],
                &[],
            )
            .iter()
            .map(chat_message_text)
            .collect::<Vec<_>>()
            .join("\n")
    };
    std::fs::write(runtime.paths.memory_md(), "cobalt hidden-value").unwrap();
    for key in ["open-a", "open-b"] {
        render(&runtime, key, "unrelated");
    }
    let args = confirm(&runtime, &msg, "cobalt").await;
    let (sender, mut receiver) = mpsc::channel::<ConfirmRequest>(1);
    runtime.confirm_tx = Some(sender);
    tokio::spawn(async move {
        if let Some(req) = receiver.recv().await {
            let _ = req.response_tx.send(true);
        }
    });
    let result = runtime
        .execute_tool_call(&tool_call("knowledge_forget", args), &msg, None)
        .await;
    assert!(
        !std::fs::read_to_string(runtime.paths.memory_md())
            .unwrap()
            .contains("hidden-value"),
        "{}",
        result.text
    );
    for key in ["open-a", "open-b"] {
        assert!(!render(&runtime, key, "cobalt").contains("hidden-value"));
    }
}

#[tokio::test]
async fn forced_skill_tracks_destination_not_previous_session() {
    let (mut runtime, mut msg) = fixture();
    runtime.init_memory_system("previous".into()).await.unwrap();
    let dir = runtime.paths.skills_dir().join("trackdemo");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("SKILL.md"), "# Track Demo\n\nAnswer briefly.").unwrap();
    std::fs::write(
        dir.join("meta.yaml"),
        "name: trackdemo\ndescription: track demo\n",
    )
    .unwrap();
    msg.metadata = json!({"forced_skill_name":"trackdemo"});
    let key = persist_session_key_for(&msg);
    runtime.process_message(msg).await.unwrap();
    let current = runtime.memory_system().unwrap();
    assert_eq!(current.session_id(), key);
    assert!(current
        .skill_tracker()
        .all_records()
        .contains_key("trackdemo"));
    let previous = runtime
        .session_memory_systems
        .lock()
        .unwrap()
        .take("previous")
        .unwrap();
    assert!(previous.skill_tracker().is_empty());
}
