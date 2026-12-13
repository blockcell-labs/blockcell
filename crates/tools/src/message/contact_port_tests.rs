//! Host contact queries must win over a conflicting legacy file registry.
//! These tests exercise MessageTool itself and its real outbound queue; policy
//! admission remains the responsibility of the runtime/tool-pipeline tests.
use super::*;
use blockcell_runtime_api::contacts::{ChannelContact, ChannelContactsHandle, ChannelContactsOps};
use std::sync::{Arc, Mutex};
use tempfile::TempDir;
use tokio::sync::mpsc;

struct HostContacts {
    rows: Vec<ChannelContact>,
    failure: bool,
    channels: Mutex<Vec<String>>,
}

impl ChannelContactsOps for HostContacts {
    fn upsert(&self, _contact: ChannelContact) -> Result<()> {
        panic!("message queries must not write contacts")
    }

    fn list_by_channel(&self, channel: &str) -> Result<Vec<ChannelContact>> {
        self.channels.lock().unwrap().push(channel.to_string());
        if self.failure {
            return Err(Error::Tool("host contacts unavailable sentinel".into()));
        }
        Ok(self
            .rows
            .iter()
            .filter(|row| row.channel == channel)
            .cloned()
            .collect())
    }
}

// Deliberately only implements the original write contract. Query defaults
// must report unsupported rather than allowing a silent local-file fallback.
struct WriteOnlyContacts;

impl ChannelContactsOps for WriteOnlyContacts {
    fn upsert(&self, _contact: ChannelContact) -> Result<()> {
        Ok(())
    }
}

fn contact(name: &str, chat_id: &str, last_active: &str) -> ChannelContact {
    ChannelContact {
        channel: "telegram".into(),
        chat_id: chat_id.into(),
        sender_id: format!("sender-{chat_id}"),
        name: name.into(),
        chat_type: "private".into(),
        last_active: last_active.into(),
    }
}

fn host(rows: Vec<ChannelContact>, failure: bool) -> Arc<HostContacts> {
    Arc::new(HostContacts {
        rows,
        failure,
        channels: Mutex::new(Vec::new()),
    })
}

struct Fixture {
    _root: TempDir,
    ctx: ToolContext,
    rx: mpsc::Receiver<OutboundMessage>,
}

fn fixture(backend: Option<ChannelContactsHandle>) -> Fixture {
    let root = TempDir::new().unwrap();
    let paths = Paths::with_base(root.path().to_path_buf());
    let legacy = blockcell_storage::ChannelContacts::new(paths.clone());
    legacy
        .upsert(contact("Alice", "legacy-alice", "2026-12-10T00:00:00Z"))
        .unwrap();
    legacy
        .upsert(contact("Local Only", "legacy-only", "2026-12-10T00:00:00Z"))
        .unwrap();
    let (tx, rx) = mpsc::channel(4);
    let ctx = ToolContext {
        workspace: root.path().to_path_buf(),
        sandbox_writable_roots: None,
        base: root.path().to_path_buf(),
        builtin_skills_dir: None,
        active_skill_dir: None,
        session_key: "contact-port-session".into(),
        channel: "slack".into(),
        account_id: Some("source-slack-account".into()),
        sender_id: None,
        sender_role: None,
        chat_id: "source-chat".into(),
        config: blockcell_core::Config::default(),
        permissions: crate::PermissionSet::new(),
        task_manager: None,
        memory_store: None,
        memory_file_store: None,
        ghost_memory_lifecycle: None,
        skill_file_store: None,
        session_search: None,
        outbound_tx: Some(tx),
        capability_registry: None,
        core_evolution: None,
        event_emitter: None,
        channel_contacts_file: Some(paths.channel_contacts_file()),
        channel_contacts: backend,
        response_cache: None,
        tool_results: None,
        runtime_handle: None,
        agent_identity: None,
        skill_mutex: None,
        agent_type_registry: None,
        evolution_workflow_store: None,
    };
    Fixture {
        _root: root,
        ctx,
        rx,
    }
}

#[tokio::test]
async fn injected_exact_lookup_sends_to_host_instead_of_conflicting_file() {
    let backend = host(vec![contact("Alice", "host-alice", "2026-12-11")], false);
    let Fixture { _root, ctx, mut rx } = fixture(Some(backend.clone()));
    let result = MessageTool
        .execute(
            ctx,
            json!({"channel":"telegram", "target_name":"Alice", "content":"hello host"}),
        )
        .await
        .unwrap();
    assert_eq!(result["chat_id"], "host-alice");
    let sent = rx.try_recv().unwrap();
    assert_eq!(sent.channel, "telegram");
    assert_eq!(sent.chat_id, "host-alice");
    assert_eq!(sent.content, "hello host");
    assert_eq!(sent.account_id, None);
    assert_eq!(*backend.channels.lock().unwrap(), vec!["telegram"]);
    assert!(rx.try_recv().is_err());
}

#[tokio::test]
async fn injected_case_insensitive_substring_lookup_sends_host_match() {
    let backend = host(
        vec![contact("Alice Cooper", "host-cooper", "2026-12-11")],
        false,
    );
    let Fixture { _root, ctx, mut rx } = fixture(Some(backend.clone()));
    MessageTool
        .execute(
            ctx,
            json!({"channel":"telegram", "target_name":"ICE COO", "content":"partial"}),
        )
        .await
        .unwrap();
    assert_eq!(rx.try_recv().unwrap().chat_id, "host-cooper");
    assert_eq!(*backend.channels.lock().unwrap(), vec!["telegram"]);
}

#[tokio::test]
async fn injected_lookup_works_without_legacy_file_configuration() {
    let backend = host(vec![contact("Alice", "host-alone", "2026-12-11")], false);
    let Fixture {
        _root,
        mut ctx,
        mut rx,
    } = fixture(Some(backend));
    ctx.channel_contacts_file = None;
    MessageTool
        .execute(
            ctx,
            json!({"channel":"telegram", "target_name":"Alice", "content":"hello"}),
        )
        .await
        .unwrap();
    assert_eq!(rx.try_recv().unwrap().chat_id, "host-alone");
}

#[tokio::test]
async fn injected_no_match_lists_host_contacts_without_local_fallback() {
    let backend = host(vec![contact("Host Bob", "host-bob", "2026-12-11")], false);
    let Fixture { _root, ctx, mut rx } = fixture(Some(backend.clone()));
    let error = MessageTool
        .execute(
            ctx,
            json!({"channel":"telegram", "target_name":"Alice", "content":"hello"}),
        )
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains("No contact matching 'Alice'"), "{error}");
    assert!(error.contains("Host Bob"), "{error}");
    assert!(!error.contains("Local Only"), "{error}");
    assert_eq!(
        *backend.channels.lock().unwrap(),
        vec!["telegram", "telegram"]
    );
    assert!(rx.try_recv().is_err());
}

#[tokio::test]
async fn injected_empty_channel_does_not_send_to_local_match() {
    let backend = host(Vec::new(), false);
    let Fixture { _root, ctx, mut rx } = fixture(Some(backend));
    let error = MessageTool
        .execute(
            ctx,
            json!({"channel":"telegram", "target_name":"Alice", "content":"hello"}),
        )
        .await
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("No known contacts for channel 'telegram'"),
        "{error}"
    );
    assert!(rx.try_recv().is_err());
}

#[tokio::test]
async fn injected_ambiguity_lists_host_matches_newest_first_without_sending() {
    let backend = host(
        vec![
            contact("Alice Old", "host-old", "2026-12-09"),
            contact("Alice New", "host-new", "2026-12-11"),
        ],
        false,
    );
    let Fixture { _root, ctx, mut rx } = fixture(Some(backend));
    let error = MessageTool
        .execute(
            ctx,
            json!({"channel":"telegram", "target_name":"alice", "content":"hello"}),
        )
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains("Multiple contacts matching"), "{error}");
    assert!(
        error.find("host-new").unwrap() < error.find("host-old").unwrap(),
        "{error}"
    );
    assert!(!error.contains("legacy-alice"), "{error}");
    assert!(rx.try_recv().is_err());
}

#[tokio::test]
async fn injected_query_error_propagates_without_sending_to_local_match() {
    let backend = host(Vec::new(), true);
    let Fixture { _root, ctx, mut rx } = fixture(Some(backend.clone()));
    let error = MessageTool
        .execute(
            ctx,
            json!({"channel":"telegram", "target_name":"Alice", "content":"hello"}),
        )
        .await
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("host contacts unavailable sentinel"),
        "{error}"
    );
    assert!(!error.contains("No known contacts"), "{error}");
    assert_eq!(*backend.channels.lock().unwrap(), vec!["telegram"]);
    assert!(rx.try_recv().is_err());
}

#[tokio::test]
async fn injected_write_only_backend_cannot_silently_use_legacy_query() {
    let Fixture { _root, ctx, mut rx } = fixture(Some(Arc::new(WriteOnlyContacts)));
    let error = MessageTool
        .execute(
            ctx,
            json!({"channel":"telegram", "target_name":"Alice", "content":"hello"}),
        )
        .await
        .unwrap_err()
        .to_string();
    // Error wording belongs to the API contract; the consumer must preserve
    // its meaning and must not relabel an unsupported query as an empty list.
    assert!(!error.contains("No known contacts"), "{error}");
    assert!(!error.contains("No contact matching"), "{error}");
    assert!(rx.try_recv().is_err());
}

#[tokio::test]
async fn injected_missing_target_hint_lists_only_host_contacts() {
    let backend = host(vec![contact("Host Bob", "host-bob", "2026-12-11")], false);
    let Fixture { _root, ctx, mut rx } = fixture(Some(backend.clone()));
    let error = MessageTool
        .execute(ctx, json!({"channel":"telegram", "content":"hello"}))
        .await
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("must provide 'chat_id' or 'target_name'"),
        "{error}"
    );
    assert!(error.contains("Host Bob"), "{error}");
    assert!(error.contains("host-bob"), "{error}");
    assert!(!error.contains("legacy-alice"), "{error}");
    assert_eq!(*backend.channels.lock().unwrap(), vec!["telegram"]);
    assert!(rx.try_recv().is_err());
}

#[tokio::test]
async fn injected_hint_query_failure_is_visible_instead_of_claiming_empty() {
    let backend = host(Vec::new(), true);
    let Fixture { _root, ctx, mut rx } = fixture(Some(backend.clone()));
    let error = MessageTool
        .execute(ctx, json!({"channel":"telegram", "content":"hello"}))
        .await
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("host contacts unavailable sentinel"),
        "{error}"
    );
    assert!(!error.contains("No known contacts"), "{error}");
    assert!(!error.contains("legacy-alice"), "{error}");
    assert_eq!(*backend.channels.lock().unwrap(), vec!["telegram"]);
    assert!(rx.try_recv().is_err());
}

#[tokio::test]
async fn explicit_chat_id_bypasses_even_a_failing_injected_backend() {
    let backend = host(Vec::new(), true);
    let Fixture { _root, ctx, mut rx } = fixture(Some(backend.clone()));
    MessageTool
        .execute(ctx, json!({"channel":"telegram", "chat_id":"explicit-target", "target_name":"Alice", "content":"direct"}))
        .await
        .unwrap();
    assert_eq!(rx.try_recv().unwrap().chat_id, "explicit-target");
    assert!(backend.channels.lock().unwrap().is_empty());
}

#[tokio::test]
async fn same_channel_reply_preserves_account_and_does_not_query_contacts() {
    let backend = host(Vec::new(), true);
    let Fixture { _root, ctx, mut rx } = fixture(Some(backend.clone()));
    MessageTool
        .execute(ctx, json!({"content":"reply"}))
        .await
        .unwrap();
    let sent = rx.try_recv().unwrap();
    assert_eq!(sent.channel, "slack");
    assert_eq!(sent.chat_id, "source-chat");
    assert_eq!(sent.account_id.as_deref(), Some("source-slack-account"));
    assert!(backend.channels.lock().unwrap().is_empty());
}

#[tokio::test]
async fn absent_injected_backend_keeps_legacy_file_lookup() {
    let Fixture { _root, ctx, mut rx } = fixture(None);
    let result = MessageTool
        .execute(
            ctx,
            json!({"channel":"telegram", "target_name":"Alice", "content":"legacy"}),
        )
        .await
        .unwrap();
    assert_eq!(result["chat_id"], "legacy-alice");
    assert_eq!(rx.try_recv().unwrap().chat_id, "legacy-alice");
}

#[tokio::test]
async fn absent_injected_backend_keeps_legacy_file_contact_hint() {
    let Fixture { _root, ctx, mut rx } = fixture(None);
    let error = MessageTool
        .execute(ctx, json!({"channel":"telegram", "content":"legacy"}))
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains("legacy-alice"), "{error}");
    assert!(error.contains("Local Only"), "{error}");
    assert!(rx.try_recv().is_err());
}
