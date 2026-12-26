use super::*;
use blockcell_tools::ToolRegistry;
use std::collections::BTreeMap;
use tokio::time::{sleep, timeout, Duration};

const QUERY_ID: &str = "spawn-data-query";
const WRITE_ID: &str = "spawn-data-write";
const READ_ID: &str = "spawn-data-read";
const MARKER: &str = "spawn-data-read-marker";
const DONE: &str = "spawn data fixture completed";

#[derive(Default)]
struct SpawnDataTrace {
    schemas: Vec<Vec<String>>,
    replies: BTreeMap<String, String>,
}

struct SpawnDataProvider {
    prompt: String,
    csv: PathBuf,
    marker: PathBuf,
    trace: Mutex<SpawnDataTrace>,
}

#[async_trait::async_trait]
impl Provider for SpawnDataProvider {
    async fn chat(
        &self,
        messages: &[ChatMessage],
        tools: &[serde_json::Value],
    ) -> Result<LLMResponse> {
        let names = crate::forked::tool_names_from_schemas(tools);
        let is_task = names.iter().any(|name| name == "read_file")
            && messages.iter().any(|message| {
                message.role == "user" && message.content.to_string().contains(&self.prompt)
            });
        if !is_task {
            return Ok(LLMResponse {
                content: Some("{}".into()),
                finish_reason: "stop".into(),
                ..Default::default()
            });
        }

        let mut trace = self.trace.lock().unwrap();
        trace.schemas.push(names);
        for message in messages {
            if message.role == "tool" {
                if let Some(id @ (QUERY_ID | WRITE_ID | READ_ID)) = message.tool_call_id.as_deref()
                {
                    trace.replies.insert(
                        id.to_string(),
                        message
                            .content
                            .as_str()
                            .map(str::to_string)
                            .unwrap_or_else(|| message.content.to_string()),
                    );
                }
            }
        }
        let already_requested = messages.iter().any(|message| {
            message
                .tool_calls
                .as_ref()
                .is_some_and(|calls| calls.iter().any(|call| call.id == QUERY_ID))
        });
        if already_requested {
            return Ok(LLMResponse {
                content: Some(DONE.into()),
                finish_reason: "stop".into(),
                ..Default::default()
            });
        }
        Ok(LLMResponse {
            tool_calls: vec![
                tool_call_with_id(
                    QUERY_ID,
                    "data_process",
                    serde_json::json!({"action":"query", "data":[{"fixture":17}]}),
                ),
                tool_call_with_id(
                    WRITE_ID,
                    "data_process",
                    serde_json::json!({
                        "action":"write_csv", "path":self.csv,
                        "data":[{"fixture":17}]
                    }),
                ),
                tool_call_with_id(
                    READ_ID,
                    "read_file",
                    serde_json::json!({"path":self.marker}),
                ),
            ],
            finish_reason: "tool_calls".into(),
            ..Default::default()
        })
    }
}

fn spawn_data_json(text: &str) -> serde_json::Value {
    serde_json::Deserializer::from_str(text)
        .into_iter::<serde_json::Value>()
        .next()
        .expect("tool JSON payload")
        .expect("valid tool JSON")
}

#[tokio::test]
async fn independent_child_inherits_parent_data_catalog_and_enforces_real_calls() {
    for data in [true, false] {
        let fixture = tempfile::tempdir_in(crate::test_support::fixture_root()).unwrap();
        let csv = fixture.path().join("output.csv");
        let marker = fixture.path().join("marker.txt");
        std::fs::write(&marker, MARKER).unwrap();
        let provider = Arc::new(SpawnDataProvider {
            prompt: format!("spawn_data_fixture_{}", uuid::Uuid::new_v4()),
            csv: csv.clone(),
            marker,
            trace: Mutex::new(SpawnDataTrace::default()),
        });
        let mut parent = test_runtime_with_provider(provider.clone());
        let host = ToolRegistry::with_defaults();
        parent.tool_registry = match data {
            true => host.into(),
            false => host.evaluation_without(&["tools.data"]).into(),
        };
        let policy = fixture.path().join("path_access.json5");
        std::fs::write(
            &policy,
            serde_json::json!({
                "default_policy":"confirm",
                "builtin_protected_paths":false,
                "rules":[{
                    "name":"spawn-data-fixture", "action":"allow",
                    "ops":["read","write"], "paths":[fixture.path()]
                }]
            })
            .to_string(),
        )
        .unwrap();
        parent.config.security.path_access.policy_file = policy.display().to_string();
        parent.path_policy = blockcell_core::path_policy::PathPolicy::load(&policy);
        allow_test_tool(&mut parent, "data_process");
        let msg = test_main_session_inbound("cli", "spawn-data-parent");
        let ctx = parent.build_tool_context(&msg, None);
        let spawned = ctx
            .runtime_handle
            .unwrap()
            .subagents()
            .spawn(
                blockcell_runtime_api::subagent::SubagentRequest::independent(
                    provider.prompt.clone(),
                    "spawn data".into(),
                ),
            )
            .await
            .unwrap();
        let task_id = spawned.id();
        let finished = timeout(Duration::from_secs(30), async {
            loop {
                if let Some(task) = parent.task_manager.get_task(task_id).await {
                    if !matches!(task.status, TaskStatus::Queued | TaskStatus::Running) {
                        break task;
                    }
                }
                sleep(Duration::from_millis(10)).await;
            }
        })
        .await;
        if finished.is_err() {
            let _ = parent.task_manager.cancel_task(task_id).await;
        }
        timeout(Duration::from_secs(35), parent.wait_for_background_tasks())
            .await
            .expect("parent background cleanup timed out");
        let task = finished.expect("legacy spawn timed out");
        assert_eq!(task.status, TaskStatus::Completed, "{data:?}: {task:?}");
        assert!(task.result.as_deref().unwrap_or_default().contains(DONE));

        let trace = provider.trace.lock().unwrap();
        assert_eq!(trace.replies.len(), 3, "{data:?}: {:?}", trace.replies);
        assert_eq!(spawn_data_json(&trace.replies[READ_ID])["content"], MARKER);
        if data {
            let query = spawn_data_json(&trace.replies[QUERY_ID]);
            assert_eq!(query["total_rows"], 1, "{query}");
            assert_eq!(query["data"], serde_json::json!([{"fixture":17}]));
            let written = spawn_data_json(&trace.replies[WRITE_ID]);
            assert_eq!(written["status"], "written", "{written}");
            assert_eq!(written["rows"], 1);
            let contents = std::fs::read_to_string(&csv).unwrap();
            assert_eq!(contents.lines().collect::<Vec<_>>(), ["fixture", "17"]);
        } else {
            for id in [QUERY_ID, WRITE_ID] {
                let reply = spawn_data_json(&trace.replies[id]);
                assert_eq!(reply["tool"], "data_process", "{id}: {reply}");
                assert!(
                    reply["error"].as_str().unwrap().contains("not available"),
                    "{id}: {reply}"
                );
                assert!(reply.get("data").is_none());
                assert!(reply.get("filtered_rows").is_none());
            }
            assert!(!csv.exists(), "excluded data tool wrote {}", csv.display());
        }
        assert!(!trace.schemas.is_empty());
        for names in &trace.schemas {
            assert!(names.iter().any(|name| name == "read_file"), "{names:?}");
            if !data {
                assert!(
                    !names.iter().any(|name| name == "data_process"),
                    "{names:?}"
                );
            }
        }
    }
}
