use super::channel_ids::{resolve_runtime_agent_id, with_route_agent_id};
use blockcell_core::message_receipt::{complete_message_receipt, MESSAGE_RECEIPT_ID};
use blockcell_core::{Config, InboundMessage};
use std::collections::HashMap;
use tokio::sync::{broadcast, mpsc};
use tracing::warn;

#[cfg(test)]
mod heartbeat_request;

#[cfg(test)]
pub(super) async fn dispatch_runtime_inbound(
    config: Config,
    senders: HashMap<String, mpsc::Sender<InboundMessage>>,
    inbound: mpsc::Receiver<InboundMessage>,
    shutdown: broadcast::Receiver<()>,
) {
    dispatch_runtime_inbound_with_events(config, senders, inbound, shutdown, None).await;
}

fn reject_inbound(msg: &InboundMessage, reason: &str, events: Option<&broadcast::Sender<String>>) {
    warn!(channel = %msg.channel, chat_id = %msg.chat_id, %reason, "Rejected inbound message");
    if let Some(id) = msg
        .metadata
        .get(MESSAGE_RECEIPT_ID)
        .and_then(|id| id.as_str())
    {
        complete_message_receipt(id, Err(reason.into()));
    }
    if let Some(events) = events.filter(|_| msg.channel == "ws") {
        let _ = events.send(serde_json::json!({
            "type": "error",
            "channel": "ws",
            "agent_id": msg.metadata.get("route_agent_id").and_then(|id| id.as_str()).unwrap_or("default"),
            "chat_id": msg.chat_id,
            "ws_connection_id": msg.metadata.get("ws_connection_id"),
            "message": reason,
        }).to_string());
    }
}

pub(super) async fn dispatch_runtime_inbound_with_events(
    config: Config,
    senders: HashMap<String, mpsc::Sender<InboundMessage>>,
    mut inbound: mpsc::Receiver<InboundMessage>,
    mut shutdown: broadcast::Receiver<()>,
    events: Option<broadcast::Sender<String>>,
) {
    loop {
        let msg = tokio::select! {
            msg = inbound.recv() => match msg {
                Some(msg) => msg,
                None => break,
            },
            _ = shutdown.recv() => break,
        };
        let Some(agent_id) = resolve_runtime_agent_id(&config, &msg) else {
            reject_inbound(&msg, "Unable to resolve target agent", events.as_ref());
            continue;
        };
        let Some(agent_tx) = senders.get(&agent_id) else {
            reject_inbound(&msg, "Agent runtime unavailable", events.as_ref());
            continue;
        };
        match agent_tx.try_send(with_route_agent_id(msg, &agent_id)) {
            Ok(()) => {}
            Err(mpsc::error::TrySendError::Full(msg)) => {
                reject_inbound(
                    &msg,
                    "Agent runtime queue full; retry later",
                    events.as_ref(),
                );
            }
            Err(mpsc::error::TrySendError::Closed(msg)) => {
                reject_inbound(&msg, "Agent runtime closed", events.as_ref());
            }
        }
    }
    inbound.close();
    while let Ok(msg) = inbound.try_recv() {
        reject_inbound(&msg, "Gateway shutting down", events.as_ref());
    }
}

#[cfg(test)]
mod tests {
    use super::dispatch_runtime_inbound;
    use crate::commands::runtime_jobs::heartbeat::HeartbeatService;
    use blockcell_core::{config::AgentProfileConfig, Config, InboundMessage, Paths};
    use serde_json::json;
    use std::collections::HashMap;
    use std::{sync::Arc, time::Duration};
    use tokio::sync::{broadcast, mpsc};

    #[tokio::test]
    async fn saturated_agent_does_not_block_another_agent_or_strand_a_receipt() {
        let mut config = Config::default();
        config.agents.list.push(AgentProfileConfig {
            id: "ops".into(),
            enabled: true,
            ..Default::default()
        });
        let (default_tx, _blocked) = mpsc::channel(1);
        let (ops_tx, mut ops_rx) = mpsc::channel(1);
        let (sender, receiver) = mpsc::channel(2);
        let (_shutdown, shutdown_rx) = broadcast::channel(1);
        let (id, receipt) = blockcell_core::message_receipt::register_message_receipt();
        let (events, mut errors) = broadcast::channel(1);
        let mut msg = InboundMessage::cli("pending");
        msg.channel = "ws".into();
        default_tx.try_send(msg.clone()).unwrap();
        msg.metadata = json!({"route_agent_id":"default", "ws_connection_id":"origin"});
        msg.metadata[blockcell_core::message_receipt::MESSAGE_RECEIPT_ID] = json!(id);
        sender.try_send(msg).unwrap();
        let mut other = InboundMessage::cli("independent");
        other.metadata = json!({"route_agent_id":"ops"});
        sender.try_send(other).unwrap();
        drop(sender);
        let senders = HashMap::from([("default".into(), default_tx), ("ops".into(), ops_tx)]);
        tokio::time::timeout(
            Duration::from_secs(2),
            super::dispatch_runtime_inbound_with_events(
                config,
                senders,
                receiver,
                shutdown_rx,
                Some(events),
            ),
        )
        .await
        .unwrap();
        assert_eq!(ops_rx.try_recv().unwrap().content, "independent");
        let error: serde_json::Value = serde_json::from_str(&errors.try_recv().unwrap()).unwrap();
        assert_eq!(error["ws_connection_id"], "origin");
        assert_eq!(error["agent_id"], "default");
        assert!(receipt.await.unwrap().is_err());
    }

    #[tokio::test]
    async fn heartbeat_tick_reaches_default_runtime_queue() {
        let directory = tempfile::tempdir().unwrap();
        let paths = Paths::with_base(directory.path().to_owned());
        std::fs::create_dir_all(paths.workspace()).unwrap();
        std::fs::write(paths.heartbeat_md(), "Check the fixture queue").unwrap();
        let (inbound_tx, inbound_rx) = mpsc::channel(4);
        let (agent_tx, mut agent_rx) = mpsc::channel(4);
        let (shutdown, heartbeat_shutdown) = broadcast::channel(1);
        let heartbeat = Arc::new(
            HeartbeatService::new(paths, inbound_tx).with_interval(Duration::from_millis(20)),
        );
        let dispatcher = dispatch_runtime_inbound(
            Config::default(),
            HashMap::from([("default".into(), agent_tx)]),
            inbound_rx,
            shutdown.subscribe(),
        );
        tokio::time::timeout(Duration::from_secs(5), async {
            tokio::join!(heartbeat.run_loop(heartbeat_shutdown), dispatcher, async {
                let message = agent_rx.recv().await.unwrap();
                assert_eq!(message.channel, "heartbeat");
                assert_eq!(message.session_key(), "heartbeat:heartbeat");
                assert_eq!(message.metadata, json!({"route_agent_id": "default"}));
                shutdown.send(()).unwrap();
            });
        })
        .await
        .expect("heartbeat and dispatcher did not deliver and stop");
    }

    #[tokio::test]
    async fn maintenance_messages_reach_default_queue_without_external_route_metadata() {
        let mut config = Config::default();
        config.agents.list.push(AgentProfileConfig {
            id: "ops".into(),
            enabled: true,
            ..Default::default()
        });
        let (default_tx, mut default_rx) = mpsc::channel(3);
        let (ops_tx, mut ops_rx) = mpsc::channel(3);
        let senders = HashMap::from([("default".into(), default_tx), ("ops".into(), ops_tx)]);
        let (inbound_tx, inbound_rx) = mpsc::channel(3);
        let (_shutdown_tx, shutdown_rx) = broadcast::channel(1);
        for (channel, chat_id, metadata) in [
            ("ghost", "invalid", json!({"route_agent_id": "missing"})),
            ("heartbeat", "heartbeat", json!(null)),
            (
                "ghost",
                "ghost_20261210_000000",
                json!({"ghost": true, "routine": true, "model": "probe"}),
            ),
        ] {
            inbound_tx
                .send(InboundMessage {
                    channel: channel.into(),
                    account_id: None,
                    sender_id: channel.into(),
                    chat_id: chat_id.into(),
                    content: "maintenance".into(),
                    media: vec![],
                    metadata,
                    timestamp_ms: 1,
                })
                .await
                .unwrap();
        }
        drop(inbound_tx);
        tokio::time::timeout(
            Duration::from_secs(5),
            dispatch_runtime_inbound(config, senders, inbound_rx, shutdown_rx),
        )
        .await
        .expect("dispatcher did not finish after the inbound queue closed");
        for (chat_id, metadata) in [
            ("heartbeat", json!({"route_agent_id": "default"})),
            (
                "ghost_20261210_000000",
                json!({"ghost": true, "routine": true, "model": "probe", "route_agent_id": "default"}),
            ),
        ] {
            let msg = default_rx.try_recv().unwrap();
            assert_eq!(msg.chat_id, chat_id);
            assert_eq!(msg.account_id, None);
            assert_eq!(msg.metadata, metadata);
        }
        assert!(default_rx.recv().await.is_none());
        assert!(ops_rx.recv().await.is_none());
    }
}
