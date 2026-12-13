use super::super::agent_catalog::configured_host_builtin_catalog;
use super::super::plugin_plan::{HostPluginPlan, Selection};
use super::RuntimeBuilder;
use blockcell_agent::runtime_kernel::{
    AgentEvent, AgentEventContext, AgentEventListener, EventDecision, ListenerSpec,
};
use blockcell_agent::AgentRuntime;
use blockcell_core::types::{ChatMessage, LLMResponse, ToolCallRequest};
use blockcell_core::{current_agent_context, Config, InboundMessage, Paths};
use blockcell_providers::{Provider, ProviderPool};
use blockcell_storage::SessionStore;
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

const DATA: &str = "data_process";
const SEARCH: &str = "tool_search";

struct Fixture {
    _directory: tempfile::TempDir,
    root: Paths,
    config: Config,
    manager: Arc<McpManager>,
}

impl Fixture {
    async fn new() -> anyhow::Result<Self> {
        let directory = tempfile::tempdir()?;
        let root = Paths::with_base(directory.path().to_owned());
        root.ensure_dirs()?;
        let manager = Arc::new(McpManager::load(&root).await?);
        let config = serde_json::from_value(json!({
            "agents": {
                "defaults": {"provider": "fixture", "model": "fixture/selection"},
                "list": [{"id": "a"}, {"id": "b"}]
            },
            "intentRouter": {"profiles": {"default": {
                "basePacks": [],
                "coreTools": ["read_file", SEARCH, DATA],
                "intentTools": {"Unknown": []}
            }}}
        }))?;
        Ok(Self {
            _directory: directory,
            root,
            config,
            manager,
        })
    }

    async fn build(
        &self,
        host: &HostPluginPlan,
        agent: &str,
        local: Selection<'_>,
        pool: &Arc<ProviderPool>,
    ) -> anyhow::Result<AgentRuntime> {
        let paths = self.root.for_agent(agent);
        paths.ensure_dirs()?;
        fs::create_dir_all(paths.managed_builtin_skills_dir())?;
        let mut config = self.config.config_for_agent(agent).unwrap();
        config.agents.defaults.workspace = paths.workspace().display().to_string();
        config.security.path_access.policy_file = paths.path_access_file().display().to_string();
        config.agents.ghost.learning.enabled = false;
        config.agents.defaults.llm_max_retries = 0;
        config.agents.defaults.llm_retry_delay_ms = 1;
        let plan = host.agent(agent, local)?;
        let mut runtime =
            Box::pin(RuntimeBuilder::Gateway.build(&plan, &config, &paths, pool, &self.manager))
                .await?;
        runtime.set_agent_id(Some(agent.into()));
        runtime.set_background_tasks_enabled(false);
        Ok(runtime)
    }
}

fn message(chat: &str, content: &str) -> InboundMessage {
    InboundMessage {
        channel: "gateway".into(),
        account_id: None,
        sender_id: "user".into(),
        chat_id: chat.into(),
        content: content.into(),
        media: vec![],
        metadata: Value::Null,
        timestamp_ms: 0,
    }
}

#[derive(Default)]
struct ChatProbe(Mutex<Vec<(String, Vec<ChatMessage>)>>);

#[async_trait::async_trait]
impl Provider for ChatProbe {
    async fn chat(
        &self,
        messages: &[ChatMessage],
        tools: &[Value],
    ) -> blockcell_core::Result<LLMResponse> {
        assert!(tools.iter().all(|tool| tool["function"]["name"] != DATA));
        let agent = current_agent_context().unwrap().agent_id;
        self.0
            .lock()
            .unwrap()
            .push((agent.clone(), messages.to_vec()));
        Ok(LLMResponse {
            content: Some(format!("C2 chat for {agent}.")),
            finish_reason: "stop".into(),
            ..Default::default()
        })
    }
}

async fn empty_only_preserves_chat_and_named_persistence(layer: &str) -> anyhow::Result<()> {
    let fixture = Fixture::new().await?;
    let empty = Selection {
        only: Some(&[]),
        ..Default::default()
    };
    let all = Selection::default();
    let host = HostPluginPlan::compile(
        if layer == "host" { empty } else { all },
        if layer == "defaults" { empty } else { all },
    )?;
    let local = if layer == "local" { empty } else { all };
    let probe = Arc::new(ChatProbe::default());
    let pool = ProviderPool::from_single_provider("fixture/selection", "fixture", probe.clone());
    let first = message("c2-named-session", "C2 first greeting");
    let second = message("c2-named-session", "C2 second greeting");
    let key = first.session_key();
    let paths = fixture.root.for_agent("a");
    let expected = "C2 chat for a.";
    // Keep large child futures on the heap and each runtime in its own scope:
    // this helper runs several full turns on the default test-thread stack.
    {
        let mut runtime = Box::pin(fixture.build(&host, "a", local, &pool)).await?;
        assert_eq!(
            Box::pin(runtime.process_message(first.clone())).await?,
            expected
        );
        assert!(runtime.take_last_turn_llm_failure().is_none());
    }

    let stored = SessionStore::new(paths.clone()).load(&key)?;
    assert!(stored
        .iter()
        .any(|entry| entry.role == "user" && entry.content == first.content));
    assert!(stored
        .iter()
        .any(|entry| entry.role == "assistant" && entry.content == expected));
    let session_file = paths.session_file(&key);
    assert!(session_file.is_file());
    assert!(!fixture.root.session_file(&key).exists());
    assert!(!fixture.root.for_agent("b").session_file(&key).exists());
    let names: Value = serde_json::from_slice(&fs::read(paths.sessions_dir().join("_meta.json"))?)?;
    let stem = session_file.file_stem().unwrap().to_str().unwrap();
    assert_eq!(names[stem]["name"], first.content);

    {
        let mut resumed = Box::pin(fixture.build(&host, "a", local, &pool)).await?;
        assert_eq!(
            Box::pin(resumed.process_message(second.clone())).await?,
            expected
        );
        assert!(resumed.take_last_turn_llm_failure().is_none());
    }
    {
        let requests = probe.0.lock().unwrap();
        assert_eq!(requests.len(), 2);
        assert!(requests.iter().all(|(agent, _)| agent == "a"));
        assert!(requests[1]
            .1
            .iter()
            .any(|entry| entry.role == "assistant" && entry.content == expected));
    }
    let stored = SessionStore::new(paths.clone()).load(&key)?;
    assert_eq!(
        stored.iter().filter(|entry| entry.role == "user").count(),
        2
    );
    assert_eq!(
        stored
            .iter()
            .filter(|entry| entry.role == "assistant")
            .count(),
        2
    );
    assert!(stored
        .iter()
        .any(|entry| entry.role == "user" && entry.content == second.content));

    {
        let data_probe = Arc::new(DataProbe {
            first_requests: Barrier::new(1),
            traces: Mutex::default(),
        });
        let data_pool =
            ProviderPool::from_single_provider("fixture/selection", "fixture", data_probe.clone());
        let mut denied = Box::pin(fixture.build(&host, "a", local, &data_pool)).await?;
        let count = Arc::new(DataExecutions::default());
        denied.event_bus().register(count.clone());
        assert_eq!(
            Box::pin(denied.process_message(message(
                "c2-empty-selection",
                "Query this sample using data_process."
            )))
            .await?,
            "C2 selection complete."
        );
        assert!(denied.take_last_turn_llm_failure().is_none());
        let trace = data_probe.traces.lock().unwrap().remove("a").unwrap();
        assert!(!trace.search_visible);
        assert_data_trace("a", false, trace, &count);
    }

    {
        let empty_pool = ProviderPool::from_entries(Vec::new());
        let mut unavailable = Box::pin(fixture.build(&host, "a", local, &empty_pool)).await?;
        assert!(Arc::ptr_eq(unavailable.provider_pool(), &empty_pool));
        assert!(unavailable.take_last_turn_llm_failure().is_none());
        let response =
            Box::pin(unavailable.process_message(message("c2-no-provider", "C2 provider check")))
                .await?;
        let failure = unavailable
            .take_last_turn_llm_failure()
            .expect("an empty provider pool must fail during the real turn, after build succeeds");
        assert!(
            failure.contains("ProviderPool: no healthy providers"),
            "{failure}"
        );
        assert!(response.contains("no healthy providers"), "{response}");
        assert!(unavailable.take_last_turn_llm_failure().is_none());
    }
    Ok(())
}

#[tokio::test]
async fn empty_host_only_preserves_chat_and_named_persistence() -> anyhow::Result<()> {
    empty_only_preserves_chat_and_named_persistence("host").await
}

#[tokio::test]
async fn empty_defaults_only_preserves_chat_and_named_persistence() -> anyhow::Result<()> {
    empty_only_preserves_chat_and_named_persistence("defaults").await
}

#[tokio::test]
async fn empty_local_only_preserves_chat_and_named_persistence() -> anyhow::Result<()> {
    empty_only_preserves_chat_and_named_persistence("local").await
}

#[test]
fn host_builtin_catalog_needs_no_provider_and_ignores_agent_defaults() -> anyhow::Result<()> {
    let all = Selection::default();
    let empty = Selection {
        only: Some(&[]),
        ..Default::default()
    };
    for (root, defaults, data_available) in
        [(all, all, true), (empty, all, false), (all, empty, true)]
    {
        let host = HostPluginPlan::compile(root, defaults)?;
        let catalog = configured_host_builtin_catalog(&host)?.build();
        assert_eq!(catalog.get(DATA).is_some(), data_available);
        assert_eq!(catalog.is_excluded_builtin(DATA), !data_available);
        assert_eq!(catalog.get("read_file").is_some(), root.only.is_none());
        assert_eq!(catalog.get(SEARCH).is_some(), root.only.is_none());
    }
    Ok(())
}

#[derive(Default)]
struct DataExecutions(AtomicUsize);

#[async_trait::async_trait]
impl AgentEventListener for DataExecutions {
    fn spec(&self) -> ListenerSpec {
        ListenerSpec::new("c2-selection-data-executions")
    }

    async fn handle(
        &self,
        _ctx: &AgentEventContext,
        event: &mut AgentEvent,
    ) -> blockcell_core::Result<EventDecision> {
        if matches!(event, AgentEvent::ToolPostExecute { tool_name, .. } if tool_name.as_str() == DATA)
        {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
        Ok(EventDecision::Continue)
    }
}

#[derive(Default)]
struct DataTrace {
    visible: bool,
    search_visible: bool,
    search: Option<Value>,
    result: Option<Value>,
}

fn assert_data_trace(agent: &str, allowed: bool, trace: DataTrace, count: &DataExecutions) {
    assert_eq!(
        count.0.load(Ordering::SeqCst),
        usize::from(allowed),
        "agent={agent}, allowed={allowed}"
    );
    assert_eq!(trace.visible, allowed, "agent={agent}");
    let search = trace.search.expect("missing search response");
    if trace.search_visible {
        assert_eq!(search["query"], DATA);
        let matches = search["matches"]
            .as_array()
            .expect("missing search matches");
        assert_eq!(
            matches.iter().any(|entry| entry["name"] == DATA),
            allowed,
            "{search}"
        );
    } else {
        assert_eq!(search["tool"], SEARCH, "{search}");
        assert!(
            search["error"]
                .as_str()
                .is_some_and(|error| error.contains("not available")),
            "{search}"
        );
    }
    let result = trace.result.expect("missing data response");
    if allowed {
        assert_eq!(result["data"], json!([{"agent": agent}]), "{result}");
        assert_eq!(result["filtered_rows"], 1, "{result}");
    } else {
        assert_eq!(result["tool"], DATA, "{result}");
        assert!(
            result["error"]
                .as_str()
                .is_some_and(|error| error.contains("not available")),
            "{result}"
        );
        assert!(
            result.get("data").is_none() && result.get("filtered_rows").is_none(),
            "{result}"
        );
    }
}

struct DataProbe {
    first_requests: Barrier,
    traces: Mutex<HashMap<String, DataTrace>>,
}

#[async_trait::async_trait]
impl Provider for DataProbe {
    async fn chat(
        &self,
        messages: &[ChatMessage],
        tools: &[Value],
    ) -> blockcell_core::Result<LLMResponse> {
        let agent = current_agent_context().unwrap().agent_id;
        let id = |name: &str| format!("c2-{agent}-{name}");
        let call = |name: &str, arguments| ToolCallRequest {
            id: id(name),
            name: name.into(),
            arguments,
            thought_signature: None,
        };
        if !messages.iter().any(|entry| entry.role == "tool") {
            let trace = DataTrace {
                search_visible: tools.iter().any(|tool| tool["function"]["name"] == SEARCH),
                visible: tools.iter().any(|tool| tool["function"]["name"] == DATA),
                ..Default::default()
            };
            assert!(self
                .traces
                .lock()
                .unwrap()
                .insert(agent.clone(), trace)
                .is_none());
            tokio::time::timeout(Duration::from_secs(10), self.first_requests.wait())
                .await
                .expect("both named agents must reach the real model request");
            return Ok(LLMResponse {
                tool_calls: vec![call(SEARCH, json!({"query": DATA}))],
                finish_reason: "tool_calls".into(),
                ..Default::default()
            });
        }
        let result_for = |name: &str| -> Value {
            let reply = messages
                .iter()
                .find(|entry| {
                    entry.role == "tool" && entry.tool_call_id.as_ref() == Some(&id(name))
                })
                .expect("missing real tool response");
            assert_eq!(reply.name.as_deref(), Some(name));
            serde_json::from_str(
                reply
                    .content
                    .as_str()
                    .expect("tool reply must be JSON text"),
            )
            .expect("invalid tool response JSON")
        };
        let mut traces = self.traces.lock().unwrap();
        let trace = traces.get_mut(&agent).unwrap();
        if trace.search.is_none() {
            trace.search = Some(result_for(SEARCH));
            Ok(LLMResponse {
                tool_calls: vec![call(
                    DATA,
                    json!({"action": "query", "data": [{"agent": agent}]}),
                )],
                finish_reason: "tool_calls".into(),
                ..Default::default()
            })
        } else {
            assert!(trace.result.replace(result_for(DATA)).is_none());
            Ok(LLMResponse {
                content: Some("C2 selection complete.".into()),
                finish_reason: "stop".into(),
                ..Default::default()
            })
        }
    }
}

#[tokio::test]
async fn swapping_a_b_data_exclusion_swaps_search_denial_and_execution_counts() -> anyhow::Result<()>
{
    for (disabled, order) in [
        ("b", ["a", "b"]),
        ("a", ["a", "b"]),
        ("b", ["b", "a"]),
        ("a", ["b", "a"]),
    ] {
        let fixture = Fixture::new().await?;
        let host = HostPluginPlan::all_compiled()?;
        let probe = Arc::new(DataProbe {
            first_requests: Barrier::new(2),
            traces: Mutex::default(),
        });
        let pool =
            ProviderPool::from_single_provider("fixture/selection", "fixture", probe.clone());
        let selection = |agent| Selection {
            exclude: if agent == disabled {
                &["tools.data"]
            } else {
                &[]
            },
            ..Default::default()
        };
        let mut first = fixture
            .build(&host, order[0], selection(order[0]), &pool)
            .await?;
        let mut second = fixture
            .build(&host, order[1], selection(order[1]), &pool)
            .await?;
        let counts = [
            Arc::new(DataExecutions::default()),
            Arc::new(DataExecutions::default()),
        ];
        first.event_bus().register(counts[0].clone());
        second.event_bus().register(counts[1].clone());
        let inbound = message("c2-shared-chat", "Query this sample using data_process.");
        let (first_response, second_response) = tokio::try_join!(
            first.process_message(inbound.clone()),
            second.process_message(inbound)
        )?;
        assert_eq!(first_response, "C2 selection complete.");
        assert_eq!(second_response, "C2 selection complete.");
        assert!(first.take_last_turn_llm_failure().is_none());
        assert!(second.take_last_turn_llm_failure().is_none());
        let mut traces = probe.traces.lock().unwrap();
        for (agent, count) in order.into_iter().zip(counts) {
            let trace = traces.remove(agent).expect("missing model trace");
            assert!(trace.search_visible);
            assert_data_trace(agent, agent != disabled, trace, &count);
        }
        assert!(traces.is_empty());
    }
    Ok(())
}
