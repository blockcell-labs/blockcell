//! Cross-instance persistence and actual acknowledgement of in-flight work.
use blockcell_core::{
    message_receipt::{claim_message_receipt, complete_message_receipt, MESSAGE_RECEIPT_ID},
    InboundMessage, Paths,
};
use blockcell_scheduler::{CronJob, CronService};
use std::{sync::Arc, time::Duration};
use tokio::sync::{broadcast, mpsc};

struct Fixture(Paths);
impl Fixture {
    async fn new() -> Self {
        let paths = Paths::with_base(
            std::env::temp_dir().join(format!("cron-acceptance-{}", uuid::Uuid::new_v4())),
        );
        tokio::fs::create_dir_all(paths.cron_dir()).await.unwrap();
        let job: CronJob = serde_json::from_value(serde_json::json!({
            "id":"unknown-side-effect", "name":"acceptance", "enabled":true,
            "schedule":{"kind":"at", "atMs":1},
            "payload":{"kind":"agent", "message":"perform a possibly non-idempotent action"},
            "state":{"nextRunAtMs":1}, "createdAtMs":1, "updatedAtMs":1
        }))
        .unwrap();
        tokio::fs::write(
            paths.cron_jobs_file(),
            serde_json::to_vec(&serde_json::json!({"version":1,"jobs":[job]})).unwrap(),
        )
        .await
        .unwrap();
        Self(paths)
    }
    fn service(&self) -> (Arc<CronService>, mpsc::Receiver<InboundMessage>) {
        let (sender, receiver) = mpsc::channel(4);
        (
            Arc::new(CronService::new_with_options(
                self.0.clone(),
                sender,
                None,
                Some(1),
                None,
            )),
            receiver,
        )
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0.base);
    }
}
async fn receive(receiver: &mut mpsc::Receiver<InboundMessage>) -> InboundMessage {
    tokio::time::timeout(Duration::from_secs(3), receiver.recv())
        .await
        .unwrap()
        .unwrap()
}
async fn assert_quarantined(service: &CronService, inbound: &mut mpsc::Receiver<InboundMessage>) {
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            tokio::select! {
                biased;
                duplicate = inbound.recv() => panic!("duplicate dispatch: {duplicate:?}"),
                result = service.run_tick() => result.unwrap(),
            }
            if !service.list_jobs().await[0].enabled {
                break;
            }
            tokio::task::yield_now().await;
        }
        service.run_tick().await.unwrap();
        assert!(inbound.try_recv().is_err());
    })
    .await
    .expect("unknown execution was not quarantined");
}

fn receipt(message: &InboundMessage) -> &str {
    message.metadata[MESSAGE_RECEIPT_ID].as_str().unwrap()
}

#[tokio::test]
async fn completed_job_is_persisted_and_not_replayed_by_a_new_service() {
    let fixture = Fixture::new().await;
    let (service, mut inbound) = fixture.service();
    let tick = tokio::spawn({
        let service = service.clone();
        async move { service.run_tick().await }
    });
    let message = receive(&mut inbound).await;
    assert!(
        !tick.is_finished(),
        "job completed before its runtime acknowledgement"
    );
    assert!(complete_message_receipt(receipt(&message), Ok(())));
    tokio::time::timeout(Duration::from_secs(3), tick)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    drop(service);
    let (restarted, mut inbound) = fixture.service();
    restarted.load().await.unwrap();
    restarted.run_tick().await.unwrap();
    assert!(inbound.try_recv().is_err());
    let jobs = restarted.list_jobs().await;
    assert!(!jobs[0].enabled);
    assert!(jobs[0].state.last_run_at_ms.is_some());
}

#[tokio::test]
async fn shutdown_waits_for_claimed_turn_to_acknowledge_cancellation() {
    let fixture = Fixture::new().await;
    let (service, mut inbound) = fixture.service();
    let (shutdown, receiver) = broadcast::channel(1);
    let mut running = tokio::spawn(service.run_loop(receiver));
    let message = receive(&mut inbound).await;
    let claim = claim_message_receipt(receipt(&message)).unwrap();
    shutdown.send(()).unwrap();
    tokio::time::timeout(Duration::from_secs(3), claim.cancelled())
        .await
        .unwrap();
    assert!(
        tokio::time::timeout(Duration::from_millis(50), &mut running)
            .await
            .is_err(),
        "scheduler returned while the runtime still owned its in-flight turn"
    );
    drop(claim);
    tokio::time::timeout(Duration::from_secs(3), running)
        .await
        .unwrap()
        .unwrap();
    assert!(!complete_message_receipt(receipt(&message), Ok(())));
}

#[tokio::test]
async fn restart_must_not_automatically_replay_a_claimed_unknown_result() {
    let fixture = Fixture::new().await;
    let (service, mut inbound) = fixture.service();
    let tick = tokio::spawn({
        let service = service.clone();
        async move { service.run_tick().await }
    });
    let message = receive(&mut inbound).await;
    let claim = claim_message_receipt(receipt(&message)).unwrap();
    // The effect happened, but its result was not acknowledged before loss of
    // the owner. Never manufacture a successful receipt for this case.
    let effects = fixture.0.cron_dir().join("effect-ledger.jsonl");
    tokio::fs::write(&effects, b"{\"effect\":\"committed-without-receipt\"}\n")
        .await
        .unwrap();
    tick.abort();
    assert!(tick.await.unwrap_err().is_cancelled());
    claim.cancelled().await;
    drop(claim);
    drop(service);
    let (restarted, mut second_inbound) = fixture.service();
    restarted.load().await.unwrap();
    assert_quarantined(&restarted, &mut second_inbound).await;
    assert_eq!(
        tokio::fs::read_to_string(effects)
            .await
            .unwrap()
            .lines()
            .count(),
        1
    );
    let jobs = restarted.list_jobs().await;
    assert!(!jobs[0].enabled);
    assert!(jobs[0]
        .state
        .last_error
        .as_deref()
        .unwrap()
        .contains("unknown outcome"));
}

#[tokio::test]
async fn lost_completion_receipt_is_unknown_and_not_an_automatic_retry() {
    let fixture = Fixture::new().await;
    let (service, mut inbound) = fixture.service();
    let tick = tokio::spawn({
        let service = service.clone();
        async move { service.run_tick().await }
    });
    let message = receive(&mut inbound).await;
    let claim = claim_message_receipt(receipt(&message)).unwrap();
    tokio::fs::write(
        fixture.0.cron_dir().join("effect-before-receipt-loss"),
        "committed",
    )
    .await
    .unwrap();
    // Dropping/revoking the completion route is not an explicit runtime error
    // acknowledgement: the preceding effect may already have happened.
    blockcell_core::message_receipt::cancel_message_receipt(receipt(&message));
    drop(claim);
    tokio::time::timeout(Duration::from_secs(3), tick)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let jobs = service.list_jobs().await;
    assert!(
        !jobs[0].enabled,
        "lost acknowledgement was treated as a retryable known failure"
    );
    assert!(jobs[0]
        .state
        .last_error
        .as_deref()
        .unwrap()
        .contains("unknown outcome"));
    let retry = tokio::spawn(async move { service.run_tick().await });
    tokio::time::timeout(Duration::from_secs(3), retry)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert!(inbound.try_recv().is_err());
}

#[tokio::test]
async fn same_runtime_claimed_abort_does_not_replay_an_unknown_effect() {
    let fixture = Fixture::new().await;
    let (service, mut inbound) = fixture.service();
    let tick = tokio::spawn({
        let service = service.clone();
        async move { service.run_tick().await }
    });
    let message = receive(&mut inbound).await;
    let claim = claim_message_receipt(receipt(&message)).unwrap();
    let ledger = fixture.0.cron_dir().join("same-runtime-effect.jsonl");
    tokio::fs::write(&ledger, b"{\"effect\":\"committed-before-abort\"}\n")
        .await
        .unwrap();
    tick.abort();
    assert!(tick.await.unwrap_err().is_cancelled());
    tokio::time::timeout(Duration::from_secs(3), claim.cancelled())
        .await
        .unwrap();
    drop(claim);
    assert_quarantined(&service, &mut inbound).await;
    assert_eq!(
        tokio::fs::read_to_string(ledger)
            .await
            .unwrap()
            .lines()
            .count(),
        1
    );
    let jobs = service.list_jobs().await;
    assert!(!jobs[0].enabled);
    assert!(jobs[0]
        .state
        .last_error
        .as_deref()
        .unwrap()
        .contains("unknown outcome"));
}
