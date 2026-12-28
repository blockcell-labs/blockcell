//! R2 feature and transport contracts; no real channel credentials.
use blockcell_channels::{channel_plugin_catalog, compiled_channel_plugins};
use std::collections::BTreeSet;
use std::time::{Duration, Instant};

#[test]
fn available_channel_plan_matches_every_compiled_feature() {
    let expected = [
        ("telegram", cfg!(feature = "telegram")),
        ("whatsapp", cfg!(feature = "whatsapp")),
        ("feishu", cfg!(feature = "feishu")),
        ("slack", cfg!(feature = "slack")),
        ("discord", cfg!(feature = "discord")),
        ("dingtalk", cfg!(feature = "dingtalk")),
        ("wecom", cfg!(feature = "wecom")),
        ("lark", cfg!(feature = "lark")),
        ("qq", cfg!(feature = "qq")),
        ("napcat", cfg!(feature = "napcat")),
        ("weixin", cfg!(feature = "weixin")),
    ];
    let catalog: Vec<_> = channel_plugin_catalog().collect();
    assert_eq!(catalog.len(), expected.len());
    for (name, compiled) in expected {
        let entry = catalog.iter().find(|p| p.channel == name).unwrap();
        assert_eq!(entry.id, format!("channel.{name}"));
        assert_eq!(entry.compiled, compiled);
    }
    assert_eq!(
        compiled_channel_plugins()
            .map(|p| p.channel)
            .collect::<BTreeSet<_>>(),
        expected
            .into_iter()
            .filter(|(_, enabled)| *enabled)
            .map(|(name, _)| name)
            .collect()
    );
}

#[tokio::test]
async fn exhausted_limiter_waits_and_cancelled_wait_does_not_spend_a_token() {
    let limiter = blockcell_channels::rate_limit::ChannelRateLimiter::new(1, 10.0);
    limiter.acquire().await;
    let start = Instant::now();
    assert!(
        tokio::time::timeout(Duration::from_millis(20), limiter.acquire())
            .await
            .is_err()
    );
    tokio::time::timeout(Duration::from_secs(2), limiter.acquire())
        .await
        .unwrap();
    assert!(
        start.elapsed() >= Duration::from_millis(80),
        "empty bucket must refill before next send"
    );
    assert!(
        tokio::time::timeout(Duration::from_millis(20), limiter.acquire())
            .await
            .is_err(),
        "one refill cannot serve two sends"
    );
}

#[cfg(feature = "whatsapp")]
#[tokio::test]
async fn bridge_reconnect_retains_dedup_account_and_reuses_outbound_connection() {
    use blockcell_channels::{ChannelManager, ListenerExit};
    use blockcell_core::{config::WhatsAppAccountConfig, Config};
    use futures::{SinkExt, StreamExt};
    use serde_json::{json, Value};
    use tokio_tungstenite::{accept_async, tungstenite::Message};

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}", listener.local_addr().unwrap());
    let (release_tx, release_rx) = tokio::sync::oneshot::channel();
    let (out_tx, out_rx) = tokio::sync::oneshot::channel();
    let peer = tokio::spawn(async move {
        tokio::time::timeout(Duration::from_secs(8), async {
            let frame = |id: &str, content: &str| Message::Text(json!({"type":"message","id":id,"sender":"100@s.whatsapp.net","content":content}).to_string());
            let (socket, _) = listener.accept().await.unwrap();
            let mut first = accept_async(socket).await.unwrap();
            first.send(frame("original", "first")).await.unwrap();
            release_rx.await.unwrap();
            first.close(None).await.unwrap();
            // Read the close handshake so reconnection is a clean transport close.
            let _ = first.next().await;
            let (socket, _) = listener.accept().await.unwrap();
            let mut second = accept_async(socket).await.unwrap();
            second.send(frame("original", "duplicate")).await.unwrap();
            second.send(frame("next", "second")).await.unwrap();
            let outbound = loop {
                match second.next().await.unwrap().unwrap() {
                    Message::Text(text) => break serde_json::from_str::<Value>(&text).unwrap(),
                    Message::Ping(data) => second.send(Message::Pong(data)).await.unwrap(),
                    other => panic!("unexpected bridge message {other:?}"),
                }
            };
            out_tx.send(outbound).unwrap();
            while second.next().await.is_some() {}
        }).await.expect("bridge peer deadline");
    });
    let mut config = Config::default();
    config.channels.whatsapp.enabled = true;
    config.channels.whatsapp.bridge_url = url.clone();
    config.channels.whatsapp.allow_from = vec!["100".into()];
    config.channels.whatsapp.accounts.insert(
        "account-A".into(),
        WhatsAppAccountConfig {
            enabled: true,
            bridge_url: url,
            allow_from: vec!["100".into()],
        },
    );
    let (tx, mut rx) = tokio::sync::mpsc::channel(8);
    let mut manager =
        ChannelManager::assemble(config, blockcell_core::Paths::new(), tx, &["whatsapp"]);
    let (shutdown_tx, _) = tokio::sync::broadcast::channel(1);
    let mut tasks = manager.prepare_listeners(&shutdown_tx, None);
    assert_eq!(tasks.len(), 1);
    let worker = tokio::spawn(tasks.pop().unwrap().run);
    let first = tokio::time::timeout(Duration::from_secs(8), rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(first.content, "first");
    assert_eq!(first.account_id.as_deref(), Some("account-A"));
    release_tx.send(()).unwrap();
    let second = tokio::time::timeout(Duration::from_secs(8), rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        second.content, "second",
        "duplicate must not reenter after reconnect"
    );
    assert_eq!(second.account_id, first.account_id);
    assert_eq!(second.chat_id, first.chat_id);
    assert_eq!(manager.health("whatsapp").running, 1);
    let mut reply = blockcell_core::OutboundMessage::new("whatsapp", "100@s.whatsapp.net", "reply");
    reply.account_id = first.account_id;
    manager.dispatch_outbound_msg(&reply).await.unwrap();
    let outbound = tokio::time::timeout(Duration::from_secs(8), out_rx)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        outbound,
        json!({"type":"send","to":"100@s.whatsapp.net","text":"reply"})
    );
    assert!(rx.try_recv().is_err());
    shutdown_tx.send(()).unwrap();
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(8), worker)
            .await
            .unwrap()
            .unwrap()
            .unwrap(),
        ListenerExit::Shutdown
    );
    assert_eq!(manager.health("whatsapp").running, 0);
    drop(manager);
    tokio::time::timeout(Duration::from_secs(8), peer)
        .await
        .unwrap()
        .unwrap();
}
