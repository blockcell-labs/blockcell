//! WebSocket server mode for NapCatQQ.
//!
//! In server mode, BlockCell acts as the WebSocket server,
//! and NapCatQQ connects to it. This is useful when NapCatQQ
//! is behind a NAT or firewall and cannot be directly connected to.
//!
//! # Configuration
//!
//! Add to your `~/.blockcell/config.json5`:
//!
//! ```json5
//! {
//!   "channels": {
//!     "napcat": {
//!       "enabled": true,
//!       "mode": "server",
//!       "serverHost": "0.0.0.0",
//!       "serverPort": 8080,
//!       "serverPath": "/onebot/v11/ws",
//!       "accessToken": "your-token"
//!     }
//!   }
//! }
//! ```

use futures::{SinkExt, StreamExt};
use serde_json::Value;
use std::collections::HashSet;
use std::net::IpAddr;
use std::sync::Arc;
use tokio::net::TcpListener;
use tokio::sync::{mpsc, Mutex, Semaphore};
use tokio_tungstenite::tungstenite::handshake::server::{Request, Response};
use tokio_tungstenite::{accept_hdr_async, tungstenite::Message as WsMessage};
use tracing::{error, info, warn};

use blockcell_core::{Config, Error, InboundMessage, Result};

use super::super::event::MessageEvent;
use super::super::media::{build_enhanced_content, build_media_metadata, process_media_segments};
use super::super::types::ApiResponse;
use super::sender::{connection, is_duplicate, Responses, SESSION};
use blockcell_channel_api::napcat::{resolve_account, NapCatApi, NapCatRegistry, Registration};

/// Maximum number of concurrent WebSocket connections.
const MAX_CONNECTIONS: usize = 100;

fn validate_server_auth(host: &str, access_token: &str) -> Result<()> {
    let loopback = host.eq_ignore_ascii_case("localhost")
        || host
            .parse::<IpAddr>()
            .map(|ip| ip.is_loopback())
            .unwrap_or(false);
    if !loopback && access_token.trim().is_empty() {
        return Err(Error::Config(
            "NapCat WebSocket server requires an access token when bound outside loopback"
                .to_string(),
        ));
    }
    Ok(())
}

/// Connection info for a NapCatQQ client.
#[derive(Debug)]
pub struct ConnectionInfo {
    /// Self QQ number (bot account).
    pub self_id: Option<String>,
    /// Remote address.
    pub remote_addr: String,
}

/// WebSocket server for NapCatQQ.
///
/// This server listens for incoming WebSocket connections from NapCatQQ
/// instances and handles event distribution and API calls.
pub struct NapCatWsServer {
    config: Config,
    inbound_tx: mpsc::Sender<InboundMessage>,
    bot_id: Mutex<Option<String>>,
    dedup: Mutex<HashSet<String>>,
    api: Mutex<Option<std::sync::Weak<dyn NapCatApi>>>,
}

impl NapCatWsServer {
    /// Create a new WebSocket server.
    pub fn new(config: Config, inbound_tx: mpsc::Sender<InboundMessage>) -> Self {
        let mut config = config;
        let napcat = &mut config.channels.napcat;
        if let Ok(account) = resolve_account(napcat, None) {
            napcat.default_account_id = account;
        }
        Self {
            config,
            inbound_tx,
            bot_id: Mutex::new(None),
            dedup: Mutex::new(HashSet::new()),
            api: Mutex::new(None),
        }
    }

    /// Run the WebSocket server.
    pub async fn run(
        self: Arc<Self>,
        mut shutdown: tokio::sync::broadcast::Receiver<()>,
    ) -> Result<()> {
        let napcat = &self.config.channels.napcat;
        let host = &napcat.server_host;
        let port = napcat.server_port;
        let server_path = &napcat.server_path;
        let access_token = &napcat.access_token;

        if let Err(e) = validate_server_auth(host, access_token) {
            error!(error = %e, host = %host, "Refusing unsafe NapCat WebSocket server configuration");
            return Err(e);
        }

        let bind_addr = format!("{}:{}", host, port);

        info!(
            "NapCatQQ WebSocket server starting on {} (path: {}, token: {})",
            bind_addr,
            server_path,
            if access_token.is_empty() {
                "none"
            } else {
                "configured"
            }
        );

        let listener = match TcpListener::bind(&bind_addr).await {
            Ok(l) => l,
            Err(e) => {
                error!("Failed to bind to {}: {}", bind_addr, e);
                return Err(e.into());
            }
        };

        info!(
            "NapCatQQ WebSocket server listening on ws://{}{}{}",
            bind_addr,
            server_path,
            if access_token.is_empty() {
                ""
            } else {
                "?access_token=***"
            }
        );

        let account = resolve_account(napcat, None).map_err(Error::Config)?;
        let registration = NapCatRegistry::for_config(&self.config).register(account);
        let mut connections = futures::stream::FuturesUnordered::new();
        loop {
            tokio::select! {
                _ = registration.replaced() => break,
                _ = shutdown.recv() => break,
                Some(()) = connections.next() => {}
                accept_result = listener.accept() => {
                    match accept_result {
                        Ok((stream, addr)) if connections.len() < MAX_CONNECTIONS => {
                            connections.push(self.clone().handle_connection(
                                stream, addr.to_string(), &registration,
                            ));
                        }
                        Ok(_) => warn!("NapCat WebSocket connection limit reached"),
                        Err(err) => error!("Failed to accept connection: {}", err),
                    }
                }
            }
        }
        Ok(())
    }

    /// Handle a single WebSocket connection.
    #[allow(clippy::result_large_err)]
    async fn handle_connection(
        self: Arc<Self>,
        stream: tokio::net::TcpStream,
        remote_addr: String,
        registration: &Registration,
    ) {
        // Get config values for validation
        let napcat = &self.config.channels.napcat;
        let expected_token = napcat.access_token.clone();
        let expected_path = napcat.server_path.clone();

        // Callback for validating the handshake request
        // The callback must return Ok(response) to accept the connection
        // or Err(response) to reject with an error response
        let expected_path_clone = expected_path.clone();
        let expected_token_clone = expected_token.clone();
        let remote_addr_for_callback = remote_addr.clone();
        let callback = move |request: &Request, response: Response| {
            // Validate path
            let request_path = request.uri().path();
            if request_path != expected_path_clone {
                warn!(
                    "Rejecting connection: invalid path '{}' (expected '{}')",
                    request_path, expected_path_clone
                );
                // Return Err to reject the connection
                return Err(Response::builder()
                    .status(404)
                    .body(Some(format!(
                        "Not Found: expected path '{}'",
                        expected_path_clone
                    )))
                    .unwrap());
            }

            // Validate access token
            if !expected_token_clone.is_empty() {
                let mut token_valid = false;

                // Check Authorization header
                if let Some(auth_header) = request.headers().get("Authorization") {
                    if let Ok(auth_str) = auth_header.to_str() {
                        let token = auth_str.strip_prefix("Bearer ").unwrap_or(auth_str);
                        if token == expected_token_clone {
                            token_valid = true;
                        } else {
                            warn!("Invalid Authorization header token");
                        }
                    }
                }

                // Check access_token query parameter
                if !token_valid {
                    if let Some(query) = request.uri().query() {
                        for pair in query.split('&') {
                            if let Some((key, value)) = pair.split_once('=') {
                                if key == "access_token" && value == expected_token_clone {
                                    token_valid = true;
                                    break;
                                }
                            }
                        }
                    }
                }

                if !token_valid {
                    warn!("Rejecting connection: invalid or missing access token");
                    return Err(Response::builder()
                        .status(401)
                        .body(Some("Unauthorized".to_string()))
                        .unwrap());
                }
            }

            info!(
                "Accepting WebSocket connection from {} on path '{}'",
                remote_addr_for_callback, request_path
            );

            // Accept the connection
            Ok(response)
        };

        // Accept the WebSocket connection with header callback
        let ws_stream = match accept_hdr_async(stream, callback).await {
            Ok(ws) => ws,
            Err(e) => {
                warn!(
                    "Failed to accept WebSocket connection from {}: {}",
                    remote_addr, e
                );
                return;
            }
        };

        info!(
            "NapCatQQ WebSocket connection established from {}",
            remote_addr
        );

        let (mut write, mut read) = ws_stream.split();

        let (api, mut commands) = connection();
        let mut guard = None;
        let mut responses = Responses::default();
        let mut handlers = tokio::task::JoinSet::new();
        let semaphore = Arc::new(Semaphore::new(10));
        loop {
            tokio::select! {
                Some(_) = handlers.join_next() => {}
                Some(command) = commands.recv() => {
                    let Ok(text) = responses.encode(command) else { break };
                    if write.send(WsMessage::Text(text)).await.is_err() {
                        break;
                    }
                }
                msg = read.next() => {
                    match msg {
                        Some(Ok(WsMessage::Text(text))) => {
                            let Ok(event) = serde_json::from_str::<Value>(&text) else { continue };
                            if let Some(id) = event.get("self_id") {
                                let id = match id {
                                    Value::Number(number) => number.to_string(),
                                    Value::String(id) if !id.is_empty() => id.clone(),
                                    _ => break,
                                };
                                let mut bound = self.bot_id.lock().await;
                                if bound.as_ref().is_some_and(|known| known != &id) {
                                    warn!("Rejecting a different bot on a bound NapCat listener");
                                    break;
                                }
                                if guard.is_none() {
                                    let Ok(session) = registration.connect(api.clone()) else { break };
                                    guard = Some(session);
                                    *bound = Some(id);
                                    *self.api.lock().await = Some(Arc::downgrade(&api));
                                }
                            }
                            if guard.is_none() {
                                continue;
                            }
                            if event.get("post_type").is_none() {
                                responses.dispatch(event).await;
                                continue;
                            }
                            let server = self.clone();
                            let sem = semaphore.clone();
                            handlers.spawn(SESSION.scope(api.clone(), async move {
                                let _permit = sem.acquire_owned().await;
                                server.handle_ws_message(event).await;
                            }));
                        }
                        Some(Ok(WsMessage::Ping(data))) => {
                            if let Err(e) = write.send(WsMessage::Pong(data)).await {
                                error!("Failed to send pong: {}", e);
                                break;
                            }
                        }
                        Some(Ok(WsMessage::Pong(_))) => {
                            // Ignore pong
                        }
                        Some(Ok(WsMessage::Close(frame))) => {
                            info!("NapCatQQ WebSocket closed by client: {:?}", frame);
                            break;
                        }
                        Some(Err(e)) => {
                            error!("NapCatQQ WebSocket error: {}", e);
                            break;
                        }
                        None => {
                            info!("NapCatQQ WebSocket stream ended");
                            break;
                        }
                        _ => {}
                    }
                }

            }
        }
        drop(guard);
        drop(commands);

        // Send close frame
        let _ = write.send(WsMessage::Close(None)).await;
    }

    /// Handle a WebSocket message (events from NapCatQQ).
    async fn handle_ws_message(&self, event: Value) {
        {
            let post_type = event
                .get("post_type")
                .and_then(|v| v.as_str())
                .unwrap_or("");

            match post_type {
                "message" => {
                    // Handle message event
                    if let Err(e) = self.handle_message_event(&event).await {
                        error!("Failed to handle message event: {}", e);
                    }
                }
                "notice" => {
                    // Notice event - not handled
                }
                "request" => {
                    // Request event - not handled
                }
                "meta_event" => {
                    let meta_type = event
                        .get("meta_event_type")
                        .and_then(|v| v.as_str())
                        .unwrap_or("");
                    match meta_type {
                        "lifecycle" => {
                            let sub_type =
                                event.get("sub_type").and_then(|v| v.as_str()).unwrap_or("");
                            info!("NapCatQQ lifecycle event: {}", sub_type);
                        }
                        "heartbeat" => {}
                        _ => {}
                    }
                }
                _ => {}
            }
        }
    }

    /// Handle a message event from NapCatQQ.
    async fn handle_message_event(&self, event: &serde_json::Value) -> Result<()> {
        use super::super::event::MessageEvent;

        // Parse message event
        let msg_event: MessageEvent = serde_json::from_value(event.clone())
            .map_err(|e| Error::Channel(format!("Failed to parse message event: {}", e)))?;

        // Check for duplicate message
        let msg_id = msg_event.message_id.to_string();
        if is_duplicate(&self.dedup, &msg_id).await {
            return Ok(());
        }

        // Check user permission
        if !self.is_user_allowed(&msg_event.user_id) {
            return Ok(());
        }

        // Check group permission for group messages
        if msg_event.is_group() {
            if let Some(ref group_id) = msg_event.group_id {
                if !self.is_group_allowed(group_id) {
                    return Ok(());
                }
            }

            // Check group response mode
            if !self.should_respond_to_group(&msg_event) {
                return Ok(());
            }
        }

        // Build chat_id first (needed for media download)
        let chat_id = if msg_event.is_group() {
            format!("group:{}", msg_event.group_id.clone().unwrap_or_default())
        } else {
            format!("user:{}", msg_event.user_id)
        };

        // Get original text content
        let original_text = if msg_event.is_group() && msg_event.is_at_me() {
            msg_event.get_text_without_at()
        } else {
            msg_event.get_text()
        };

        // Get message segments for media processing
        let segments = msg_event.message.as_segments();

        // Auto-download media if configured
        let workspace = &self.config.agents.defaults.workspace;
        let napcat_config = &self.config.channels.napcat;
        let downloaded =
            process_media_segments(napcat_config, segments, &chat_id, workspace).await?;

        // Build enhanced content with downloaded media info
        let content = build_enhanced_content(&original_text, &downloaded, &chat_id);

        // Skip if no content and no media
        if content.is_empty() && downloaded.is_empty() {
            return Ok(());
        }

        // Build metadata
        let mut metadata = if msg_event.is_group() {
            let group_id = msg_event.group_id.clone().unwrap_or_default();
            serde_json::json!({
                "message_id": msg_event.message_id,
                "group_id": group_id,
                "message_type": "group",
                "sender_nickname": msg_event.sender.nickname,
                "sender_card": msg_event.sender.card,
                "sender_role": msg_event.sender.role,
            })
        } else {
            serde_json::json!({
                "message_id": msg_event.message_id,
                "message_type": "private",
                "sender_nickname": msg_event.sender.nickname,
            })
        };

        // Add downloaded media info to metadata
        if !downloaded.is_empty() {
            let media_metadata = build_media_metadata(&downloaded);
            if let Some(obj) = metadata.as_object_mut() {
                if let Some(media_obj) = media_metadata.as_object() {
                    for (k, v) in media_obj {
                        obj.insert(k.clone(), v.clone());
                    }
                }
            }
        }

        // Extract media paths for InboundMessage.media field
        // NOTE: 不把下载的媒体放入 media 字段，避免 LLM 把它发送回群聊。
        // 这些媒体已经在聊天中存在，无需再次发送。
        // 下载的媒体路径已经在 content 中展示给 LLM（通过 build_enhanced_content）。
        // media 字段应保留给工具生成的媒体（如截图、生成图片等）。
        let media: Vec<String> = vec![];

        let inbound = InboundMessage {
            channel: "napcat".to_string(),
            account_id: self.config.channels.napcat.default_account_id.clone(),
            sender_id: msg_event.user_id.clone(),
            chat_id,
            content,
            media,
            metadata,
            timestamp_ms: msg_event.time * 1000,
        };

        // Send to agent for processing
        self.inbound_tx
            .send(inbound)
            .await
            .map_err(|e| Error::Channel(e.to_string()))?;

        Ok(())
    }

    /// Check if a user is allowed.
    fn is_user_allowed(&self, user_id: &str) -> bool {
        let napcat = &self.config.channels.napcat;

        // Check blocklist first
        if napcat.block_from.iter().any(|b| b == user_id || b == "*") {
            return false;
        }

        // Check allowlist
        if napcat.allow_from.is_empty() {
            return true;
        }

        napcat.allow_from.iter().any(|a| a == user_id || a == "*")
    }

    /// Check if a group is allowed.
    fn is_group_allowed(&self, group_id: &str) -> bool {
        let napcat = &self.config.channels.napcat;

        if napcat.allow_groups.is_empty() {
            return true;
        }

        napcat
            .allow_groups
            .iter()
            .any(|g| g == group_id || g == "*")
    }

    /// Check if should respond to a group message based on response mode.
    fn should_respond_to_group(&self, event: &MessageEvent) -> bool {
        let mode = &self.config.channels.napcat.group_response_mode;

        match mode.as_str() {
            "none" => false,
            "at_only" => event.is_at_me() || event.is_at_all(),
            _ => true,
        }
    }

    /// Send an API request via WebSocket and wait for response.
    #[allow(dead_code)]
    pub async fn call_api(
        &self,
        self_id: &str,
        request: super::super::types::ApiRequest,
    ) -> Result<ApiResponse> {
        if self.bot_id.lock().await.as_deref() != Some(self_id) {
            return Err(Error::Channel(format!(
                "No connection found for self_id: {self_id}"
            )));
        }
        let api = self
            .api
            .lock()
            .await
            .as_ref()
            .and_then(std::sync::Weak::upgrade)
            .ok_or_else(|| Error::Channel("NapCat WebSocket not connected".into()))?;
        api.call(request).await.map_err(Error::Channel)
    }

    // =========================================================================
    // Convenience API Methods (WebSocket)
    // =========================================================================

    /// Send a private message via WebSocket.
    pub async fn send_private_msg(
        &self,
        self_id: &str,
        user_id: &str,
        message: &serde_json::Value,
    ) -> Result<i64> {
        use super::super::types::ApiRequest;
        let request = ApiRequest::send_private_msg(user_id, message, None, None);
        let response = self.call_api(self_id, request).await?;
        if !response.is_success() {
            return Err(Error::Channel(format!(
                "send_private_msg failed: {}",
                response.error_message()
            )));
        }
        let msg_id = response
            .data
            .get("message_id")
            .and_then(|v| v.as_i64())
            .unwrap_or(0);
        Ok(msg_id)
    }

    /// Send a group message via WebSocket.
    pub async fn send_group_msg(
        &self,
        self_id: &str,
        group_id: &str,
        message: &serde_json::Value,
    ) -> Result<i64> {
        use super::super::types::ApiRequest;
        let request = ApiRequest::send_group_msg(group_id, message, None, None);
        let response = self.call_api(self_id, request).await?;
        if !response.is_success() {
            return Err(Error::Channel(format!(
                "send_group_msg failed: {}",
                response.error_message()
            )));
        }
        let msg_id = response
            .data
            .get("message_id")
            .and_then(|v| v.as_i64())
            .unwrap_or(0);
        Ok(msg_id)
    }

    /// Recall a message via WebSocket.
    pub async fn delete_msg(&self, self_id: &str, message_id: i64) -> Result<()> {
        use super::super::types::ApiRequest;
        let request = ApiRequest::delete_msg(message_id, None);
        let response = self.call_api(self_id, request).await?;
        if !response.is_success() {
            return Err(Error::Channel(format!(
                "delete_msg failed: {}",
                response.error_message()
            )));
        }
        Ok(())
    }

    /// Get a message via WebSocket.
    pub async fn get_msg(&self, self_id: &str, message_id: i64) -> Result<serde_json::Value> {
        use super::super::types::ApiRequest;
        let request = ApiRequest::get_msg(message_id, None);
        let response = self.call_api(self_id, request).await?;
        if !response.is_success() {
            return Err(Error::Channel(format!(
                "get_msg failed: {}",
                response.error_message()
            )));
        }
        Ok(response.data)
    }

    /// Get login info via WebSocket.
    pub async fn get_login_info(&self, self_id: &str) -> Result<serde_json::Value> {
        use super::super::types::ApiRequest;
        let request = ApiRequest::get_login_info(None);
        let response = self.call_api(self_id, request).await?;
        if !response.is_success() {
            return Err(Error::Channel(format!(
                "get_login_info failed: {}",
                response.error_message()
            )));
        }
        Ok(response.data)
    }

    /// Get group list via WebSocket.
    pub async fn get_group_list(&self, self_id: &str) -> Result<Vec<serde_json::Value>> {
        use super::super::types::ApiRequest;
        let request = ApiRequest::get_group_list(None);
        let response = self.call_api(self_id, request).await?;
        if !response.is_success() {
            return Err(Error::Channel(format!(
                "get_group_list failed: {}",
                response.error_message()
            )));
        }
        let groups: Vec<serde_json::Value> = serde_json::from_value(response.data)
            .map_err(|e| Error::Channel(format!("Failed to parse group list: {}", e)))?;
        Ok(groups)
    }

    /// Get friend list via WebSocket.
    pub async fn get_friend_list(&self, self_id: &str) -> Result<Vec<serde_json::Value>> {
        use super::super::types::ApiRequest;
        let request = ApiRequest::get_friend_list(None);
        let response = self.call_api(self_id, request).await?;
        if !response.is_success() {
            return Err(Error::Channel(format!(
                "get_friend_list failed: {}",
                response.error_message()
            )));
        }
        let friends: Vec<serde_json::Value> = serde_json::from_value(response.data)
            .map_err(|e| Error::Channel(format!("Failed to parse friend list: {}", e)))?;
        Ok(friends)
    }

    // =========================================================================
    // Group Management via WebSocket
    // =========================================================================

    /// Set group admin via WebSocket.
    pub async fn set_group_admin(
        &self,
        self_id: &str,
        group_id: &str,
        user_id: &str,
        enable: bool,
    ) -> Result<()> {
        use super::super::types::ApiRequest;
        let request = ApiRequest::set_group_admin(group_id, user_id, enable, None);
        let response = self.call_api(self_id, request).await?;
        if !response.is_success() {
            return Err(Error::Channel(format!(
                "set_group_admin failed: {}",
                response.error_message()
            )));
        }
        Ok(())
    }

    /// Set group card via WebSocket.
    pub async fn set_group_card(
        &self,
        self_id: &str,
        group_id: &str,
        user_id: &str,
        card: &str,
    ) -> Result<()> {
        use super::super::types::ApiRequest;
        let request = ApiRequest::set_group_card(group_id, user_id, card, None);
        let response = self.call_api(self_id, request).await?;
        if !response.is_success() {
            return Err(Error::Channel(format!(
                "set_group_card failed: {}",
                response.error_message()
            )));
        }
        Ok(())
    }

    /// Set group name via WebSocket.
    pub async fn set_group_name(
        &self,
        self_id: &str,
        group_id: &str,
        group_name: &str,
    ) -> Result<()> {
        use super::super::types::ApiRequest;
        let request = ApiRequest::set_group_name(group_id, group_name, None);
        let response = self.call_api(self_id, request).await?;
        if !response.is_success() {
            return Err(Error::Channel(format!(
                "set_group_name failed: {}",
                response.error_message()
            )));
        }
        Ok(())
    }

    /// Get group member info via WebSocket.
    pub async fn get_group_member_info(
        &self,
        self_id: &str,
        group_id: &str,
        user_id: &str,
        no_cache: bool,
    ) -> Result<serde_json::Value> {
        use super::super::types::ApiRequest;
        let request = ApiRequest::get_group_member_info(group_id, user_id, no_cache, None);
        let response = self.call_api(self_id, request).await?;
        if !response.is_success() {
            return Err(Error::Channel(format!(
                "get_group_member_info failed: {}",
                response.error_message()
            )));
        }
        Ok(response.data)
    }

    /// Get group member list via WebSocket.
    pub async fn get_group_member_list(
        &self,
        self_id: &str,
        group_id: &str,
    ) -> Result<Vec<serde_json::Value>> {
        use super::super::types::ApiRequest;
        let request = ApiRequest::get_group_member_list(group_id, None);
        let response = self.call_api(self_id, request).await?;
        if !response.is_success() {
            return Err(Error::Channel(format!(
                "get_group_member_list failed: {}",
                response.error_message()
            )));
        }
        let members: Vec<serde_json::Value> = serde_json::from_value(response.data)
            .map_err(|e| Error::Channel(format!("Failed to parse member list: {}", e)))?;
        Ok(members)
    }

    /// Set group kick via WebSocket.
    pub async fn set_group_kick(&self, self_id: &str, group_id: &str, user_id: &str) -> Result<()> {
        use super::super::types::ApiRequest;
        let request = ApiRequest::set_group_kick(group_id, user_id, None, None);
        let response = self.call_api(self_id, request).await?;
        if !response.is_success() {
            return Err(Error::Channel(format!(
                "set_group_kick failed: {}",
                response.error_message()
            )));
        }
        Ok(())
    }

    /// Set group ban via WebSocket.
    pub async fn set_group_ban(
        &self,
        self_id: &str,
        group_id: &str,
        user_id: &str,
        duration: u32,
    ) -> Result<()> {
        use super::super::types::ApiRequest;
        let request = ApiRequest::set_group_ban(group_id, user_id, duration, None);
        let response = self.call_api(self_id, request).await?;
        if !response.is_success() {
            return Err(Error::Channel(format!(
                "set_group_ban failed: {}",
                response.error_message()
            )));
        }
        Ok(())
    }

    /// Set group whole ban via WebSocket.
    pub async fn set_group_whole_ban(
        &self,
        self_id: &str,
        group_id: &str,
        enable: bool,
    ) -> Result<()> {
        use super::super::types::ApiRequest;
        let request = ApiRequest::set_group_whole_ban(group_id, enable, None);
        let response = self.call_api(self_id, request).await?;
        if !response.is_success() {
            return Err(Error::Channel(format!(
                "set_group_whole_ban failed: {}",
                response.error_message()
            )));
        }
        Ok(())
    }

    /// Leave a group via WebSocket.
    pub async fn set_group_leave(
        &self,
        self_id: &str,
        group_id: &str,
        is_dismiss: bool,
    ) -> Result<()> {
        use super::super::types::ApiRequest;
        let request = ApiRequest::set_group_leave(group_id, is_dismiss, None);
        let response = self.call_api(self_id, request).await?;
        if !response.is_success() {
            return Err(Error::Channel(format!(
                "set_group_leave failed: {}",
                response.error_message()
            )));
        }
        Ok(())
    }

    // =========================================================================
    // User Info via WebSocket
    // =========================================================================

    /// Get stranger info via WebSocket.
    pub async fn get_stranger_info(
        &self,
        self_id: &str,
        user_id: &str,
        no_cache: bool,
    ) -> Result<serde_json::Value> {
        use super::super::types::ApiRequest;
        let request = ApiRequest::get_stranger_info(user_id, no_cache, None);
        let response = self.call_api(self_id, request).await?;
        if !response.is_success() {
            return Err(Error::Channel(format!(
                "get_stranger_info failed: {}",
                response.error_message()
            )));
        }
        Ok(response.data)
    }

    /// Send like via WebSocket.
    pub async fn send_like(&self, self_id: &str, user_id: &str, times: u32) -> Result<()> {
        use super::super::types::ApiRequest;
        let request = ApiRequest::send_like(user_id, times, None);
        let response = self.call_api(self_id, request).await?;
        if !response.is_success() {
            return Err(Error::Channel(format!(
                "send_like failed: {}",
                response.error_message()
            )));
        }
        Ok(())
    }

    // =========================================================================
    // File Operations via WebSocket
    // =========================================================================

    /// Upload group file via WebSocket.
    pub async fn upload_group_file(
        &self,
        self_id: &str,
        group_id: &str,
        file: &str,
        name: Option<&str>,
    ) -> Result<serde_json::Value> {
        use super::super::types::ApiRequest;
        let request = ApiRequest::upload_group_file(group_id, file, name, None);
        let response = self.call_api(self_id, request).await?;
        if !response.is_success() {
            return Err(Error::Channel(format!(
                "upload_group_file failed: {}",
                response.error_message()
            )));
        }
        Ok(response.data)
    }

    /// Get group file system info via WebSocket.
    pub async fn get_group_file_system_info(
        &self,
        self_id: &str,
        group_id: &str,
    ) -> Result<serde_json::Value> {
        use super::super::types::ApiRequest;
        let request = ApiRequest::get_group_file_system_info(group_id, None);
        let response = self.call_api(self_id, request).await?;
        if !response.is_success() {
            return Err(Error::Channel(format!(
                "get_group_file_system_info failed: {}",
                response.error_message()
            )));
        }
        Ok(response.data)
    }

    // =========================================================================
    // Misc via WebSocket
    // =========================================================================

    /// Get status via WebSocket.
    pub async fn get_status(&self, self_id: &str) -> Result<serde_json::Value> {
        use super::super::types::ApiRequest;
        let request = ApiRequest::get_status(None);
        let response = self.call_api(self_id, request).await?;
        if !response.is_success() {
            return Err(Error::Channel(format!(
                "get_status failed: {}",
                response.error_message()
            )));
        }
        Ok(response.data)
    }

    /// Get version info via WebSocket.
    pub async fn get_version_info(&self, self_id: &str) -> Result<serde_json::Value> {
        use super::super::types::ApiRequest;
        let request = ApiRequest::get_version_info(None);
        let response = self.call_api(self_id, request).await?;
        if !response.is_success() {
            return Err(Error::Channel(format!(
                "get_version_info failed: {}",
                response.error_message()
            )));
        }
        Ok(response.data)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn public_bind_requires_access_token() {
        assert!(validate_server_auth("0.0.0.0", "").is_err());
        assert!(validate_server_auth("192.168.1.10", "").is_err());
        assert!(validate_server_auth("0.0.0.0", "secret").is_ok());
        assert!(validate_server_auth("127.0.0.1", "").is_ok());
    }

    #[test]
    fn test_is_user_allowed_empty_allowlist() {
        let config = Config::default();
        let (tx, _rx) = mpsc::channel(1);
        let server = NapCatWsServer::new(config, tx);

        // Empty allowlist should allow all (but blocklist is empty too)
        assert!(server.is_user_allowed("123456"));
    }

    #[test]
    fn test_is_user_allowed_blocklist() {
        let mut config = Config::default();
        config.channels.napcat.block_from = vec!["123456".to_string()];

        let (tx, _rx) = mpsc::channel(1);
        let server = NapCatWsServer::new(config, tx);

        // Blocklist should block
        assert!(!server.is_user_allowed("123456"));
        assert!(server.is_user_allowed("789012"));
    }

    #[test]
    fn test_is_user_allowed_allowlist() {
        let mut config = Config::default();
        config.channels.napcat.allow_from = vec!["123456".to_string()];

        let (tx, _rx) = mpsc::channel(1);
        let server = NapCatWsServer::new(config, tx);

        // Allowlist should only allow specified users
        assert!(server.is_user_allowed("123456"));
        assert!(!server.is_user_allowed("789012"));
    }
}
