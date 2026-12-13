use super::dispatch_runtime_inbound;
use crate::commands::agent_catalog::ToolExecution;
use crate::commands::runtime_builder::RuntimeBuilder;
use crate::commands::runtime_jobs::heartbeat::HeartbeatService;
use anyhow::Context;
use blockcell_core::config::AgentProfileConfig;
use blockcell_core::types::{ChatMessage, LLMResponse};
use blockcell_core::{current_agent_context, AgentIdentity, AgentRole, Config, Paths};
use blockcell_providers::{Provider, ProviderPool};
use blockcell_storage::{JsonlSessionEventLog, SessionEventKind, SessionEventReader};
use blockcell_tools::sandbox::native_sandbox_available;
use serde_json::Value;
use std::{collections::HashMap, sync::Arc, time::Duration};
use tokio::sync::{broadcast, mpsc};

#[derive(Debug)]
struct Request {
    identity: AgentIdentity,
    messages: Vec<ChatMessage>,
    names: Vec<String>,
}

struct FirstRequestProvider(mpsc::Sender<Request>);

#[async_trait::async_trait]
impl Provider for FirstRequestProvider {
    async fn chat(
        &self,
        messages: &[ChatMessage],
        tools: &[Value],
    ) -> blockcell_core::Result<LLMResponse> {
        self.0
            .try_send(Request {
                identity: current_agent_context().expect("model call outside an agent turn"),
                messages: messages.to_vec(),
                names: tools
                    .iter()
                    .map(|schema| {
                        schema["function"]["name"]
                            .as_str()
                            .expect("unnamed tool")
                            .to_owned()
                    })
                    .collect(),
            })
            .expect("unexpected extra model request");
        Ok(LLMResponse {
            content: Some("HEARTBEAT_OK".into()),
            reasoning_content: None,
            tool_calls: vec![],
            finish_reason: "stop".into(),
            usage: Value::Null,
        })
    }
}

#[tokio::test]
async fn heartbeat_first_request_in_default_runtime() -> anyhow::Result<()> {
    tokio::time::timeout(Duration::from_secs(60), trace_first_request())
        .await
        .context("heartbeat runtime did not finish setup and shutdown")??;
    Ok(())
}

async fn trace_first_request() -> anyhow::Result<()> {
    let directory = tempfile::tempdir()?;
    let root = Paths::with_base(directory.path().to_owned());
    let paths = root.for_agent("default");
    paths.ensure_dirs()?;
    std::fs::create_dir_all(paths.managed_builtin_skills_dir())?;
    std::fs::write(root.heartbeat_md(), "Check the fixture queue")?;

    let mut config = Config::default();
    config.security.path_access.policy_file = paths.path_access_file().display().to_string();
    config.tools.web.search.api_key = "offline-fixture".into();
    config.tools.exec.sandbox_policy = Some("workspace-write".into());
    config.agents.defaults.model = "fixture/heartbeat".into();
    config.agents.defaults.provider = Some("fixture".into());
    config.agents.list.push(AgentProfileConfig {
        id: "support".into(),
        enabled: true,
        model: Some("fixture/support".into()),
        ..Default::default()
    });
    config.agents.ghost.learning.enabled = false;
    let default_config = config.config_for_agent("default").unwrap();
    let (capture_tx, mut capture_rx) = mpsc::channel(1);
    let pool = ProviderPool::from_single_provider(
        default_config.agents.defaults.model.clone(),
        "fixture",
        Arc::new(FirstRequestProvider(capture_tx)),
    );
    let plan = crate::commands::agent_catalog::configured_agent_plan(&config, "default")?;
    let manager = ToolExecution::Agent(&plan).load_mcp(&root).await?;
    let mut runtime = RuntimeBuilder::Gateway
        .build(&plan, &default_config, &paths, &pool, &manager)
        .await?;
    runtime.set_background_tasks_enabled(false);
    runtime.set_agent_id(Some("default".into()));
    runtime.init_runtime_handle();
    let (outbound_tx, mut outbound_rx) = mpsc::channel(4);
    runtime.set_outbound(outbound_tx);

    let (shutdown, _) = broadcast::channel(1);
    let (tick_tx, mut tick_rx) = mpsc::channel(1);
    let heartbeat =
        Arc::new(HeartbeatService::new(root, tick_tx).with_interval(Duration::from_millis(10)));
    let tick = tokio::select! {
        _ = heartbeat.run_loop(shutdown.subscribe()) => panic!("heartbeat stopped before first tick"),
        tick = tokio::time::timeout(Duration::from_secs(5), tick_rx.recv()) => {
            tick.context("heartbeat timer did not send its first tick")?.expect("heartbeat closed before first tick")
        },
    };
    assert_eq!(
        (&*tick.channel, &*tick.chat_id, &*tick.sender_id),
        ("heartbeat", "heartbeat", "heartbeat")
    );
    assert!(tick.account_id.is_none() && tick.metadata.is_null());
    assert!(tick.content.contains("Read HEARTBEAT.md") && tick.content.contains("HEARTBEAT_OK"));
    let prompt = tick.content.clone();
    let session_id = tick.session_key();
    assert_eq!(session_id, "heartbeat:heartbeat");

    let (inbound_tx, inbound_rx) = mpsc::channel(1);
    let (agent_tx, agent_rx) = mpsc::channel(1);
    let (support_tx, mut support_rx) = mpsc::channel(1);
    inbound_tx.send(tick).await?;
    let (_, _, request) = tokio::join!(
        dispatch_runtime_inbound(
            config,
            HashMap::from([("default".into(), agent_tx), ("support".into(), support_tx)]),
            inbound_rx,
            shutdown.subscribe()
        ),
        runtime.run_loop(agent_rx, Some(shutdown.subscribe())),
        async {
            let request = tokio::time::timeout(Duration::from_secs(30), capture_rx.recv())
                .await
                .expect("dispatched heartbeat did not reach provider")
                .expect("provider closed");
            let reply = tokio::time::timeout(Duration::from_secs(10), outbound_rx.recv())
                .await
                .expect("provider replied but runtime did not deliver response")
                .expect("outbound closed");
            assert_eq!(reply.content, "HEARTBEAT_OK");
            assert_eq!(
                (reply.channel.as_str(), reply.chat_id.as_str()),
                ("heartbeat", "heartbeat")
            );
            assert!(reply.account_id.is_none());
            shutdown.send(()).unwrap();
            request
        },
    );
    assert!(support_rx.recv().await.is_none());
    assert!(
        capture_rx.try_recv().is_err(),
        "unexpected second provider call"
    );
    assert_eq!(request.identity.agent_id, "default");
    assert_eq!(request.identity.role, AgentRole::Lead);
    assert!(request.messages.iter().any(|message| message.role == "user"
        && message
            .content
            .as_str()
            .is_some_and(|text| text.contains(&prompt))));
    assert!(!request
        .messages
        .iter()
        .any(|message| matches!(message.role.as_str(), "assistant" | "tool")));

    let events = JsonlSessionEventLog::new(paths).read(&session_id)?;
    let event = |kind| {
        events
            .iter()
            .find(|event| event.kind == kind)
            .expect("missing heartbeat event")
    };
    let user = event(SessionEventKind::UserMessage);
    let model = event(SessionEventKind::ModelRequest);
    assert_eq!(user.payload["content"], prompt);
    assert!(user.seq < model.seq && user.turn_id.is_some());
    assert_eq!(user.turn_id, model.turn_id);
    assert_eq!(model.step, Some(1));
    assert_eq!(model.payload["tool_count"], request.names.len());
    let response = event(SessionEventKind::ModelResponse);
    assert!(model.seq < response.seq);
    assert_eq!(response.turn_id, model.turn_id);
    assert_eq!(response.payload["model"], "fixture/heartbeat");
    assert_eq!(response.payload["provider"], "fixture");

    let mut expected = vec![
        "edit_file",
        "file_ops",
        "glob",
        "grep",
        "list_dir",
        "list_skills",
        "read_file",
        "shell_close",
        "shell_input",
        "shell_poll",
        "shell_run",
        "skill_view",
        "tool_search",
        "web_fetch",
        "web_search",
        "write_file",
    ];
    if !native_sandbox_available() {
        expected.push("exec");
    }
    expected.sort_unstable();
    let mut names = request.names;
    names.sort_unstable();
    assert_eq!(names, expected, "first heartbeat provider tools");
    Ok(())
}
