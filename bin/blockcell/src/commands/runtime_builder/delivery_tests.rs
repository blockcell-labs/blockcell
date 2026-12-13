//! Delivery rollback uses two approved assembly paths and one temporary store.
//! This is an assembly drill; the Python harness additionally switches binaries.
use super::*;
use blockcell_core::types::{ChatMessage, LLMResponse};
use blockcell_core::InboundMessage;
use blockcell_providers::Provider;
use serde_json::{json, Value};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

struct TakeoverModel {
    calls: AtomicUsize,
}

fn assert_current_user_and_task_context(messages: &[ChatMessage], expected: &str) {
    let message = messages.iter().rev().find(|m| m.role == "user").unwrap();
    let text = message
        .content
        .as_str()
        .expect("model user content must be text");
    let (original, context) = text
        .split_once("\n\n<task-context>\n")
        .expect("missing real ephemeral task context");
    assert_eq!(original, expected);
    let body = context
        .strip_suffix("\n</task-context>")
        .expect("task context fence must close once");
    let (notice, state) = body
        .rsplit_once('\n')
        .expect("missing serialized task state");
    assert!(notice.contains("grants no permissions or approvals"));
    let state: Value = serde_json::from_str(state).expect("task state must be valid JSON");
    assert_eq!(state["version"], 1);
    assert_eq!(state["objective"], expected);
    assert_eq!(state["recent_request"], expected);
    assert_eq!(state["recent_tools"], json!([]));
}

#[async_trait::async_trait]
impl Provider for TakeoverModel {
    async fn chat(
        &self,
        messages: &[ChatMessage],
        _tools: &[Value],
    ) -> blockcell_core::Result<LLMResponse> {
        let index = self.calls.fetch_add(1, Ordering::SeqCst);
        let marker = format!("takeover-{index}");
        assert_current_user_and_task_context(messages, &marker);
        for previous in 0..index {
            let reply = json!(format!("accepted-takeover-{previous}"));
            assert_eq!(
                messages
                    .iter()
                    .filter(|m| m.role == "assistant" && m.content == reply)
                    .count(),
                1,
                "new owner must read each previously committed reply once"
            );
        }
        Ok(LLMResponse {
            content: Some(format!("accepted-{marker}")),
            reasoning_content: None,
            tool_calls: vec![],
            finish_reason: "stop".into(),
            usage: Value::Null,
        })
    }
}

#[tokio::test]
async fn default_and_explicit_assembly_take_over_one_store_without_dual_writes(
) -> anyhow::Result<()> {
    let temp = tempfile::tempdir()?;
    let paths = Paths::with_base(temp.path().to_owned());
    paths.ensure_dirs()?;
    let mut config: Config = serde_json::from_value(json!({
        "agents": {"defaults": {"provider": "fixture", "model": "takeover"}}
    }))?;
    config.agents.defaults.workspace = paths.workspace().display().to_string();
    config.security.path_access.policy_file = paths.path_access_file().display().to_string();
    config.agents.ghost.learning.enabled = false;
    let model = Arc::new(TakeoverModel {
        calls: AtomicUsize::new(0),
    });
    let pool = ProviderPool::from_single_provider("takeover", "fixture", model.clone());
    let key = "cli:delivery-takeover";
    for index in 0..3 {
        let registry = ToolRegistry::new();
        let mut runtime = if index == 1 {
            RuntimeBuilder::from_registry(&config, &paths, &pool, registry)?
        } else {
            blockcell_host_services::new_runtime(
                config.clone(),
                paths.clone(),
                pool.clone(),
                registry,
            )?
        };
        runtime.set_background_tasks_enabled(false);
        tokio::time::timeout(
            Duration::from_secs(10),
            runtime.process_message(InboundMessage {
                channel: "cli".into(),
                account_id: None,
                sender_id: "delivery".into(),
                chat_id: "delivery-takeover".into(),
                content: format!("takeover-{index}"),
                media: vec![],
                metadata: Value::Null,
                timestamp_ms: 0,
            }),
        )
        .await??;
        runtime.wait_for_background_tasks().await;
        drop(runtime);
        let loaded = blockcell_storage::SessionStore::new(paths.clone()).load(key)?;
        let users: Vec<_> = loaded
            .iter()
            .filter(|m| m.role == "user")
            .map(|m| m.content.clone())
            .collect();
        let replies: Vec<_> = loaded
            .iter()
            .filter(|m| m.role == "assistant")
            .map(|m| m.content.clone())
            .collect();
        assert_eq!(
            users,
            (0..=index)
                .map(|i| json!(format!("takeover-{i}")))
                .collect::<Vec<_>>()
        );
        assert_eq!(
            replies,
            (0..=index)
                .map(|i| json!(format!("accepted-takeover-{i}")))
                .collect::<Vec<_>>()
        );
    }
    assert_eq!(model.calls.load(Ordering::SeqCst), 3);
    Ok(())
}

struct MinimalChatModel(AtomicUsize);

#[async_trait::async_trait]
impl Provider for MinimalChatModel {
    async fn chat(
        &self,
        messages: &[ChatMessage],
        tools: &[Value],
    ) -> blockcell_core::Result<LLMResponse> {
        assert!(
            tools.is_empty(),
            "minimal chat unexpectedly exposed optional tool schemas: {tools:?}"
        );
        let index = self.0.fetch_add(1, Ordering::SeqCst);
        assert!(
            index < 2,
            "minimal chat must make one request per user turn"
        );
        assert_current_user_and_task_context(messages, &format!("minimal-chat-{index}"));
        if index == 1 {
            assert_eq!(
                messages
                    .iter()
                    .filter(|m| m.role == "assistant" && m.content == json!("minimal-answer-0"))
                    .count(),
                1,
                "the reopened runtime must load the previous committed conversation"
            );
        }
        Ok(LLMResponse {
            content: Some(format!("minimal-answer-{index}")),
            reasoning_content: None,
            tool_calls: vec![],
            finish_reason: "stop".into(),
            usage: Value::Null,
        })
    }
}

#[tokio::test]
async fn empty_builtin_catalog_still_chats_and_reopens_required_history_without_tools_or_learning(
) -> anyhow::Result<()> {
    let temp = tempfile::tempdir()?;
    let paths = Paths::with_base(temp.path().to_owned());
    paths.ensure_dirs()?;
    std::fs::create_dir_all(paths.managed_builtin_skills_dir())?;
    let mut config: Config = serde_json::from_value(json!({
        "agents": {"defaults": {"provider": "fixture", "model": "minimal"}, "ghost": {"learning": {"enabled": false}}},
        "memory": {"learningSystem": {"enabled": false}},
        "selfImprove": {"review": {"enabled": false}},
        "intentRouter": {"enabled": false, "loadAllTools": true}
    }))?;
    assert!(!config.memory.learning_system.enabled());
    assert!(!config.agents.ghost.learning.enabled);
    assert!(!config.self_improve.review.enabled);
    for channel in [
        "telegram", "whatsapp", "feishu", "slack", "discord", "dingtalk", "wecom", "lark", "qq",
        "napcat", "weixin",
    ] {
        assert!(
            !blockcell_channels::account::channel_enabled(&config, channel),
            "unexpected enabled channel: {channel}"
        );
    }
    config.agents.defaults.workspace = paths.workspace().display().to_string();
    config.security.path_access.policy_file = paths.path_access_file().display().to_string();
    let model = Arc::new(MinimalChatModel(AtomicUsize::new(0)));
    let pool = ProviderPool::from_single_provider("minimal", "fixture", model.clone());
    let key = "cli:delivery-minimal";
    for index in 0..2 {
        let catalog = blockcell_tools::BuiltinToolCatalog::from_package_ids(&[])?;
        assert!(catalog.selected_package_ids().is_empty());
        let registry = catalog.build();
        assert!(
            registry.tool_names().is_empty(),
            "an empty package selection must not restore default tools"
        );
        let mut runtime = RuntimeBuilder::from_registry(&config, &paths, &pool, registry)?;
        runtime.set_background_tasks_enabled(false);
        tokio::time::timeout(
            Duration::from_secs(10),
            runtime.process_message(InboundMessage {
                channel: "cli".into(),
                account_id: None,
                sender_id: "minimal-user".into(),
                chat_id: "delivery-minimal".into(),
                content: format!("minimal-chat-{index}"),
                media: vec![],
                metadata: Value::Null,
                timestamp_ms: 0,
            }),
        )
        .await??;
        runtime.wait_for_background_tasks().await;
        drop(runtime);
        let history = blockcell_storage::SessionStore::new(paths.clone()).load(key)?;
        assert_eq!(
            history.iter().filter(|m| m.role == "user").count(),
            index + 1
        );
        assert_eq!(
            history.iter().filter(|m| m.role == "assistant").count(),
            index + 1
        );
        assert_eq!(
            history.last().unwrap().content,
            json!(format!("minimal-answer-{index}"))
        );
        assert_eq!(model.0.load(Ordering::SeqCst), index + 1);
    }
    assert!(!paths.workspace().join("delivery-probe.jsonl").exists());
    Ok(())
}
