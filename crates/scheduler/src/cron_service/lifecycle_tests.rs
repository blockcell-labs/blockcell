use super::*;
use crate::job::{JobPayload, JobSchedule, JobState};
use blockcell_core::message_receipt::complete_message_receipt;

struct TestPaths {
    base: std::path::PathBuf,
    paths: Paths,
}

impl Drop for TestPaths {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.base);
    }
}

fn due_job(index: usize) -> CronJob {
    CronJob {
        id: format!("r5-job-{index}"),
        name: format!("job {index}"),
        enabled: true,
        schedule: JobSchedule {
            kind: ScheduleKind::At,
            at_ms: Some(1),
            every_ms: None,
            expr: None,
            tz: None,
            run_immediately: false,
        },
        payload: JobPayload {
            kind: "agent".into(),
            message: format!("perform job {index}"),
            deliver: false,
            channel: None,
            to: None,
            account_id: None,
            script_kind: None,
            skill_name: None,
        },
        state: JobState {
            next_run_at_ms: Some(1),
            ..Default::default()
        },
        created_at_ms: 1,
        updated_at_ms: 1,
        delete_after_run: false,
    }
}

async fn fixture(count: usize) -> (TestPaths, Arc<CronService>, mpsc::Receiver<InboundMessage>) {
    let base =
        std::env::temp_dir().join(format!("blockcell-cron-lifecycle-{}", uuid::Uuid::new_v4()));
    let paths = Paths::with_base(base.clone());
    tokio::fs::create_dir_all(paths.cron_dir()).await.unwrap();
    let store = JobStore {
        version: 1,
        jobs: (0..count).map(due_job).collect(),
    };
    tokio::fs::write(paths.cron_jobs_file(), serde_json::to_vec(&store).unwrap())
        .await
        .unwrap();
    let (tx, rx) = mpsc::channel(32);
    let service = Arc::new(CronService::new_with_options(
        paths.clone(),
        tx,
        None,
        Some(1),
        None,
    ));
    (TestPaths { base, paths }, service, rx)
}

async fn start_due_tick(service: &Arc<CronService>) -> tokio::task::JoinHandle<Result<()>> {
    let mut tick = tokio::spawn({
        let service = service.clone();
        async move { service.run_tick().await }
    });
    await_durable_setup(service, &mut tick, "r5-job-0", "initial dispatch").await;
    tick
}

async fn receive(rx: &mut mpsc::Receiver<InboundMessage>) -> InboundMessage {
    tokio::time::timeout(std::time::Duration::from_millis(500), rx.recv())
        .await
        .expect("due job was blocked by another pending receipt")
        .expect("cron sender")
}

// Durable reservation is setup, not receipt latency. Never complete or wait
// for a receipt here; a tick that misses selection still fails this gate.
async fn await_durable_setup(
    service: &CronService,
    tick: &mut tokio::task::JoinHandle<Result<()>>,
    job_id: &str,
    stage: &str,
) {
    let started = std::time::Instant::now();
    let setup = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            let selected = service.in_flight.lock().unwrap().contains_key(job_id);
            if selected {
                break;
            }
            if tick.is_finished() {
                return false;
            }
            tokio::task::yield_now().await;
        }
        // Selection and durable reservation share this lock. Delivery and the
        // receipt wait run after it is released, so no receipt is needed here.
        let _reservation_finished = service.operation_lock.lock().await;
        true
    })
    .await;
    eprintln!(
        "cron durable setup stage={stage} job={job_id} elapsed={:?} result={setup:?}",
        started.elapsed()
    );
    if !matches!(setup, Ok(true)) {
        let finished = tick.is_finished();
        let outcome = futures::FutureExt::now_or_never(&mut *tick);
        panic!("cron durable setup failed: stage={stage} job={job_id} setup={setup:?} tick_finished={finished} tick_outcome={outcome:?}");
    }
}

// Diagnostic-only variant: preserve the receive deadline and never wait for
// locks or a pending tick after failure, so diagnostics cannot hide a stall.
async fn receive_stage(
    rx: &mut mpsc::Receiver<InboundMessage>,
    stage: &str,
    tick: &mut tokio::task::JoinHandle<Result<()>>,
    service: &CronService,
    tick_started: std::time::Instant,
) -> InboundMessage {
    let received = tokio::time::timeout(std::time::Duration::from_millis(500), rx.recv()).await;
    let elapsed = tick_started.elapsed();
    if let Ok(Some(message)) = received {
        eprintln!(
            "cron diagnostic stage={stage} tick_elapsed={elapsed:?} received={}",
            message.chat_id
        );
        return message;
    }
    let finished = tick.is_finished();
    let outcome = futures::FutureExt::now_or_never(&mut *tick);
    let flights = service
        .in_flight
        .try_lock()
        .ok()
        .map(|flights| flights.keys().cloned().collect::<Vec<_>>());
    let jobs = service.jobs.try_read().ok().map(|jobs| {
        jobs.iter()
            .map(|job| (job.id.clone(), job.enabled, job.state.last_status.clone()))
            .collect::<Vec<_>>()
    });
    let operation_available = service.operation_lock.try_lock().is_ok();
    let reservation_exists = service.paths.cron_dir().join("executions.json").exists();
    panic!(
        "due job was blocked by another pending receipt: stage={stage} receive={received:?} tick_elapsed={elapsed:?} tick_finished={finished} tick_outcome={outcome:?} flights={flights:?} jobs={jobs:?} operation_available={operation_available} reservation_exists={reservation_exists}"
    );
}

fn complete(message: &InboundMessage) {
    let _ = complete_message_receipt(
        message.metadata[MESSAGE_RECEIPT_ID].as_str().unwrap(),
        Ok(()),
    );
}

#[tokio::test]
async fn failed_delivery_consumes_the_occurrence_without_replaying_the_model() {
    for recurring in [false, true] {
        let (root, service, mut rx) = fixture(1).await;
        let mut job = due_job(0);
        if recurring {
            job.schedule.kind = ScheduleKind::Every;
            job.schedule.at_ms = None;
            job.schedule.every_ms = Some(60_000);
        } else {
            job.delete_after_run = true;
        }
        service.add_job(job).await.unwrap();
        let tick = start_due_tick(&service).await;
        let message = receive(&mut rx).await;
        let error = format!(
            "{}channel unavailable",
            blockcell_core::message_receipt::DELIVERY_FAILED
        );
        assert!(complete_message_receipt(
            message.metadata[MESSAGE_RECEIPT_ID].as_str().unwrap(),
            Err(error.clone())
        ));
        tick.await.unwrap().unwrap();
        let saved = CronRepository::read(&root.paths).unwrap().jobs.remove(0);
        assert_eq!(saved.state.last_status, Some(JobStatus::DeliveryFailed));
        assert_eq!(saved.state.last_error, Some(error));
        assert!(saved.state.last_run_at_ms.is_some());
        assert_eq!(saved.enabled, recurring);
        assert_eq!(saved.state.next_run_at_ms.is_some(), recurring);
        service.run_tick().await.unwrap();
        assert!(rx.try_recv().is_err());
        assert!(
            read_execution_reservations(&root.paths.cron_dir().join("executions.json"))
                .unwrap()
                .is_empty()
        );
    }
}

#[tokio::test]
async fn stale_writer_cannot_undo_an_external_disable() {
    let (root, first, _rx) = fixture(1).await;
    first.load().await.unwrap();
    let second = CronService::new(root.paths.clone(), mpsc::channel(1).0);
    second.load().await.unwrap();
    second.update_job_enabled("r5-job-0", false).await.unwrap();
    first.add_job(due_job(1)).await.unwrap();
    second.load().await.unwrap();
    let jobs = second.list_jobs().await;
    assert_eq!(jobs.len(), 2);
    assert!(
        !jobs
            .iter()
            .find(|job| job.id == "r5-job-0")
            .unwrap()
            .enabled
    );
}

#[tokio::test]
async fn completion_cannot_replace_external_edits_or_leave_a_reservation() {
    let (root, service, mut rx) = fixture(1).await;
    let tick = start_due_tick(&service).await;
    let message = receive(&mut rx).await;
    let writer = CronService::new(root.paths.clone(), mpsc::channel(1).0);
    let mut replacement = due_job(0);
    replacement.payload.message = "edited".into();
    writer.add_job(replacement).await.unwrap();
    complete(&message);
    tick.await.unwrap().unwrap();
    service.load().await.unwrap();
    let jobs = service.list_jobs().await;
    assert_eq!(jobs[0].payload.message, "edited");
    assert!(jobs[0].state.last_run_at_ms.is_none());
    assert!(
        read_execution_reservations(&root.paths.cron_dir().join("executions.json"))
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn cancellation_while_waiting_for_queue_capacity_releases_reservation() {
    let (root, _, _) = fixture(1).await;
    let (tx, mut rx) = mpsc::channel(1);
    let permit = tx.reserve().await.unwrap();
    let service = Arc::new(CronService::new(root.paths.clone(), tx.clone()));
    let mut tick = tokio::spawn({
        let service = service.clone();
        async move { service.run_tick().await }
    });
    await_durable_setup(&service, &mut tick, "r5-job-0", "queue").await;
    service.remove_job("r5-job-0").await.unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(2), tick)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    drop(permit);
    assert!(rx.try_recv().is_err());
    assert!(service.in_flight.lock().unwrap().is_empty());
    assert!(
        read_execution_reservations(&root.paths.cron_dir().join("executions.json"))
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn invalid_disk_state_cannot_dispatch_cached_work() {
    let (root, service, mut rx) = fixture(1).await;
    service.load().await.unwrap();
    std::fs::write(root.paths.cron_jobs_file(), b"{broken").unwrap();
    assert!(service.run_tick().await.is_err());
    assert!(service.add_job(due_job(1)).await.is_err());
    assert_eq!(service.list_jobs().await.len(), 1);
    assert!(rx.try_recv().is_err());
    assert_eq!(
        std::fs::read(root.paths.cron_jobs_file()).unwrap(),
        b"{broken"
    );
}

#[tokio::test]
async fn external_delete_while_queue_is_full_prevents_late_delivery() {
    let (root, _, _) = fixture(1).await;
    let (tx, mut rx) = mpsc::channel(1);
    let permit = tx.reserve().await.unwrap();
    let service = Arc::new(CronService::new(root.paths.clone(), tx.clone()));
    let mut tick = tokio::spawn({
        let service = service.clone();
        async move { service.run_tick().await }
    });
    await_durable_setup(&service, &mut tick, "r5-job-0", "external delete").await;
    let writer = CronService::new(root.paths.clone(), mpsc::channel(1).0);
    assert!(writer.remove_job("r5-job-0").await.unwrap());
    drop(permit);
    tokio::time::timeout(std::time::Duration::from_secs(2), tick)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert!(rx.try_recv().is_err());
    assert!(service.list_jobs().await.is_empty());
    assert!(
        read_execution_reservations(&root.paths.cron_dir().join("executions.json"))
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn queue_timeout_is_retryable_and_never_enqueues_late() {
    let (root, _, _) = fixture(1).await;
    let (tx, mut rx) = mpsc::channel(1);
    let permit = tx.reserve().await.unwrap();
    let service = CronService::new(root.paths.clone(), tx.clone());
    tokio::time::timeout(
        CRON_EXECUTION_TIMEOUT + std::time::Duration::from_secs(3),
        service.run_tick(),
    )
    .await
    .unwrap()
    .unwrap();
    drop(permit);
    assert!(rx.try_recv().is_err());
    let job = service.list_jobs().await.remove(0);
    assert!(job.enabled);
    assert!(job.state.last_error.unwrap().contains("enqueue timed out"));
    assert!(
        read_execution_reservations(&root.paths.cron_dir().join("executions.json"))
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn concurrent_scheduler_does_not_quarantine_live_work() {
    let (root, service, mut rx) = fixture(1).await;
    let tick = start_due_tick(&service).await;
    let message = receive(&mut rx).await;
    let (tx, mut other_rx) = mpsc::channel(1);
    let other = CronService::new(root.paths.clone(), tx);
    other.run_tick().await.unwrap();
    assert!(other_rx.try_recv().is_err());
    assert!(other.list_jobs().await[0].enabled);
    complete(&message);
    tick.await.unwrap().unwrap();
    other.load().await.unwrap();
    assert_eq!(
        other.list_jobs().await[0].state.last_status,
        Some(JobStatus::Ok)
    );
}

#[tokio::test]
async fn invalid_job_never_replaces_a_valid_schedule() {
    let (root, service, _) = fixture(1).await;
    let before = std::fs::read(root.paths.cron_jobs_file()).unwrap();
    let mut job = due_job(0);
    job.schedule.kind = ScheduleKind::Cron;
    job.schedule.at_ms = None;
    job.schedule.expr = Some("not valid".into());
    assert!(service.add_job(job).await.is_err());
    assert_eq!(std::fs::read(root.paths.cron_jobs_file()).unwrap(), before);
}

#[tokio::test]
async fn r5_due_jobs_dispatch_while_first_receipt_is_pending() {
    let (_paths, service, mut rx) = fixture(2).await;
    let tick = start_due_tick(&service).await;
    let first = receive(&mut rx).await;
    let second = receive(&mut rx).await;
    assert_ne!(first.chat_id, second.chat_id);
    complete(&first);
    complete(&second);
    tick.await.unwrap().unwrap();
}

#[tokio::test]
async fn r5_concurrent_ticks_do_not_dispatch_same_job_twice() {
    let (_paths, service, mut rx) = fixture(1).await;
    let first_tick = start_due_tick(&service).await;
    let first = receive(&mut rx).await;
    tokio::time::timeout(std::time::Duration::from_millis(500), service.run_tick())
        .await
        .expect("a duplicate tick waited on a second execution of the same job")
        .unwrap();
    assert!(
        rx.try_recv().is_err(),
        "same job was dispatched twice while its first receipt was pending"
    );
    complete(&first);
    first_tick.await.unwrap().unwrap();
}

#[tokio::test]
async fn r5_replacement_is_not_completed_by_an_older_execution() {
    let (_paths, service, mut rx) = fixture(1).await;
    let tick = start_due_tick(&service).await;
    let old = receive(&mut rx).await;
    let mut replacement = due_job(0);
    replacement.payload.message = "replacement task".into();
    replacement.updated_at_ms = 2;
    service.add_job(replacement).await.unwrap();
    complete(&old);
    tick.await.unwrap().unwrap();
    let jobs = service.list_jobs().await;
    assert_eq!(jobs.len(), 1);
    assert!(
        jobs[0].enabled,
        "old completion disabled the replacement job"
    );
    assert!(
        jobs[0].state.last_run_at_ms.is_none(),
        "old completion was attributed to a replacement"
    );
}

#[tokio::test]
async fn r5_disable_and_delete_cancel_unclaimed_execution_without_waiting() {
    for delete in [false, true] {
        let (paths, service, mut rx) = fixture(1).await;
        let tick_started = std::time::Instant::now();
        let mut tick = tokio::spawn({
            let service = service.clone();
            async move { service.run_tick().await }
        });
        let stage = if delete {
            "delete/initial-dispatch"
        } else {
            "disable/initial-dispatch"
        };
        await_durable_setup(&service, &mut tick, "r5-job-0", stage).await;
        let message = receive_stage(&mut rx, stage, &mut tick, &service, tick_started).await;
        if delete {
            service.remove_job(&message.chat_id).await.unwrap();
        } else {
            service
                .update_job_enabled(&message.chat_id, false)
                .await
                .unwrap();
        }
        let result = tokio::time::timeout(std::time::Duration::from_millis(500), &mut tick).await;
        if result.is_err() {
            tick.abort();
        }
        assert!(
            result.is_ok(),
            "mutation left an unclaimed execution waiting for its deadline"
        );
        let saved: JobStore =
            serde_json::from_slice(&tokio::fs::read(paths.paths.cron_jobs_file()).await.unwrap())
                .unwrap();
        assert!(if delete {
            saved.jobs.is_empty()
        } else {
            saved.jobs.len() == 1 && !saved.jobs[0].enabled
        });
        assert!(
            !complete_message_receipt(
                message.metadata[MESSAGE_RECEIPT_ID].as_str().unwrap(),
                Ok(())
            ),
            "cancelled unclaimed execution retained its receipt"
        );
    }
}

#[tokio::test]
async fn r5_dropped_tick_cleans_receipt_and_allows_a_fresh_execution() {
    let (_paths, service, mut rx) = fixture(1).await;
    let tick = start_due_tick(&service).await;
    let message = receive(&mut rx).await;
    let old_id = message.metadata[MESSAGE_RECEIPT_ID]
        .as_str()
        .unwrap()
        .to_string();
    tick.abort();
    let _ = tick.await;
    assert!(
        !cancel_message_receipt(&old_id),
        "dropped tick orphaned its receipt sender"
    );
    let fresh = start_due_tick(&service).await;
    let retry = receive(&mut rx).await;
    assert_ne!(retry.metadata[MESSAGE_RECEIPT_ID].as_str().unwrap(), old_id);
    complete(&retry);
    fresh.await.unwrap().unwrap();
}

#[tokio::test]
async fn r5_shutdown_does_not_wait_for_execution_receipt_deadline() {
    let (_paths, service, mut rx) = fixture(1).await;
    let (shutdown_tx, shutdown_rx) = tokio::sync::broadcast::channel(1);
    let mut run = tokio::spawn(service.run_loop(shutdown_rx));
    let message = tokio::time::timeout(std::time::Duration::from_secs(2), rx.recv())
        .await
        .unwrap()
        .unwrap();
    shutdown_tx.send(()).unwrap();
    let stopped = tokio::time::timeout(std::time::Duration::from_millis(500), &mut run).await;
    if stopped.is_err() {
        run.abort();
    }
    let _ = cancel_message_receipt(message.metadata[MESSAGE_RECEIPT_ID].as_str().unwrap());
    assert!(
        stopped.is_ok(),
        "shutdown waited on the cron completion deadline"
    );
}

#[tokio::test]
async fn r5_in_flight_is_bounded_to_eight_jobs_across_ticks() {
    let (_paths, service, mut rx) = fixture(10).await;
    let first_started = std::time::Instant::now();
    let mut first_tick = tokio::spawn({
        let service = service.clone();
        async move { service.run_tick().await }
    });
    await_durable_setup(
        &service,
        &mut first_tick,
        "r5-job-0",
        "cap8/initial-dispatch",
    )
    .await;
    let mut pending = Vec::new();
    for index in 0..8 {
        pending.push(
            receive_stage(
                &mut rx,
                &format!("cap8/initial-dispatch/{}", index + 1),
                &mut first_tick,
                &service,
                first_started,
            )
            .await,
        );
    }
    service.run_tick().await.unwrap();
    assert!(
        tokio::time::timeout(std::time::Duration::from_millis(100), rx.recv())
            .await
            .is_err(),
        "more than eight jobs started before any receipt completed"
    );
    let completed_id = pending[0].chat_id.clone();
    complete(&pending.remove(0));
    tokio::time::timeout(std::time::Duration::from_secs(2), async {
        loop {
            if service
                .list_jobs()
                .await
                .iter()
                .any(|job| job.id == completed_id && job.state.last_status == Some(JobStatus::Ok))
            {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    let next_started = std::time::Instant::now();
    let mut next_tick = tokio::spawn({
        let service = service.clone();
        async move { service.run_tick().await }
    });
    await_durable_setup(&service, &mut next_tick, "r5-job-8", "cap8/ninth-dispatch").await;
    pending.push(
        receive_stage(
            &mut rx,
            "cap8/ninth-dispatch",
            &mut next_tick,
            &service,
            next_started,
        )
        .await,
    );
    for message in pending {
        complete(&message);
    }
    first_tick.await.unwrap().unwrap();
    next_tick.await.unwrap().unwrap();
    let last_started = std::time::Instant::now();
    let mut last_tick = tokio::spawn({
        let service = service.clone();
        async move { service.run_tick().await }
    });
    await_durable_setup(&service, &mut last_tick, "r5-job-9", "cap8/tenth-dispatch").await;
    complete(
        &receive_stage(
            &mut rx,
            "cap8/tenth-dispatch",
            &mut last_tick,
            &service,
            last_started,
        )
        .await,
    );
    last_tick.await.unwrap().unwrap();
}
