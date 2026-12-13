//! Real runtime/model/message integration, with temporary local poison contacts.
//! The deterministic provider replaces only the remote LLM; MessageTool, admission,
//! confirmation, inbound persistence and the outbound queue are production paths.

use super::services::AgentServices;
use super::{AgentRuntime, ConfirmRequest};
use crate::steering::SteeringChannel;
use blockcell_core::types::{ChatMessage, LLMResponse, ToolCallRequest};
use blockcell_core::{Config, Error, InboundMessage, OutboundMessage, Paths, Result};
use blockcell_model_api::{Provider, ProviderPool};
use blockcell_runtime_api::contacts::{ChannelContact, ChannelContactsOps};
use blockcell_storage::ChannelContacts;
use blockcell_tools::{message::MessageTool, ToolRegistry};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tempfile::TempDir;
use tokio::sync::mpsc;

const CONTENT: &str = "batch35-contact-query-payload";
const QUERY_ERROR: &str = "batch35-host-contacts-unavailable";

#[derive(Default)]
struct Contacts {
    entries: Mutex<Vec<ChannelContact>>,
    writes: AtomicUsize,
    reads: AtomicUsize,
    fail_reads: AtomicBool,
}

impl ChannelContactsOps for Contacts {
    fn upsert(&self, contact: ChannelContact) -> Result<()> {
        self.writes.fetch_add(1, Ordering::SeqCst);
        let mut entries = self.entries.lock().unwrap();
        entries
            .retain(|entry| entry.channel != contact.channel || entry.chat_id != contact.chat_id);
        entries.push(contact);
        Ok(())
    }

    fn list_by_channel(&self, channel: &str) -> Result<Vec<ChannelContact>> {
        self.reads.fetch_add(1, Ordering::SeqCst);
        if self.fail_reads.load(Ordering::SeqCst) {
            return Err(Error::Tool(QUERY_ERROR.into()));
        }
        Ok(self
            .entries
            .lock()
            .unwrap()
            .iter()
            .filter(|entry| entry.channel == channel)
            .cloned()
            .collect())
    }
    // Deliberately use the API's default lookup, so the real tool must reach
    // this list implementation rather than a fixture-specific lookup override.
}

struct Model {
    arguments: Value,
    calls: AtomicUsize,
    results: Mutex<Vec<String>>,
}

#[async_trait::async_trait]
impl Provider for Model {
    async fn chat(&self, messages: &[ChatMessage], tools: &[Value]) -> Result<LLMResponse> {
        assert!(
            self.calls.fetch_add(1, Ordering::SeqCst) < 8,
            "bounded fixture must not retry a denied or failed tool indefinitely"
        );
        assert!(tools
            .iter()
            .any(|schema| schema["function"]["name"] == "message"));
        let result = messages.iter().rev().find(|message| message.role == "tool");
        let content = result.map(|message| message.content.to_string());
        if let Some(result) = &content {
            self.results.lock().unwrap().push(result.clone());
        }
        Ok(LLMResponse {
            content,
            reasoning_content: None,
            tool_calls: if result.is_some() {
                vec![]
            } else {
                vec![ToolCallRequest {
                    id: "batch35-message-call".into(),
                    name: "message".into(),
                    arguments: self.arguments.clone(),
                    thought_signature: None,
                }]
            },
            finish_reason: if result.is_some() {
                "stop"
            } else {
                "tool_calls"
            }
            .into(),
            usage: Value::Null,
        })
    }
}

struct Fixture {
    _root: TempDir,
    paths: Paths,
    runtime: AgentRuntime,
    contacts: Arc<Contacts>,
    factories: Arc<AtomicUsize>,
    model: Arc<Model>,
    outbound: mpsc::Receiver<OutboundMessage>,
    confirmations: mpsc::Receiver<ConfirmRequest>,
}

fn contact(chat_id: &str) -> ChannelContact {
    ChannelContact {
        channel: "telegram".into(),
        chat_id: chat_id.into(),
        sender_id: chat_id.into(),
        name: "Alice".into(),
        chat_type: "private".into(),
        last_active: "2026-12-11T00:00:00Z".into(),
    }
}

fn arguments() -> Value {
    json!({"channel": "telegram", "target_name": "Alice", "content": CONTENT})
}

impl Fixture {
    fn new(arguments: Value, inject: bool) -> Self {
        let root = TempDir::new().unwrap();
        let paths = Paths::with_base(root.path().to_path_buf());
        paths.ensure_dirs().unwrap();
        ChannelContacts::new(paths.clone())
            .upsert(contact("wrong-local-target"))
            .unwrap();
        let contacts = Arc::new(Contacts::default());
        let factories = Arc::new(AtomicUsize::new(0));
        let mut services = AgentServices::local_filesystem();
        if inject {
            let backend = contacts.clone();
            let calls = factories.clone();
            let expected_base = paths.base.clone();
            services = services.with_channel_contacts_factory(Arc::new(move |paths| {
                assert_eq!(paths.base, expected_base);
                calls.fetch_add(1, Ordering::SeqCst);
                backend.clone()
            }));
        }
        let model = Arc::new(Model {
            arguments,
            calls: AtomicUsize::new(0),
            results: Mutex::new(vec![]),
        });
        let mut config = Config::default();
        config.agents.defaults.model = "test/mock".into();
        config.agents.defaults.provider = Some("test".into());
        config.agents.defaults.max_tool_iterations = 3;
        config.agents.ghost.learning.capture_enabled = Some(false);
        config.agents.ghost.learning.recall_enabled = Some(false);
        config.security.path_access.policy_file = paths.path_access_file().display().to_string();
        let pool = ProviderPool::from_single_provider("test/mock", "test", model.clone());
        let mut registry = ToolRegistry::new();
        registry.register(Arc::new(MessageTool));
        let mut runtime =
            AgentRuntime::with_services(config, paths.clone(), pool, registry, services).unwrap();
        // The default profile grants message, but initial schema exposure defers
        // non-core tools until discovery or an explicit user tool-name mention.
        // Keep the normal capability/admission rules and verify this fixture's
        // registered production tool is available before entering the model loop.
        assert!(runtime.tool_registry.get("message").is_some());
        assert!(!runtime.tool_registry.is_model_hidden("message"));
        assert!(runtime.tool_within_capability("message", &model.arguments));
        runtime.set_background_tasks_enabled(false);
        let (outbound_tx, outbound) = mpsc::channel(8);
        runtime.set_outbound(outbound_tx);
        let (confirm_tx, confirmations) = mpsc::channel(8);
        runtime.set_confirm(confirm_tx);
        Self {
            _root: root,
            paths,
            runtime,
            contacts,
            factories,
            model,
            outbound,
            confirmations,
        }
    }

    fn assert_local_poison_unchanged(&self) {
        let local = ChannelContacts::new(self.paths.clone()).load();
        assert_eq!(local.len(), 1);
        assert_eq!(local[0].chat_id, "wrong-local-target");
    }

    fn assert_model_outbound(&mut self, target: Option<&str>, session: &str, answer: &str) {
        assert_ne!(
            answer, CONTENT,
            "model answer must differ from tool payload"
        );
        let mut sends = Vec::new();
        let mut replies = Vec::new();
        while let Ok(outbound) = self.outbound.try_recv() {
            if outbound.content == CONTENT {
                sends.push(outbound);
            } else {
                replies.push(outbound);
            }
        }
        // Final runtime replies belong to the originating CLI conversation;
        // they are independent of MessageTool's cross-channel delivery.
        assert_eq!(replies.len(), 1, "one ordinary final answer per model turn");
        assert_eq!(replies[0].channel, "cli");
        assert_eq!(replies[0].chat_id, session);
        assert_eq!(replies[0].content, answer);
        assert!(replies[0].media.is_empty());
        assert_eq!(
            sends.len(),
            usize::from(target.is_some()),
            "count only exact tool payloads, including any sent to a wrong target"
        );
        let Some(chat_id) = target else {
            return;
        };
        let sent = &sends[0];
        assert_eq!(sent.channel, "telegram");
        assert_eq!(sent.chat_id, chat_id);
        assert!(sent.media.is_empty());
        let results = self.model.results.lock().unwrap();
        let result = results
            .last()
            .expect("second model turn must see tool result");
        assert!(result.contains("sent"), "{result}");
        assert!(result.contains(chat_id), "{result}");
    }
}

async fn remember(
    runtime: &mut AgentRuntime,
    outbound: &mut mpsc::Receiver<OutboundMessage>,
    chat_id: &str,
) {
    let mut inbound = InboundMessage::cli("remember this contact");
    inbound.channel = "telegram".into();
    inbound.chat_id = chat_id.into();
    inbound.sender_id = chat_id.into();
    inbound.metadata = json!({
        "sender_nick": "Alice", "reminder": true,
        "reminder_message": "remembered", "job_name": "batch35"
    });
    let result = tokio::time::timeout(Duration::from_secs(10), runtime.process_message(inbound))
        .await
        .expect("inbound fast path must be bounded")
        .unwrap();
    assert_eq!(result, "⏰ [batch35] remembered");
    let reply = outbound.try_recv().expect("real inbound reminder reply");
    assert_eq!(reply.channel, "telegram");
    assert_eq!(reply.chat_id, chat_id);
    assert_eq!(reply.content, result);
    assert!(reply.media.is_empty());
    assert!(
        outbound.try_recv().is_err(),
        "only the reminder reply is queued"
    );
}

async fn model_send(
    runtime: &mut AgentRuntime,
    confirmations: &mut mpsc::Receiver<ConfirmRequest>,
    session: &str,
) -> String {
    // Exercise the existing explicit-name exposure path, as in
    // static_scope_runtime_schemas_stay_available_across_coding_and_chat.
    // Registering MessageTool alone does not initially expose its schema, and
    // this fixture intentionally does not simulate a tool_search round first.
    let mut inbound = InboundMessage::cli(
        "Use the message tool to send the fixture payload to Alice on telegram",
    );
    inbound.chat_id = session.into();
    tokio::time::timeout(Duration::from_secs(10), async {
        let process = runtime.process_message(inbound);
        tokio::pin!(process);
        let mut approvals = 0;
        loop {
            tokio::select! {
                result = &mut process => {
                    assert!(approvals > 0, "real cross-target confirmation must be approved");
                    return result.unwrap();
                }
                request = confirmations.recv() => {
                    let request = request.expect("confirmation channel remains open");
                    assert_eq!(request.tool_name, "message");
                    approvals += 1;
                    assert!(approvals <= 3, "unexpected repeated confirmation");
                    request.response_tx.send(true).expect("approve real tool invocation");
                }
            }
        }
    })
    .await
    .expect("real model/message loop must finish within ten seconds")
}

#[tokio::test]
async fn inbound_then_model_name_send_uses_injected_contacts_not_local_poison() {
    let mut fixture = Fixture::new(arguments(), true);
    remember(&mut fixture.runtime, &mut fixture.outbound, "host-alice").await;
    assert_eq!(fixture.contacts.writes.load(Ordering::SeqCst), 1);
    assert_eq!(
        fixture.contacts.entries.lock().unwrap()[0].chat_id,
        "host-alice"
    );
    let answer = model_send(
        &mut fixture.runtime,
        &mut fixture.confirmations,
        "host-query",
    )
    .await;
    fixture.assert_model_outbound(Some("host-alice"), "host-query", &answer);
    assert!(fixture.contacts.reads.load(Ordering::SeqCst) > 0);
    assert_eq!(fixture.factories.load(Ordering::SeqCst), 1);
    assert_eq!(fixture.model.calls.load(Ordering::SeqCst), 2);
    fixture.assert_local_poison_unchanged();
}

#[tokio::test]
async fn message_fork_reads_and_writes_the_same_injected_contacts_without_new_factory() {
    let mut fixture = Fixture::new(arguments(), true);
    remember(&mut fixture.runtime, &mut fixture.outbound, "host-alice").await;
    let (steering, sender) = SteeringChannel::new(4);
    let mut fork = fixture.runtime.fork_for_message_task(
        steering,
        sender,
        fixture.runtime.abort_token.child(),
    );
    let answer = model_send(&mut fork, &mut fixture.confirmations, "fork-query").await;
    fixture.assert_model_outbound(Some("host-alice"), "fork-query", &answer);
    // Update through the fork's actual inbound path, then query through the
    // parent. Reuse the same contact key so default substring lookup is unique.
    remember(&mut fork, &mut fixture.outbound, "host-alice").await;
    let answer = model_send(
        &mut fixture.runtime,
        &mut fixture.confirmations,
        "parent-query",
    )
    .await;
    fixture.assert_model_outbound(Some("host-alice"), "parent-query", &answer);
    assert_eq!(fixture.contacts.writes.load(Ordering::SeqCst), 2);
    assert!(fixture.contacts.reads.load(Ordering::SeqCst) >= 2);
    assert_eq!(fixture.factories.load(Ordering::SeqCst), 1);
    assert_eq!(fixture.model.calls.load(Ordering::SeqCst), 4);
    fixture.assert_local_poison_unchanged();
}

#[tokio::test]
async fn injected_query_error_reaches_model_without_sending_to_local_fallback() {
    let mut fixture = Fixture::new(arguments(), true);
    remember(&mut fixture.runtime, &mut fixture.outbound, "host-alice").await;
    fixture.contacts.fail_reads.store(true, Ordering::SeqCst);
    let output = model_send(
        &mut fixture.runtime,
        &mut fixture.confirmations,
        "host-query-error",
    )
    .await;
    assert!(fixture.contacts.reads.load(Ordering::SeqCst) > 0);
    fixture.assert_model_outbound(None, "host-query-error", &output);
    assert!(output.contains(QUERY_ERROR), "{output}");
    let results = fixture.model.results.lock().unwrap();
    assert_eq!(results.len(), 1, "error must reach the second model turn");
    assert!(results[0].contains(QUERY_ERROR), "{}", results[0]);
    assert_eq!(fixture.model.calls.load(Ordering::SeqCst), 2);
    fixture.assert_local_poison_unchanged();
}

#[tokio::test]
async fn explicit_chat_id_bypasses_even_a_failing_injected_query_backend() {
    let mut args = arguments();
    args["chat_id"] = json!("explicit-target");
    let mut fixture = Fixture::new(args, true);
    fixture.contacts.fail_reads.store(true, Ordering::SeqCst);
    let answer = model_send(
        &mut fixture.runtime,
        &mut fixture.confirmations,
        "explicit-query",
    )
    .await;
    fixture.assert_model_outbound(Some("explicit-target"), "explicit-query", &answer);
    assert_eq!(fixture.contacts.reads.load(Ordering::SeqCst), 0);
    assert_eq!(fixture.contacts.writes.load(Ordering::SeqCst), 0);
    assert_eq!(fixture.model.calls.load(Ordering::SeqCst), 2);
    fixture.assert_local_poison_unchanged();
}

#[tokio::test]
async fn default_services_keep_local_name_resolution_through_real_message_pipeline() {
    let mut fixture = Fixture::new(arguments(), false);
    let answer = model_send(
        &mut fixture.runtime,
        &mut fixture.confirmations,
        "legacy-query",
    )
    .await;
    // The local poison is the intentional target only for this compatibility case.
    fixture.assert_model_outbound(Some("wrong-local-target"), "legacy-query", &answer);
    assert_eq!(fixture.factories.load(Ordering::SeqCst), 0);
    assert_eq!(fixture.contacts.reads.load(Ordering::SeqCst), 0);
    assert_eq!(fixture.model.calls.load(Ordering::SeqCst), 2);
    fixture.assert_local_poison_unchanged();
}
