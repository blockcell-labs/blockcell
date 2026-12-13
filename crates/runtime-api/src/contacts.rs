//! Channel contact persistence supplied by the host.

use blockcell_core::{Error, Paths, Result};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

/// A single known contact/chat entry for a channel.
/// The legacy file format identifies entries by `(channel, chat_id)`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChannelContact {
    pub channel: String,
    pub chat_id: String,
    pub sender_id: String,
    /// Human-readable name (nick, username, group title, etc.)
    pub name: String,
    /// "private" or "group"
    pub chat_type: String,
    /// ISO-8601 timestamp of last activity
    pub last_active: String,
}

/// Contacts backend shared by inbound updates and outbound name resolution.
/// Existing write-only backends may retain the default unsupported read methods.
pub trait ChannelContactsOps: Send + Sync {
    fn upsert(&self, contact: ChannelContact) -> Result<()>;

    fn list_by_channel(&self, _channel: &str) -> Result<Vec<ChannelContact>> {
        Err(Error::Tool(
            "Channel contacts backend does not support queries.".into(),
        ))
    }

    fn lookup(&self, channel: &str, name: &str) -> Result<Vec<ChannelContact>> {
        let name = name.to_lowercase();
        let mut contacts: Vec<_> = self
            .list_by_channel(channel)?
            .into_iter()
            .filter(|contact| {
                contact.channel == channel && contact.name.to_lowercase().contains(&name)
            })
            .collect();
        contacts.sort_by(|a, b| b.last_active.cmp(&a.last_active));
        Ok(contacts)
    }
}

pub type ChannelContactsHandle = Arc<dyn ChannelContactsOps>;
pub type ChannelContactsFactory = Arc<dyn Fn(&Paths) -> ChannelContactsHandle + Send + Sync>;
