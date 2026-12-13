use super::*;
use std::fs;
use tokio::sync::{broadcast, mpsc::error::TryRecvError};

struct Fixture {
    service: Arc<HeartbeatService>,
    inbound: mpsc::Receiver<InboundMessage>,
}

impl Fixture {
    fn new() -> Self {
        let paths = Paths::with_base(
            std::env::temp_dir().join(format!("blockcell-heartbeat-{}", uuid::Uuid::new_v4())),
        );
        fs::create_dir_all(paths.workspace()).unwrap();
        let (sender, inbound) = mpsc::channel(8);
        Self {
            service: Arc::new(HeartbeatService::new(paths, sender)),
            inbound,
        }
    }

    fn write(&self, content: &[u8]) {
        fs::write(self.service.paths.heartbeat_md(), content).unwrap();
    }

    fn assert_empty(&mut self) {
        assert!(matches!(self.inbound.try_recv(), Err(TryRecvError::Empty)));
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.service.paths.base);
    }
}

#[tokio::test]
async fn actionable_file_enqueues_one_heartbeat_message() {
    let mut fixture = Fixture::new();
    fixture.write(b"# Heartbeat\n<!-- note -->\n- [ ] Check the build queue\n");
    let before = Utc::now().timestamp_millis();
    fixture.service.trigger().await.unwrap();
    let after = Utc::now().timestamp_millis();

    let message = fixture.inbound.try_recv().unwrap();
    assert_eq!(message.channel, "heartbeat");
    assert_eq!(message.sender_id, "heartbeat");
    assert_eq!(message.chat_id, "heartbeat");
    assert_eq!(message.account_id, None);
    assert_eq!(
        message.content,
        "Read HEARTBEAT.md in your workspace (if it exists).\n\
         Follow any instructions or tasks listed there.\n\
         If nothing needs attention, reply with just: HEARTBEAT_OK"
    );
    assert!(message.media.is_empty());
    assert!(message.metadata.is_null());
    assert!((before.min(after)..=before.max(after)).contains(&message.timestamp_ms));
    fixture.assert_empty();
}

#[tokio::test]
async fn missing_or_effectively_empty_file_skips_enqueue() {
    let mut fixture = Fixture::new();
    fixture.service.trigger().await.unwrap();
    fixture.assert_empty();
    assert!(!fixture.service.paths.heartbeat_md().exists());

    for content in [
        "",
        " \t\r\n",
        "  ## Header\n <!-- note --> \n - [ ]\n- [x]  \n",
    ] {
        fixture.write(content.as_bytes());
        fixture.service.trigger().await.unwrap();
        fixture.assert_empty();
    }
}

#[tokio::test]
async fn invalid_utf8_skips_enqueue() {
    let mut fixture = Fixture::new();
    fixture.write(&[0xff]);
    fixture.service.trigger().await.unwrap();
    fixture.assert_empty();
}

#[tokio::test]
async fn closed_inbound_errors_only_for_actionable_file() {
    let mut fixture = Fixture::new();
    fixture.inbound.close();
    fixture.service.trigger().await.unwrap();
    fixture.write(b"Check the queue");
    assert!(matches!(
        fixture.service.trigger().await,
        Err(blockcell_core::Error::Channel(_))
    ));
}

async fn assert_shutdown_without_enqueue(mut fixture: Fixture, shutdown: broadcast::Receiver<()>) {
    fixture.write(b"Check the queue");
    tokio::time::timeout(
        Duration::from_secs(10),
        fixture.service.clone().run_loop(shutdown),
    )
    .await
    .expect("heartbeat loop ignored shutdown");
    fixture.assert_empty();
}

#[tokio::test]
async fn shutdown_signal_exits_without_enqueue() {
    let (sender, receiver) = broadcast::channel(1);
    sender.send(()).unwrap();
    assert_shutdown_without_enqueue(Fixture::new(), receiver).await;
}

#[tokio::test]
async fn closed_shutdown_channel_exits_without_enqueue() {
    let (sender, receiver) = broadcast::channel(1);
    drop(sender);
    assert_shutdown_without_enqueue(Fixture::new(), receiver).await;
}
