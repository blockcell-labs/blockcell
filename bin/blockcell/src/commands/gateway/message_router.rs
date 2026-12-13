use super::confirmation::{consume_channel_reply, ChannelConfirms};
use super::{
    create_session_clear_callback, is_internal_channel, resolve_runtime_agent_id, Config,
    InboundMessage, OutboundMessage, Paths, ResponseCache, TaskManager,
};
use crate::commands::slash_commands::{
    reply_to_source, CommandContext, CommandResult, SLASH_COMMAND_HANDLER,
};
use std::collections::HashMap;
use std::sync::{Arc, RwLock};
use tokio::sync::{broadcast, mpsc};
use tracing::{info, warn};

pub(super) struct MessageRouter {
    pub(super) config: Config,
    pub(super) paths: Paths,
    pub(super) task_manager: TaskManager,
    pub(super) tools: Arc<HashMap<String, Arc<[blockcell_tool_api::ToolSearchEntry]>>>,
    pub(super) caches: Arc<RwLock<HashMap<String, ResponseCache>>>,
    pub(super) channels: ChannelConfirms,
    pub(super) outbound: mpsc::Sender<OutboundMessage>,
}

impl MessageRouter {
    pub(super) async fn run(
        self,
        mut inbound: mpsc::Receiver<InboundMessage>,
        runtime: mpsc::Sender<InboundMessage>,
        mut shutdown: broadcast::Receiver<()>,
    ) {
        loop {
            let msg = tokio::select! {
                msg = inbound.recv() => match msg {
                    Some(msg) => msg,
                    None => break,
                },
                _ = shutdown.recv() => break,
            };
            if let Some(msg) = self.route(msg).await {
                if runtime.send(msg).await.is_err() {
                    break;
                }
            }
        }
    }

    async fn route(&self, mut msg: InboundMessage) -> Option<InboundMessage> {
        if is_internal_channel(&msg.channel) {
            return Some(msg);
        }
        if consume_channel_reply(&self.channels, &msg).await {
            return None;
        }
        if !msg.content.starts_with('/') {
            return Some(msg);
        }

        let Some(agent_id) = resolve_runtime_agent_id(&self.config, &msg) else {
            return Some(msg);
        };
        let ctx = CommandContext::for_gateway(
            self.paths.clone(),
            self.task_manager.clone(),
            &msg,
            &agent_id,
        )
        .with_tools(self.tools.get(&agent_id).cloned().unwrap_or_default())
        .with_clear_callback(create_session_clear_callback(
            self.caches.clone(),
            agent_id,
            msg.session_key(),
        ));

        let reply = match SLASH_COMMAND_HANDLER.try_handle(&msg.content, &ctx).await {
            CommandResult::Handled(response) => reply_to_source(&msg, &response.content),
            CommandResult::NotACommand => return Some(msg),
            CommandResult::PermissionDenied(reason) => {
                reply_to_source(&msg, &format!("权限不足: {}", reason))
            }
            CommandResult::Error(reason) => {
                reply_to_source(&msg, &format!("命令执行错误: {}", reason))
            }
            CommandResult::ExitRequested => reply_to_source(&msg, "此命令仅在 CLI 模式可用"),
            CommandResult::ForwardToRuntime {
                transformed_content,
                original_command,
            } => {
                info!(channel = %msg.channel, command = %original_command, "Forwarding command to AgentRuntime");
                msg.content = transformed_content;
                if !msg.metadata.is_object() {
                    msg.metadata = serde_json::json!({});
                }
                msg.metadata["source"] = serde_json::json!("slash_command");
                msg.metadata["original_command"] = serde_json::json!(original_command);
                return Some(msg);
            }
        };
        if let Err(error) = self.outbound.send(reply).await {
            warn!(%error, "Failed to send command response");
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::super::confirmation::{PendingChannelConfirm, PendingChannelConfirmScope};
    use super::*;

    #[tokio::test]
    async fn only_matching_sender_consumes_confirmation_before_slash_handling() {
        let (outbound, mut replies) = mpsc::channel(1);
        let router = MessageRouter {
            config: Config::default(),
            paths: Paths::new(),
            task_manager: TaskManager::new(),
            tools: Default::default(),
            caches: Default::default(),
            channels: Default::default(),
            outbound,
        };
        let (response_tx, mut answer) = tokio::sync::oneshot::channel();
        router.channels.lock().await.insert(
            PendingChannelConfirmScope::new("telegram", Some("bot-a"), "chat", "user"),
            PendingChannelConfirm {
                request_id: "pending".into(),
                response_tx,
            },
        );
        let mut msg = InboundMessage::cli("yes pending");
        msg.channel = "telegram".into();
        msg.chat_id = "chat".into();
        msg.sender_id = "user".into();
        msg.account_id = Some("bot-b".into());
        assert!(router.route(msg.clone()).await.is_some());
        msg.account_id = Some("bot-a".into());
        msg.sender_id = "other".into();
        assert!(router.route(msg.clone()).await.is_some());
        msg.sender_id = "user".into();
        msg.content = "no pending".into();
        assert!(router.route(msg.clone()).await.is_none());
        assert_eq!(answer.try_recv(), Ok(false));
        assert!(replies.try_recv().is_err());
        msg.content = "yes".into();
        assert_eq!(router.route(msg).await.unwrap().content, "yes");
    }

    #[tokio::test]
    async fn forwarded_command_keeps_agent_account_and_receipt() {
        let mut config = Config::default();
        config
            .agents
            .list
            .push(blockcell_core::config::AgentProfileConfig {
                id: "ops".into(),
                enabled: true,
                ..Default::default()
            });
        let router = MessageRouter {
            config,
            paths: Paths::new(),
            task_manager: TaskManager::new(),
            tools: Default::default(),
            caches: Default::default(),
            channels: Default::default(),
            outbound: mpsc::channel(1).0,
        };
        let mut msg = InboundMessage::cli("/compact");
        msg.channel = "telegram".into();
        msg.account_id = Some("bot-b".into());
        msg.metadata = serde_json::json!({"route_agent_id":"ops", "route_match_level":"explicit"});
        let receipt = blockcell_core::message_receipt::MESSAGE_RECEIPT_ID;
        msg.metadata[receipt] = serde_json::json!("receipt");
        let mut unknown = msg.clone();
        unknown.metadata["route_agent_id"] = serde_json::json!("unknown-agent");
        let unhandled = router.route(unknown).await.unwrap();
        assert_eq!(unhandled.content, "/compact");
        assert_eq!(resolve_runtime_agent_id(&router.config, &unhandled), None);
        let forwarded = router.route(msg).await.unwrap();
        assert_eq!(forwarded.content, "__COMPACT_REQUEST__");
        assert_eq!(forwarded.account_id.as_deref(), Some("bot-b"));
        assert_eq!(
            resolve_runtime_agent_id(&router.config, &forwarded).as_deref(),
            Some("ops")
        );
        assert_eq!(forwarded.metadata["route_match_level"], "explicit");
        assert_eq!(forwarded.metadata[receipt], "receipt");
        assert_eq!(forwarded.metadata["original_command"], "/compact");
    }
}
