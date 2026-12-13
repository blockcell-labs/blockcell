//! WebSocket client for NapCatQQ.
//!
//! This module implements the WebSocket client mode where BlockCell
//! connects to NapCatQQ's WebSocket server.

use futures::{SinkExt, StreamExt};
use serde_json::Value;
use std::collections::HashSet;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{mpsc, Mutex};
use tokio_tungstenite::{
    connect_async,
    tungstenite::{client::IntoClientRequest, http::HeaderValue, Message as WsMessage},
};
use tracing::{error, info, warn};

use blockcell_core::{Config, Error, InboundMessage, Result};

use super::super::media::{build_enhanced_content, build_media_metadata, process_media_segments};

use super::super::event::{
    FriendAddEvent, FriendRequestEvent, GroupAdminEvent, GroupBanEvent, GroupDecreaseEvent,
    GroupIncreaseEvent, GroupRecallEvent, GroupRequestEvent, MessageEvent, PokeEvent,
};
use super::super::types::{ApiRequest, ApiResponse};
use super::sender::{connection, is_duplicate, Responses, SESSION};
use blockcell_channel_api::napcat::{resolve_account, NapCatApi, NapCatRegistry, Registration};

mod api;

/// WebSocket client for NapCatQQ.
///
/// Connects to NapCatQQ's WebSocket server and handles event messages.
pub struct NapCatWsClient {
    config: Config,
    inbound_tx: mpsc::Sender<InboundMessage>,
    request_id: AtomicU64,
    dedup: Mutex<HashSet<String>>,
    api: Mutex<Option<std::sync::Weak<dyn NapCatApi>>>,
}

impl NapCatWsClient {
    /// Create a new WebSocket client.
    pub fn new(config: Config, inbound_tx: mpsc::Sender<InboundMessage>) -> Self {
        let mut config = config;
        let napcat = &mut config.channels.napcat;
        if let Ok(account) = resolve_account(napcat, None) {
            napcat.default_account_id = account;
        }
        Self {
            config,
            inbound_tx,
            request_id: AtomicU64::new(0),
            dedup: Mutex::new(HashSet::new()),
            api: Mutex::new(None),
        }
    }

    /// Generate a new request ID.
    fn next_request_id(&self) -> u64 {
        self.request_id.fetch_add(1, Ordering::SeqCst)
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

    /// Handle a message event.
    async fn handle_message_event(&self, event: &MessageEvent) -> Result<()> {
        // Deduplicate
        let msg_id = event.message_id.to_string();
        if is_duplicate(&self.dedup, &msg_id).await {
            return Ok(());
        }

        // Check user permission
        if !self.is_user_allowed(&event.user_id) {
            return Ok(());
        }

        // Check group permission for group messages
        if event.is_group() {
            if let Some(ref group_id) = event.group_id {
                if !self.is_group_allowed(group_id) {
                    return Ok(());
                }
            }

            // Check group response mode
            if !self.should_respond_to_group(event) {
                return Ok(());
            }
        }

        // Build chat_id first (needed for media download)
        let chat_id = if event.is_group() {
            format!("group:{}", event.group_id.clone().unwrap_or_default())
        } else {
            format!("user:{}", event.user_id)
        };

        // Get original text content
        let original_text = if event.is_group() && event.is_at_me() {
            event.get_text_without_at()
        } else {
            event.get_text()
        };

        // Get message segments for media processing
        let segments = event.message.as_segments();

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
        let mut metadata = if event.is_group() {
            let group_id = event.group_id.clone().unwrap_or_default();
            serde_json::json!({
                "message_id": event.message_id,
                "group_id": group_id,
                "message_type": "group",
                "sender_nickname": event.sender.nickname,
                "sender_card": event.sender.card,
                "sender_role": event.sender.role,
            })
        } else {
            serde_json::json!({
                "message_id": event.message_id,
                "message_type": "private",
                "sender_nickname": event.sender.nickname,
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
            sender_id: event.user_id.clone(),
            chat_id: chat_id.clone(),
            content,
            media,
            metadata,
            timestamp_ms: event.time * 1000,
        };

        // Send to agent for processing
        self.inbound_tx
            .send(inbound)
            .await
            .map_err(|e| Error::Channel(e.to_string()))?;

        Ok(())
    }

    // =========================================================================
    // Notice Event Handlers
    // =========================================================================

    /// Handle group recall event.
    async fn handle_group_recall(&self, event: &GroupRecallEvent) {
        info!(
            group_id = %event.group_id,
            operator_id = %event.operator_id,
            message_id = event.message_id,
            "Group message recalled"
        );

        // Send notification to agent
        let notification = InboundMessage {
            channel: "napcat".to_string(),
            account_id: self.config.channels.napcat.default_account_id.clone(),
            sender_id: event.operator_id.clone(),
            chat_id: format!("group:{}", event.group_id),
            content: format!(
                "[系统] 消息 {} 在群 {} 被 {} 撤回",
                event.message_id, event.group_id, event.operator_id
            ),
            media: vec![],
            metadata: serde_json::json!({
                "event_type": "group_recall",
                "group_id": event.group_id,
                "user_id": event.user_id,
                "operator_id": event.operator_id,
                "message_id": event.message_id,
            }),
            timestamp_ms: event.time * 1000,
        };

        let _ = self.inbound_tx.send(notification).await;
    }

    /// Handle group member increase event.
    async fn handle_group_increase(&self, event: &GroupIncreaseEvent) {
        info!(
            group_id = %event.group_id,
            user_id = %event.user_id,
            operator_id = %event.operator_id,
            sub_type = %event.sub_type,
            "Group member increased"
        );

        let action = match event.sub_type.as_str() {
            "approve" => "加入群",
            "invite" => "被邀请加入群",
            _ => "加入群",
        };

        let notification = InboundMessage {
            channel: "napcat".to_string(),
            account_id: self.config.channels.napcat.default_account_id.clone(),
            sender_id: event.operator_id.clone(),
            chat_id: format!("group:{}", event.group_id),
            content: format!(
                "[系统] 用户 {} {} {}",
                event.user_id, action, event.group_id
            ),
            media: vec![],
            metadata: serde_json::json!({
                "event_type": "group_increase",
                "group_id": event.group_id,
                "user_id": event.user_id,
                "operator_id": event.operator_id,
                "sub_type": event.sub_type,
            }),
            timestamp_ms: event.time * 1000,
        };

        let _ = self.inbound_tx.send(notification).await;
    }

    /// Handle group member decrease event.
    async fn handle_group_decrease(&self, event: &GroupDecreaseEvent) {
        info!(
            group_id = %event.group_id,
            user_id = %event.user_id,
            operator_id = %event.operator_id,
            sub_type = %event.sub_type,
            "Group member decreased"
        );

        let action = match event.sub_type.as_str() {
            "leave" => "主动退出群",
            "kick" => "被踢出群",
            "kick_me" => "机器人被踢出群",
            _ => "离开群",
        };

        let notification = InboundMessage {
            channel: "napcat".to_string(),
            account_id: self.config.channels.napcat.default_account_id.clone(),
            sender_id: event.operator_id.clone(),
            chat_id: format!("group:{}", event.group_id),
            content: format!(
                "[系统] 用户 {} {} {}",
                event.user_id, action, event.group_id
            ),
            media: vec![],
            metadata: serde_json::json!({
                "event_type": "group_decrease",
                "group_id": event.group_id,
                "user_id": event.user_id,
                "operator_id": event.operator_id,
                "sub_type": event.sub_type,
            }),
            timestamp_ms: event.time * 1000,
        };

        let _ = self.inbound_tx.send(notification).await;
    }

    /// Handle group admin change event.
    async fn handle_group_admin(&self, event: &GroupAdminEvent) {
        info!(
            group_id = %event.group_id,
            user_id = %event.user_id,
            sub_type = %event.sub_type,
            "Group admin changed"
        );

        let action = match event.sub_type.as_str() {
            "set" => "被设置为管理员",
            "unset" => "被取消管理员",
            _ => "管理员状态变更",
        };

        let notification = InboundMessage {
            channel: "napcat".to_string(),
            account_id: self.config.channels.napcat.default_account_id.clone(),
            sender_id: event.user_id.clone(),
            chat_id: format!("group:{}", event.group_id),
            content: format!(
                "[系统] 用户 {} 在群 {} {}",
                event.user_id, event.group_id, action
            ),
            media: vec![],
            metadata: serde_json::json!({
                "event_type": "group_admin",
                "group_id": event.group_id,
                "user_id": event.user_id,
                "sub_type": event.sub_type,
            }),
            timestamp_ms: event.time * 1000,
        };

        let _ = self.inbound_tx.send(notification).await;
    }

    /// Handle group ban event.
    async fn handle_group_ban(&self, event: &GroupBanEvent) {
        info!(
            group_id = %event.group_id,
            user_id = %event.user_id,
            operator_id = %event.operator_id,
            duration = event.duration,
            "Group ban event"
        );

        let content = if event.duration == 0 {
            format!(
                "[系统] 用户 {} 在群 {} 被解除禁言",
                event.user_id, event.group_id
            )
        } else {
            format!(
                "[系统] 用户 {} 在群 {} 被禁言 {} 秒",
                event.user_id, event.group_id, event.duration
            )
        };

        let notification = InboundMessage {
            channel: "napcat".to_string(),
            account_id: self.config.channels.napcat.default_account_id.clone(),
            sender_id: event.operator_id.clone(),
            chat_id: format!("group:{}", event.group_id),
            content,
            media: vec![],
            metadata: serde_json::json!({
                "event_type": "group_ban",
                "group_id": event.group_id,
                "user_id": event.user_id,
                "operator_id": event.operator_id,
                "duration": event.duration,
            }),
            timestamp_ms: event.time * 1000,
        };

        let _ = self.inbound_tx.send(notification).await;
    }

    /// Handle friend add event.
    async fn handle_friend_add(&self, event: &FriendAddEvent) {
        info!(
            user_id = %event.user_id,
            "New friend added"
        );

        let notification = InboundMessage {
            channel: "napcat".to_string(),
            account_id: self.config.channels.napcat.default_account_id.clone(),
            sender_id: event.user_id.clone(),
            chat_id: format!("user:{}", event.user_id),
            content: format!("[系统] 新好友添加: {}", event.user_id),
            media: vec![],
            metadata: serde_json::json!({
                "event_type": "friend_add",
                "user_id": event.user_id,
            }),
            timestamp_ms: event.time * 1000,
        };

        let _ = self.inbound_tx.send(notification).await;
    }

    /// Handle poke event.
    async fn handle_poke(&self, event: &PokeEvent) {
        info!(
            user_id = %event.user_id,
            target_id = %event.target_id,
            group_id = ?event.group_id,
            "Poke event received"
        );

        let chat_id = if let Some(ref group_id) = event.group_id {
            format!("group:{}", group_id)
        } else {
            format!("user:{}", event.user_id)
        };

        let notification = InboundMessage {
            channel: "napcat".to_string(),
            account_id: self.config.channels.napcat.default_account_id.clone(),
            sender_id: event.user_id.clone(),
            chat_id,
            content: format!("[系统] 用户 {} 戳了戳你", event.user_id),
            media: vec![],
            metadata: serde_json::json!({
                "event_type": "poke",
                "user_id": event.user_id,
                "target_id": event.target_id,
                "group_id": event.group_id,
            }),
            timestamp_ms: event.time * 1000,
        };

        let _ = self.inbound_tx.send(notification).await;
    }

    // =========================================================================
    // Request Event Handlers
    // =========================================================================

    /// Handle friend request event.
    async fn handle_friend_request(&self, event: &FriendRequestEvent) {
        info!(
            user_id = %event.user_id,
            comment = %event.comment,
            "Friend request received"
        );

        let notification = InboundMessage {
            channel: "napcat".to_string(),
            account_id: self.config.channels.napcat.default_account_id.clone(),
            sender_id: event.user_id.clone(),
            chat_id: format!("user:{}", event.user_id),
            content: format!(
                "[系统] 好友请求: 用户 {} 请求添加好友. 验证信息: {}",
                event.user_id,
                if event.comment.is_empty() {
                    "无"
                } else {
                    &event.comment
                }
            ),
            media: vec![],
            metadata: serde_json::json!({
                "event_type": "friend_request",
                "user_id": event.user_id,
                "comment": event.comment,
                "flag": event.flag,
            }),
            timestamp_ms: event.time * 1000,
        };

        let _ = self.inbound_tx.send(notification).await;
    }

    /// Handle group request event.
    async fn handle_group_request(&self, event: &GroupRequestEvent) {
        info!(
            group_id = %event.group_id,
            user_id = %event.user_id,
            sub_type = %event.sub_type,
            "Group request received"
        );

        let action = match event.sub_type.as_str() {
            "add" => "请求加入群",
            "invite" => "邀请加入群",
            _ => "群请求",
        };

        let notification = InboundMessage {
            channel: "napcat".to_string(),
            account_id: self.config.channels.napcat.default_account_id.clone(),
            sender_id: event.user_id.clone(),
            chat_id: format!("group:{}", event.group_id),
            content: format!(
                "[系统] {}: 用户 {} {} {}. 验证信息: {}",
                action,
                event.user_id,
                action,
                event.group_id,
                if event.comment.is_empty() {
                    "无"
                } else {
                    &event.comment
                }
            ),
            media: vec![],
            metadata: serde_json::json!({
                "event_type": "group_request",
                "group_id": event.group_id,
                "user_id": event.user_id,
                "sub_type": event.sub_type,
                "comment": event.comment,
                "flag": event.flag,
            }),
            timestamp_ms: event.time * 1000,
        };

        let _ = self.inbound_tx.send(notification).await;
    }

    /// Handle a WebSocket event message.
    async fn handle_ws_message(&self, event: Value) {
        {
            let post_type = event
                .get("post_type")
                .and_then(|v| v.as_str())
                .unwrap_or("");

            match post_type {
                "message" => {
                    if let Ok(msg_event) = serde_json::from_value::<MessageEvent>(event.clone()) {
                        if let Err(err) = self.handle_message_event(&msg_event).await {
                            error!("Failed to handle message event: {}", err);
                        }
                    } else {
                        let parse_error =
                            serde_json::from_value::<MessageEvent>(event.clone()).unwrap_err();
                        warn!(
                            error = %parse_error,
                            raw_json = %serde_json::to_string(&event).unwrap_or_else(|_| "serialize error".to_string()),
                            "Failed to parse message event"
                        );
                    }
                }
                "notice" => {
                    let notice_type = event
                        .get("notice_type")
                        .and_then(|v| v.as_str())
                        .unwrap_or("");
                    match notice_type {
                        "group_recall" => {
                            if let Ok(recall) =
                                serde_json::from_value::<GroupRecallEvent>(event.clone())
                            {
                                self.handle_group_recall(&recall).await;
                            }
                        }
                        "group_increase" => {
                            if let Ok(increase) =
                                serde_json::from_value::<GroupIncreaseEvent>(event.clone())
                            {
                                self.handle_group_increase(&increase).await;
                            }
                        }
                        "group_decrease" => {
                            if let Ok(decrease) =
                                serde_json::from_value::<GroupDecreaseEvent>(event.clone())
                            {
                                self.handle_group_decrease(&decrease).await;
                            }
                        }
                        "group_admin" => {
                            if let Ok(admin) =
                                serde_json::from_value::<GroupAdminEvent>(event.clone())
                            {
                                self.handle_group_admin(&admin).await;
                            }
                        }
                        "group_ban" => {
                            if let Ok(ban) = serde_json::from_value::<GroupBanEvent>(event.clone())
                            {
                                self.handle_group_ban(&ban).await;
                            }
                        }
                        "friend_add" => {
                            if let Ok(add) = serde_json::from_value::<FriendAddEvent>(event.clone())
                            {
                                self.handle_friend_add(&add).await;
                            }
                        }
                        "notify" => {
                            // Check sub_type for poke
                            let sub_type =
                                event.get("sub_type").and_then(|v| v.as_str()).unwrap_or("");
                            if sub_type == "poke" {
                                if let Ok(poke) = serde_json::from_value::<PokeEvent>(event.clone())
                                {
                                    self.handle_poke(&poke).await;
                                }
                            } else {
                                // Unhandled notify event
                            }
                        }
                        _ => {
                            // Unhandled notice event
                        }
                    }
                }
                "request" => {
                    let request_type = event
                        .get("request_type")
                        .and_then(|v| v.as_str())
                        .unwrap_or("");
                    match request_type {
                        "friend" => {
                            if let Ok(friend_req) =
                                serde_json::from_value::<FriendRequestEvent>(event.clone())
                            {
                                self.handle_friend_request(&friend_req).await;
                            }
                        }
                        "group" => {
                            if let Ok(group_req) =
                                serde_json::from_value::<GroupRequestEvent>(event.clone())
                            {
                                self.handle_group_request(&group_req).await;
                            }
                        }
                        _ => {}
                    }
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

    /// Run the WebSocket client loop.
    pub async fn run(self: Arc<Self>, shutdown: tokio::sync::broadcast::Receiver<()>) {
        let account = match resolve_account(&self.config.channels.napcat, None) {
            Ok(account) => account,
            Err(err) => {
                error!("{}", err);
                return;
            }
        };
        let registration = NapCatRegistry::for_config(&self.config).register(account);
        tokio::select! {
            biased;
            _ = registration.replaced() => {}
            _ = self.run_registered(shutdown, &registration) => {}
        }
    }

    async fn run_registered(
        self: Arc<Self>,
        mut shutdown: tokio::sync::broadcast::Receiver<()>,
        registration: &Registration,
    ) {
        let napcat = &self.config.channels.napcat;
        let ws_url = napcat.ws_url.clone();
        let access_token = napcat.access_token.clone();
        let heartbeat_interval = napcat.heartbeat_interval_secs;

        let mut reconnect_delay = napcat.reconnect_delay_secs;

        loop {
            // Check for shutdown
            if shutdown.try_recv().is_ok() {
                info!("NapCatQQ WebSocket client shutting down");
                return;
            }

            // Build WebSocket request with optional access_token
            // NapCatQQ requires URL to end with "/" (e.g., ws://127.0.0.1:13001/)
            // Ensure the URL has a trailing slash before the path
            let ws_url_with_path = if ws_url.ends_with('/') {
                ws_url.clone()
            } else if ws_url.contains('?') {
                // URL has query params, insert "/" before "?"
                ws_url.replacen('?', "/?", 1)
            } else {
                format!("{}/", ws_url)
            };

            // Add token parameter for authentication
            let ws_url_with_token = if !access_token.is_empty() {
                // Use "access_token" as parameter name (OneBot 11 standard)
                if ws_url_with_path.contains('?') {
                    format!("{}&access_token={}", ws_url_with_path, access_token)
                } else {
                    format!("{}?access_token={}", ws_url_with_path, access_token)
                }
            } else {
                ws_url_with_path
            };

            let ws_request_result = ws_url_with_token.clone().into_client_request();

            let ws_request = match ws_request_result {
                Ok(mut req) => {
                    // Also add Authorization header for compatibility with OneBot 11 spec
                    if !access_token.is_empty() {
                        if let Ok(auth_value) =
                            HeaderValue::from_str(&format!("Bearer {}", access_token))
                        {
                            req.headers_mut().insert("Authorization", auth_value);
                        }
                        info!(
                            "Connecting to NapCatQQ WebSocket server: {} (with token)",
                            ws_url
                        );
                    } else {
                        info!(
                            "Connecting to NapCatQQ WebSocket server: {} (no token)",
                            ws_url
                        );
                    }
                    req
                }
                Err(e) => {
                    error!("Invalid WebSocket URL '{}': {}", ws_url, e);
                    return;
                }
            };

            match connect_async(ws_request).await {
                Ok((ws_stream, _)) => {
                    info!("NapCatQQ WebSocket connected");
                    reconnect_delay = napcat.reconnect_delay_secs; // Reset delay on success

                    let (mut write, mut read) = ws_stream.split();

                    let (api, mut commands) = connection();
                    let Ok(_guard) = registration.connect(api.clone()) else {
                        return;
                    };
                    *self.api.lock().await = Some(Arc::downgrade(&api));
                    let mut responses = Responses::default();
                    let mut handlers = tokio::task::JoinSet::new();

                    // Heartbeat timer
                    let mut heartbeat_timer =
                        tokio::time::interval(Duration::from_secs(heartbeat_interval as u64));
                    heartbeat_timer
                        .set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

                    // Main event loop
                    loop {
                        tokio::select! {
                            _ = shutdown.recv() => {
                                info!("NapCatQQ WebSocket shutting down");
                                let _ = write.send(WsMessage::Close(None)).await;
                                return;
                            }

                            _ = heartbeat_timer.tick() => {
                                // Send heartbeat via API
                                let heartbeat = serde_json::json!({
                                    "action": "get_status",
                                    "echo": format!("heartbeat_{}", self.next_request_id())
                                });
                                if let Ok(text) = serde_json::to_string(&heartbeat) {
                                    if let Err(e) = write.send(WsMessage::Text(text)).await {
                                        error!("Failed to send heartbeat: {}", e);
                                        break;
                                    }
                                }
                            }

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
                                        if event.get("post_type").is_none() {
                                            responses.dispatch(event).await;
                                            continue;
                                        }
                                        let client = self.clone();
                                        handlers.spawn(SESSION.scope(api.clone(), async move {
                                            client.handle_ws_message(event).await;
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
                                        warn!("NapCatQQ WebSocket closed by server: {:?}", frame);
                                        break;
                                    }
                                    Some(Err(e)) => {
                                        error!("NapCatQQ WebSocket error: {}", e);
                                        break;
                                    }
                                    None => {
                                        warn!("NapCatQQ WebSocket stream ended");
                                        break;
                                    }
                                    _ => {}
                                }
                            }
                        }
                    }
                }
                Err(e) => {
                    // Provide detailed error message with troubleshooting hints
                    let error_hint =
                        match &e {
                            tokio_tungstenite::tungstenite::Error::Http(response) => {
                                let status = response.status();
                                match status.as_u16() {
                                400 => "HTTP 400 Bad Request. Possible causes:\n\
                                    1. access_token mismatch (check NapCatQQ config)\n\
                                    2. Invalid WebSocket endpoint path\n\
                                    3. NapCatQQ may require a different URL format".to_string(),
                                401 => "HTTP 401 Unauthorized. access_token is missing or incorrect".to_string(),
                                403 => "HTTP 403 Forbidden. access_token is invalid".to_string(),
                                404 => format!(
                                    "HTTP 404 Not Found. The WebSocket endpoint '{}' may be incorrect.\n\
                                    NapCatQQ default WebSocket path is '/' (e.g., ws://127.0.0.1:3001)",
                                    ws_url
                                ),
                                _ => format!("HTTP {} {}",
                                    status.as_u16(),
                                    status.canonical_reason().unwrap_or("Unknown")
                                ),
                            }
                            }
                            tokio_tungstenite::tungstenite::Error::Io(io_err) => {
                                match io_err.kind() {
                                std::io::ErrorKind::ConnectionRefused => format!(
                                    "Connection refused. Is NapCatQQ running at {}?\n\
                                    Check: 1) NapCatQQ is started 2) WebSocket is enabled 3) Port is correct",
                                    ws_url
                                ),
                                std::io::ErrorKind::TimedOut => format!(
                                    "Connection timed out. Check network connectivity to {}",
                                    ws_url
                                ),
                                _ => format!("IO error: {}", io_err),
                            }
                            }
                            _ => e.to_string(),
                        };
                    error!(
                        "Failed to connect to NapCatQQ WebSocket: {}\n{}",
                        e, error_hint
                    );
                }
            }

            // Wait before reconnecting with exponential backoff
            info!(
                "Reconnecting to NapCatQQ WebSocket in {} seconds...",
                reconnect_delay
            );

            tokio::select! {
                _ = tokio::time::sleep(Duration::from_secs(reconnect_delay as u64)) => {}
                _ = shutdown.recv() => {
                    info!("NapCatQQ WebSocket client shutting down");
                    return;
                }
            }

            // Exponential backoff
            reconnect_delay = std::cmp::min(reconnect_delay * 2, 60);
        }
    }

    /// Call an API via WebSocket and wait for response.
    pub async fn call_api(&self, request: ApiRequest) -> Result<ApiResponse> {
        let api = self
            .api
            .lock()
            .await
            .as_ref()
            .and_then(std::sync::Weak::upgrade)
            .ok_or_else(|| Error::Channel("NapCat WebSocket not connected".into()))?;
        api.call(request).await.map_err(Error::Channel)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_is_user_allowed_empty_allowlist() {
        let config = Config::default();
        let (tx, _rx) = mpsc::channel(1);
        let client = NapCatWsClient::new(config, tx);

        // Empty allowlist should allow all (but blocklist is empty too)
        assert!(client.is_user_allowed("123456"));
    }

    #[test]
    fn test_is_user_allowed_blocklist() {
        let mut config = Config::default();
        config.channels.napcat.block_from = vec!["123456".to_string()];

        let (tx, _rx) = mpsc::channel(1);
        let client = NapCatWsClient::new(config, tx);

        // Blocklist should block
        assert!(!client.is_user_allowed("123456"));
        assert!(client.is_user_allowed("789012"));
    }

    #[test]
    fn test_is_user_allowed_allowlist() {
        let mut config = Config::default();
        config.channels.napcat.allow_from = vec!["123456".to_string()];

        let (tx, _rx) = mpsc::channel(1);
        let client = NapCatWsClient::new(config, tx);

        // Allowlist should only allow specified users
        assert!(client.is_user_allowed("123456"));
        assert!(!client.is_user_allowed("789012"));
    }
}
