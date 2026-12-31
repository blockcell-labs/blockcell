use super::*;
use crate::desktop_project::{scope, Grant};
use serde_json::{json, Value};
use std::time::Duration;

fn plugin_grant(root: &std::path::Path, batch: bool) -> Grant {
    #[cfg(unix)]
    let (dev, ino) = {
        use std::os::unix::fs::MetadataExt;
        let metadata = root.metadata().unwrap();
        (metadata.dev(), metadata.ino())
    };
    #[cfg(not(unix))]
    let (dev, ino) = (0, 0);
    let draft = uuid::Uuid::new_v4().to_string();
    let targets = if batch {
        vec![json!({"draft": draft, "name": "fixture"})]
    } else {
        Vec::new()
    };
    serde_json::from_value(json!({
        "root": root, "id":"fixture", "agent":"default", "chat":"plugin",
        "dev":dev, "ino":ino, "plugin":draft, "batch":targets, "plugin_delivery":true
    }))
    .unwrap()
}

fn plugin_message() -> InboundMessage {
    let mut msg = test_main_session_inbound("ws", "plugin");
    msg.content = "实现已授权的插件，不运行外部命令".into();
    msg.metadata = json!({"ws_connection_id":"owner", "team_mode":"auto",
        "task_contract":{"verification":"forbidden"}});
    msg
}

fn model_pool(primary: Arc<dyn Provider>, fallback: Arc<dyn Provider>) -> Arc<ProviderPool> {
    let entry = |model: &str, priority, provider| blockcell_providers::ProviderPoolEntry {
        model: model.into(),
        provider_name: "test".into(),
        weight: 1,
        priority,
        provider,
    };
    ProviderPool::from_entries(vec![
        entry("primary", 1, primary),
        entry("fallback", 2, fallback),
    ])
}

#[tokio::test]
async fn plugin_team_only_delegates_scoped_files_without_execution() {
    #[derive(Default)]
    struct Probe {
        lead: AtomicUsize,
        member: AtomicUsize,
    }

    #[async_trait::async_trait]
    impl Provider for Probe {
        async fn chat(&self, messages: &[ChatMessage], tools: &[Value]) -> Result<LLMResponse> {
            let transcript = messages
                .iter()
                .map(chat_message_text)
                .collect::<Vec<_>>()
                .join("\n");
            let has = |name: &str| tools.iter().any(|tool| tool["function"]["name"] == name);
            assert!(!has("agent") && !has("spawn"));
            let calls = if transcript.contains("<team-task>") {
                assert!(
                    transcript.contains("forbidden")
                        && transcript.contains("Desktop Plugin Builder")
                );
                assert!(has("write_file") && has("read_file"));
                for denied in [
                    "exec_command",
                    "shell_run",
                    "verify",
                    "spawn_agent",
                    "plugin_project",
                ] {
                    assert!(!has(denied), "unexpected member tool {denied}");
                }
                if self.member.fetch_add(1, Ordering::SeqCst) == 0 {
                    vec![
                        tool_call_with_id(
                            "css",
                            "write_file",
                            json!({"path":"styles.css","content":".card{}"}),
                        ),
                        tool_call_with_id(
                            "sibling",
                            "write_file",
                            json!({"path":"main.js","content":"denied"}),
                        ),
                    ]
                } else {
                    vec![]
                }
            } else {
                assert!(has("spawn_agent") && has("wait_agent"));
                if self.lead.fetch_add(1, Ordering::SeqCst) == 0 {
                    vec![
                        tool_call_with_id(
                            "style",
                            "spawn_agent",
                            json!({"name":"style","task":"Implement styles only","workspace_scope":["styles.css"]}),
                        ),
                        tool_call_with_id("wait", "wait_agent", json!({})),
                    ]
                } else {
                    vec![]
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
                ..Default::default()
            })
        }
    }

    let probe = Arc::new(Probe::default());
    let mut runtime = test_runtime_with_provider(probe.clone());
    runtime.provider_pool = model_pool(Arc::new(SuccessfulFallbackProvider), probe.clone());
    runtime.tool_registry = ToolRegistry::with_defaults().into();
    runtime.set_background_tasks_enabled(false);
    runtime.init_runtime_handle();
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let mut msg = plugin_message();
    msg.metadata["model_selection"] = json!({"provider":"test","model":"fallback"});
    msg.metadata["team_roles"] = json!(runtime.config.agents.team);
    let answer = tokio::time::timeout(
        Duration::from_secs(15),
        scope(
            plugin_grant(&root, false),
            Box::pin(runtime.process_message(msg)),
        ),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(probe.member.load(Ordering::SeqCst) > 0);
    assert_eq!(
        std::fs::read_to_string(root.join("styles.css")).unwrap(),
        ".card{}"
    );
    assert!(!root.join("main.js").exists());
    assert!(
        answer.contains("缺少文件：manifest.json、main.js"),
        "{answer}"
    );
}

#[tokio::test]
async fn plugin_team_scope_rejects_other_files_and_batch_delegation() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let grant = plugin_grant(&root, false);
    assert!(grant.checked_scope(&["styles.css".into()]).is_ok());
    std::fs::create_dir(root.join("main.js")).unwrap();
    for path in [
        "other.js",
        "main.js",
        "styles.css/",
        "sub/main.js",
        "../styles.css",
        ".",
    ] {
        assert!(grant.checked_scope(&[path.into()]).is_err(), "{path}");
    }
    let probe = Arc::new(ScopeSchemaProvider::default());
    let mut runtime = test_runtime_with_provider(probe.clone());
    runtime.tool_registry = ToolRegistry::with_defaults().into();
    runtime.init_runtime_handle();
    let mut msg = plugin_message();
    msg.metadata["team_roles"] = json!(runtime.config.agents.team);
    scope(plugin_grant(&root, true), runtime.process_message(msg))
        .await
        .unwrap();
    let schemas = probe.schemas.lock().unwrap();
    assert!(!schemas.is_empty());
    for tools in schemas.iter() {
        for name in crate::forked::tool_names_from_schemas(tools) {
            assert!(!matches!(
                name.as_str(),
                "agent" | "spawn" | "spawn_agent" | "dispatch_team"
            ));
        }
    }
}

struct SlowModel {
    calls: AtomicUsize,
    first_output_delay: Duration,
}

#[async_trait::async_trait]
impl Provider for SlowModel {
    async fn chat(&self, _: &[ChatMessage], _: &[Value]) -> Result<LLMResponse> {
        panic!("a slow first output is not evidence of broken streaming")
    }

    async fn chat_stream(
        &self,
        _: &[ChatMessage],
        _: &[Value],
    ) -> Result<mpsc::Receiver<StreamChunk>> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let delay = self.first_output_delay;
        tokio::time::sleep(Duration::from_millis(650)).await;
        let (sender, receiver) = mpsc::channel(1);
        tokio::spawn(async move {
            tokio::time::sleep(delay).await;
            let _ = sender
                .send(StreamChunk::Done {
                    response: LLMResponse::default(),
                })
                .await;
        });
        Ok(receiver)
    }
}

#[tokio::test]
async fn plugin_headers_do_not_consume_first_output_budget() {
    let provider = Arc::new(SlowModel {
        calls: AtomicUsize::new(0),
        first_output_delay: Duration::from_millis(650),
    });
    let mut runtime = test_runtime_with_provider(provider);
    runtime
        .config
        .agents
        .defaults
        .stream_first_event_timeout_secs = 1;
    runtime.config.agents.defaults.llm_max_retries = 0;
    runtime.turn.coding.enabled = true;
    let temp = tempfile::tempdir().unwrap();
    let mut requests = 0;
    scope(
        plugin_grant(&temp.path().canonicalize().unwrap(), false),
        runtime.call_llm_with_retry(
            &[ChatMessage::user("implement")],
            &[json!({"function":{"name":"write_file"}})],
            &plugin_message(),
            None,
            &HashMap::new(),
            &mut false,
            &mut requests,
        ),
    )
    .await
    .unwrap();
    assert_eq!(requests, 1);
}

#[tokio::test]
async fn plugin_first_output_timeout_retries_stream_and_respects_pinned_model() {
    for pinned in [false, true] {
        let silent = Arc::new(SlowModel {
            calls: AtomicUsize::new(0),
            first_output_delay: Duration::from_secs(5),
        });
        let mut runtime = test_runtime_with_provider(silent.clone());
        runtime.provider_pool = model_pool(silent.clone(), Arc::new(SuccessfulFallbackProvider));
        runtime
            .config
            .agents
            .defaults
            .stream_first_event_timeout_secs = 1;
        runtime.config.agents.defaults.llm_retry_delay_ms = 0;
        runtime.config.agents.defaults.llm_max_retries = 3;
        runtime.turn.coding.enabled = true;
        let (sender, mut events) = tokio::sync::broadcast::channel(64);
        runtime.set_event_tx(sender);
        let temp = tempfile::tempdir().unwrap();
        let mut msg = plugin_message();
        if pinned {
            msg.metadata["model_selection"] = json!({"provider":"test","model":"primary"});
        }
        let grant = plugin_grant(&temp.path().canonicalize().unwrap(), false);
        scope(grant, async {
            for step in 0..2 {
                let mut requests = 0;
                let result = runtime
                    .call_llm_with_retry(
                        &[ChatMessage::user("implement")],
                        &[json!({"function":{"name":"write_file"}})],
                        &msg,
                        None,
                        &HashMap::new(),
                        &mut false,
                        &mut requests,
                    )
                    .await;
                if pinned {
                    let error = result.err().expect("no output");
                    assert_eq!(error.provider_failure_kind().as_str(), "model_timeout");
                    assert!(error.to_string().contains("first_output"));
                    assert_eq!(requests, 2);
                    break;
                }
                assert_eq!(result.unwrap().1.model, "fallback");
                assert_eq!(requests, if step == 0 { 2 } else { 1 });
            }
        })
        .await;
        assert_eq!(
            silent.calls.load(Ordering::SeqCst),
            if pinned { 2 } else { 1 }
        );
        let mut summaries = Vec::new();
        while let Ok(raw) = events.try_recv() {
            let event: Value = serde_json::from_str(&raw).unwrap();
            if event["type"] == "work_summary" {
                assert_eq!(event["ws_connection_id"], "owner");
                summaries.push(event["summary"].as_str().unwrap().to_owned());
            }
        }
        let message = if pinned { "重试" } else { "切换" };
        assert!(
            summaries.iter().any(|text| text.contains(message)),
            "{summaries:?}"
        );
        assert_eq!(summaries.last().unwrap(), "");
    }
}

#[tokio::test]
async fn plugin_deadline_and_silent_retry_limit_apply_inside_the_model_pool() {
    for deadline in [None, Some(300)] {
        let provider = Arc::new(SlowModel {
            calls: AtomicUsize::new(0),
            first_output_delay: Duration::from_secs(5),
        });
        let mut runtime = test_runtime_with_provider(provider.clone());
        runtime.provider_pool = ProviderPool::from_entries(
            (1..=3)
                .map(|priority| blockcell_providers::ProviderPoolEntry {
                    model: format!("route-{priority}"),
                    provider_name: "test".into(),
                    weight: 1,
                    priority,
                    provider: provider.clone(),
                })
                .collect(),
        );
        runtime
            .config
            .agents
            .defaults
            .stream_first_event_timeout_secs = 1;
        runtime.config.agents.defaults.llm_retry_policy.deadline_ms = deadline;
        runtime.turn.coding.enabled = true;
        let temp = tempfile::tempdir().unwrap();
        let mut requests = 0;
        let error = scope(
            plugin_grant(&temp.path().canonicalize().unwrap(), false),
            runtime.call_llm_with_retry(
                &[ChatMessage::user("implement")],
                &[json!({"function":{"name":"write_file"}})],
                &plugin_message(),
                None,
                &HashMap::new(),
                &mut false,
                &mut requests,
            ),
        )
        .await
        .err()
        .expect("timeout");
        let (phase, attempts) = if deadline.is_some() {
            ("deadline", 1)
        } else {
            ("first_output", 2)
        };
        assert!(error.to_string().contains(phase), "{error}");
        assert_eq!(requests, attempts);
        assert!(runtime
            .provider_pool
            .status_summary()
            .iter()
            .all(|route| route.fail_count == 0));
    }
}

#[tokio::test]
async fn plugin_delayed_responses_tool_arguments_are_not_an_idle_stream() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/v1", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut bytes = Vec::new();
        let mut buffer = [0; 4096];
        loop {
            let count = socket.read(&mut buffer).await.unwrap();
            assert!(count > 0 && bytes.len() < 65536);
            bytes.extend_from_slice(&buffer[..count]);
            let Some(end) = bytes.windows(4).position(|part| part == b"\r\n\r\n") else {
                continue;
            };
            let Ok(body) = serde_json::from_slice::<Value>(&bytes[end + 4..]) else {
                continue;
            };
            assert!(bytes.starts_with(b"POST /v1/responses "));
            assert_eq!(body["stream"], true);
            assert_eq!(body["tools"][0]["name"], "write_file");
            break;
        }
        socket.write_all(concat!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n",
            "data: {\"type\":\"response.created\"}\n\n",
            "data: {\"type\":\"response.in_progress\"}\n\n",
            "data: {\"type\":\"response.output_item.added\",\"output_index\":0,\"item\":{\"type\":\"function_call\",\"name\":\"write_file\"}}\n\n",
        ).as_bytes()).await.unwrap();
        tokio::time::sleep(Duration::from_millis(1250)).await;
        let arguments = json!({"path":"main.js","content":"export function activate() {}"});
        let delta =
            json!({"type":"response.function_call_arguments.delta","output_index":0,"delta":"{"});
        let done = json!({"type":"response.completed","response":{"status":"completed","output":[{
            "type":"function_call", "call_id":"fixture", "name":"write_file", "arguments":arguments.to_string()
        }]}});
        socket
            .write_all(format!("data: {delta}\n\ndata: {done}\n\n").as_bytes())
            .await
            .unwrap();
    });
    let provider = blockcell_providers::OpenAIResponsesProvider::new_with_proxy(
        "fixture",
        Some(&url),
        "fixture",
        8192,
        0.0,
        Some(""),
        None,
        &[],
        blockcell_core::config::ToolCallMode::Native,
    )
    .unwrap();
    let mut runtime = test_runtime_with_provider(Arc::new(provider));
    runtime
        .config
        .agents
        .defaults
        .stream_first_event_timeout_secs = 3;
    runtime.config.agents.defaults.stream_idle_timeout_secs = 1;
    runtime.config.agents.defaults.llm_max_retries = 0;
    runtime.turn.coding.enabled = true;
    let temp = tempfile::tempdir().unwrap();
    let mut requests = 0;
    let (answer, _) = scope(
        plugin_grant(&temp.path().canonicalize().unwrap(), false),
        runtime.call_llm_with_retry(
            &[ChatMessage::user("implement")],
            &[json!({"function":{"name":"write_file"}})],
            &plugin_message(),
            None,
            &HashMap::new(),
            &mut false,
            &mut requests,
        ),
    )
    .await
    .unwrap();
    server.await.unwrap();
    assert_eq!(requests, 1);
    assert_eq!(answer.tool_calls.len(), 1);
    assert_eq!(answer.tool_calls[0].arguments["path"], "main.js");
    let date = chrono::Utc::now().format("%Y-%m-%d");
    let log =
        std::fs::read_to_string(runtime.paths.audit_dir().join(format!("{date}.jsonl"))).unwrap();
    let record: Value = serde_json::from_str(log.lines().last().unwrap()).unwrap();
    let timing = &record["event"]["timing"];
    assert_eq!(timing["mode"], "stream");
    assert_eq!(timing["http_status"], 200);
    assert_eq!(timing["first_sse_type"], "response.created");
    assert!(timing["first_tool_delta_ms"].as_u64().unwrap() >= 1000);
    assert!(timing["first_output_ms"].as_u64().unwrap() >= 1000);
    assert!(timing["timeout_phase"].is_null());
}

#[tokio::test]
async fn plugin_active_stream_keeps_first_chunk_and_can_outlive_startup_timeout() {
    struct ActiveModel;

    #[async_trait::async_trait]
    impl Provider for ActiveModel {
        async fn chat(&self, _: &[ChatMessage], _: &[Value]) -> Result<LLMResponse> {
            panic!("a progressing stream must not be retried")
        }

        async fn chat_stream(
            &self,
            _: &[ChatMessage],
            _: &[Value],
        ) -> Result<mpsc::Receiver<StreamChunk>> {
            let (sender, receiver) = mpsc::channel(4);
            tokio::spawn(async move {
                sender
                    .send(StreamChunk::TextDelta {
                        delta: "first".into(),
                    })
                    .await
                    .unwrap();
                tokio::time::sleep(Duration::from_millis(600)).await;
                sender
                    .send(StreamChunk::TextDelta {
                        delta: " last".into(),
                    })
                    .await
                    .unwrap();
                tokio::time::sleep(Duration::from_millis(600)).await;
                sender
                    .send(StreamChunk::Done {
                        response: LLMResponse::default(),
                    })
                    .await
                    .unwrap();
            });
            Ok(receiver)
        }
    }

    let mut runtime = test_runtime_with_provider(Arc::new(ActiveModel));
    runtime
        .config
        .agents
        .defaults
        .stream_first_event_timeout_secs = 1;
    runtime.config.agents.defaults.stream_idle_timeout_secs = 1;
    runtime.config.agents.defaults.llm_max_retries = 0;
    runtime.turn.coding.enabled = true;
    let temp = tempfile::tempdir().unwrap();
    let mut requests = 0;
    let (answer, _) = scope(
        plugin_grant(&temp.path().canonicalize().unwrap(), false),
        runtime.call_llm_with_retry(
            &[ChatMessage::user("implement")],
            &[json!({"function":{"name":"write_file"}})],
            &plugin_message(),
            None,
            &HashMap::new(),
            &mut false,
            &mut requests,
        ),
    )
    .await
    .unwrap();
    assert_eq!(answer.content.as_deref(), Some("first last"));
    assert_eq!(requests, 1);
}
