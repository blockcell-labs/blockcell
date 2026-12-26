use super::*;
use serde_json::{json, Value};

#[derive(Default)]
struct Reader(Mutex<Vec<(String, Vec<Value>)>>);

struct TestModel(bool);

#[async_trait::async_trait]
impl Provider for TestModel {
    async fn chat(&self, _: &[ChatMessage], _: &[Value]) -> Result<LLMResponse> {
        if !self.0 {
            return Err(blockcell_core::Error::Provider("HTTP 429".into()));
        }
        Ok(LLMResponse {
            content: Some("引用 [1]".into()),
            reasoning_content: None,
            tool_calls: vec![],
            finish_reason: "stop".into(),
            usage: Value::Null,
        })
    }
}

#[tokio::test]
async fn only_automatic_routes_retry_before_output() {
    use blockcell_model_api::{ProviderPool, ProviderPoolEntry};
    let temp = tempfile::tempdir().unwrap();
    blockcell_markdown_library::manage(
        temp.path(),
        json!({"action":"save","path":"a.md","text":"内容"}),
    )
    .unwrap();
    for automatic in [false, true] {
        let pool = ProviderPool::from_entries(
            [false, true]
                .into_iter()
                .map(|healthy| ProviderPoolEntry {
                    model: if healthy { "backup" } else { "primary" }.into(),
                    provider_name: "local".into(),
                    weight: 1,
                    priority: if healthy { 2 } else { 1 },
                    provider: Arc::new(TestModel(healthy)),
                })
                .collect(),
        );
        let question=blockcell_markdown_library::Question::prepare(temp.path(),&json!({"question":"总结","scope":{"kind":"file","path":"a.md"},"thread":"1468a2c2-3f53-4d03-8ad9-3cce26f30a93"})).unwrap();
        let (events, mut receiver) = tokio::sync::mpsc::channel(32);
        let route = (!automatic).then(|| ("local".to_owned(), "primary".to_owned()));
        let result = crate::runtime::knowledge_agent::run(
            temp.path().into(),
            question,
            pool,
            route,
            vec![],
            events,
        )
        .await;
        let mut fallback = false;
        while let Ok(event) = receiver.try_recv() {
            fallback |= event["type"] == "fallback";
        }
        assert_eq!(fallback, automatic);
        if automatic {
            let result = result.unwrap();
            assert_eq!(result["model"], "backup");
            assert_eq!(result["sources"][0]["cited"], true);
        } else {
            assert!(result.unwrap_err().contains("受限"));
        }
    }
}

#[tokio::test]
async fn isolated_knowledge_agent_runs_scoped_tools_and_streams() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path();
    blockcell_markdown_library::manage(
        base,
        json!({"action":"save","path":"资料/发布.md","text":"流程标记"}),
    )
    .unwrap();
    let question = blockcell_markdown_library::Question::prepare(
        base,
        &json!({"scope":{"kind":"folder","path":"资料"},"question":"总结","thread":"1468a2c2-3f53-4d03-8ad9-3cce26f30a93"}),
    )
    .unwrap();
    let provider = Arc::new(Reader::default());
    let pool =
        blockcell_model_api::ProviderPool::from_single_provider("test", "local", provider.clone());
    let (events, mut receiver) = tokio::sync::mpsc::channel(16);
    let result = crate::runtime::knowledge_agent::run(
        base.into(),
        question,
        pool,
        Some(("local".into(), "test".into())),
        vec!["knowledge_save".into()],
        events,
    )
    .await
    .unwrap();
    assert_eq!(result["answer"], "finished");
    assert_eq!(result["sources"][0]["path"], "资料/发布.md");
    assert_eq!(result["sources"][0]["number"], 1);
    assert_eq!(result["sources"][0]["cited"], false);
    let mut types = vec![];
    while let Ok(event) = receiver.try_recv() {
        types.push(event["type"].clone());
    }
    assert!(types.contains(&json!("tool")) && types.contains(&json!("delta")));
    assert!(types.contains(&json!("tool_result")));
    let requests = provider.0.lock().unwrap();
    assert_eq!(requests.len(), 2);
    assert!(requests[1].0.contains("流程标记"));
    assert!(requests[0].1.iter().all(|tool| matches!(
        tool["function"]["name"].as_str(),
        Some("knowledge_list" | "knowledge_read" | "knowledge_search")
    )));
}

#[tokio::test]
async fn save_only_turn_does_not_grant_read_or_write_without_confirmation() {
    let mut runtime = test_runtime_with_provider(Arc::new(Reader::default()));
    let (events, mut receiver) = broadcast::channel(8);
    runtime.set_event_tx(events);
    let mut msg = test_main_session_inbound("ws", "save-only");
    msg.metadata =
        json!({"ws_connection_id":"owner","markdown_save":true,"runtime_task_id":"msg_test"});
    assert!(markdown_library::scope(&msg).unwrap().is_none());
    let schemas = runtime.library_schemas(&HashSet::new(), false, true);
    assert_eq!(schemas.len(), 1);
    assert_eq!(schemas[0]["function"]["name"], "knowledge_save");
    assert!(runtime
        .library_schemas(&HashSet::from(["knowledge_save".into()]), false, true)
        .is_empty());
    let args = json!({"mode":"create","path":"摘要.md","text":"摘要","revision":"forged"});
    runtime.library_draft(&msg, &args).unwrap();
    let event: Value = serde_json::from_str(&receiver.try_recv().unwrap()).unwrap();
    assert_eq!(event["ws_connection_id"], "owner");
    assert_eq!(event["draft"], json!({"path":"摘要.md","text":"摘要"}));
    assert!(!runtime.paths.base.join("knowledge/摘要.md").exists());
    msg.metadata["subagent_session_key"] = json!("child");
    assert!(markdown_library::scope(&msg).is_err());
}

#[async_trait::async_trait]
impl Provider for Reader {
    async fn chat(&self, messages: &[ChatMessage], tools: &[Value]) -> Result<LLMResponse> {
        let mut requests = self.0.lock().unwrap();
        requests.push((serde_json::to_string(messages).unwrap(), tools.to_vec()));
        let first = requests.len() == 1;
        Ok(LLMResponse {
            content: (!first).then(|| "finished".into()),
            reasoning_content: None,
            tool_calls: if first {
                vec![tool_call("knowledge_read", json!({"path":"资料/发布.md"}))]
            } else {
                vec![]
            },
            finish_reason: if first { "tool_calls" } else { "stop" }.into(),
            usage: Value::Null,
        })
    }
}

#[tokio::test]
async fn markdown_library_turn_is_scoped_and_transient() {
    let provider = Arc::new(Reader::default());
    let mut runtime = test_runtime_with_provider(provider.clone());
    runtime.config.agents.ghost.learning.enabled = false;
    blockcell_markdown_library::manage(
        &runtime.paths.base,
        json!({"action":"save","path":"资料/发布.md","text":"# 发布\nprivate-marker-5527"}),
    )
    .unwrap();
    let mut msg = test_main_session_inbound("ws", "markdown-round-trip");
    msg.metadata = json!({"runtime_task_id":"msg_test","ws_connection_id":"owner","markdown_scope":[{"kind":"folder","path":"资料"}]});
    msg.content = "如何发布？".into();
    runtime.process_message(msg.clone()).await.unwrap();
    let (history, _) = runtime
        .session_store
        .load_snapshot(&msg.session_key())
        .unwrap();
    assert!(!serde_json::to_string(&history)
        .unwrap()
        .contains("private-marker-5527"));
    msg.metadata = json!({"ws_connection_id":"owner"});
    msg.content = "下一轮".into();
    runtime.process_message(msg).await.unwrap();
    let turns = provider.0.lock().unwrap();
    assert!(turns[0].0.contains("private-marker-5527"));
    assert!(turns[0]
        .1
        .iter()
        .any(|tool| tool["function"]["name"] == "knowledge_read"));
    assert!(turns[1].0.matches("private-marker-5527").count() >= 2);
    assert!(!turns.last().unwrap().0.contains("private-marker-5527"));
    assert!(!turns
        .last()
        .unwrap()
        .1
        .iter()
        .any(|tool| tool["function"]["name"] == "knowledge_read"));
}
