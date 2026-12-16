use blockcell_core::{build_session_key, InboundMessage};
use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use tokio::sync::mpsc;
use tokio::sync::Mutex;

#[derive(Debug, Clone, Eq, Hash, PartialEq)]
pub struct ActiveConversationKey {
    pub agent_id: String,
    pub session_key: String,
}

impl ActiveConversationKey {
    pub fn from_message(agent_id: &str, msg: &InboundMessage) -> Self {
        Self {
            agent_id: agent_id.to_string(),
            session_key: msg.session_key(),
        }
    }

    pub fn from_channel_chat(agent_id: &str, channel: &str, chat_id: &str) -> Self {
        Self {
            agent_id: agent_id.to_string(),
            session_key: build_session_key(channel, chat_id),
        }
    }
}

pub type SteeringSessionKey = ActiveConversationKey;

pub type SteeringRegistry = Arc<Mutex<HashMap<SteeringSessionKey, SteeringSender>>>;

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct SteeringMessage {
    pub content: String,
    pub channel: String,
    pub chat_id: String,
}

pub struct SteeringChannel {
    rx: mpsc::Receiver<SteeringMessage>,
    mailbox: Option<ConversationMailbox>,
}

const MAILBOX_CAPACITY: usize = 16;

#[derive(Default)]
struct PendingMessages(VecDeque<InboundMessage>);

impl Drop for PendingMessages {
    fn drop(&mut self) {
        for msg in self.0.drain(..) {
            if let Some(id) = receipt_id(&msg) {
                blockcell_core::message_receipt::cancel_message_receipt(id);
            }
        }
    }
}

pub(crate) fn receipt_id(msg: &InboundMessage) -> Option<&str> {
    msg.metadata
        .get(blockcell_core::message_receipt::MESSAGE_RECEIPT_ID)
        .and_then(serde_json::Value::as_str)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SteeringIdentity {
    sender_id: String,
    role: Option<serde_json::Value>,
    connection: Option<serde_json::Value>,
}

impl SteeringIdentity {
    pub(crate) fn of(msg: &InboundMessage) -> Self {
        Self {
            sender_id: msg.sender_id.clone(),
            role: msg.metadata.get("sender_role").cloned(),
            connection: msg.metadata.get("ws_connection_id").cloned(),
        }
    }
}

#[derive(Clone, Default)]
pub(crate) struct ConversationMailbox(Arc<std::sync::Mutex<PendingMessages>>);

impl ConversationMailbox {
    fn pending(&self) -> std::sync::MutexGuard<'_, PendingMessages> {
        self.0.lock().unwrap_or_else(|error| error.into_inner())
    }

    pub(crate) fn enqueue(&self, msg: InboundMessage) -> Result<(), InboundMessage> {
        let mut pending = self.pending();
        if pending.0.len() >= MAILBOX_CAPACITY {
            return Err(msg);
        }
        pending.0.push_back(msg);
        Ok(())
    }

    pub(crate) fn next(&self) -> Option<InboundMessage> {
        let mut pending = self.pending();
        while let Some(msg) = pending.0.pop_front() {
            if receipt_id(&msg).is_none_or(|id| {
                blockcell_core::message_receipt::observe_message_receipt(id)
                    .is_some_and(|receipt| !receipt.was_claimed())
            }) {
                return Some(msg);
            }
        }
        None
    }

    pub(crate) fn channel(&self) -> (SteeringChannel, SteeringSender) {
        let (mut channel, sender) = SteeringChannel::new(1);
        channel.rx.close();
        channel.mailbox = Some(self.clone());
        (channel, sender)
    }

    fn drain_for(&self, active: &InboundMessage) -> Vec<SteeringMessage> {
        let mut messages = Vec::new();
        if receipt_id(active).is_some()
            || active.metadata.get("project_ticket").is_some()
            || active.sender_id.trim().is_empty()
            || active.metadata.get("source").is_some()
        {
            return messages;
        }
        let identity = SteeringIdentity::of(active);
        let mut pending = self.pending();
        while let Some(msg) = pending.0.pop_front_if(|item| {
            item.channel == active.channel
                && item.account_id == active.account_id
                && item.chat_id == active.chat_id
                && SteeringIdentity::of(item) == identity
                && item.media.is_empty()
                && !item.content.trim().is_empty()
                && receipt_id(item).is_none()
                && (item.metadata.is_null()
                    || item.metadata.as_object().is_some_and(|metadata| {
                        metadata.keys().all(|key| {
                            matches!(
                                key.as_str(),
                                "sender_role"
                                    | "ws_connection_id"
                                    | "route_agent_id"
                                    | "route_match_level"
                            )
                        })
                    }))
                && !matches!(
                    item.channel.as_str(),
                    "cron" | "system" | "heartbeat" | "ghost"
                )
        }) {
            messages.push(SteeringMessage {
                content: msg.content,
                channel: msg.channel,
                chat_id: msg.chat_id,
            });
        }
        messages
    }
}

#[derive(Clone)]
pub struct SteeringSender {
    tx: mpsc::Sender<SteeringMessage>,
}

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum SteeringRouteOutcome {
    Enqueued,
    Full,
    Closed,
}

impl SteeringChannel {
    pub fn new(buffer_size: usize) -> (Self, SteeringSender) {
        let (tx, rx) = mpsc::channel(buffer_size);
        (Self { rx, mailbox: None }, SteeringSender { tx })
    }

    pub(crate) fn drain_for(&mut self, active: &InboundMessage) -> Vec<SteeringMessage> {
        match &self.mailbox {
            Some(mailbox) => mailbox.drain_for(active),
            None => self.drain(),
        }
    }

    pub fn try_recv(&mut self) -> Option<SteeringMessage> {
        self.rx.try_recv().ok()
    }

    pub fn drain(&mut self) -> Vec<SteeringMessage> {
        let mut messages = Vec::new();
        while let Ok(message) = self.rx.try_recv() {
            messages.push(message);
        }
        messages
    }

    pub fn has_pending(&self) -> bool {
        !self.rx.is_empty()
            || self
                .mailbox
                .as_ref()
                .is_some_and(|mailbox| !mailbox.pending().0.is_empty())
    }
}

impl SteeringSender {
    pub(crate) fn same_channel(&self, other: &Self) -> bool {
        self.tx.same_channel(&other.tx)
    }

    /// Route without waiting for capacity so a busy conversation cannot block
    /// the runtime's global inbound dispatcher.
    pub fn try_route(&self, message: SteeringMessage) -> SteeringRouteOutcome {
        match self.tx.try_send(message) {
            Ok(()) => SteeringRouteOutcome::Enqueued,
            Err(mpsc::error::TrySendError::Full(_)) => SteeringRouteOutcome::Full,
            Err(mpsc::error::TrySendError::Closed(_)) => SteeringRouteOutcome::Closed,
        }
    }

    pub async fn send(
        &self,
        message: SteeringMessage,
    ) -> std::result::Result<(), mpsc::error::SendError<SteeringMessage>> {
        self.tx.send(message).await
    }

    pub fn try_send(
        &self,
        message: SteeringMessage,
    ) -> std::result::Result<(), mpsc::error::TrySendError<SteeringMessage>> {
        self.tx.try_send(message)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use blockcell_core::InboundMessage;

    fn inbound(channel: &str, account_id: Option<&str>, chat_id: &str) -> InboundMessage {
        InboundMessage {
            channel: channel.to_string(),
            account_id: account_id.map(str::to_string),
            sender_id: "user".to_string(),
            chat_id: chat_id.to_string(),
            content: "hello".to_string(),
            media: vec![],
            metadata: serde_json::Value::Null,
            timestamp_ms: 1,
        }
    }

    #[test]
    fn active_conversation_key_separates_channels_with_same_chat_id() {
        let ws = inbound("ws", None, "shared-chat");
        let telegram = inbound("telegram", None, "shared-chat");

        assert_ne!(
            ActiveConversationKey::from_message("default", &ws),
            ActiveConversationKey::from_message("default", &telegram)
        );
    }

    #[test]
    fn active_conversation_key_separates_accounts_with_same_channel_and_chat_id() {
        let primary = inbound("telegram", Some("primary"), "shared-chat");
        let secondary = inbound("telegram", Some("secondary"), "shared-chat");

        assert_ne!(
            ActiveConversationKey::from_message("default", &primary),
            ActiveConversationKey::from_message("default", &secondary)
        );
    }

    fn message(content: &str) -> SteeringMessage {
        SteeringMessage {
            content: content.to_string(),
            channel: "ws".to_string(),
            chat_id: "chat-1".to_string(),
        }
    }

    #[test]
    fn mailbox_preserves_identity_and_fifo_across_message_forks() {
        let mailbox = ConversationMailbox::default();
        let first = inbound("telegram", Some("bot"), "group");
        let mut other = first.clone();
        other.sender_id = "other".into();
        let mut followup = first.clone();
        followup.content = "later".into();
        for item in [first.clone(), other.clone(), followup] {
            mailbox.enqueue(item).unwrap();
        }
        let (mut channel, sender) = mailbox.channel();
        assert!(sender.try_send(message("unattributed")).is_err());
        assert_eq!(channel.drain_for(&first).len(), 1);
        assert!(channel.drain_for(&first).is_empty());
        drop(channel);
        let next = mailbox.next().unwrap();
        assert_eq!(next.sender_id, other.sender_id);
        let (mut channel, _) = mailbox.channel();
        assert!(channel.drain_for(&next).is_empty());
        assert_eq!(mailbox.next().unwrap().content, "later");
        assert!(mailbox.next().is_none());
    }

    #[test]
    fn mailbox_only_steers_plain_text_from_the_same_principal() {
        let active = inbound("ws", None, "room");
        for metadata in [
            serde_json::json!({"sender_role":"admin"}),
            serde_json::json!({"ws_connection_id":"other"}),
            serde_json::json!({"source":"slash_command"}),
        ] {
            let mailbox = ConversationMailbox::default();
            let mut item = active.clone();
            item.metadata = metadata.clone();
            mailbox.enqueue(item).unwrap();
            assert!(mailbox.channel().0.drain_for(&active).is_empty());
            assert_eq!(mailbox.next().unwrap().metadata, metadata);
        }
        let mailbox = ConversationMailbox::default();
        let mut attachment = active.clone();
        attachment.media.push("attachment".into());
        mailbox.enqueue(attachment).unwrap();
        assert!(mailbox.channel().0.drain_for(&active).is_empty());
        assert_eq!(mailbox.next().unwrap().media, vec!["attachment"]);
    }

    #[test]
    fn full_mailbox_returns_the_rejected_envelope_without_evicting_older_work() {
        let mailbox = ConversationMailbox::default();
        for index in 0..MAILBOX_CAPACITY {
            let mut item = inbound("cli", None, "room");
            item.content = index.to_string();
            mailbox.enqueue(item).unwrap();
        }
        let rejected = mailbox.enqueue(inbound("cli", None, "room")).unwrap_err();
        assert_eq!(rejected.content, "hello");
        assert_eq!(mailbox.next().unwrap().content, "0");
        mailbox.enqueue(rejected).unwrap();
    }

    #[tokio::test]
    async fn revoked_receipts_are_skipped_and_shutdown_releases_unclaimed_work() {
        use blockcell_core::message_receipt::{
            cancel_message_receipt, register_message_receipt, MESSAGE_RECEIPT_ID,
        };
        let mailbox = ConversationMailbox::default();
        let (revoked, _receiver) = register_message_receipt();
        let (waiting, mut waiting_rx) = register_message_receipt();
        let mut job = inbound("cron", None, "room");
        job.metadata = serde_json::json!({});
        job.metadata[MESSAGE_RECEIPT_ID] = serde_json::json!(revoked);
        mailbox.enqueue(job.clone()).unwrap();
        cancel_message_receipt(&revoked);
        assert!(mailbox.next().is_none());
        job.metadata[MESSAGE_RECEIPT_ID] = serde_json::json!(waiting);
        mailbox.enqueue(job).unwrap();
        drop(mailbox);
        assert_eq!(
            waiting_rx.try_recv(),
            Err(tokio::sync::oneshot::error::TryRecvError::Closed)
        );
    }

    #[test]
    fn drain_returns_pending_messages_in_send_order() {
        let (mut channel, sender) = SteeringChannel::new(4);

        sender.try_send(message("first")).expect("send first");
        sender.try_send(message("second")).expect("send second");

        assert!(channel.has_pending());
        let drained = channel.drain();

        assert_eq!(drained, vec![message("first"), message("second")]);
        assert!(!channel.has_pending());
        assert!(channel.drain().is_empty());
    }

    #[test]
    fn try_recv_returns_none_when_empty() {
        let (mut channel, _sender) = SteeringChannel::new(1);

        assert_eq!(channel.try_recv(), None);
        assert!(!channel.has_pending());
    }

    #[tokio::test]
    async fn send_reports_closed_channel() {
        let (channel, sender) = SteeringChannel::new(1);
        drop(channel);

        let result = sender.send(message("closed")).await;

        assert!(result.is_err());
    }

    #[test]
    fn steering_queue_full_rejects_newest_without_waiting() {
        let (mut channel, sender) = SteeringChannel::new(1);
        assert_eq!(
            sender.try_route(message("first")),
            SteeringRouteOutcome::Enqueued
        );

        assert_eq!(
            sender.try_route(message("second")),
            SteeringRouteOutcome::Full
        );
        assert_eq!(channel.drain(), vec![message("first")]);
    }
}
