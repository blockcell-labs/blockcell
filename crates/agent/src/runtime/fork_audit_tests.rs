//! Batch 33 RED fixtures: real in-process fork/typed loops, scripted model,
//! real local tools and JSONL audit sinks in a separate temporary root.
//! Session event logs intentionally retain the original runtime root.

use super::services::AgentServices;
use super::subagent_provider::InProcessSubagentProvider;
use super::{persist_session_key_for, AgentRuntime};
use crate::context::ContextBuilder;
use blockcell_core::types::{ChatMessage, LLMResponse, ToolCallRequest};
use blockcell_core::{Config, InboundMessage, Paths};
use blockcell_model_api::{Provider, ProviderPool};
use blockcell_runtime_api::audit::{AuditEvent, AuditSinkHandle};
use blockcell_runtime_api::session::SessionStoreHandle;
use blockcell_runtime_api::subagent::{
    SubagentKind, SubagentPermissions, SubagentProvider, SubagentRequest,
};
use blockcell_skills::SkillManager;
use blockcell_storage::{AuditLogger, AuditRecord, SessionStore};
use blockcell_tools::BuiltinToolCatalog;
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};
use tempfile::TempDir;
use tokio::time::{timeout, Duration};

const CALL_ID: &str = "fork-audit-call";
const MARKER: &str = "fork audit real file content";
const COMPLETE: &str = "fork audit model completed";

struct ScriptedProvider {
    unavailable_once: std::sync::atomic::AtomicBool,
    tool: &'static str,
    arguments: Value,
    calls: Mutex<Vec<Vec<ChatMessage>>>,
}

#[async_trait::async_trait]
impl Provider for ScriptedProvider {
    async fn chat(
        &self,
        messages: &[ChatMessage],
        _: &[Value],
    ) -> blockcell_core::Result<LLMResponse> {
        // Let two spawned calls overlap without keeping any mutex across await.
        tokio::task::yield_now().await;
        self.calls.lock().unwrap().push(messages.to_vec());
        if self
            .unavailable_once
            .swap(false, std::sync::atomic::Ordering::SeqCst)
        {
            return Err(blockcell_core::Error::Provider(
                "HTTP_STATUS=503 overloaded (retry_after=0)".into(),
            ));
        }
        let finished = messages.iter().any(|message| {
            message.role == "tool" && message.tool_call_id.as_deref() == Some(CALL_ID)
        });
        Ok(LLMResponse {
            content: finished.then(|| COMPLETE.into()),
            reasoning_content: None,
            tool_calls: if finished {
                vec![]
            } else {
                vec![ToolCallRequest {
                    id: CALL_ID.into(),
                    name: self.tool.into(),
                    arguments: self.arguments.clone(),
                    thought_signature: None,
                }]
            },
            finish_reason: if finished { "stop" } else { "tool_calls" }.into(),
            usage: json!({"input_tokens":40,"output_tokens":5}),
        })
    }
}

struct Fixture {
    _root: TempDir,
    _audit_root: TempDir,
    paths: Paths,
    audit_paths: Paths,
    runtime: AgentRuntime,
    model: Arc<ScriptedProvider>,
    sinks: Arc<Mutex<Vec<AuditSinkHandle>>>,
    target: std::path::PathBuf,
}

impl Fixture {
    fn new(deny_write: bool, max_tokens: u64) -> Self {
        Self::with_event_log(deny_write, max_tokens, false)
    }

    fn with_event_log(deny_write: bool, max_tokens: u64, inject_events: bool) -> Self {
        let root = TempDir::new().unwrap();
        let audit_root = TempDir::new().unwrap();
        let paths = Paths::with_base(root.path().to_path_buf());
        let audit_paths = Paths::with_base(audit_root.path().to_path_buf());
        paths.ensure_dirs().unwrap();
        audit_paths.ensure_dirs().unwrap();
        std::fs::create_dir_all(paths.workspace()).unwrap();
        let target = paths.workspace().join(if deny_write {
            "denied.txt"
        } else {
            "marker.txt"
        });
        if !deny_write {
            std::fs::write(&target, MARKER).unwrap();
        }
        let model = Arc::new(ScriptedProvider {
            unavailable_once: false.into(),
            tool: if deny_write {
                "write_file"
            } else {
                "read_file"
            },
            arguments: if deny_write {
                json!({"file_path":target,"content":"must never be written"})
            } else {
                json!({"file_path":target})
            },
            calls: Mutex::new(vec![]),
        });
        let sinks = Arc::new(Mutex::new(Vec::new()));
        let created = sinks.clone();
        let injected = audit_paths.clone();
        let expected = paths.base.clone();
        let mut services = AgentServices::new(
            Arc::new(|paths| -> SessionStoreHandle { Arc::new(SessionStore::new(paths.clone())) }),
            Arc::new(move |paths| -> AuditSinkHandle {
                assert_eq!(
                    paths.base, expected,
                    "factory receives logical runtime paths"
                );
                let sink: AuditSinkHandle =
                    Arc::new(Mutex::new(Box::new(AuditLogger::new(injected.clone()))));
                created.lock().unwrap().push(sink.clone());
                sink
            }),
            Arc::new(|paths, config| {
                Ok(ContextBuilder::with_skill_manager(
                    paths.clone(),
                    config.clone(),
                    SkillManager::new(),
                ))
            }),
            super::services::AgentServiceBackends::local_filesystem(),
        );
        if inject_events {
            let event_paths = audit_paths.clone();
            services = services.with_session_event_log_factory(Arc::new(move |_| {
                Arc::new(blockcell_storage::JsonlSessionEventLog::new(
                    event_paths.clone(),
                ))
            }));
        }
        let mut config = Config::default();
        config.agents.defaults.model = "test/mock".into();
        config.agents.defaults.provider = Some("test".into());
        config.security.path_access.policy_file = paths.path_access_file().display().to_string();
        config.budget.max_tokens_per_session = max_tokens;
        config.budget.max_cost_cents_per_session = 0;
        config.budget.warning_threshold = 0.8;
        let pool = ProviderPool::from_single_provider("test/mock", "test", model.clone());
        let mut runtime = AgentRuntime::with_services(
            config,
            paths.clone(),
            pool,
            BuiltinToolCatalog::from_package_ids(&["tools.filesystem"])
                .unwrap()
                .build(),
            services,
        )
        .unwrap();
        runtime.set_agent_id(Some("default".into()));
        runtime.set_background_tasks_enabled(false);
        Self {
            _root: root,
            _audit_root: audit_root,
            paths,
            audit_paths,
            runtime,
            model,
            sinks,
            target,
        }
    }

    fn provider(&self, session: &str) -> (InProcessSubagentProvider, String) {
        let message = InboundMessage {
            channel: "cli".into(),
            account_id: None,
            sender_id: "fixture".into(),
            chat_id: session.into(),
            content: "audit fixture".into(),
            media: vec![],
            metadata: Value::Null,
            timestamp_ms: 0,
        };
        let key = persist_session_key_for(&message);
        (
            InProcessSubagentProvider::from_runtime(&self.runtime)
                .for_invocation(&self.runtime, &message),
            key,
        )
    }

    fn records(&self) -> Vec<AuditRecord> {
        let mut records = vec![];
        for entry in std::fs::read_dir(self.audit_paths.audit_dir()).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().and_then(|ext| ext.to_str()) == Some("jsonl") {
                for line in std::fs::read_to_string(path).unwrap().lines() {
                    records.push(serde_json::from_str(line).unwrap());
                }
            }
        }
        records
    }

    fn assert_injected_only(&self, expected_sinks: usize) {
        assert!(
            std::fs::read_dir(self.paths.audit_dir())
                .unwrap()
                .next()
                .is_none(),
            "fork/typed audit must not bypass the injected sink and write in the original root"
        );
        let sinks = self.sinks.lock().unwrap();
        assert_eq!(
            sinks.len(),
            expected_sinks,
            "one parent sink plus one fresh sink per invocation"
        );
        for (index, sink) in sinks.iter().enumerate() {
            for other in &sinks[..index] {
                assert!(
                    !Arc::ptr_eq(sink, other),
                    "mutable audit identity must not be shared between invocations"
                );
            }
        }
    }
}

fn request(typed: bool) -> SubagentRequest {
    SubagentRequest {
        kind: if typed {
            SubagentKind::Typed {
                agent_type: "explore".into(),
            }
        } else {
            SubagentKind::Fork
        },
        prompt: "Execute the provided tool once, then report its result.".into(),
        description: Some("injected audit fixture".into()),
        permissions: SubagentPermissions::read_only(),
    }
}

fn assert_identity(record: &AuditRecord, key: &str) {
    assert_eq!(
        record.session_id, key,
        "sink identity must bind to the calling session"
    );
    let event = serde_json::to_value(&record.event).unwrap();
    assert_eq!(event["session_key"], key);
}

#[tokio::test]
async fn recovery_typed_retry_keeps_one_tool_execution() {
    let fixture = Fixture::new(false, 200);
    fixture
        .model
        .unavailable_once
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let (provider, _) = fixture.provider("retry-503");
    let handle = provider.spawn(request(true)).await.unwrap();
    let result = timeout(Duration::from_secs(10), handle.result())
        .await
        .unwrap()
        .unwrap();
    assert!(result.contains(COMPLETE));
    let calls = fixture.model.calls.lock().unwrap();
    assert_eq!(calls.len(), 3);
    assert_eq!(calls[2].iter().filter(|row| row.role == "tool").count(), 1);
}

async fn successful_call(typed: bool, denied: bool) {
    let fixture = Fixture::new(denied, 100);
    let (provider, key) = fixture.provider("audit-success");
    let handle = provider.spawn(request(typed)).await.unwrap();
    let result = timeout(Duration::from_secs(10), handle.result())
        .await
        .unwrap()
        .unwrap();
    assert!(result.contains(COMPLETE), "{result}");
    let calls = fixture.model.calls.lock().unwrap();
    assert_eq!(calls.len(), 2);
    let output = calls[1]
        .iter()
        .find(|message| message.tool_call_id.as_deref() == Some(CALL_ID))
        .unwrap();
    if denied {
        assert!(
            output.content.as_str().unwrap().contains("denied"),
            "{output:?}"
        );
        assert!(!fixture.target.exists(), "denied tool must not write");
    } else {
        assert_eq!(
            output.content,
            json!(MARKER),
            "real read result reaches next model call"
        );
    }
    drop(calls);
    let records = fixture.records();
    assert_eq!(
        records
            .iter()
            .filter(|record| matches!(
                &record.event,
                AuditEvent::ProviderCall {
                    input_tokens: 40,
                    output_tokens: 5,
                    ..
                }
            ))
            .count(),
        2
    );
    assert_eq!(records.iter().filter(|record| matches!(&record.event, AuditEvent::ToolCall { call_id:Some(id), outcome:Some(outcome), .. } if id == CALL_ID && outcome == if denied { "rejected" } else { "succeeded" })).count(), 1);
    assert!(records.iter().any(|record| matches!(&record.event, AuditEvent::BudgetEvent { event_kind, tokens_used:90, .. } if event_kind == "warning")));
    assert_eq!(records.iter().filter(|record| matches!(&record.event, AuditEvent::PermissionDecision { decision, .. } if decision == "Deny")).count(), usize::from(denied));
    for record in &records {
        assert_identity(record, &key);
    }
    assert_eq!(
        fixture
            .runtime
            .budget_tracker_for_session(&key)
            .snapshot()
            .total_tokens_used,
        90
    );
    assert!(
        fixture.paths.session_events_file(&key).exists(),
        "session event log intentionally stays in original root"
    );
    assert!(!fixture.audit_paths.session_events_file(&key).exists());
    fixture.assert_injected_only(2);
}

async fn exhausted_call(typed: bool, already_exhausted: bool) {
    let fixture = Fixture::new(false, 40);
    let (provider, key) = fixture.provider("audit-exhausted");
    if already_exhausted {
        fixture
            .runtime
            .budget_tracker_for_session(&key)
            .record_usage(40, 0, 0);
    }
    let handle = provider.spawn(request(typed)).await.unwrap();
    let error = timeout(Duration::from_secs(10), handle.result())
        .await
        .unwrap()
        .unwrap_err();
    assert!(
        error.to_string().to_lowercase().contains("budget"),
        "{error}"
    );
    assert_eq!(
        fixture.model.calls.lock().unwrap().len(),
        usize::from(!already_exhausted)
    );
    let records = fixture.records();
    assert!(records.iter().any(|record| matches!(&record.event, AuditEvent::BudgetEvent { event_kind, .. } if event_kind == "exhausted")));
    assert_eq!(
        records
            .iter()
            .filter(|record| matches!(&record.event, AuditEvent::ProviderCall { .. }))
            .count(),
        usize::from(!already_exhausted)
    );
    assert!(
        !records
            .iter()
            .any(|record| matches!(&record.event, AuditEvent::ToolCall { .. })),
        "budget gates pending tools"
    );
    for record in &records {
        assert_identity(record, &key);
    }
    assert_eq!(
        fixture
            .runtime
            .budget_tracker_for_session(&key)
            .snapshot()
            .total_tokens_used,
        if already_exhausted { 40 } else { 45 }
    );
    assert_eq!(std::fs::read_to_string(&fixture.target).unwrap(), MARKER);
    fixture.assert_injected_only(2);
}

async fn independent_sessions(typed: bool) {
    let fixture = Fixture::new(false, 100);
    let (provider_a, key_a) = fixture.provider("audit-session-a");
    let (provider_b, key_b) = fixture.provider("audit-session-b");
    let a = provider_a.spawn(request(typed)).await.unwrap();
    let b = provider_b.spawn(request(typed)).await.unwrap();
    let (result_a, result_b) = timeout(Duration::from_secs(10), async {
        tokio::join!(a.result(), b.result())
    })
    .await
    .unwrap();
    assert!(result_a.unwrap().contains(COMPLETE));
    assert!(result_b.unwrap().contains(COMPLETE));
    let records = fixture.records();
    for key in [&key_a, &key_b] {
        let own: Vec<_> = records
            .iter()
            .filter(|record| {
                serde_json::to_value(&record.event).unwrap()["session_key"] == key.as_str()
            })
            .collect();
        assert_eq!(
            own.iter()
                .filter(|record| matches!(&record.event, AuditEvent::ProviderCall { .. }))
                .count(),
            2
        );
        assert_eq!(
            own.iter()
                .filter(|record| matches!(&record.event, AuditEvent::ToolCall { .. }))
                .count(),
            1
        );
        assert!(own
            .iter()
            .any(|record| matches!(&record.event, AuditEvent::BudgetEvent { .. })));
        for record in own {
            assert_identity(record, key);
        }
        assert_eq!(
            fixture
                .runtime
                .budget_tracker_for_session(key)
                .snapshot()
                .total_tokens_used,
            90
        );
    }
    assert_eq!(fixture.model.calls.lock().unwrap().len(), 4);
    fixture.assert_injected_only(3);
}

#[tokio::test]
async fn fork_provider_tool_and_budget_audit_use_injected_root() {
    successful_call(false, false).await;
}
#[tokio::test]
async fn typed_provider_tool_and_budget_audit_use_injected_root() {
    successful_call(true, false).await;
}
#[tokio::test]
async fn fork_permission_denial_audit_uses_injected_root_without_write() {
    successful_call(false, true).await;
}
#[tokio::test]
async fn typed_permission_denial_audit_uses_injected_root_without_write() {
    successful_call(true, true).await;
}
#[tokio::test]
async fn fork_budget_crossing_audit_uses_injected_root_and_gates_tools() {
    exhausted_call(false, false).await;
}
#[tokio::test]
async fn typed_budget_crossing_audit_uses_injected_root_and_gates_tools() {
    exhausted_call(true, false).await;
}
#[tokio::test]
async fn fork_preexhausted_audit_uses_injected_root_without_provider_call() {
    exhausted_call(false, true).await;
}
#[tokio::test]
async fn typed_preexhausted_audit_uses_injected_root_without_provider_call() {
    exhausted_call(true, true).await;
}
#[tokio::test]
async fn fork_calls_have_independent_audit_sinks_and_session_budgets() {
    independent_sessions(false).await;
}
#[tokio::test]
async fn typed_calls_have_independent_audit_sinks_and_session_budgets() {
    independent_sessions(true).await;
}

struct RecordedCompletion(Arc<tokio::sync::Notify>);

#[async_trait::async_trait]
impl crate::runtime_kernel::AgentEventListener for RecordedCompletion {
    fn spec(&self) -> crate::runtime_kernel::ListenerSpec {
        crate::runtime_kernel::ListenerSpec::new("injected-child-event-completion")
            .priority(i32::MAX)
    }

    async fn handle(
        &self,
        _: &crate::runtime_kernel::AgentEventContext,
        event: &mut crate::runtime_kernel::AgentEvent,
    ) -> blockcell_core::Result<crate::runtime_kernel::EventDecision> {
        if matches!(
            event,
            crate::runtime_kernel::AgentEvent::SubagentCompleted { .. }
        ) {
            self.0.notify_one();
        }
        Ok(crate::runtime_kernel::EventDecision::Continue)
    }
}

async fn injected_child_events(typed: bool, denied: bool) {
    use blockcell_runtime_api::session_event::{SessionEventKind, SessionEventReader};
    let fixture = Fixture::with_event_log(denied, 100, true);
    let completed = Arc::new(tokio::sync::Notify::new());
    if typed {
        fixture
            .runtime
            .event_bus()
            .register(Arc::new(RecordedCompletion(completed.clone())));
    }
    let (provider, key) = fixture.provider("child-event-port");
    let handle = provider.spawn(request(typed)).await.unwrap();
    let result = timeout(Duration::from_secs(10), handle.result())
        .await
        .unwrap()
        .unwrap();
    assert!(result.contains(COMPLETE), "{result}");
    if typed {
        timeout(Duration::from_secs(10), completed.notified())
            .await
            .unwrap();
    }
    let all_events = blockcell_storage::JsonlSessionEventLog::new(fixture.audit_paths.clone())
        .read(&key)
        .unwrap();
    assert_eq!(all_events.len(), if typed { 3 } else { 2 });
    assert!(all_events.iter().all(|event| event.session_id == key));
    assert!(all_events
        .windows(2)
        .all(|pair| pair[1].seq == pair[0].seq + 1));
    let events: Vec<_> = all_events
        .iter()
        .filter(|event| {
            matches!(
                event.kind,
                SessionEventKind::ToolCall | SessionEventKind::ToolResult
            )
        })
        .collect();
    assert_eq!(
        events.len(),
        2,
        "child call/result must reach the injected event backend"
    );
    assert_eq!(events[0].kind, SessionEventKind::ToolCall);
    assert_eq!(events[1].kind, SessionEventKind::ToolResult);
    assert_eq!(events[0].seq, 1);
    assert_eq!(events[1].seq, 2);
    for event in &events {
        assert_eq!(event.session_id, key);
        assert_eq!(event.payload["call_id"], CALL_ID);
        assert_eq!(
            event.payload["tool"],
            if denied { "write_file" } else { "read_file" }
        );
    }
    assert_eq!(
        events[1].payload["outcome"],
        if denied { "rejected" } else { "succeeded" }
    );
    assert_eq!(events[1].payload["is_error"], denied);
    if typed {
        let terminal = all_events.last().unwrap();
        assert_eq!(terminal.kind, SessionEventKind::SubagentCompleted);
        assert_eq!(terminal.payload["success"], true);
        assert_eq!(terminal.payload["task_id"], events[0].payload["task_id"]);
        assert!(terminal.payload["task_id"].is_string());
    }
    if denied {
        assert!(!fixture.target.exists());
    } else {
        assert!(events[1].payload["result"]["output"]
            .as_str()
            .unwrap()
            .contains(MARKER));
    }
    assert!(
        !fixture.paths.session_events_file(&key).exists(),
        "must not bypass injected event log"
    );
    assert_eq!(
        fixture
            .runtime
            .budget_tracker_for_session(&key)
            .snapshot()
            .total_tokens_used,
        90
    );
    fixture.assert_injected_only(2);
}

#[tokio::test]
async fn fork_tool_events_use_injected_log() {
    injected_child_events(false, false).await;
}

#[tokio::test]
async fn typed_tool_events_use_injected_log() {
    injected_child_events(true, false).await;
}

#[tokio::test]
async fn fork_rejected_tool_events_use_injected_log_without_write() {
    injected_child_events(false, true).await;
}

#[tokio::test]
async fn typed_rejected_tool_events_use_injected_log_without_write() {
    injected_child_events(true, true).await;
}
