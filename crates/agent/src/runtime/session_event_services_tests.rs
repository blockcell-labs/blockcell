//! Host session event backend contracts exercised with real JSONL and tools.

use super::services::AgentServices;
use super::{persist_session_key_for, AgentRuntime};
use crate::steering::SteeringChannel;
use blockcell_core::types::{ChatMessage, LLMResponse, ToolCallRequest};
use blockcell_core::{Config, InboundMessage, Paths, Result};
use blockcell_learning::ghost_learning::GhostEpisodeSnapshot;
use blockcell_model_api::{Provider, ProviderPool};
use blockcell_runtime_api::session_event::{
    NewSessionEvent, SessionEvent, SessionEventKind, SessionEventLog, SessionEventLogHandle,
    SessionEventReader, SessionEventWriter,
};
use blockcell_storage::{GhostLedger, JsonlSessionEventLog};
use blockcell_tools::ToolRegistry;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use tempfile::TempDir;

const CALL_ID: &str = "session-port-read";
const CONTENT: &str = "real session event tool content";
const ANSWER: &str = "session event model completed";

struct Model {
    path: std::path::PathBuf,
    calls: Mutex<Vec<Vec<ChatMessage>>>,
}

#[async_trait::async_trait]
impl Provider for Model {
    async fn chat(&self, messages: &[ChatMessage], _: &[Value]) -> Result<LLMResponse> {
        self.calls.lock().unwrap().push(messages.to_vec());
        let finished = messages.iter().any(|message| {
            message.role == "tool" && message.tool_call_id.as_deref() == Some(CALL_ID)
        });
        Ok(LLMResponse {
            content: finished.then(|| ANSWER.into()),
            reasoning_content: None,
            tool_calls: if finished {
                vec![]
            } else {
                vec![ToolCallRequest {
                    id: CALL_ID.into(),
                    name: "read_file".into(),
                    arguments: json!({"path":self.path}),
                    thought_signature: None,
                }]
            },
            finish_reason: if finished { "stop" } else { "tool_calls" }.into(),
            usage: json!({"input_tokens":10,"output_tokens":5}),
        })
    }
}

// Delegate all operations to the real backend; only observe which sessions are read.
struct ObservedLog {
    local: JsonlSessionEventLog,
    reads: Arc<Mutex<Vec<String>>>,
    writes: Arc<AtomicUsize>,
}

impl SessionEventReader for ObservedLog {
    fn read(&self, session: &str) -> Result<Vec<SessionEvent>> {
        self.reads.lock().unwrap().push(session.into());
        self.local.read(session)
    }
}

impl SessionEventWriter for ObservedLog {
    fn append(&self, session: &str, event: NewSessionEvent) -> Result<SessionEvent> {
        self.writes.fetch_add(1, Ordering::SeqCst);
        self.local.append(session, event)
    }
}

impl SessionEventLog for ObservedLog {}

struct Fixture {
    _root: TempDir,
    _events_root: TempDir,
    paths: Paths,
    event_paths: Paths,
    runtime: AgentRuntime,
    model: Arc<Model>,
    factory_calls: Arc<AtomicUsize>,
    reads: Arc<Mutex<Vec<String>>>,
    writes: Arc<AtomicUsize>,
}

fn fixture_root() -> TempDir {
    #[cfg(target_os = "macos")]
    {
        TempDir::new_in("/tmp").unwrap()
    }
    #[cfg(not(target_os = "macos"))]
    {
        TempDir::new().unwrap()
    }
}

impl Fixture {
    fn new() -> Self {
        let root = fixture_root();
        let events_root = fixture_root();
        let paths = Paths::with_base(root.path().canonicalize().unwrap());
        let event_paths = Paths::with_base(events_root.path().canonicalize().unwrap());
        paths.ensure_dirs().unwrap();
        event_paths.ensure_dirs().unwrap();
        std::fs::create_dir_all(paths.workspace()).unwrap();
        let path = paths.workspace().join("session-port.txt");
        std::fs::write(&path, CONTENT).unwrap();
        let model = Arc::new(Model {
            path,
            calls: Mutex::new(vec![]),
        });
        let factory_calls = Arc::new(AtomicUsize::new(0));
        let reads = Arc::new(Mutex::new(vec![]));
        let writes = Arc::new(AtomicUsize::new(0));
        let handle: SessionEventLogHandle = Arc::new(ObservedLog {
            local: JsonlSessionEventLog::new(event_paths.clone()),
            reads: reads.clone(),
            writes: writes.clone(),
        });
        let created = factory_calls.clone();
        let logical_root = paths.base.clone();
        let services = AgentServices::local_filesystem().with_session_event_log_factory(Arc::new(
            move |paths| {
                assert_eq!(paths.base, logical_root);
                created.fetch_add(1, Ordering::SeqCst);
                handle.clone()
            },
        ));
        let mut config = Config::default();
        config.agents.defaults.model = "test/mock".into();
        config.agents.defaults.provider = Some("test".into());
        config.agents.ghost.learning.capture_enabled = Some(true);
        config.agents.ghost.learning.turn_review_interval = 1;
        config.security.path_access.policy_file = paths.path_access_file().display().to_string();
        let pool = ProviderPool::from_single_provider("test/mock", "test", model.clone());
        let mut tools = ToolRegistry::new();
        tools.register(Arc::new(blockcell_tools::fs::ReadFileTool::default()));
        let mut runtime =
            AgentRuntime::with_services(config, paths.clone(), pool, tools, services).unwrap();
        assert_ne!(
            blockcell_core::path_policy::PathPolicy::load(&paths.path_access_file()).evaluate(
                &model.path.canonicalize().unwrap(),
                blockcell_core::path_policy::PathOp::Read,
            ),
            blockcell_core::path_policy::PolicyAction::Deny,
            "fixture file must not be denied by the default policy",
        );
        assert!(
            runtime.is_path_safe(&model.path),
            "fixture target must be workspace-safe"
        );
        runtime.set_agent_id(Some("default".into()));
        runtime.set_background_tasks_enabled(false);
        Self {
            _root: root,
            _events_root: events_root,
            paths,
            event_paths,
            runtime,
            model,
            factory_calls,
            reads,
            writes,
        }
    }

    fn events(&self, key: &str) -> Vec<SessionEvent> {
        JsonlSessionEventLog::new(self.event_paths.clone())
            .read(key)
            .unwrap()
    }

    fn assert_injected_only(&self, key: &str) {
        assert_eq!(
            self.factory_calls.load(Ordering::SeqCst),
            1,
            "one backend per runtime family"
        );
        assert!(
            !self.paths.session_events_file(key).exists(),
            "event writes must not bypass the injected backend"
        );
    }

    fn assert_tool_turn(&self, key: &str) {
        let events = self.events(key);
        assert!(
            !events.is_empty(),
            "the injected root must contain the real turn"
        );
        assert_eq!(events[0].kind, SessionEventKind::SessionStart);
        assert_eq!(events.last().unwrap().kind, SessionEventKind::TurnEnd);
        assert!(events.iter().all(|event| event.session_id == key));
        assert!(events
            .iter()
            .all(|event| event.turn_id.is_some() && event.turn_id == events[0].turn_id));
        assert!(events.windows(2).all(|pair| pair[1].seq == pair[0].seq + 1));
        for kind in [
            SessionEventKind::ModelRequest,
            SessionEventKind::ModelResponse,
        ] {
            assert_eq!(events.iter().filter(|event| event.kind == kind).count(), 2);
        }
        let calls: Vec<_> = events
            .iter()
            .filter(|event| event.kind == SessionEventKind::ToolCall)
            .collect();
        let results: Vec<_> = events
            .iter()
            .filter(|event| event.kind == SessionEventKind::ToolResult)
            .collect();
        assert_eq!((calls.len(), results.len()), (1, 1));
        assert_eq!(calls[0].payload["call_id"], CALL_ID);
        assert_eq!(results[0].payload["call_id"], CALL_ID);
        assert_eq!(results[0].payload["outcome"], "succeeded");
        assert!(results[0].payload["result"].to_string().contains(CONTENT));
        assert_eq!(self.writes.load(Ordering::SeqCst), events.len());
        self.assert_injected_only(key);
    }
}

fn message(chat: &str) -> InboundMessage {
    InboundMessage {
        channel: "cli".into(),
        account_id: None,
        sender_id: "fixture".into(),
        chat_id: chat.into(),
        content: "Read the requested file then report the result.".into(),
        media: vec![],
        metadata: Value::Null,
        timestamp_ms: 0,
    }
}

#[tokio::test]
async fn web_approval_timeout_is_paired_and_does_not_grant_access() {
    let mut fixture = Fixture::new();
    let mut msg = message("trace-approval");
    msg.channel = "ws".into();
    fixture.runtime.turn.id = Some("approval-test".into());
    fixture.runtime.begin_step();
    let (_sender, receiver) = tokio::sync::oneshot::channel();
    let outcome = fixture
        .runtime
        .observe_confirmation(
            &msg,
            "shell",
            "path",
            std::time::Duration::from_millis(5),
            receiver,
        )
        .await;
    assert!(outcome.is_err());
    let events = fixture.events(&msg.session_key());
    assert_eq!(events.len(), 2);
    assert_eq!(events[0].payload["phase"], "approval_start");
    assert_eq!(events[1].payload["decision"], "timeout");
    assert_eq!(
        events[0].payload["approval_id"],
        events[1].payload["approval_id"]
    );
    assert!(events[1].payload["duration_ms"].as_u64().unwrap() >= 5);
}

#[tokio::test]
async fn web_requests_record_context_sizes_without_prompt_text() {
    let mut fixture = Fixture::new();
    let mut msg = message("context-sizes");
    msg.channel = "ws".into();
    let key = persist_session_key_for(&msg);
    assert_eq!(fixture.runtime.process_message(msg).await.unwrap(), ANSWER);
    let events = fixture.events(&key);
    let attempts: Vec<_> = events
        .iter()
        .filter(|event| event.payload["phase"] == "attempt_end")
        .collect();
    assert_eq!(attempts.len(), 2);
    assert_eq!(attempts[0].step, Some(1));
    assert!(attempts
        .iter()
        .all(|event| event.payload["duration_ms"].is_number()));
    for event in events
        .iter()
        .filter(|event| event.kind == SessionEventKind::ModelRequest)
    {
        assert!(event.payload["fingerprints"]["tools"].is_string());
        assert!(!event.payload.to_string().contains(CONTENT));
    }
    let sizes: Vec<_> = events
        .iter()
        .filter(|event| event.kind == SessionEventKind::ModelRequest)
        .map(|event| &event.payload["context"])
        .collect();
    assert_eq!(sizes.len(), 2);
    assert_eq!(sizes[0]["tool_results"], 0);
    for field in [
        "system",
        "user",
        "assistant",
        "tools",
        "tool_results",
        "window",
    ] {
        assert!(sizes[1][field].as_u64().unwrap() > 0, "{field}");
    }
    assert!(!sizes[1].to_string().contains(CONTENT));
}

#[tokio::test]
async fn model_and_tool_events_use_host_session_event_backend() {
    let mut fixture = Fixture::new();
    let msg = message("session-port-model");
    let key = persist_session_key_for(&msg);
    assert_eq!(fixture.runtime.process_message(msg).await.unwrap(), ANSWER);
    let calls = fixture.model.calls.lock().unwrap();
    assert_eq!(calls.len(), 2);
    let tool_result = calls[1]
        .iter()
        .find(|message| message.tool_call_id.as_deref() == Some(CALL_ID))
        .expect("the second model call must receive the tool result");
    assert!(
        tool_result.content.to_string().contains(CONTENT),
        "expected real file content, got tool message: {tool_result:?}"
    );
    drop(calls);
    fixture.assert_tool_turn(&key);
}

#[tokio::test]
async fn message_fork_shares_event_backend_without_reconstructing_or_duplicate_recording() {
    let fixture = Fixture::new();
    let (steering, sender) = SteeringChannel::new(4);
    let mut fork = fixture.runtime.fork_for_message_task(
        steering,
        sender,
        fixture.runtime.abort_token.child(),
    );
    let msg = message("session-port-child");
    let key = persist_session_key_for(&msg);
    assert_eq!(fork.process_message(msg).await.unwrap(), ANSWER);
    fixture.assert_tool_turn(&key);
    assert!(Arc::ptr_eq(
        &fixture.runtime.session_event_log,
        &fork.session_event_log
    ));
    assert!(fixture
        .events(&persist_session_key_for(&message("session-port-parent")))
        .is_empty());
}

#[tokio::test]
async fn injected_event_write_failure_preserves_model_tool_result() {
    let mut fixture = Fixture::new();
    std::fs::create_dir_all(fixture.event_paths.session_events_dir()).unwrap();
    std::fs::remove_dir(fixture.event_paths.session_events_dir()).unwrap();
    std::fs::write(fixture.event_paths.session_events_dir(), "not a directory").unwrap();
    let msg = message("session-port-write-failure");
    let key = persist_session_key_for(&msg);
    assert_eq!(fixture.runtime.process_message(msg).await.unwrap(), ANSWER);
    assert_eq!(fixture.model.calls.lock().unwrap().len(), 2);
    assert!(
        fixture.writes.load(Ordering::SeqCst) > 0,
        "real failing backend must have been attempted"
    );
    assert_eq!(
        std::fs::read_to_string(fixture.event_paths.session_events_dir()).unwrap(),
        "not a directory"
    );
    fixture.assert_injected_only(&key);
}

fn capture(fixture: &mut Fixture, msg: &InboundMessage) -> GhostEpisodeSnapshot {
    fixture.runtime.set_background_tasks_enabled(true);
    fixture.runtime.turn.id = Some("injected-read-turn".into());
    let id = fixture
        .runtime
        .capture_turn_end_learning_boundary(
            msg,
            &[ChatMessage::user("read fixture")],
            "useful result",
            &HashMap::from([("read_file".into(), 2)]),
            true,
        )
        .unwrap()
        .expect("review interval one captures the boundary");
    let record = GhostLedger::open(&fixture.paths.ghost_ledger_db())
        .unwrap()
        .get_episode(&id)
        .unwrap()
        .unwrap();
    serde_json::from_value(record.metadata).unwrap()
}

#[test]
fn learning_reads_turn_facts_from_injected_session_event_backend() {
    let mut fixture = Fixture::new();
    let msg = message("session-port-learning");
    let key = persist_session_key_for(&msg);
    JsonlSessionEventLog::new(fixture.event_paths.clone())
        .append(
            &key,
            NewSessionEvent {
                turn_id: Some("injected-read-turn".into()),
                step: Some(1),
                kind: SessionEventKind::MemoryWrite,
                payload: json!({"tool":"memory_write","call_id":"seed"}),
            },
        )
        .unwrap();
    let snapshot = capture(&mut fixture, &msg);
    assert_eq!(
        snapshot.memory_write_count, 1,
        "learning must use injected event facts instead of fallback counters"
    );
    assert_eq!(snapshot.tool_call_count, 0);
    assert_eq!(snapshot.turn_facts.unwrap().memory_writes, 1);
    assert_eq!(*fixture.reads.lock().unwrap(), vec![key.clone()]);
    fixture.assert_injected_only(&key);
}

#[test]
fn injected_event_read_failure_preserves_learning_counter_fallback() {
    let mut fixture = Fixture::new();
    let msg = message("session-port-read-failure");
    let key = persist_session_key_for(&msg);
    std::fs::create_dir_all(fixture.event_paths.session_events_file(&key)).unwrap();
    let snapshot = capture(&mut fixture, &msg);
    assert_eq!(snapshot.tool_call_count, 2);
    assert!(snapshot.turn_facts.is_none());
    assert_eq!(
        *fixture.reads.lock().unwrap(),
        vec![key.clone()],
        "learning must attempt the injected reader even when it fails"
    );
    fixture.assert_injected_only(&key);
}
