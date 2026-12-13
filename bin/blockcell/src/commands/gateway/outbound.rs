use super::*;
// ---------------------------------------------------------------------------
// Outbound → WebSocket broadcast bridge
// ---------------------------------------------------------------------------

/// Dispatches runtime outbound messages to their target non-WebSocket channels.
///
/// WebSocket clients receive runtime events through `event_tx`, where each
/// connection applies its own session filter. Mirroring non-WS outbound traffic
/// into `ws_broadcast` would leak external-channel conversations to WebUI users.
pub(super) async fn outbound_to_ws_bridge(
    mut outbound_rx: mpsc::Receiver<blockcell_core::OutboundMessage>,
    _ws_broadcast: broadcast::Sender<String>,
    channel_manager: Arc<ChannelManager>,
    mut shutdown_rx: broadcast::Receiver<()>,
) {
    let mut draining = false;
    loop {
        let msg = tokio::select! {
            biased;
            _ = shutdown_rx.recv(), if !draining => {
                outbound_rx.close();
                draining = true;
                continue;
            }
            msg = outbound_rx.recv() => msg,
        };
        let Some(msg) = msg else { break };
        if !is_internal_channel(&msg.channel) && msg.channel != "http" {
            if let Err(e) = channel_manager.dispatch_outbound_msg(&msg).await {
                error!(error = %e, channel = %msg.channel, "Failed to dispatch outbound message");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::sync::{broadcast, mpsc};

    #[tokio::test]
    async fn shutdown_dispatches_queued_and_reserved_external_messages_with_live_senders() {
        let (sender, receiver) = mpsc::channel(2);
        let (events, mut events_rx) = broadcast::channel(4);
        let manager = Arc::new(ChannelManager::assemble(
            Config::default(),
            Paths::new(),
            mpsc::channel(1).0,
            &[],
        ));
        let (stop, shutdown) = broadcast::channel(1);
        let mut first = OutboundMessage::new("telegram", "chat", "queued");
        let first_ack = first.request_delivery_ack();
        sender.try_send(first).unwrap();
        let permit = sender.reserve().await.unwrap();
        stop.send(()).unwrap();
        let worker = tokio::spawn(outbound_to_ws_bridge(receiver, events, manager, shutdown));
        tokio::time::timeout(std::time::Duration::from_secs(2), async {
            sender.closed().await;
            let mut last = OutboundMessage::new("telegram", "chat", "reserved");
            let last_ack = last.request_delivery_ack();
            permit.send(last);
            worker.await.unwrap();
            assert!(first_ack.await.unwrap().is_err());
            assert!(last_ack.await.unwrap().is_err());
            assert!(events_rx.try_recv().is_err());
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn outbound_bridge_does_not_broadcast_non_ws_messages_to_websocket_clients() {
        let (outbound_tx, outbound_rx) = mpsc::channel(4);
        let (ws_broadcast, mut ws_rx) = broadcast::channel(4);
        let channel_manager = Arc::new(ChannelManager::assemble(
            Config::default(),
            Paths::with_base(std::env::temp_dir().join("blockcell-outbound-bridge-test")),
            mpsc::channel(1).0,
            &[],
        ));
        let (shutdown_tx, shutdown_rx) = broadcast::channel(1);

        let handle = tokio::spawn(outbound_to_ws_bridge(
            outbound_rx,
            ws_broadcast,
            channel_manager,
            shutdown_rx,
        ));

        outbound_tx
            .send(OutboundMessage::new("telegram", "chat-a", "private reply"))
            .await
            .expect("outbound bridge should accept test message");

        let leaked = tokio::time::timeout(std::time::Duration::from_millis(50), ws_rx.recv()).await;
        assert!(
            leaked.is_err(),
            "non-ws outbound messages must not be visible to websocket clients"
        );

        let _ = shutdown_tx.send(());
        handle
            .await
            .expect("outbound bridge task should exit cleanly");
    }
}
