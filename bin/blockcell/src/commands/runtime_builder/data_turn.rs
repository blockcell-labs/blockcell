use super::super::plugin_plan::{HostPluginPlan, Selection};
use super::RuntimeBuilder;
use blockcell_agent::runtime_kernel::{
    AgentEvent, AgentEventContext, AgentEventListener, EventDecision, ListenerSpec,
};
use blockcell_core::types::{ChatMessage, LLMResponse, ToolCallRequest};
use blockcell_core::{current_agent_context, Config, InboundMessage, Paths};
use blockcell_providers::{Provider, ProviderPool};
use blockcell_tools::mcp::manager::McpManager;
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    fs,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc, Mutex,
    },
    time::Duration,
};
use tokio::sync::Barrier;

const TOOL: &str = "data_process";
const SEARCH: &str = "tool_search";
const CSV: &str = "s2-turn.csv";

#[derive(Default)]
struct DataExecutions(AtomicUsize);

#[async_trait::async_trait]
impl AgentEventListener for DataExecutions {
    fn spec(&self) -> ListenerSpec {
        ListenerSpec::new("s2-data-executions")
    }

    async fn handle(
        &self,
        _ctx: &AgentEventContext,
        event: &mut AgentEvent,
    ) -> blockcell_core::Result<EventDecision> {
        if matches!(event, AgentEvent::ToolPostExecute { tool_name, .. } if tool_name.as_str() == TOOL)
        {
            self.0.fetch_add(1, Ordering::Relaxed);
        }
        Ok(EventDecision::Continue)
    }
}

#[derive(Default)]
struct TurnTrace {
    visible: bool,
    search: Option<Value>,
    result: Option<Value>,
    csv_result: Option<Value>,
}

struct DataProbe {
    host_excluded: bool,
    first_requests: Barrier,
    turns: Mutex<HashMap<String, TurnTrace>>,
}

#[async_trait::async_trait]
impl Provider for DataProbe {
    async fn chat(
        &self,
        messages: &[ChatMessage],
        tools: &[Value],
    ) -> blockcell_core::Result<LLMResponse> {
        let agent = current_agent_context()
            .expect("missing runtime identity")
            .agent_id;
        let call_id = |name| format!("s2-{name}-{agent}");
        let call = |name: &'static str, arguments| ToolCallRequest {
            id: call_id(name),
            name: name.into(),
            arguments,
            thought_signature: None,
        };
        let (content, tool_calls, finish_reason) = match messages
            .iter()
            .rev()
            .find(|msg| msg.role == "tool")
        {
            None => {
                let visible = |name: &str| {
                    tools
                        .iter()
                        .any(|schema| schema["function"]["name"] == name)
                };
                assert!(
                    visible(SEARCH),
                    "{agent}: missing first-request tool_search schema"
                );
                let trace = TurnTrace {
                    visible: visible(TOOL),
                    ..Default::default()
                };
                assert!(
                    self.turns
                        .lock()
                        .unwrap()
                        .insert(agent.clone(), trace)
                        .is_none(),
                    "{agent}: repeated first request"
                );
                tokio::time::timeout(Duration::from_secs(10), self.first_requests.wait()).await
                    .unwrap_or_else(|_| panic!("{agent}: timed out after 10s waiting for both agents' first model requests before tool_search"));
                (
                    None,
                    vec![call(SEARCH, json!({"query": TOOL}))],
                    "tool_calls",
                )
            }
            Some(_) => {
                let mut turns = self.turns.lock().unwrap();
                let trace = turns.get_mut(&agent).expect("missing first request");
                let result_for = |name, id: String| -> Value {
                    let reply = messages
                        .iter()
                        .find(|msg| msg.role == "tool" && msg.tool_call_id.as_ref() == Some(&id))
                        .unwrap_or_else(|| panic!("{agent}: missing {name} response for {id}"));
                    assert_eq!(reply.name.as_deref(), Some(name), "{id}: {reply:?}");
                    reply
                        .content
                        .as_str()
                        .and_then(|text| serde_json::from_str(text).ok())
                        .unwrap_or_else(|| {
                            panic!("{id}: expected JSON tool response, got {}", reply.content)
                        })
                };
                let probe_denied_write = agent == "b" || self.host_excluded;
                if trace.search.is_none() {
                    trace.search = Some(result_for(SEARCH, call_id(SEARCH)));
                    if let Some(schema) = tools
                        .iter()
                        .find(|schema| schema["function"]["name"] == TOOL)
                    {
                        let params = &schema["function"]["parameters"];
                        assert_eq!(params["properties"]["data"]["type"], "array", "{schema}");
                        assert!(
                            params["properties"]["action"]["enum"]
                                .as_array()
                                .is_some_and(|actions| actions.contains(&json!("query"))),
                            "{schema}"
                        );
                    }
                    let mut args = json!({"action": "query", "data": [{"agent": agent}]});
                    let mut calls = vec![call(TOOL, args.clone())];
                    if probe_denied_write {
                        args["output_path"] = json!(CSV);
                        calls.push(ToolCallRequest {
                            id: call_id("csv"),
                            ..call(TOOL, args)
                        });
                    }
                    (None, calls, "tool_calls")
                } else {
                    assert!(
                        trace
                            .result
                            .replace(result_for(TOOL, call_id(TOOL)))
                            .is_none(),
                        "unexpected extra model request"
                    );
                    if probe_denied_write {
                        trace.csv_result = Some(result_for(TOOL, call_id("csv")));
                    }
                    (Some("Query complete.".into()), vec![], "stop")
                }
            }
        };
        Ok(LLMResponse {
            content,
            reasoning_content: None,
            tool_calls,
            finish_reason: finish_reason.into(),
            usage: Value::Null,
        })
    }
}

#[tokio::test]
async fn gateway_enforces_data_plan_on_model_turns() -> anyhow::Result<()> {
    let exclude_data = Selection {
        exclude: &["tools.data"],
        ..Default::default()
    };
    for (host_excluded, order) in [(false, ["a", "b"]), (false, ["b", "a"]), (true, ["a", "b"])] {
        let directory = tempfile::tempdir()?;
        let root = Paths::with_base(directory.path().to_owned());
        root.ensure_dirs()?;
        let manager = Arc::new(McpManager::load(&root).await?);
        let probe = Arc::new(DataProbe {
            host_excluded,
            first_requests: Barrier::new(2),
            turns: Mutex::default(),
        });
        let pool = ProviderPool::from_single_provider("fixture/data", "fixture", probe.clone());
        let config: Config = serde_json::from_value(json!({
            "agents": {"defaults": {"provider": "fixture", "model": "fixture/data"}, "list": [{"id":"a"}, {"id":"b"}]},
            "intentRouter": {"profiles": {"default": {"basePacks": [], "coreTools": ["read_file", SEARCH, TOOL], "intentTools": {"Unknown": []}}}}
        }))?;
        let host = HostPluginPlan::compile(
            if host_excluded {
                exclude_data
            } else {
                Selection::default()
            },
            Selection::default(),
        )?;
        let build = async |agent: &str| -> anyhow::Result<_> {
            let paths = root.for_agent(agent);
            paths.ensure_dirs()?;
            fs::create_dir_all(paths.managed_builtin_skills_dir())?;
            let mut config = config
                .config_for_agent(agent)
                .expect("missing fixture agent");
            config.agents.defaults.workspace = paths.workspace().display().to_string();
            config.security.path_access.policy_file =
                paths.path_access_file().display().to_string();
            config.agents.ghost.learning.enabled = false;
            let plan = host.agent(
                agent,
                if agent == "b" {
                    exclude_data
                } else {
                    Selection::default()
                },
            )?;
            let mut runtime = RuntimeBuilder::Gateway
                .build(&plan, &config, &paths, &pool, &manager)
                .await?;
            runtime.set_agent_id(Some(agent.into()));
            runtime.set_background_tasks_enabled(false);
            let executions = Arc::new(DataExecutions::default());
            runtime.event_bus().register(executions.clone());
            Ok((runtime, executions))
        };
        let (mut first, first_executions) = build(order[0]).await?;
        let (mut second, second_executions) = build(order[1]).await?;
        let message = InboundMessage {
            channel: "gateway".into(),
            account_id: None,
            sender_id: "user".into(),
            chat_id: "s2-shared-chat".into(),
            content: "Query the sample in memory with data_process.".into(),
            media: vec![],
            metadata: Value::Null,
            timestamp_ms: 0,
        };
        tokio::try_join!(
            first.process_message(message.clone()),
            second.process_message(message)
        )?;
        for (agent, executions) in order.into_iter().zip([first_executions, second_executions]) {
            let allowed = !host_excluded && agent == "a";
            assert_eq!(
                executions.0.load(Ordering::Relaxed),
                usize::from(allowed),
                "data_process post-execute count: agent={agent}, host_excluded={host_excluded}"
            );
            let trace = probe
                .turns
                .lock()
                .unwrap()
                .remove(agent)
                .expect("missing first request");
            assert_eq!(
                trace.visible, allowed,
                "agent={agent}, host_excluded={host_excluded}"
            );
            let search = trace.search.expect("missing tool_search result");
            assert_eq!(search["query"], TOOL, "{search}");
            let matches = search["matches"]
                .as_array()
                .expect("missing tool_search matches");
            assert_eq!(
                matches.iter().any(|entry| entry["name"] == TOOL),
                allowed,
                "agent={agent}, host_excluded={host_excluded}: {search}"
            );
            if matches.is_empty() {
                let summary = search["recovery"]["catalog_summary"]
                    .as_array()
                    .expect("empty search must report the remaining authorized catalog");
                assert!(!summary.is_empty(), "{agent}: missing search catalog");
                assert!(
                    summary.iter().all(|entry| entry["name"] != TOOL),
                    "{search}"
                );
            }
            let result = trace.result.expect("missing data_process result");
            if allowed {
                assert_eq!(
                    result["data"],
                    json!([{"agent": agent}]),
                    "{agent}: {result}"
                );
                assert_eq!(result["filtered_rows"], 1, "{agent}: {result}");
            } else {
                for denied in [result, trace.csv_result.expect("missing CSV probe result")] {
                    assert_eq!(denied["tool"], TOOL, "{agent}: {denied}");
                    assert!(
                        denied["error"]
                            .as_str()
                            .is_some_and(|error| error.contains("not available")),
                        "{agent}: {denied}"
                    );
                    assert!(
                        denied.get("data").is_none() && denied.get("filtered_rows").is_none(),
                        "{agent}: {denied}"
                    );
                }
            }
            let output = root.for_agent(agent).workspace().join(CSV);
            assert!(
                !output.try_exists()?,
                "unexpected write: {}",
                output.display()
            );
        }
    }
    Ok(())
}
