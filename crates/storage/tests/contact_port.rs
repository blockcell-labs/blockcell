use blockcell_core::Paths;
use blockcell_runtime_api::contacts::{ChannelContact, ChannelContactsOps};
use blockcell_storage::ChannelContacts;

fn contact(channel: &str, id: &str, name: &str, active: &str) -> ChannelContact {
    ChannelContact {
        channel: channel.into(),
        chat_id: id.into(),
        sender_id: id.into(),
        name: name.into(),
        chat_type: "private".into(),
        last_active: active.into(),
    }
}

#[test]
fn port_queries_share_upserts_and_preserve_legacy_ordering_and_format() {
    let dir = tempfile::tempdir().unwrap();
    let paths = Paths::with_base(dir.path().into());
    let store = ChannelContacts::new(paths.clone());
    let port: &dyn ChannelContactsOps = &store;
    for row in [
        contact("telegram", "old", "ALIce", "2026-01-01"),
        contact("slack", "other", "Alice", "2026-01-03"),
        contact("telegram", "new", "Alice B", "2026-01-02"),
    ] {
        port.upsert(row).unwrap();
    }
    assert_eq!(port.list_by_channel("telegram").unwrap().len(), 2);
    let matches = port.lookup("telegram", "aLiCe").unwrap();
    assert_eq!(
        matches
            .iter()
            .map(|row| row.chat_id.as_str())
            .collect::<Vec<_>>(),
        ["new", "old"]
    );
    assert_eq!(port.list_by_channel("missing").unwrap().len(), 0);
    let persisted: serde_json::Value =
        serde_json::from_slice(&std::fs::read(paths.channel_contacts_file()).unwrap()).unwrap();
    assert_eq!(persisted.as_array().unwrap().len(), 3);
    assert_eq!(persisted[0].as_object().unwrap().len(), 6);
    assert_eq!(store.lookup("telegram", "alice").len(), 2);
}

#[test]
fn local_port_preserves_legacy_lenient_reads_without_overwriting_corruption() {
    let dir = tempfile::tempdir().unwrap();
    let paths = Paths::with_base(dir.path().into());
    std::fs::write(paths.channel_contacts_file(), "{broken").unwrap();
    let store = ChannelContacts::new(paths.clone());
    let port: &dyn ChannelContactsOps = &store;
    assert!(port.list_by_channel("telegram").unwrap().is_empty());
    assert!(port.lookup("telegram", "alice").unwrap().is_empty());
    assert!(port
        .upsert(contact("telegram", "id", "Alice", "2026"))
        .is_err());
    assert_eq!(
        std::fs::read_to_string(paths.channel_contacts_file()).unwrap(),
        "{broken"
    );
}

struct WriteOnly;
impl ChannelContactsOps for WriteOnly {
    fn upsert(&self, _: ChannelContact) -> blockcell_core::Result<()> {
        Ok(())
    }
}

#[test]
fn write_only_backend_reports_unsupported_queries_instead_of_empty_contacts() {
    assert!(WriteOnly
        .list_by_channel("telegram")
        .unwrap_err()
        .to_string()
        .contains("does not support queries"));
    assert!(WriteOnly.lookup("telegram", "Alice").is_err());
}
