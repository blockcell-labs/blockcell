//! Contacts injection through the real inbound reminder fast path, without a model.
//! All storage, including the deliberately corrupt backend, uses temporary roots.

use super::services::AgentServices;
use super::AgentRuntime;
use crate::steering::SteeringChannel;
use blockcell_core::{Config, InboundMessage, Paths, Result};
use blockcell_model_api::ProviderPool;
use blockcell_runtime_api::contacts::{ChannelContact, ChannelContactsHandle, ChannelContactsOps};
use blockcell_storage::ChannelContacts;
use blockcell_tools::ToolRegistry;
use serde_json::json;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use tempfile::TempDir;

/// Observe attempts while delegating every write to the real storage adapter.
struct ObservedContacts {
    backend: ChannelContacts,
    attempts: Arc<AtomicUsize>,
}

impl ChannelContactsOps for ObservedContacts {
    fn upsert(&self, contact: ChannelContact) -> Result<()> {
        self.attempts.fetch_add(1, Ordering::SeqCst);
        ChannelContactsOps::upsert(&self.backend, contact)
    }
}

struct Fixture {
    _runtime_root: TempDir,
    _contacts_root: TempDir,
    runtime_paths: Paths,
    contacts_paths: Paths,
    factory_calls: Arc<AtomicUsize>,
    attempts: Arc<AtomicUsize>,
    runtime: AgentRuntime,
}

impl Fixture {
    fn new() -> Self {
        let runtime_root = TempDir::new().unwrap();
        let contacts_root = TempDir::new().unwrap();
        let runtime_paths = Paths::with_base(runtime_root.path().to_path_buf());
        let contacts_paths = Paths::with_base(contacts_root.path().to_path_buf());
        runtime_paths.ensure_dirs().unwrap();
        contacts_paths.ensure_dirs().unwrap();
        let factory_calls = Arc::new(AtomicUsize::new(0));
        let attempts = Arc::new(AtomicUsize::new(0));
        let calls = factory_calls.clone();
        let backend: ChannelContactsHandle = Arc::new(ObservedContacts {
            backend: ChannelContacts::new(contacts_paths.clone()),
            attempts: attempts.clone(),
        });
        let expected_paths = runtime_paths.clone();
        let services = AgentServices::local_filesystem().with_channel_contacts_factory(Arc::new(
            move |paths| {
                assert_eq!(paths.base, expected_paths.base);
                calls.fetch_add(1, Ordering::SeqCst);
                backend.clone()
            },
        ));
        let mut config = Config::default();
        config.security.path_access.policy_file =
            runtime_paths.path_access_file().display().to_string();
        let mut runtime = AgentRuntime::with_services(
            config,
            runtime_paths.clone(),
            ProviderPool::from_entries(Vec::new()),
            ToolRegistry::new(),
            services,
        )
        .unwrap();
        runtime.set_background_tasks_enabled(false);
        Self {
            _runtime_root: runtime_root,
            _contacts_root: contacts_root,
            runtime_paths,
            contacts_paths,
            factory_calls,
            attempts,
            runtime,
        }
    }

    fn contacts(&self) -> Vec<ChannelContact> {
        ChannelContacts::new(self.contacts_paths.clone()).load()
    }

    fn assert_no_local_write(&self) {
        assert!(
            !self.runtime_paths.channel_contacts_file().exists(),
            "inbound processing must use the injected contacts backend"
        );
    }
}

fn inbound(channel: &str, chat: &str, sender: &str, name: &str) -> InboundMessage {
    let mut msg = InboundMessage::cli("contact reminder");
    msg.channel = channel.into();
    msg.chat_id = chat.into();
    msg.sender_id = sender.into();
    msg.metadata = json!({
        "reminder": true,
        "reminder_message": "contacts path completed",
        "job_name": "contacts-test",
        "sender_nick": name,
    });
    msg
}

async fn process(runtime: &mut AgentRuntime, msg: InboundMessage) {
    assert_eq!(
        runtime.process_message(msg).await.unwrap(),
        "⏰ [contacts-test] contacts path completed"
    );
}

#[tokio::test]
async fn inbound_contact_writes_only_to_host_backend() {
    let mut fixture = Fixture::new();
    process(
        &mut fixture.runtime,
        inbound("telegram", "alice", "alice", "Alice"),
    )
    .await;
    let contacts = fixture.contacts();
    assert_eq!(
        contacts.len(),
        1,
        "inbound contact must reach the injected root"
    );
    assert_eq!(contacts[0].channel, "telegram");
    assert_eq!(contacts[0].chat_id, "alice");
    assert_eq!(contacts[0].sender_id, "alice");
    assert_eq!(contacts[0].name, "Alice");
    assert_eq!(contacts[0].chat_type, "private");
    chrono::DateTime::parse_from_rfc3339(&contacts[0].last_active).unwrap();
    assert_eq!(fixture.factory_calls.load(Ordering::SeqCst), 1);
    assert_eq!(fixture.attempts.load(Ordering::SeqCst), 1);
    let payload: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(fixture.contacts_paths.channel_contacts_file()).unwrap(),
    )
    .unwrap();
    assert_eq!(payload[0].as_object().unwrap().len(), 6);
    assert!(payload[0].get("account_id").is_none());
    fixture.assert_no_local_write();
}

#[tokio::test]
async fn inbound_updates_existing_contact_and_preserves_name_on_empty_update() {
    let mut fixture = Fixture::new();
    process(
        &mut fixture.runtime,
        inbound("telegram", "room", "alice", "Alice"),
    )
    .await;
    let mut update = inbound("telegram", "room", "bob", "Bob");
    update.metadata["conversation_type"] = json!("2");
    process(&mut fixture.runtime, update).await;
    let contacts = fixture.contacts();
    assert_eq!(contacts.len(), 1);
    assert_eq!(contacts[0].name, "Bob");
    assert_eq!(contacts[0].sender_id, "bob");
    assert_eq!(contacts[0].chat_type, "group");
    process(
        &mut fixture.runtime,
        inbound("telegram", "room", "carol", ""),
    )
    .await;
    let contacts = fixture.contacts();
    assert_eq!(contacts.len(), 1);
    assert_eq!(contacts[0].name, "Bob");
    assert_eq!(contacts[0].sender_id, "carol");
    assert_eq!(fixture.attempts.load(Ordering::SeqCst), 3);
    fixture.assert_no_local_write();
}

#[tokio::test]
async fn cli_ws_and_system_messages_do_not_persist_contacts() {
    let mut fixture = Fixture::new();
    for channel in ["cli", "ws", "system"] {
        process(
            &mut fixture.runtime,
            inbound(channel, "internal", "internal", "Internal"),
        )
        .await;
    }
    assert_eq!(fixture.attempts.load(Ordering::SeqCst), 0);
    assert!(fixture.contacts().is_empty());
    assert!(!fixture.contacts_paths.channel_contacts_file().exists());
    fixture.assert_no_local_write();
}

#[tokio::test]
async fn message_fork_reuses_host_contacts_backend_without_recreating_it() {
    let mut fixture = Fixture::new();
    process(
        &mut fixture.runtime,
        inbound("telegram", "parent", "parent", "Parent"),
    )
    .await;
    let (steering, sender) = SteeringChannel::new(4);
    let mut fork = fixture.runtime.fork_for_message_task(
        steering,
        sender,
        fixture.runtime.abort_token.child(),
    );
    process(&mut fork, inbound("telegram", "child", "child", "Child")).await;
    let mut contacts = fixture.contacts();
    contacts.sort_by(|left, right| left.chat_id.cmp(&right.chat_id));
    assert_eq!(contacts.len(), 2);
    assert_eq!(contacts[0].chat_id, "child");
    assert_eq!(contacts[1].chat_id, "parent");
    assert_eq!(fixture.factory_calls.load(Ordering::SeqCst), 1);
    assert_eq!(fixture.attempts.load(Ordering::SeqCst), 2);
    fixture.assert_no_local_write();
}

#[tokio::test]
async fn contacts_backend_io_error_does_not_block_inbound_processing_or_fallback() {
    let mut fixture = Fixture::new();
    // A real parse error must propagate through the port and be tolerated by the runtime.
    let path = fixture.contacts_paths.channel_contacts_file();
    std::fs::write(&path, "{corrupt contacts").unwrap();
    process(
        &mut fixture.runtime,
        inbound("telegram", "alice", "alice", "Alice"),
    )
    .await;
    assert_eq!(fixture.attempts.load(Ordering::SeqCst), 1);
    assert_eq!(std::fs::read_to_string(path).unwrap(), "{corrupt contacts");
    fixture.assert_no_local_write();
}

#[tokio::test]
async fn inbound_username_and_conversation_type_keep_existing_payload_semantics() {
    let mut fixture = Fixture::new();
    let mut msg = inbound("dingtalk", "room", "sender", "unused");
    msg.metadata.as_object_mut().unwrap().remove("sender_nick");
    msg.metadata["username"] = json!("User Name");
    msg.metadata["conversation_type"] = json!("1");
    process(&mut fixture.runtime, msg).await;
    let contacts = fixture.contacts();
    assert_eq!(contacts.len(), 1);
    assert_eq!(contacts[0].name, "User Name");
    assert_eq!(contacts[0].chat_type, "private");
    assert_eq!(contacts[0].sender_id, "sender");
    fixture.assert_no_local_write();
}
