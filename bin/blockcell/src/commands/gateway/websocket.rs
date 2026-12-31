use super::*;
use crate::commands::gateway::chat::assign_session_id;
use crate::commands::slash_commands::{CommandContext, CommandResult, SLASH_COMMAND_HANDLER};
// ---------------------------------------------------------------------------
// P0: WebSocket with structured protocol
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Eq, Hash, PartialEq)]
struct WsSessionScope {
    agent_id: String,
    chat_id: String,
}

#[derive(Default)]
struct WebRunSubscriptions(HashMap<String, WsSessionScope>);

impl WebRunSubscriptions {
    fn register(&mut self, reply: &serde_json::Value) {
        if reply["status"] != "accepted" { return; }
        if let (Some(owner), Some(agent), Some(chat)) = (
            reply["ws_connection_id"].as_str(), reply["agent_id"].as_str(), reply["chat_id"].as_str(),
        ) {
            self.0.insert(owner.into(), WsSessionScope { agent_id: agent.into(), chat_id: chat.into() });
        }
    }

    fn accepts(&mut self, message: &str) -> bool {
        let Ok(event) = serde_json::from_str::<WsEventRouting>(message) else { return false; };
        let Some(owner) = event.ws_connection_id.as_deref() else { return false; };
        let Some(scope) = self.0.get(owner) else { return false; };
        if event.channel.as_deref() != Some("ws")
            || event.agent_id.as_deref() != Some(scope.agent_id.as_str())
            || event.chat_id.as_deref() != Some(scope.chat_id.as_str())
        {
            return false;
        }
        match event.event_type.as_deref() {
            Some("web_status") => {
                self.0.remove(owner);
                true
            }
            Some(
                "confirm_request" | "confirm_expired" | "error" | "token" | "stream_reset"
                | "thinking" | "agent_stage" | "coding_team" | "tool_call_start" | "tool_call_result"
                | "message_done" | "session_renamed",
            ) => true,
            _ => false,
        }
    }
}

/// Only the fields needed to route a broadcast event to a connection. Used
/// instead of `serde_json::Value` so visibility checks skip the heavy payload
/// (`content`/`token`/…) without allocating a full JSON tree — this runs once
/// per event *per connection* on the streaming hot path.
#[derive(Deserialize)]
struct WsEventRouting<'a> {
    #[serde(rename = "type", borrow, default)]
    event_type: Option<std::borrow::Cow<'a, str>>,
    #[serde(borrow, default)]
    channel: Option<std::borrow::Cow<'a, str>>,
    #[serde(borrow, default)]
    chat_id: Option<std::borrow::Cow<'a, str>>,
    #[serde(borrow, default)]
    agent_id: Option<std::borrow::Cow<'a, str>>,
    #[serde(borrow, default)]
    ws_connection_id: Option<std::borrow::Cow<'a, str>>,
}

const MAX_WS_MESSAGE_BYTES: usize = 1024 * 1024;
const MAX_WS_MESSAGES_PER_WINDOW: usize = 60;
const WS_RATE_LIMIT_WINDOW: std::time::Duration = std::time::Duration::from_secs(10);

fn ws_inbound_message_size(msg: &WsMessage) -> usize {
    match msg {
        WsMessage::Text(text) => text.len(),
        WsMessage::Binary(bytes) | WsMessage::Ping(bytes) | WsMessage::Pong(bytes) => bytes.len(),
        WsMessage::Close(_) => 0,
    }
}

fn ws_inbound_message_within_size_limit(msg: &WsMessage) -> bool {
    ws_inbound_message_size(msg) <= MAX_WS_MESSAGE_BYTES
}

// Combined size + rate-limit gate. The runtime loop inlines these checks (so it
// can emit distinct log messages per rejection reason); this helper exists to
// unit-test the combined policy.
#[cfg(test)]
fn ws_inbound_message_allowed(
    msg: &WsMessage,
    limiter: &mut WsRateLimiter,
    now: std::time::Instant,
) -> bool {
    if !ws_inbound_message_within_size_limit(msg) {
        return false;
    }
    if matches!(msg, WsMessage::Close(_)) {
        return true;
    }
    limiter.allow(now)
}

struct WsRateLimiter {
    capacity: usize,
    window: std::time::Duration,
    seen_at: std::collections::VecDeque<std::time::Instant>,
}

impl WsRateLimiter {
    fn new(capacity: usize, window: std::time::Duration) -> Self {
        Self {
            capacity,
            window,
            seen_at: std::collections::VecDeque::new(),
        }
    }

    fn allow(&mut self, now: std::time::Instant) -> bool {
        while self
            .seen_at
            .front()
            .is_some_and(|seen| now.duration_since(*seen) >= self.window)
        {
            self.seen_at.pop_front();
        }

        if self.seen_at.len() >= self.capacity {
            return false;
        }

        self.seen_at.push_back(now);
        true
    }
}

fn ws_event_visible_to_connection(
    subscriptions: &std::collections::HashSet<WsSessionScope>,
    connection_id: &str,
    msg: &str,
) -> bool {
    let Ok(event) = serde_json::from_str::<WsEventRouting>(msg) else {
        return false;
    };

    let event_type = event.event_type.as_deref().unwrap_or("");
    if (event_type.starts_with("artifact_")
        || matches!(
            event_type,
            "work_summary" | "knowledge_sources" | "knowledge_draft" | "coding_team" | "plugin_check"
        ))
        && (event.ws_connection_id.as_deref() != Some(connection_id)
            || connection_id.is_empty()
            || event.agent_id.as_deref().unwrap_or_default().is_empty())
    {
        return false;
    }
    if matches!(
        event_type,
        "skills_updated"
            | "evolution_triggered"
            | "evolution_resumed"
            | "evolution_stopped"
            | "evolution_deleted"
    ) {
        return true;
    }

    if event.channel.as_deref() != Some("ws") {
        return false;
    }

    let chat_id = match event.chat_id.as_deref() {
        Some(c) if !c.is_empty() => c,
        _ => return false,
    };

    let agent_id = event.agent_id.as_deref().unwrap_or("default");

    if !subscriptions.contains(&WsSessionScope {
        agent_id: agent_id.to_string(),
        chat_id: chat_id.to_string(),
    }) {
        return false;
    }

    if let Some(expected_connection_id) = event.ws_connection_id.as_deref() {
        return expected_connection_id == connection_id;
    }

    true
}

fn ws_confirm_response_allowed(
    subscriptions: &std::collections::HashSet<WsSessionScope>,
    connection_id: &str,
    pending: &PendingWsConfirmScope,
) -> bool {
    let subscribed = subscriptions.contains(&WsSessionScope {
        agent_id: pending.agent_id.clone(),
        chat_id: pending.chat_id.clone(),
    });
    if !subscribed {
        return false;
    }

    match pending.ws_connection_id.as_deref() {
        Some(expected) => expected == connection_id,
        None => false,
    }
}

fn enqueue_ws_inbound(
    inbound: &mpsc::Sender<InboundMessage>,
    errors: &mpsc::Sender<String>,
    msg: InboundMessage,
) {
    let (msg, reason) = match inbound.try_send(msg) {
        Ok(()) => return,
        Err(mpsc::error::TrySendError::Full(msg)) => (msg, "Gateway queue full; retry later"),
        Err(mpsc::error::TrySendError::Closed(msg)) => (msg, "Gateway shutting down"),
    };
    let agent_id = msg
        .metadata
        .get("route_agent_id")
        .and_then(|value| value.as_str())
        .unwrap_or("default");
    if let Err(error) = errors
        .try_send(WsEvent::error(agent_id.to_string(), msg.chat_id, reason.to_string()).to_json())
    {
        warn!(%error, "WebSocket queue rejection could not be delivered");
    }
}

pub(super) async fn handle_ws_upgrade(
    ws: WebSocketUpgrade,
    State(state): State<GatewayState>,
    req: axum::extract::Request,
) -> impl IntoResponse {
    let requested_protocol = req
        .headers()
        .get(header::SEC_WEBSOCKET_PROTOCOL)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| {
            value
                .split(',')
                .map(str::trim)
                .find(|protocol| protocol.starts_with("blockcell-auth."))
                .map(str::to_string)
        });
    // Validate token inside the WS handler so we can close with code 4401
    // instead of rejecting the HTTP upgrade with 401 (which gives client code 1006).
    let mut lease = None;
    let token_valid = match &state.api_token {
        Some(t) if !t.is_empty() => {
            let auth_header = req
                .headers()
                .get(header::AUTHORIZATION)
                .and_then(|v| v.to_str().ok());
            let protocol_token = requested_protocol
                .as_deref()
                .and_then(token_from_websocket_protocol);
            let supplied = auth_header.and_then(|value| value.strip_prefix("Bearer "))
                .or(protocol_token.as_deref()).unwrap_or_default();
            if secure_eq(supplied, t) {
                true
            } else if let Some(secret) = supplied.strip_prefix("web2_") {
                lease = state.web_access.lock().await.authenticate(secret);
                lease.is_some()
            } else {
                false
            }
        }
        _ => true, // no token configured → open access
    };

    let ws = if let Some(protocol) = requested_protocol {
        ws.protocols([protocol])
    } else {
        ws
    };
    ws.max_message_size(MAX_WS_MESSAGE_BYTES)
        .max_frame_size(MAX_WS_MESSAGE_BYTES)
        .on_upgrade(move |socket| async move {
            if !token_valid {
                let mut socket = socket;
                let _ = socket
                    .send(WsMessage::Close(Some(axum::extract::ws::CloseFrame {
                        code: 4401,
                        reason: std::borrow::Cow::Borrowed("Unauthorized"),
                    })))
                    .await;
                return;
            }
            handle_ws_connection(socket, state, lease).await;
        })
}

fn token_from_websocket_protocol(header: &str) -> Option<String> {
    let encoded = header
        .split(',')
        .map(str::trim)
        .find_map(|protocol| protocol.strip_prefix("blockcell-auth."))?;
    if encoded.is_empty() || encoded.len() % 2 != 0 {
        return None;
    }
    let bytes = (0..encoded.len())
        .step_by(2)
        .map(|index| u8::from_str_radix(&encoded[index..index + 2], 16).ok())
        .collect::<Option<Vec<_>>>()?;
    String::from_utf8(bytes).ok()
}

fn with_ws_session_handle(event: String) -> String {
    let Ok(mut value) = serde_json::from_str::<serde_json::Value>(&event) else {
        return event;
    };
    if value.get("channel").and_then(serde_json::Value::as_str) != Some("ws") {
        return event;
    }
    let Some(chat_id) = value.get("chat_id").and_then(serde_json::Value::as_str) else {
        return event;
    };
    let key = blockcell_core::session_key::build_session_key("ws", chat_id);
    value["session_id"] =
        blockcell_core::session_id_from_file_stem(&blockcell_core::session_file_stem(&key)).into();
    value.to_string()
}

async fn set_ws_permission(
    state: &GatewayState,
    connection: &str,
    frame: &serde_json::Value,
) -> String {
    let agent = frame["agent_id"].as_str().unwrap_or_default();
    let chat = frame["chat_id"].as_str().unwrap_or_default();
    let mode = frame["mode"].as_str().unwrap_or_default();
    let change = frame["change_id"].as_str().unwrap_or_default();
    let mut reply = serde_json::json!({"type":"permission_state", "agent_id":agent, "chat_id":chat, "change_id":change});
    let result = if state.api_token.as_deref().is_none_or(str::is_empty) {
        Err("请先为网关配置认证令牌")
    } else if chat.is_empty()
        || chat.trim() != chat
        || chat == "default"
        || chat.len() > 512
        || change.is_empty()
        || change.len() > 128
        || !matches!(mode, "default" | "full_access")
        || !state.config.agent_exists(agent)
        || frame.get("request_id").is_some_and(|id| !id.is_string())
    {
        Err("无效的会话权限请求")
    } else {
        let scope = PendingWsConfirmScope {
            agent_id: agent.into(),
            chat_id: chat.into(),
            ws_connection_id: Some(connection.into()),
        };
        state.pending_confirms.lock().await.set_mode(
            &scope,
            mode == "full_access",
            frame["request_id"].as_str(),
        )
    };
    match result {
        Ok(approved) => {
            info!(%agent, %chat, %mode, "WebSocket session permission changed");
            reply["mode"] = mode.into();
            reply["approved"] = approved.into();
        }
        Err(error) => reply["error"] = error.into(),
    }
    reply.to_string()
}

async fn handle_ws_connection(
    socket: WebSocket,
    state: GatewayState,
    lease: Option<web_access::Lease>,
) {
    info!("WebSocket client connected");

    let (mut ws_sender, mut ws_receiver) = socket.split();
    let mut broadcast_rx = state
        .pending_confirms
        .lock()
        .await
        .streams
        .output
        .as_ref()
        .unwrap_or(&state.ws_broadcast)
        .subscribe();
    let subscriptions = Arc::new(Mutex::new(std::collections::HashSet::new()));
    let web_owners = Arc::new(Mutex::new(WebRunSubscriptions::default()));
    let send_owners = Arc::clone(&web_owners);
    let (direct_tx, mut direct_rx) = mpsc::channel::<String>(16);
    let connection_id = format!("ws_{}", uuid::Uuid::new_v4().simple());

    use futures::SinkExt;
    use futures::StreamExt;

    // Task: forward broadcast events to this WS client
    let send_subscriptions = Arc::clone(&subscriptions);
    let send_connection_id = connection_id.clone();
    let (watch_tx, mut watch_rx) = tokio::sync::watch::channel::<Option<(String,String)>>(None);
    let observer = state.clone();
    let remote = lease.is_some();
    let observer_lease = lease.clone();
    let expiry = web_access::Lease::wait(lease.clone());
    let mut send_task = tokio::spawn(async move {
        tokio::pin!(expiry);
        let mut direct_open = true;
        let mut refresh = None;
        loop {
            tokio::select! {
                biased;
                _ = &mut expiry => {
                    let _ = ws_sender.send(WsMessage::Close(Some(axum::extract::ws::CloseFrame {
                        code: 4401, reason: "Session expired".into(),
                    }))).await;
                    break;
                }
                changed = watch_rx.changed() => {
                    if changed.is_err() { break; }
                    refresh = Some(tokio::time::Instant::now());
                }
                _ = tokio::time::sleep_until(refresh.unwrap_or_else(tokio::time::Instant::now)), if refresh.is_some() => {
                    refresh = None;
                    let Some(key) = watch_rx.borrow().clone() else { continue };
                    if key.1.is_empty() { continue; }
                    let reply = web_runs::observe(&observer,&key,remote,&send_connection_id).await;
                    if observer_lease.as_ref().is_some_and(web_access::Lease::expired) { continue; }
                    if !watch_rx.has_changed().unwrap_or(true) && ws_sender.send(WsMessage::Text(reply.to_string())).await.is_err() { break; }
                }
                direct = direct_rx.recv(), if direct_open => {
                    let Some(msg) = direct else {
                        direct_open = false;
                        continue;
                    };
                    if ws_sender.send(WsMessage::Text(with_ws_session_handle(msg))).await.is_err() {
                        break;
                    }
                }
                received = broadcast_rx.recv() => {
                    let Ok(msg) = received else {
                        break;
                    };
                    let watched = watch_rx.borrow().clone();
                    if let Some((agent, chat)) = watched {
                        if let Ok(event) = serde_json::from_str::<WsEventRouting>(&msg) {
                            let changed = event.event_type.as_deref() == Some("conversation_changed");
                            if event.agent_id.as_deref() == Some(&agent) || (changed && event.agent_id.as_deref() == Some("")) {
                                let local = match event.ws_connection_id.as_deref() {
                                    Some(owner) if owner.starts_with("web2:") => send_owners.lock().await.0.contains_key(owner),
                                    Some(owner) => owner == send_connection_id,
                                    None => false,
                                };
                                if !local && !chat.is_empty() && (event.chat_id.as_deref() == Some(&chat) || (changed && event.chat_id.as_deref() == Some(""))) {
                                    refresh.get_or_insert_with(|| tokio::time::Instant::now() + std::time::Duration::from_millis(180));
                                }
                                if changed {
                                    let Ok(change) = serde_json::from_str::<serde_json::Value>(&msg) else { continue };
                                    let reason = change["reason"].as_str().unwrap_or_default();
                                    if local && matches!(reason,"started" | "finished") { continue; }
                                    let notice = web_runs::change(&agent,event.chat_id.as_deref().unwrap_or_default(),reason);
                                    if ws_sender.send(WsMessage::Text(notice)).await.is_err() { break; }
                                }
                            }
                            if changed { continue; }
                        }
                    }
                    let mut visible = {
                        let subscriptions = send_subscriptions.lock().await;
                        ws_event_visible_to_connection(&subscriptions, &send_connection_id, &msg)
                    };
                    if !visible && msg.contains("web2:") {
                        visible = send_owners.lock().await.accepts(&msg);
                        if visible {
                            while let Ok(reply) = direct_rx.try_recv() {
                                if ws_sender.send(WsMessage::Text(with_ws_session_handle(reply))).await.is_err() {
                                    return;
                                }
                            }
                        }
                    }
                    if !visible {
                        continue;
                    }
                    if ws_sender.send(WsMessage::Text(with_ws_session_handle(msg))).await.is_err() {
                        break;
                    }
                }
            }
        }
    });

    // Task: receive messages from this WS client
    let inbound_tx = state.inbound_tx.clone();
    let ws_broadcast = state.ws_broadcast.clone();
    let mut rate_limiter = WsRateLimiter::new(MAX_WS_MESSAGES_PER_WINDOW, WS_RATE_LIMIT_WINDOW);

    while let Some(msg) = tokio::select! {
        _ = &mut send_task => None,
        incoming = ws_receiver.next() => incoming,
    } {
        if lease.as_ref().is_some_and(web_access::Lease::expired) {
            continue;
        }
        let msg = match msg {
            Ok(m) => m,
            Err(e) => {
                warn!(error = %e, "WebSocket receive error");
                break;
            }
        };

        if !ws_inbound_message_within_size_limit(&msg) {
            warn!(
                bytes = ws_inbound_message_size(&msg),
                limit = MAX_WS_MESSAGE_BYTES,
                "Closing WebSocket connection after oversized inbound message"
            );
            break;
        }
        if !matches!(msg, WsMessage::Close(_)) && !rate_limiter.allow(std::time::Instant::now()) {
            warn!("Closing WebSocket connection after rate limit exceeded");
            break;
        }

        match msg {
            WsMessage::Text(text) => {
                // Parse structured message
                if let Ok(parsed) = serde_json::from_str::<serde_json::Value>(&text) {
                    let msg_type = parsed
                        .get("type")
                        .and_then(|v| v.as_str())
                        .unwrap_or("chat");

                    if lease.is_some() && mcp::is_desktop() {
                        if !matches!(
                            msg_type,
                            "chat"
                                | "web_resume"
                                | "web_decision"
                                | "web_cancel"
                                | "conversation_watch"
                                | "conversation_control"
                        ) {
                            continue;
                        }
                        if msg_type == "chat"
                            && (parsed.get("project_ticket").is_some()
                                || !parsed["web_run"].is_string()
                                || parsed["content"]
                                    .as_str()
                                    .is_some_and(|text| text.trim_start().starts_with('/')))
                        {
                            let _ = direct_tx.send(serde_json::json!({"type":"error","channel":"ws","agent_id":parsed["agent_id"],"chat_id":parsed["chat_id"],"message":"远程访问仅支持普通任务和已共享项目，不支持桌面凭据或斜杠指令。"}).to_string()).await;
                            continue;
                        }
                    }
                    match msg_type {
                        "conversation_watch" | "conversation_control" => {
                            let Some(agent) = parsed["agent_id"]
                                .as_str()
                                .filter(|agent| state.config.agent_exists(agent))
                            else {
                                continue;
                            };
                            let Some(chat) =
                                parsed["chat_id"].as_str().filter(|chat| chat.len() <= 1024)
                            else {
                                continue;
                            };
                            let key = (agent.to_owned(), chat.to_owned());
                            if msg_type == "conversation_watch" {
                                watch_tx.send_replace(Some(key));
                            } else {
                                let watching = watch_tx.borrow().as_ref() == Some(&key);
                                let ok = watching
                                    && web_runs::control(&state, &key, remote, &parsed).await;
                                let result = serde_json::json!({"type":"conversation_result","agent_id":agent,"chat_id":chat,"run_id":parsed["run_id"],"ok":ok});
                                if direct_tx.send(result.to_string()).await.is_err() {
                                    break;
                                }
                                if watching {
                                    watch_tx.send_replace(Some(key));
                                }
                            }
                        }
                        "web_resume" | "web_decision" | "web_cancel" => {
                            let agent = parsed["agent_id"].as_str().unwrap_or_default();
                            let chat = parsed["chat_id"].as_str().unwrap_or_default();
                            let Ok(slot) = direct_tx.reserve().await else {
                                break;
                            };
                            let mut owners = web_owners.lock().await;
                            let mut reply =
                                web_runs::handle(&state, &parsed, agent, chat, None).await;
                            owners.register(&reply);
                            if reply["status"] == "accepted" && msg_type == "web_resume" {
                                state
                                    .pending_confirms
                                    .lock()
                                    .await
                                    .streams
                                    .snapshot(&mut reply);
                            }
                            slot.send(reply.to_string());
                        }
                        "set_permission" if lease.is_some() => continue,
                        "set_permission" => {
                            let reply = set_ws_permission(&state, &connection_id, &parsed).await;
                            if direct_tx.try_send(reply).is_err() {
                                break;
                            }
                        }
                        "chat" => {
                            let mut content = parsed
                                .get("content")
                                .and_then(|v| v.as_str())
                                .unwrap_or("")
                                .to_string();
                            let client_chat_id = parsed
                                .get("chat_id")
                                .and_then(|v| v.as_str())
                                .unwrap_or("")
                                .to_string();
                            let media: Vec<String> = parsed
                                .get("media")
                                .and_then(|v| v.as_array())
                                .map(|arr| {
                                    arr.iter()
                                        .filter_map(|v| v.as_str().map(|s| s.to_string()))
                                        .collect()
                                })
                                .unwrap_or_default();

                            let requested_agent_id =
                                parsed.get("agent_id").and_then(|v| v.as_str());
                            let resolved_agent_id = match requested_agent_id {
                                Some(requested) => {
                                    match resolve_requested_agent_id(&state.config, Some(requested))
                                    {
                                        Ok(agent_id) => agent_id,
                                        Err(err) => {
                                            let _ = direct_tx
                                                .send(
                                                    serde_json::json!({
                                                        "type": "error",
                                                        "channel": "ws",
                                                        "client_chat_id": client_chat_id,
                                                        "chat_id": client_chat_id,
                                                        "message": err,
                                                    })
                                                    .to_string(),
                                                )
                                                .await;
                                            continue;
                                        }
                                    }
                                }
                                None => "default".to_string(),
                            };

                            let project = parsed.get("project_ticket");
                            let review = content.split_whitespace().next() == Some("/review");
                            let plan_only = match parsed.get("execution_mode") {
                                None => content.starts_with("先给计划，不要执行："),
                                Some(mode) if mode == "plan_only" => true,
                                Some(mode) if mode == "execute" => false,
                                _ => {
                                    let _ = direct_tx.send(serde_json::json!({"type":"error","channel":"ws","chat_id":client_chat_id,"agent_id":resolved_agent_id,"message":"不支持的执行模式"}).to_string()).await;
                                    continue;
                                }
                            };
                            if let Some(scope) = parsed.get("knowledge") {
                                if content.starts_with('/')
                                    || blockcell_markdown_library::Scope::parse(scope).is_err()
                                {
                                    let _ = direct_tx.send(serde_json::json!({"type":"error","channel":"ws","chat_id":client_chat_id,"agent_id":resolved_agent_id,"message":"知识库引用无效，请重新选择范围，不可与斜杠指令同时使用"}).to_string()).await;
                                    continue;
                                }
                            }
                            if let Some(ticket) = project {
                                if !ticket
                                    .as_str()
                                    .is_some_and(|value| uuid::Uuid::parse_str(value).is_ok())
                                    || !media.is_empty()
                                    || (content.starts_with('/') && !review)
                                    || client_chat_id.trim().is_empty()
                                    || client_chat_id == "default"
                                {
                                    let _ = direct_tx.send(serde_json::json!({
                                        "type":"error", "channel":"ws", "message":"项目请求无效，项目执行不支持工作区附件或斜杠指令",
                                        "chat_id":client_chat_id, "agent_id":resolved_agent_id,
                                    }).to_string()).await;
                                    continue;
                                }
                            }
                            let disabled_mcp = parsed.get("disabled_mcp_servers");
                            if disabled_mcp.is_some_and(|value| {
                                !value.as_array().is_some_and(|servers| {
                                    servers.iter().all(|server| {
                                        server.as_str().is_some_and(blockcell_core::mcp_config::valid_mcp_server_name)
                                    })
                                })
                            }) {
                                let _ = direct_tx.send(serde_json::json!({
                                    "type":"error", "channel":"ws", "message":"会话 MCP 服务选择无效，请重新选择",
                                    "chat_id":client_chat_id, "agent_id":resolved_agent_id,
                                }).to_string()).await;
                                continue;
                            }
                            let selection = parsed.get("model_selection");
                            if let Some(route) = selection {
                                let allowed =
                                    state.chat_models(&resolved_agent_id).iter().any(|entry| {
                                        !entry.provider.is_empty()
                                            && !entry.model.is_empty()
                                            && route["provider"].as_str()
                                                == Some(entry.provider.as_str())
                                            && route["model"].as_str() == Some(entry.model.as_str())
                                    });
                                if !allowed {
                                    let _ = direct_tx.send(serde_json::json!({
                                        "type":"error", "channel":"ws", "message":"所选模型不在当前智能体的模型池中，请重新选择或切回自动路由",
                                        "chat_id":client_chat_id, "agent_id":resolved_agent_id,
                                    }).to_string()).await;
                                    continue;
                                }
                            }
                            if !media.is_empty() {
                                let workspace =
                                    state.paths.for_agent(&resolved_agent_id).workspace();
                                if let Err(message) = validate_chat_media(&workspace, &media).await
                                {
                                    let _ = direct_tx.send(serde_json::json!({
                                        "type": "error", "channel": "ws", "message": message,
                                        "chat_id": client_chat_id, "agent_id": resolved_agent_id,
                                    }).to_string()).await;
                                    continue;
                                }
                            }
                            let web_run = parsed.get("web_run").is_some();
                            if parsed.get("web_project").is_some() && (!web_run || !media.is_empty() || parsed.get("knowledge").is_some()) {
                                let error = WsEvent::error(resolved_agent_id, client_chat_id, "项目会话需要任务回执，暂不支持工作区附件和知识库引用");
                                let _ = direct_tx.send(error.to_json()).await;
                                continue;
                            }
                            if web_run && (content.starts_with('/') || project.is_some() || client_chat_id.trim().is_empty() || client_chat_id.trim() == "default") {
                                let error = WsEvent::error(resolved_agent_id, client_chat_id, "后台回执不支持斜杠指令、桌面项目凭据或默认会话");
                                let _ = direct_tx.send(error.to_json()).await;
                                continue;
                            }
                            let chat_id = assign_session_id(&client_chat_id, &resolved_agent_id);
                            if !web_run {
                                let mut subscriptions = subscriptions.lock().await;
                                subscriptions.insert(WsSessionScope {
                                    agent_id: resolved_agent_id.clone(),
                                    chat_id: chat_id.clone(),
                                });
                            }

                            if !web_run {
                                let _ = direct_tx
                                    .send(
                                        WsEvent::SessionBound {
                                            channel: "ws".to_string(),
                                            client_chat_id: client_chat_id.clone(),
                                            chat_id: chat_id.clone(),
                                            agent_id: resolved_agent_id.clone(),
                                        }
                                        .to_json(),
                                    )
                                    .await;
                            }

                            // 斜杠命令拦截：在创建 InboundMessage 之前检查
                            let mut ws_metadata = serde_json::json!({
                                "ws_connection_id": connection_id.clone(),
                            });
                            if plan_only {
                                ws_metadata["execution_mode"] = serde_json::json!("plan_only");
                            } else if content.starts_with('/') && !review {
                                let session_key = format!("ws:{}", chat_id);
                                let ctx = CommandContext::for_websocket(
                                    state.paths.clone(),
                                    state.task_manager.clone(),
                                    chat_id.clone(),
                                    &resolved_agent_id,
                                )
                                .with_tools(
                                    state
                                        .command_tools
                                        .get(&resolved_agent_id)
                                        .cloned()
                                        .unwrap_or_default(),
                                )
                                .with_clear_callback(
                                    super::create_session_clear_callback(
                                        state.response_caches.clone(),
                                        resolved_agent_id.clone(),
                                        session_key,
                                    ),
                                );

                                match SLASH_COMMAND_HANDLER.try_handle(&content, &ctx).await {
                                    CommandResult::Handled(response) => {
                                        // 复用 message_done 事件（前端已支持）
                                        let event = serde_json::json!({
                                            "type": "message_done",
                                            "channel": "ws",
                                            "agent_id": resolved_agent_id,
                                            "chat_id": chat_id,
                                            "content": response.content,
                                            "is_markdown": response.is_markdown,
                                            "task_id": "",
                                        });
                                        let _ = ws_broadcast.send(event.to_string());
                                        continue; // 不转发给 AgentRuntime
                                    }
                                    CommandResult::NotACommand => {
                                        // 非斜杠命令，继续正常消息处理流程
                                    }
                                    CommandResult::PermissionDenied(msg) => {
                                        let _ = ws_broadcast.send(
                                            serde_json::json!({
                                                "type": "error",
                                                "channel": "ws",
                                                "agent_id": resolved_agent_id,
                                                "chat_id": chat_id,
                                                "message": format!("权限不足: {}", msg),
                                            })
                                            .to_string(),
                                        );
                                        continue;
                                    }
                                    CommandResult::Error(e) => {
                                        let _ = ws_broadcast.send(
                                            serde_json::json!({
                                                "type": "error",
                                                "channel": "ws",
                                                "agent_id": resolved_agent_id,
                                                "chat_id": chat_id,
                                                "message": format!("命令执行错误: {}", e),
                                            })
                                            .to_string(),
                                        );
                                        continue;
                                    }
                                    CommandResult::ExitRequested => {
                                        // /quit 和 /exit 在 WebSocket 模式下不应该到达这里
                                        // 因为渠道限制会在 try_handle 中处理
                                        let _ = ws_broadcast.send(
                                            serde_json::json!({
                                                "type": "error",
                                                "channel": "ws",
                                                "agent_id": resolved_agent_id,
                                                "chat_id": chat_id,
                                                "message": "此命令仅在 CLI 模式可用",
                                            })
                                            .to_string(),
                                        );
                                        continue;
                                    }
                                    CommandResult::ForwardToRuntime {
                                        transformed_content,
                                        original_command,
                                    } => {
                                        // 命令需要转发给 AgentRuntime（如 /learn, /cancel-task, /resume）
                                        tracing::info!(
                                            command = %original_command,
                                            "Forwarding command to AgentRuntime"
                                        );
                                        // 使用转换后的内容替代原始内容
                                        content = transformed_content;
                                        // 标记来源为斜杠命令，runtime 据此验证授权
                                        ws_metadata = serde_json::json!({
                                            "ws_connection_id": connection_id.clone(),
                                            "source": "slash_command",
                                            "original_command": original_command
                                        });
                                        // 继续正常流程，转发给 AgentRuntime
                                    }
                                }
                            }

                            if parsed["execution_mode"] == "execute" {
                                ws_metadata["execution_mode"] = serde_json::json!("execute");
                            }
                            if !plan_only && !web_run && project.is_none() && parsed["plugin_projects"] == 1 {
                                ws_metadata["plugin_projects"] = serde_json::json!(1);
                            }
                            if let Some(route) = selection {
                                ws_metadata["model_selection"] = serde_json::json!({"provider":route["provider"], "model":route["model"]});
                            }
                            if let Some(servers) = disabled_mcp {
                                ws_metadata["disabled_mcp_servers"] = servers.clone();
                            }
                            if let Some(team) = parsed.get("team").filter(|_| !plan_only && !review) {
                                let path = state.paths.config_file();
                                let request = team.clone();
                                let selected =
                                    blockcell_core::blocking::spawn_blocking(move || {
                                        blockcell_core::config::Config::load(&path)?
                                            .agents
                                            .team
                                            .select(request)
                                    })
                                    .await;
                                let routes = state.chat_models(&resolved_agent_id);
                                match selected {
                                    Ok(Ok(mut roles)) => {
                                        let available =
                                            |role: &blockcell_core::config::TeamMember| {
                                                role.provider.is_empty()
                                                    || routes.iter().any(|entry| {
                                                        entry.provider == role.provider
                                                            && entry.model == role.model
                                                    })
                                            };
                                        if team["mode"] == "auto" {
                                            roles.members.retain(available);
                                        } else if !roles.members.iter().all(available) {
                                            let _ = direct_tx.send(serde_json::json!({"type":"error", "channel":"ws", "message":"智能体指定模型不在当前模型池中，请重新选择", "chat_id":client_chat_id, "agent_id":resolved_agent_id}).to_string()).await;
                                            continue;
                                        }
                                        ws_metadata["team_roles"] = serde_json::json!(roles);
                                        ws_metadata["team_mode"] = team["mode"].clone();
                                    }
                                    _ => {
                                        let _ = direct_tx.send(serde_json::json!({"type":"error", "channel":"ws", "message":"协作配置无效，请检查角色是否启用、模型是否在当前模型池中", "chat_id":client_chat_id, "agent_id":resolved_agent_id}).to_string()).await;
                                        continue;
                                    }
                                }
                            }
                            if let Some(ticket) = project {
                                ws_metadata["project_ticket"] = ticket.clone();
                            } else if parsed["chat_ui"] == 1 && !content.trim_start().starts_with('/') {
                                let version = parsed["chat_ui_max"].as_u64().unwrap_or(1).clamp(1, 3);
                                ws_metadata["chat_ui"] = serde_json::json!(version);
                                if version == 3 {
                                    let focus = &parsed["chat_ui_focus"];
                                    if let (Some(card @ 1..=6), Some(series @ 1..=8), Some(style @ ("area" | "line" | "bar"))) =
                                        (focus["card"].as_u64(), focus["series"].as_u64(), focus["style"].as_str())
                                    {
                                        ws_metadata["chat_ui_focus"] = serde_json::json!({"card":card,"series":series,"style":style});
                                    }
                                }
                            }
                            if let Some(scope) = parsed.get("knowledge") {
                                ws_metadata["markdown_scope"] = scope.clone();
                            }
                            if parsed["knowledge_save"] == true && !content.starts_with('/') {
                                ws_metadata["markdown_save"] = serde_json::json!(true);
                            }
                            let inbound = InboundMessage {
                                channel: "ws".to_string(),
                                account_id: None,
                                sender_id: "user".to_string(),
                                chat_id: chat_id.clone(),
                                content,
                                media,
                                metadata: ws_metadata,
                                timestamp_ms: chrono::Utc::now().timestamp_millis(),
                            };

                            let inbound = with_route_agent_id(inbound, &resolved_agent_id);

                            if web_run {
                                let Ok(slot) = direct_tx.reserve().await else {
                                    break;
                                };
                                let mut owners = web_owners.lock().await;
                                let reply = web_runs::handle(
                                    &state,
                                    &parsed,
                                    &resolved_agent_id,
                                    &chat_id,
                                    Some(inbound),
                                )
                                .await;
                                owners.register(&reply);
                                slot.send(reply.to_string());
                            } else {
                                if let Err(reason) = web_runs::desktop(
                                    &state,
                                    inbound,
                                    &resolved_agent_id,
                                    parsed["desktop_run"].as_str(),
                                )
                                .await
                                {
                                    let _ = direct_tx
                                        .send(
                                            WsEvent::error(resolved_agent_id, chat_id, reason)
                                                .to_json(),
                                        )
                                        .await;
                                }
                            }
                        }
                        "confirm_response" => {
                            let request_id = parsed
                                .get("request_id")
                                .and_then(|v| v.as_str())
                                .unwrap_or("")
                                .to_string();
                            let approved = parsed
                                .get("approved")
                                .and_then(|v| v.as_bool())
                                .unwrap_or(false);
                            if !request_id.is_empty() {
                                let mut confirmations = state.pending_confirms.lock().await;
                                let map = &mut confirmations.pending;
                                let allowed = if let Some(pending) = map
                                    .get(&request_id)
                                    .filter(|pending| !pending.response_tx.is_closed())
                                {
                                    let subscriptions = subscriptions.lock().await;
                                    ws_confirm_response_allowed(
                                        &subscriptions,
                                        &connection_id,
                                        &pending.scope,
                                    )
                                } else {
                                    false
                                };
                                if allowed {
                                    if let Some(pending) = map.remove(&request_id) {
                                        let _ = pending.response_tx.send(approved);
                                        let _ = state.ws_broadcast.send(web_runs::change(
                                            &pending.scope.agent_id,
                                            &pending.scope.chat_id,
                                            "approval",
                                        ));
                                        debug!(request_id = %request_id, approved, "Confirm response routed");
                                    }
                                } else {
                                    warn!(request_id = %request_id, "Rejected unauthorized confirm response");
                                }
                            }
                        }
                        "cancel" => {
                            let chat_id = parsed
                                .get("chat_id")
                                .and_then(|v| v.as_str())
                                .unwrap_or("default")
                                .to_string();
                            debug!(chat_id = %chat_id, "Received cancel via WS");

                            let inbound = InboundMessage {
                                channel: "ws".to_string(),
                                account_id: None,
                                sender_id: "user".to_string(),
                                chat_id: chat_id.clone(),
                                content: "[cancel]".to_string(),
                                media: vec![],
                                metadata: serde_json::json!({
                                    "cancel": true,
                                    "ws_connection_id": connection_id.clone(),
                                }),
                                timestamp_ms: chrono::Utc::now().timestamp_millis(),
                            };

                            let inbound = match parsed.get("agent_id").and_then(|v| v.as_str()) {
                                Some(requested) => {
                                    match resolve_requested_agent_id(&state.config, Some(requested))
                                    {
                                        Ok(agent_id) => with_route_agent_id(inbound, &agent_id),
                                        Err(err) => {
                                            let _ = direct_tx
                                                .send(
                                                    serde_json::json!({
                                                        "type": "error",
                                                        "channel": "ws",
                                                        "chat_id": chat_id,
                                                        "message": err,
                                                    })
                                                    .to_string(),
                                                )
                                                .await;
                                            continue;
                                        }
                                    }
                                }
                                None => inbound,
                            };

                            enqueue_ws_inbound(&inbound_tx, &direct_tx, inbound);
                        }
                        _ => {
                            // Fallback: treat as plain chat
                            {
                                let mut subscriptions = subscriptions.lock().await;
                                subscriptions.insert(WsSessionScope {
                                    agent_id: "default".to_string(),
                                    chat_id: "default".to_string(),
                                });
                            }
                            let inbound = InboundMessage {
                                channel: "ws".to_string(),
                                account_id: None,
                                sender_id: "user".to_string(),
                                chat_id: "default".to_string(),
                                content: text.to_string(),
                                media: vec![],
                                metadata: serde_json::json!({
                                    "ws_connection_id": connection_id.clone(),
                                }),
                                timestamp_ms: chrono::Utc::now().timestamp_millis(),
                            };
                            enqueue_ws_inbound(&inbound_tx, &direct_tx, inbound);
                        }
                    }
                } else if lease.is_none() || !mcp::is_desktop() {
                    // Plain text fallback
                    {
                        let mut subscriptions = subscriptions.lock().await;
                        subscriptions.insert(WsSessionScope {
                            agent_id: "default".to_string(),
                            chat_id: "default".to_string(),
                        });
                    }
                    let inbound = InboundMessage {
                        channel: "ws".to_string(),
                        account_id: None,
                        sender_id: "user".to_string(),
                        chat_id: "default".to_string(),
                        content: text.to_string(),
                        media: vec![],
                        metadata: serde_json::json!({
                            "ws_connection_id": connection_id.clone(),
                        }),
                        timestamp_ms: chrono::Utc::now().timestamp_millis(),
                    };
                    enqueue_ws_inbound(&inbound_tx, &direct_tx, inbound);
                }
            }
            WsMessage::Close(_) => break,
            _ => {}
        }
    }

    send_task.abort();
    state
        .pending_confirms
        .lock()
        .await
        .disconnect(&connection_id);
    info!("WebSocket client disconnected");
}

#[cfg(test)]
mod tests {
    #[test]
    fn recovered_prompts_require_the_exact_scope_and_end_with_the_run() {
        let mut subscriptions = super::WebRunSubscriptions::default();
        let mut event = serde_json::json!({"type":"confirm_request", "channel":"ws", "agent_id":"default",
            "chat_id":"chat", "ws_connection_id":"web2:one", "status":"accepted"});
        assert!(!subscriptions.accepts(&event.to_string()));
        subscriptions.register(&event);
        assert!(subscriptions.accepts(&event.to_string()));
        event["type"] = "coding_team".into();
        assert!(subscriptions.accepts(&event.to_string()));
        for field in ["channel", "agent_id", "chat_id", "ws_connection_id", "type"] {
            let mut other = event.clone();
            other[field] = "other".into();
            assert!(!subscriptions.accepts(&other.to_string()));
        }
        event["type"] = "web_status".into();
        assert!(subscriptions.accepts(&event.to_string()));
        assert!(!subscriptions.accepts(&event.to_string()));
    }

    #[test]
    fn websocket_errors_preserve_the_requested_agent_scope() {
        let event = super::WsEvent::error("ops", "chat-1", "runtime unavailable").to_json();
        let subscriptions = std::collections::HashSet::from([super::WsSessionScope {
            agent_id: "ops".into(),
            chat_id: "chat-1".into(),
        }]);
        assert!(super::ws_event_visible_to_connection(
            &subscriptions,
            "connection",
            &event
        ));
        let event: serde_json::Value = serde_json::from_str(&event).unwrap();
        assert_eq!(event["agent_id"], "ops");
    }

    #[test]
    fn ws_session_events_include_a_lossless_api_handle() {
        let event = super::with_ws_session_handle(
            serde_json::json!({
                "type": "message_done", "channel": "ws", "chat_id": "a_b", "agent_id": "ops"
            })
            .to_string(),
        );
        let event: serde_json::Value = serde_json::from_str(&event).unwrap();
        assert_eq!(event["chat_id"], "a_b");
        let expected =
            blockcell_core::session_id_from_file_stem(&blockcell_core::session_file_stem("ws:a_b"));
        assert_eq!(event["session_id"], expected);
    }

    use super::*;

    #[test]
    fn websocket_auth_protocol_decodes_token_without_query_parameters() {
        let header = "chat, blockcell-auth.62635f74657374";
        assert_eq!(
            token_from_websocket_protocol(header).as_deref(),
            Some("bc_test")
        );
    }
    use std::collections::HashSet;

    fn scope(agent_id: &str, chat_id: &str) -> WsSessionScope {
        WsSessionScope {
            agent_id: agent_id.to_string(),
            chat_id: chat_id.to_string(),
        }
    }

    #[test]
    fn ws_event_filter_allows_only_subscribed_session_events() {
        let subscriptions = HashSet::from([scope("default", "chat-a")]);

        let own = serde_json::json!({
            "type": "message_done",
            "channel": "ws",
            "agent_id": "default",
            "chat_id": "chat-a",
            "content": "visible",
        })
        .to_string();
        assert!(ws_event_visible_to_connection(
            &subscriptions,
            "connection-a",
            &own
        ));

        let other_chat = serde_json::json!({
            "type": "message_done",
            "channel": "ws",
            "agent_id": "default",
            "chat_id": "chat-b",
            "content": "hidden",
        })
        .to_string();
        assert!(!ws_event_visible_to_connection(
            &subscriptions,
            "connection-a",
            &other_chat
        ));

        let other_agent = serde_json::json!({
            "type": "message_done",
            "channel": "ws",
            "agent_id": "ops",
            "chat_id": "chat-a",
            "content": "hidden",
        })
        .to_string();
        assert!(!ws_event_visible_to_connection(
            &subscriptions,
            "connection-a",
            &other_agent
        ));
    }

    #[test]
    fn ws_event_filter_rejects_non_ws_or_unscoped_session_events_even_when_chat_id_matches() {
        let subscriptions = HashSet::from([scope("default", "chat-a")]);

        let external = serde_json::json!({
            "type": "token",
            "channel": "telegram",
            "agent_id": "default",
            "chat_id": "chat-a",
            "delta": "hidden",
        })
        .to_string();
        assert!(!ws_event_visible_to_connection(
            &subscriptions,
            "connection-a",
            &external
        ));

        let missing_channel = serde_json::json!({
            "type": "token",
            "agent_id": "default",
            "chat_id": "chat-a",
            "delta": "hidden",
        })
        .to_string();
        assert!(!ws_event_visible_to_connection(
            &subscriptions,
            "connection-a",
            &missing_channel
        ));
    }

    #[test]
    fn ws_event_filter_rejects_prebind_error_without_session_subscription() {
        let subscriptions = HashSet::new();
        let event = serde_json::json!({
            "type": "error",
            "channel": "ws",
            "client_chat_id": "draft-session",
            "chat_id": "draft-session",
            "message": "Unknown agent 'missing'",
        })
        .to_string();

        assert!(!ws_event_visible_to_connection(
            &subscriptions,
            "connection-a",
            &event
        ));
    }

    #[test]
    fn ws_event_filter_keeps_global_dashboard_refresh_events() {
        let subscriptions = HashSet::new();
        let event = serde_json::json!({
            "type": "skills_updated",
            "new_skills": ["demo"],
        })
        .to_string();

        assert!(ws_event_visible_to_connection(
            &subscriptions,
            "connection-a",
            &event
        ));
    }

    #[test]
    fn ws_work_summary_requires_owner() {
        let scopes = HashSet::from([scope("default", "chat-a")]);
        let mut frame = serde_json::json!({"type":"work_summary","channel":"ws","agent_id":"default","chat_id":"chat-a"});
        let visible = |event: &serde_json::Value| {
            ws_event_visible_to_connection(&scopes, "owner", &event.to_string())
        };
        assert!(!visible(&frame));
        frame["type"] = serde_json::json!("plugin_check");
        assert!(!visible(&frame));
        frame["ws_connection_id"] = serde_json::json!("owner");
        assert!(visible(&frame));
        frame["agent_id"] = serde_json::json!("other");
        assert!(!visible(&frame));
    }

    #[test]
    fn ws_artifact_stream_requires_owner_and_scope() {
        let scopes = HashSet::from([scope("default", "chat-a")]);
        let mut frame = serde_json::json!({"type":"artifact_delta","channel":"ws","agent_id":"default","chat_id":"chat-a"});
        assert!(!ws_event_visible_to_connection(
            &scopes,
            "owner",
            &frame.to_string()
        ));
        frame["ws_connection_id"] = serde_json::json!("owner");
        assert!(ws_event_visible_to_connection(
            &scopes,
            "owner",
            &frame.to_string()
        ));
        assert!(!ws_event_visible_to_connection(
            &scopes,
            "other",
            &frame.to_string()
        ));
        frame["agent_id"] = serde_json::json!("other");
        assert!(!ws_event_visible_to_connection(
            &scopes,
            "owner",
            &frame.to_string()
        ));
    }

    #[test]
    fn ws_event_filter_restricts_connection_scoped_confirm_requests() {
        let subscriptions = HashSet::from([scope("default", "chat-a")]);
        let event = serde_json::json!({
            "type": "confirm_request",
            "channel": "ws",
            "agent_id": "default",
            "chat_id": "chat-a",
            "ws_connection_id": "origin-connection",
            "request_id": "confirm_123",
        })
        .to_string();

        assert!(!ws_event_visible_to_connection(
            &subscriptions,
            "other-connection",
            &event
        ));
        assert!(ws_event_visible_to_connection(
            &subscriptions,
            "origin-connection",
            &event
        ));
    }

    #[test]
    fn ws_confirm_response_requires_matching_connection_id() {
        let subscriptions = HashSet::from([scope("default", "chat-a")]);
        let pending = PendingWsConfirmScope {
            agent_id: "default".to_string(),
            chat_id: "chat-a".to_string(),
            ws_connection_id: Some("origin-connection".to_string()),
        };

        assert!(!ws_confirm_response_allowed(
            &subscriptions,
            "other-connection",
            &pending
        ));
        assert!(ws_confirm_response_allowed(
            &subscriptions,
            "origin-connection",
            &pending
        ));
    }

    #[test]
    fn ws_confirm_response_rejects_ws_pending_without_connection_id() {
        let pending = PendingWsConfirmScope {
            agent_id: "default".to_string(),
            chat_id: "chat-a".to_string(),
            ws_connection_id: None,
        };

        assert!(!ws_confirm_response_allowed(
            &HashSet::new(),
            "any-connection",
            &pending
        ));
        assert!(!ws_confirm_response_allowed(
            &HashSet::from([scope("default", "chat-a")]),
            "any-connection",
            &pending
        ));
    }

    #[test]
    fn ws_message_size_limit_rejects_oversized_text() {
        assert!(ws_inbound_message_within_size_limit(&WsMessage::Text(
            "a".repeat(MAX_WS_MESSAGE_BYTES)
        )));
        assert!(!ws_inbound_message_within_size_limit(&WsMessage::Text(
            "a".repeat(MAX_WS_MESSAGE_BYTES + 1)
        )));
    }

    #[test]
    fn ws_message_size_limit_rejects_oversized_binary() {
        assert!(ws_inbound_message_within_size_limit(&WsMessage::Binary(
            vec![0; MAX_WS_MESSAGE_BYTES]
        )));
        assert!(!ws_inbound_message_within_size_limit(&WsMessage::Binary(
            vec![0; MAX_WS_MESSAGE_BYTES + 1]
        )));
    }

    #[test]
    fn ws_rate_limiter_rejects_burst_above_capacity() {
        let mut limiter = WsRateLimiter::new(2, std::time::Duration::from_secs(60));

        assert!(limiter.allow(std::time::Instant::now()));
        assert!(limiter.allow(std::time::Instant::now()));
        assert!(!limiter.allow(std::time::Instant::now()));
    }

    #[test]
    fn ws_rate_limiter_applies_to_non_text_messages() {
        let mut limiter = WsRateLimiter::new(1, std::time::Duration::from_secs(60));

        assert!(ws_inbound_message_allowed(
            &WsMessage::Ping(vec![]),
            &mut limiter,
            std::time::Instant::now()
        ));
        assert!(!ws_inbound_message_allowed(
            &WsMessage::Ping(vec![]),
            &mut limiter,
            std::time::Instant::now()
        ));
    }

    #[test]
    fn ws_inbound_preserves_identity_and_reports_backpressure_to_origin() {
        let (sender, mut inbound) = mpsc::channel(1);
        let (errors, mut responses) = mpsc::channel(1);
        let mut msg = InboundMessage::cli("adjust course");
        msg.channel = "ws".into();
        msg.metadata = serde_json::json!({"route_agent_id": "ops", "ws_connection_id": "origin"});
        enqueue_ws_inbound(&sender, &errors, msg.clone());
        enqueue_ws_inbound(&sender, &errors, msg.clone());
        assert_eq!(inbound.try_recv().unwrap().metadata, msg.metadata);
        let event: serde_json::Value =
            serde_json::from_str(&responses.try_recv().unwrap()).unwrap();
        assert_eq!(event["type"], "error");
        assert_eq!(event["agent_id"], "ops");
        assert!(event["message"].as_str().unwrap().contains("queue full"));
    }
}
