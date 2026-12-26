use super::{new_confirm_request_id, ConfirmRequest, InboundMessage, OutboundMessage};
use std::collections::HashMap;
use std::sync::Arc;
use tokio::sync::{broadcast, mpsc, Mutex};
use tracing::{info, warn};

#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub(super) struct PendingWsConfirmScope {
    pub(super) agent_id: String,
    pub(super) chat_id: String,
    pub(super) ws_connection_id: Option<String>,
}

#[derive(Default)]
pub(super) struct WsConfirmations {
    pub(super) streams: super::web_runs::Streams,
    pub(super) web_receipts: HashMap<String, (String, Option<super::web_push::Target>)>,
    pub(super) pending: HashMap<String, PendingWsConfirm>,
    grants: std::collections::HashSet<PendingWsConfirmScope>,
}

impl WsConfirmations {
    fn expire(&mut self, events: &broadcast::Sender<String>) {
        for (id, pending) in self
            .pending
            .extract_if(|_, pending| pending.response_tx.is_closed())
        {
            let scope = pending.scope;
            let _ = events.send(
                serde_json::json!({"type":"confirm_expired", "request_id":id,
                "channel":"ws", "agent_id":scope.agent_id, "chat_id":scope.chat_id,
                "ws_connection_id":scope.ws_connection_id})
                .to_string(),
            );
        }
    }

    pub(super) fn set_mode(
        &mut self,
        scope: &PendingWsConfirmScope,
        full: bool,
        request: Option<&str>,
    ) -> Result<Vec<String>, &'static str> {
        if !full {
            self.grants.remove(scope);
            return Ok(Vec::new());
        }
        if scope.ws_connection_id.is_none()
            || self.grants.len() >= 4096 && !self.grants.contains(scope)
        {
            return Err("无法创建会话授权");
        }
        let mut approved = Vec::new();
        if let Some(id) = request {
            if self
                .pending
                .get(id)
                .is_none_or(|pending| pending.scope != *scope)
            {
                return Err("审批已失效");
            }
            let pending = self.pending.remove(id).ok_or("审批已失效")?;
            pending.response_tx.send(true).map_err(|_| "审批已失效")?;
            approved.push(id.to_owned());
        }
        self.grants.insert(scope.clone());
        for (id, pending) in self
            .pending
            .extract_if(|_, pending| pending.scope == *scope)
        {
            if pending.response_tx.send(true).is_ok() {
                approved.push(id);
            }
        }
        Ok(approved)
    }

    pub(super) fn disconnect(&mut self, connection: &str) {
        self.grants
            .retain(|scope| scope.ws_connection_id.as_deref() != Some(connection));
        self.pending
            .retain(|_, pending| pending.scope.ws_connection_id.as_deref() != Some(connection));
    }
}

pub(super) struct PendingWsConfirm {
    pub(super) scope: PendingWsConfirmScope,
    pub(super) prompt: serde_json::Value,
    pub(super) response_tx: tokio::sync::oneshot::Sender<bool>,
}

#[derive(Debug, Clone, Eq, Hash, PartialEq)]
pub(super) struct PendingChannelConfirmScope {
    channel: String,
    account_id: Option<String>,
    pub(super) chat_id: String,
    sender_id: String,
}

impl PendingChannelConfirmScope {
    pub(super) fn new(
        channel: &str,
        account_id: Option<&str>,
        chat_id: &str,
        sender_id: &str,
    ) -> Self {
        Self {
            channel: channel.to_string(),
            account_id: account_id.map(str::to_string),
            chat_id: chat_id.to_string(),
            sender_id: sender_id.to_string(),
        }
    }
}

pub(super) struct PendingChannelConfirm {
    pub(super) request_id: String,
    pub(super) response_tx: tokio::sync::oneshot::Sender<bool>,
}

fn register_channel_confirm(
    map: &mut HashMap<PendingChannelConfirmScope, PendingChannelConfirm>,
    scope: PendingChannelConfirmScope,
    pending: PendingChannelConfirm,
) -> bool {
    map.retain(|_, pending| !pending.response_tx.is_closed());
    if pending.response_tx.is_closed() {
        return false;
    }
    if map.contains_key(&scope) {
        let _ = pending.response_tx.send(false);
        return false;
    }
    map.insert(scope, pending);
    true
}

fn deliver_channel_confirm(pending: PendingChannelConfirm, approved: bool) -> bool {
    // The runtime owns the deadline. send() atomically detects a receiver
    // dropped by timeout/cancellation, including races after map removal.
    pending.response_tx.send(approved).is_ok()
}

fn parse_channel_reply(text: &str) -> Option<(&str, bool)> {
    let mut parts = text.split_whitespace();
    let approved = match parts.next()?.to_ascii_lowercase().as_str() {
        "y" | "yes" | "允许" | "确认" | "同意" | "ok" => true,
        "n" | "no" | "拒绝" | "不允许" | "不同意" | "不确认" => false,
        _ => return None,
    };
    let request_id = parts.next()?;
    parts.next().is_none().then_some((request_id, approved))
}

pub(super) type ChannelConfirms =
    Arc<Mutex<HashMap<PendingChannelConfirmScope, PendingChannelConfirm>>>;

#[derive(Clone, Default)]
pub(super) struct ConfirmationService {
    pub(super) ws: Arc<Mutex<WsConfirmations>>,
    pub(super) channels: ChannelConfirms,
}

impl ConfirmationService {
    pub(super) async fn run(
        self,
        mut requests: mpsc::Receiver<ConfirmRequest>,
        events: broadcast::Sender<String>,
        outbound: mpsc::Sender<OutboundMessage>,
        mut shutdown: broadcast::Receiver<()>,
    ) {
        let mut cleanup = tokio::time::interval(std::time::Duration::from_secs(1));
        cleanup.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            let req = tokio::select! {
                req = requests.recv() => match req {
                    Some(req) => req,
                    None => break,
                },
                _ = shutdown.recv() => break,
                _ = cleanup.tick() => {
                    self.ws.lock().await.expire(&events);
                    self.channels.lock().await.retain(|_, pending| !pending.response_tx.is_closed());
                    continue;
                }
            };
            if req.response_tx.is_closed() {
                continue;
            }
            if req.channel == "ws" {
                self.prompt_ws(req, &events).await;
            } else {
                tokio::select! {
                    _ = shutdown.recv() => break,
                    _ = self.prompt_channel(req, &outbound) => {}
                }
            }
        }
        *self.ws.lock().await = WsConfirmations::default();
        self.channels.lock().await.clear();
    }

    async fn prompt_ws(&self, req: ConfirmRequest, events: &broadcast::Sender<String>) {
        let request_id = new_confirm_request_id();
        let agent_id = req.agent_id.unwrap_or_else(|| "default".to_string());
        let chat_id = req.chat_id;
        let ws_connection_id = req.ws_connection_id;
        let Some(ws_connection_id) = ws_connection_id else {
            warn!(
                agent_id = %agent_id,
                chat_id = %chat_id,
                tool = %req.tool_name,
                "Rejecting ws confirmation request without a WebSocket connection binding"
            );
            let _ = req.response_tx.send(false);
            return;
        };
        let event = serde_json::json!({
            "type": "confirm_request", "channel":"ws", "request_id": request_id,
            "tool_name": req.tool_name, "description": req.description, "paths": req.paths,
            "agent_id": agent_id, "chat_id": chat_id, "ws_connection_id": ws_connection_id,
        });
        {
            let mut state = self.ws.lock().await;
            let scope = PendingWsConfirmScope {
                agent_id: agent_id.clone(),
                chat_id: chat_id.clone(),
                ws_connection_id: Some(ws_connection_id.clone()),
            };
            if state.grants.contains(&scope) {
                info!(%agent_id, %chat_id, tool = %req.tool_name, "Session full access approved tool");
                let _ = req.response_tx.send(true);
                return;
            }
            if let Some((_, Some(target))) = ws_connection_id
                .strip_prefix("web2:")
                .and_then(|id| state.web_receipts.get(id))
            {
                target.notify("waiting");
            }
            let map = &mut state.pending;
            map.insert(
                request_id.clone(),
                PendingWsConfirm {
                    scope,
                    prompt: event.clone(),
                    response_tx: req.response_tx,
                },
            );
        }
        if ws_connection_id.starts_with("web2:")
            && !super::web_runs::may_decide(&event, super::mcp::is_desktop())
        {
            let _ = events.send(serde_json::json!({"type":"agent_stage","channel":"ws","agent_id":agent_id,
                "chat_id":chat_id,"ws_connection_id":ws_connection_id,"stage":"请在电脑端处理敏感授权"}).to_string());
        } else {
            let _ = events.send(event.to_string());
        }
    }

    async fn prompt_channel(
        &self,
        req: ConfirmRequest,
        outbound_tx: &mpsc::Sender<OutboundMessage>,
    ) {
        let confirm_scope = PendingChannelConfirmScope::new(
            &req.channel,
            req.account_id.as_deref(),
            &req.chat_id,
            &req.sender_id,
        );
        let request_id = new_confirm_request_id();
        {
            let mut map = self.channels.lock().await;
            if !register_channel_confirm(
                &mut map,
                confirm_scope.clone(),
                PendingChannelConfirm {
                    request_id: request_id.clone(),
                    response_tx: req.response_tx,
                },
            ) {
                warn!(
                    ?confirm_scope,
                    "Rejecting overlapping channel confirmation request"
                );
                return;
            }
        }
        let prompt = format!(
            "⚠️ 工具 {} 需要访问以下路径：
{}

确认编号：{request_id}
允许请完整回复：
yes {request_id}
拒绝请完整回复：
no {request_id}",
            req.tool_name,
            req.paths.join("\n"),
        );
        let mut outbound = OutboundMessage::new(&req.channel, &req.chat_id, &prompt);
        outbound.account_id = req.account_id;
        outbound.metadata = serde_json::json!({
            "confirm_request": true,
            "confirm_request_id": request_id,
        });
        if outbound_tx.send(outbound).await.is_err() {
            self.rollback(&confirm_scope, &request_id).await;
        } else {
            info!(?confirm_scope, %request_id, tool = %req.tool_name, "Sent confirm_request to channel");
        }
    }

    async fn rollback(&self, scope: &PendingChannelConfirmScope, request_id: &str) {
        let mut map = self.channels.lock().await;
        if map
            .get(scope)
            .is_some_and(|pending| pending.request_id == request_id)
        {
            if let Some(pending) = map.remove(scope) {
                let _ = pending.response_tx.send(false);
            }
        }
    }
}

pub(super) async fn consume_channel_reply(
    channels: &ChannelConfirms,
    msg: &InboundMessage,
) -> bool {
    let Some((request_id, approved)) = parse_channel_reply(&msg.content) else {
        return false;
    };
    let scope = PendingChannelConfirmScope::new(
        &msg.channel,
        msg.account_id.as_deref(),
        &msg.chat_id,
        &msg.sender_id,
    );
    let pending = {
        let mut map = channels.lock().await;
        map.retain(|_, pending| !pending.response_tx.is_closed());
        if !map
            .get(&scope)
            .is_some_and(|pending| pending.request_id == request_id)
        {
            return false;
        }
        map.remove(&scope)
    };
    let Some(pending) = pending else {
        return false;
    };
    info!(?scope, request_id = %pending.request_id, "Channel confirm reply intercepted");
    deliver_channel_confirm(pending, approved)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::sync::oneshot;

    #[test]
    fn expired_confirmation_does_not_consume_next_message() {
        let (tx, rx) = tokio::sync::oneshot::channel();
        drop(rx); // The runtime timeout/cancellation drops this receiver.
        assert!(!deliver_channel_confirm(
            PendingChannelConfirm {
                request_id: "expired".into(),
                response_tx: tx,
            },
            false
        ));
    }

    #[test]
    fn expired_confirmation_allows_replacement_but_live_overlap_is_rejected() {
        let scope = PendingChannelConfirmScope::new("telegram", Some("a"), "chat", "user");
        let mut map = HashMap::new();
        let (old_tx, old_rx) = tokio::sync::oneshot::channel();
        assert!(register_channel_confirm(
            &mut map,
            scope.clone(),
            PendingChannelConfirm {
                request_id: "old".into(),
                response_tx: old_tx,
            }
        ));
        drop(old_rx);
        let (new_tx, mut new_rx) = tokio::sync::oneshot::channel();
        assert!(register_channel_confirm(
            &mut map,
            scope.clone(),
            PendingChannelConfirm {
                request_id: "new".into(),
                response_tx: new_tx,
            }
        ));
        let (overlap_tx, mut overlap_rx) = tokio::sync::oneshot::channel();
        assert!(!register_channel_confirm(
            &mut map,
            scope.clone(),
            PendingChannelConfirm {
                request_id: "overlap".into(),
                response_tx: overlap_tx,
            }
        ));
        assert_eq!(overlap_rx.try_recv(), Ok(false));
        let pending = map.remove(&scope).unwrap();
        assert_eq!(pending.request_id, "new");
        assert!(deliver_channel_confirm(pending, true));
        assert_eq!(new_rx.try_recv(), Ok(true));
        assert!(map.is_empty());
    }

    #[test]
    fn live_confirmation_denial_is_delivered_once() {
        let (tx, mut rx) = tokio::sync::oneshot::channel();
        assert!(deliver_channel_confirm(
            PendingChannelConfirm {
                request_id: "live".into(),
                response_tx: tx,
            },
            false
        ));
        assert_eq!(rx.try_recv(), Ok(false));
    }

    #[test]
    fn test_confirm_request_id_is_random_uuid_not_timestamp() {
        let first = new_confirm_request_id();
        let second = new_confirm_request_id();

        assert_ne!(first, second);
        assert!(first.starts_with("confirm_"));
        assert_eq!("confirm_".len() + 32, first.len());
        assert!(first["confirm_".len()..]
            .chars()
            .all(|ch| ch.is_ascii_hexdigit()));
    }

    #[tokio::test]
    async fn stale_or_incomplete_replies_cannot_consume_a_replacement() {
        let service = ConfirmationService::default();
        let (outbound, mut prompts) = mpsc::channel(1);
        let (old, expired) = request("telegram");
        service.prompt_channel(old, &outbound).await;
        let old_prompt = prompts.recv().await.unwrap();
        let stale = old_prompt.metadata["confirm_request_id"].as_str().unwrap();
        drop(expired);
        let (new, mut answer) = request("telegram");
        service.prompt_channel(new, &outbound).await;
        let prompt = prompts.recv().await.unwrap();
        let id = prompt.metadata["confirm_request_id"].as_str().unwrap();
        assert!(prompt.content.contains(&format!("yes {id}")));
        assert!(prompt.content.contains(&format!("no {id}")));
        let mut msg = InboundMessage::cli("");
        msg.channel = "telegram".into();
        msg.chat_id = "chat".into();
        msg.account_id = Some("bot-a".into());
        for text in [
            "yes".into(),
            "no".into(),
            "允许".into(),
            format!("yes {stale}"),
            format!("no {stale}"),
            format!("yes {id} extra"),
            format!("maybe {id}"),
        ] {
            msg.content = text;
            assert!(!consume_channel_reply(&service.channels, &msg).await);
            assert_eq!(answer.try_recv(), Err(oneshot::error::TryRecvError::Empty));
        }
        msg.content = format!(" YES {id} ");
        assert!(consume_channel_reply(&service.channels, &msg).await);
        assert_eq!(answer.try_recv(), Ok(true));
        assert!(!consume_channel_reply(&service.channels, &msg).await);
    }

    #[test]
    fn channel_confirmation_scope_includes_account_and_sender() {
        let base = PendingChannelConfirmScope::new("telegram", Some("bot-a"), "chat-1", "user-1");
        let other_account =
            PendingChannelConfirmScope::new("telegram", Some("bot-b"), "chat-1", "user-1");
        let other_sender =
            PendingChannelConfirmScope::new("telegram", Some("bot-a"), "chat-1", "user-2");

        assert_ne!(base, other_account);
        assert_ne!(base, other_sender);
    }

    fn request(channel: &str) -> (ConfirmRequest, oneshot::Receiver<bool>) {
        let (response_tx, receiver) = oneshot::channel();
        (
            ConfirmRequest {
                description: serde_json::Value::Null,
                tool_name: "read_file".into(),
                paths: vec!["/example".into()],
                response_tx,
                agent_id: Some("agent-a".into()),
                channel: channel.into(),
                account_id: Some("bot-a".into()),
                chat_id: "chat".into(),
                sender_id: "user".into(),
                ws_connection_id: None,
            },
            receiver,
        )
    }

    #[tokio::test]
    async fn full_access_is_bound_to_connection_agent_and_chat() {
        let service = ConfirmationService::default();
        let (events, mut prompts) = broadcast::channel(8);
        let scope = PendingWsConfirmScope {
            agent_id: "agent-a".into(),
            chat_id: "chat".into(),
            ws_connection_id: Some("owner".into()),
        };
        let prompt = |connection: &str, agent: &str, chat: &str| {
            let (mut req, answer) = request("ws");
            req.ws_connection_id = Some(connection.into());
            req.agent_id = Some(agent.into());
            req.chat_id = chat.into();
            (req, answer)
        };
        let (req, answer) = prompt("owner", "agent-a", "chat");
        service.prompt_ws(req, &events).await;
        let event: serde_json::Value =
            serde_json::from_str(&prompts.recv().await.unwrap()).unwrap();
        let id = event["request_id"].as_str().unwrap();
        let mut state = service.ws.lock().await;
        assert!(state.set_mode(&scope, true, Some("expired")).is_err());
        assert_eq!(state.set_mode(&scope, true, Some(id)).unwrap(), vec![id]);
        drop(state);
        assert!(answer.await.unwrap());
        let (req, mut answer) = prompt("owner", "agent-a", "chat");
        service.prompt_ws(req, &events).await;
        assert_eq!(answer.try_recv(), Ok(true));
        assert!(prompts.try_recv().is_err());
        for (conn, agent, chat) in [
            ("other", "agent-a", "chat"),
            ("owner", "other", "chat"),
            ("owner", "agent-a", "other"),
        ] {
            let (req, mut answer) = prompt(conn, agent, chat);
            service.prompt_ws(req, &events).await;
            assert!(prompts.try_recv().is_ok());
            assert!(answer.try_recv().is_err());
        }
        let mut state = service.ws.lock().await;
        state.set_mode(&scope, false, None).unwrap();
        assert!(!state.grants.contains(&scope));
        state.set_mode(&scope, true, None).unwrap();
        state.disconnect("owner");
        assert!(state.grants.is_empty());
    }

    #[tokio::test]
    async fn expired_ws_confirmation_notifies_only_originating_scope_once() {
        let service = ConfirmationService::default();
        let (events, mut prompts) = broadcast::channel(4);
        let (mut req, answer) = request("ws");
        req.ws_connection_id = Some("owner".into());
        service.prompt_ws(req, &events).await;
        let request: serde_json::Value =
            serde_json::from_str(&prompts.try_recv().unwrap()).unwrap();
        drop(answer);
        let mut state = service.ws.lock().await;
        state.expire(&events);
        state.expire(&events);
        let expired: serde_json::Value =
            serde_json::from_str(&prompts.try_recv().unwrap()).unwrap();
        assert_eq!(expired["type"], "confirm_expired");
        for field in ["request_id", "agent_id", "chat_id", "ws_connection_id"] {
            assert_eq!(expired[field], request[field]);
        }
        assert!(prompts.try_recv().is_err());
    }

    #[tokio::test]
    async fn unbound_ws_request_is_denied_without_broadcast() {
        let service = ConfirmationService::default();
        let (events, mut events_rx) = broadcast::channel(1);
        let (req, mut answer) = request("ws");
        service.prompt_ws(req, &events).await;
        assert_eq!(answer.try_recv(), Ok(false));
        assert!(events_rx.try_recv().is_err());
        assert!(service.ws.lock().await.pending.is_empty());
    }

    #[tokio::test]
    async fn failed_prompt_denies_only_its_own_request() {
        let service = ConfirmationService::default();
        let (outbound, receiver) = mpsc::channel(1);
        drop(receiver);
        let (req, mut answer) = request("telegram");
        service.prompt_channel(req, &outbound).await;
        assert_eq!(answer.try_recv(), Ok(false));
        assert!(service.channels.lock().await.is_empty());

        let (outbound, mut receiver) = mpsc::channel(1);
        let (req, mut replacement) = request("telegram");
        service.prompt_channel(req, &outbound).await;
        let prompt = receiver.try_recv().unwrap();
        assert_eq!(prompt.account_id.as_deref(), Some("bot-a"));
        assert_eq!(prompt.metadata["confirm_request"], true);
        let scope = PendingChannelConfirmScope::new("telegram", Some("bot-a"), "chat", "user");
        service.rollback(&scope, "old").await;
        assert_eq!(
            replacement.try_recv(),
            Err(oneshot::error::TryRecvError::Empty)
        );
        let pending = service.channels.lock().await;
        assert_eq!(
            Some(pending[&scope].request_id.as_str()),
            prompt.metadata["confirm_request_id"].as_str()
        );
    }

    #[tokio::test]
    async fn shutdown_releases_confirm_blocked_on_full_outbound_queue() {
        let service = ConfirmationService::default();
        let (events, _) = broadcast::channel(1);
        let (outbound, _receiver) = mpsc::channel(1);
        let _occupied = outbound.clone().reserve_owned().await.unwrap();
        let (requests, receiver) = mpsc::channel(1);
        let (shutdown, stop) = broadcast::channel(1);
        let worker = tokio::spawn(service.clone().run(receiver, events, outbound, stop));
        let (req, answer) = request("telegram");
        requests.send(req).await.unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(2), async {
            while service.channels.lock().await.is_empty() {
                tokio::task::yield_now().await;
            }
            shutdown.send(()).unwrap();
            worker.await.unwrap();
            assert!(answer.await.is_err());
            assert!(service.channels.lock().await.is_empty());
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn shutdown_releases_ws_and_channel_waiters_with_live_senders() {
        let service = ConfirmationService::default();
        let (events, mut events_rx) = broadcast::channel(1);
        let (outbound, mut outbound_rx) = mpsc::channel(1);
        let (requests, receiver) = mpsc::channel(2);
        let (shutdown, stop) = broadcast::channel(1);
        let worker = tokio::spawn(service.clone().run(receiver, events, outbound, stop));
        let (mut ws, ws_answer) = request("ws");
        ws.ws_connection_id = Some("origin".into());
        let (channel, channel_answer) = request("telegram");
        requests.send(ws).await.unwrap();
        requests.send(channel).await.unwrap();
        let event: serde_json::Value =
            serde_json::from_str(&events_rx.recv().await.unwrap()).unwrap();
        assert_eq!(event["ws_connection_id"], "origin");
        assert_eq!(event["agent_id"], "agent-a");
        assert_eq!(event["chat_id"], "chat");
        outbound_rx.recv().await.unwrap();
        shutdown.send(()).unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(2), worker)
            .await
            .unwrap()
            .unwrap();
        assert!(requests.is_closed());
        assert!(service.ws.lock().await.pending.is_empty());
        assert!(service.channels.lock().await.is_empty());
        assert!(ws_answer.await.is_err());
        assert!(channel_answer.await.is_err());
    }
}
