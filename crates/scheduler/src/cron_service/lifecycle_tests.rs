use super::*;
use crate::job::{JobPayload, JobSchedule, JobState};
use blockcell_core::message_receipt::complete_message_receipt;

#[tokio::test]
async fn cancellation_targets_only_one_generation_and_skips_one_interval() {
    let (_root, service, mut rx) = fixture(1).await;
    let mut job = due_job(0);
    job.schedule.kind = ScheduleKind::Every;
    job.schedule.at_ms = None;
    job.schedule.every_ms = Some(60_000);
    service.add_job(job.clone()).await.unwrap();
    let tick = start_due_tick(&service).await;
    let message = receive(&mut rx).await;
    let (run, _, _) = service.active_run(&job.id).unwrap();
    assert!(!service.cancel_run(&job.id, "stale"));
    assert!(service.cancel_run(&job.id, &run));
    tick.await.unwrap().unwrap();
    assert!(!service.cancel_run(&job.id, &run));
    assert!(!complete_message_receipt(
        message.metadata[MESSAGE_RECEIPT_ID].as_str().unwrap(),
        Ok(())
    ));
    let saved = service.list_jobs().await.remove(0);
    assert!(saved.enabled && saved.state.next_run_at_ms.unwrap() > 1);
    assert_eq!(saved.state.consecutive_failures, 0);
    assert_eq!(
        service.history().await.unwrap()[0].status,
        JobStatus::Cancelled
    );
}

#[tokio::test]
async fn claimed_cancel_quarantines_even_after_cancellation_ack() {
    let (_root, service, mut rx) = fixture(1).await;
    let tick = start_due_tick(&service).await;
    let message = receive(&mut rx).await;
    let claim = blockcell_core::message_receipt::claim_message_receipt(
        message.metadata[MESSAGE_RECEIPT_ID].as_str().unwrap(),
    )
    .unwrap();
    let (run, _, _) = service.active_run(&message.chat_id).unwrap();
    assert!(service.cancel_run(&message.chat_id, &run));
    tokio::time::timeout(std::time::Duration::from_secs(2), claim.cancelled())
        .await
        .unwrap();
    assert!(service.is_running(&message.chat_id));
    drop(claim);
    tick.await.unwrap().unwrap();
    assert!(CronService::requires_review(&service.list_jobs().await[0]));
    assert!(service.trigger(&message.chat_id).await.is_err());
    assert_eq!(
        service.history().await.unwrap()[0].status,
        JobStatus::Cancelled
    );
}

#[tokio::test]
async fn claimed_timeout_never_schedules_a_retry() {
    let (_root, service, mut rx) = fixture(1).await;
    let tick = start_due_tick(&service).await;
    let message = receive(&mut rx).await;
    let claim = blockcell_core::message_receipt::claim_message_receipt(
        message.metadata[MESSAGE_RECEIPT_ID].as_str().unwrap(),
    )
    .unwrap();
    tokio::time::timeout(
        CRON_EXECUTION_TIMEOUT + std::time::Duration::from_secs(2),
        claim.cancelled(),
    )
    .await
    .unwrap();
    drop(claim);
    tick.await.unwrap().unwrap();
    let saved = service.list_jobs().await.remove(0);
    assert!(CronService::requires_review(&saved));
    assert_eq!(saved.state.next_run_at_ms, None);
    let record = service.history().await.unwrap().remove(0);
    assert_eq!(record.status, JobStatus::TimedOut);
    assert!(record.next_retry_at_ms.is_none());
}

#[tokio::test]
async fn editing_policy_can_stop_a_pending_retry_without_changing_the_schedule() {
    let (root, service, _) = fixture(1).await;
    let mut job = due_job(0);
    job.state.consecutive_failures = 1;
    job.state.last_status = Some(JobStatus::Error);
    service.add_job(job.clone()).await.unwrap();
    let version = service.list_jobs().await[0].updated_at_ms;
    let policy = blockcell_core::cron::ExecutionPolicy {
        timeout_minutes: 3,
        max_retries: 0,
        fixed_delay_minutes: None,
    };
    service
        .edit_with_policy(
            &job.id,
            version,
            job.name,
            job.payload.message,
            None,
            Some(policy.clone()),
        )
        .await
        .unwrap();
    let saved = CronRepository::read(&root.paths).unwrap().jobs.remove(0);
    assert_eq!(saved.policy, policy);
    assert_eq!(saved.schedule, job.schedule);
    assert!(!saved.enabled);
    assert_eq!(saved.state.next_run_at_ms, None);
}

#[tokio::test]
async fn execution_policy_defaults_limits_and_retry_now() {
    let (_root, service, _) = fixture(1).await;
    let mut job = due_job(0);
    assert_eq!(job.policy.timeout_minutes, 15);
    assert_eq!(job.policy.max_retries, 4);
    job.policy.timeout_minutes = 30;
    assert_eq!(execution_timeout(&job).as_secs(), 1800);
    job.policy.fixed_delay_minutes = Some(3);
    job.policy.max_retries = 1;
    job.state.last_status = Some(JobStatus::Error);
    let now = chrono::Utc::now().timestamp_millis();
    service.apply_failure_policy(&mut job, now);
    assert_eq!(job.state.next_run_at_ms, Some(now + 180_000));
    service.add_job(job.clone()).await.unwrap();
    assert!(service.retry_now(&job.id, now + 180_000).await.is_ok());
    assert!(service.retry_now(&job.id, now + 180_000).await.is_err());
    service.apply_failure_policy(&mut job, now);
    assert!(!job.enabled);
    job.policy.timeout_minutes = 0;
    assert!(job.policy.validate().is_err());
}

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
        policy: Default::default(),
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
async fn cron_overdue_intervals_merge_and_keep_the_original_phase_and_output() {
    let (_root, service, mut messages) = fixture(0).await;
    let mut job = due_job(0);
    let now = chrono::Utc::now().timestamp_millis();
    let due = now - 215_000;
    job.schedule.kind = ScheduleKind::Every;
    job.schedule.at_ms = None;
    job.schedule.every_ms = Some(60_000);
    job.state.next_run_at_ms = Some(due);
    service.add_job(job).await.unwrap();
    let tick = start_due_tick(&service).await;
    let message = receive(&mut messages).await;
    let id = message.metadata[MESSAGE_RECEIPT_ID].as_str().unwrap();
    let claim = blockcell_core::message_receipt::claim_message_receipt(id).unwrap();
    claim.set_output(&"产".repeat(9000));
    complete(&message);
    drop(claim);
    tick.await.unwrap().unwrap();
    service.run_tick().await.unwrap();
    assert!(messages.try_recv().is_err());
    let job = service.list_jobs().await.remove(0);
    assert_eq!(job.state.next_run_at_ms, Some(due + 240_000));
    let run = service.history().await.unwrap().remove(0);
    assert_eq!(run.scheduled_at_ms, Some(due));
    let output = run.output.unwrap();
    assert!(output.starts_with('产') && output.ends_with('…'));
    assert_eq!(output.chars().count(), 8192);
}

#[tokio::test]
async fn editing_a_live_job_is_rejected_without_cancelling_it() {
    let (_root, service, mut messages) = fixture(1).await;
    let tick = start_due_tick(&service).await;
    let message = receive(&mut messages).await;
    assert!(service
        .edit_job(&message.chat_id, 1, "changed".into(), "text".into(), None)
        .await
        .is_err());
    complete(&message);
    tick.await.unwrap().unwrap();
    let job = service.list_jobs().await.remove(0);
    assert_eq!(job.name, "job 0");
    assert_eq!(job.state.last_status, Some(JobStatus::Ok));
}

#[tokio::test]
async fn failure_cooldown_respects_weekdays_and_intervals_then_resets() {
    let (_root, service, _) = fixture(0).await;
    let mut job = due_job(0);
    let friday = "2026-12-18T08:04:30Z"
        .parse::<chrono::DateTime<chrono::Utc>>()
        .unwrap()
        .timestamp_millis();
    let monday = "2026-12-21T08:05:00Z"
        .parse::<chrono::DateTime<chrono::Utc>>()
        .unwrap()
        .timestamp_millis();
    job.schedule = blockcell_core::cron::ScheduleInput {
        cron_expr: Some("0 5 8 * * MON,FRI".into()),
        ..Default::default()
    }
    .build(friday, Some("UTC"))
    .unwrap();
    job.schedule.validate::<cron::Schedule>(friday).unwrap();
    job.state.last_status = Some(JobStatus::Error);
    service.apply_failure_policy(&mut job, friday);
    assert_eq!(job.state.next_run_at_ms, Some(monday));
    job.schedule = blockcell_core::cron::ScheduleInput {
        every_seconds: Some(45),
        ..Default::default()
    }
    .build(friday, None)
    .unwrap();
    job.state.next_run_at_ms = Some(friday + 45_000);
    service.apply_failure_policy(&mut job, friday);
    assert_eq!(job.state.next_run_at_ms, Some(friday + 135_000));
    job.state.last_status = Some(JobStatus::Ok);
    service.apply_failure_policy(&mut job, friday);
    assert_eq!(job.state.consecutive_failures, 0);
}

#[tokio::test]
async fn edit_keeps_route_pause_and_version_and_rejects_stale_writes() {
    let (_root, service, _) = fixture(0).await;
    let mut job = due_job(0);
    job.enabled = false;
    job.payload.channel = Some("telegram".into());
    job.payload.account_id = Some("account".into());
    service.add_job(job.clone()).await.unwrap();
    let schedule = JobSchedule {
        kind: ScheduleKind::Every,
        every_ms: Some(60_000),
        at_ms: None,
        ..job.schedule.clone()
    };
    service
        .edit_job(&job.id, 1, "edited".into(), "text".into(), Some(schedule))
        .await
        .unwrap();
    let saved = service.list_jobs().await.remove(0);
    assert_eq!(saved.id, job.id);
    assert!(!saved.enabled);
    assert_eq!(saved.payload.account_id, job.payload.account_id);
    assert_eq!(saved.payload.channel, job.payload.channel);
    assert_eq!(saved.payload.kind, "agent");
    assert_eq!(saved.payload.message, "text");
    assert_ne!(saved.state.next_run_at_ms, Some(1));
    assert!(service
        .edit_job(&job.id, 1, "stale".into(), "text".into(), None)
        .await
        .is_err());
    assert_eq!(service.list_jobs().await[0], saved);
}

#[tokio::test]
async fn automatic_failures_back_off_pause_and_reset_on_resume() {
    let (root, service, mut messages) = fixture(1).await;
    for attempt in 1..=5 {
        let before = chrono::Utc::now().timestamp_millis();
        let tick = start_due_tick(&service).await;
        let message = receive(&mut messages).await;
        assert!(complete_message_receipt(
            message.metadata[MESSAGE_RECEIPT_ID].as_str().unwrap(),
            Err("provider failed".into())
        ));
        tick.await.unwrap().unwrap();
        let mut job = CronRepository::read(&root.paths).unwrap().jobs.remove(0);
        assert_eq!(job.state.consecutive_failures, attempt);
        assert_eq!(job.enabled, attempt < 5);
        service.run_tick().await.unwrap();
        assert!(messages.try_recv().is_err());
        if attempt < 5 {
            assert!(job.state.next_run_at_ms.unwrap() >= before + (60_000 << (attempt - 1)));
            job.state.next_run_at_ms = Some(1);
            service.add_job(job).await.unwrap();
        }
    }
    service.update_job_enabled("r5-job-0", true).await.unwrap();
    let job = service.list_jobs().await.remove(0);
    assert_eq!(job.state.consecutive_failures, 0);
    assert!(job.enabled);
}

#[tokio::test]
async fn manual_execution_is_cancelled_on_shutdown_and_cannot_restart() {
    let (_root, service, mut messages) = fixture(1).await;
    let (shutdown, receiver) = tokio::sync::broadcast::channel(1);
    let worker = tokio::spawn(service.clone().run_loop(receiver));
    let id = "r5-job-0";
    service.trigger(id).await.unwrap().unwrap();
    let message = receive(&mut messages).await;
    shutdown.send(()).unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(3), worker)
        .await
        .unwrap()
        .unwrap();
    assert!(!service.is_running(id));
    assert!(!complete_message_receipt(
        message.metadata[MESSAGE_RECEIPT_ID].as_str().unwrap(),
        Ok(())
    ));
    assert!(service.trigger(id).await.is_err());
}

#[tokio::test]
async fn damaged_history_does_not_replay_a_completed_occurrence() {
    let (root, service, mut messages) = fixture(1).await;
    let history = root.paths.cron_dir().join("runs.json");
    std::fs::write(&history, "broken").unwrap();
    let (result, ()) = tokio::join!(service.run_tick(), async {
        complete(&receive(&mut messages).await);
    });
    result.unwrap();
    service.run_tick().await.unwrap();
    assert!(messages.try_recv().is_err());
    assert!(service.history().await.is_err());
    assert_eq!(std::fs::read_to_string(history).unwrap(), "broken");
    assert_eq!(
        service.list_jobs().await[0].state.last_status,
        Some(JobStatus::Ok)
    );
}

#[tokio::test]
async fn manual_execution_refuses_unknown_outcomes_until_reenabled() {
    let (_root, service, mut messages) = fixture(1).await;
    let mut job = due_job(0);
    job.enabled = false;
    job.state.last_status = Some(JobStatus::Error);
    job.state.last_error = Some("Previous cron execution has an unknown outcome; explicitly modify or re-enable this job before retrying".into());
    service.add_job(job.clone()).await.unwrap();
    assert!(service.trigger(&job.id).await.is_err());
    assert!(messages.try_recv().is_err());
    service.update_job_enabled(&job.id, true).await.unwrap();
    service.trigger(&job.id).await.unwrap().unwrap();
    complete(&receive(&mut messages).await);
    wait_until_idle(&service, &job.id).await;
}

#[tokio::test]
async fn manual_execution_shares_reservations_and_preserves_a_paused_schedule() {
    let (_root, service, mut messages) = fixture(1).await;
    let id = "r5-job-0";
    service.update_job_enabled(id, false).await.unwrap();
    let before = service.list_jobs().await;
    assert!(service.trigger("missing").await.unwrap().is_none());
    let run_id = service.trigger(id).await.unwrap().unwrap();
    let message = receive(&mut messages).await;
    assert_eq!(message.metadata["manual_trigger"], true);
    assert!(service.is_running(id));
    assert!(service.trigger(id).await.is_err());
    service.run_tick().await.unwrap();
    assert!(messages.try_recv().is_err());
    assert!(complete_message_receipt(
        message.metadata[MESSAGE_RECEIPT_ID].as_str().unwrap(),
        Err(format!(
            "{}offline",
            blockcell_core::message_receipt::DELIVERY_FAILED
        )),
    ));
    wait_until_idle(&service, id).await;
    assert_eq!(service.list_jobs().await, before);
    let runs = service.history().await.unwrap();
    assert_eq!(runs[0].id, run_id);
    assert!(runs[0].manual);
    assert_eq!(runs[0].status, JobStatus::DeliveryFailed);
}

async fn wait_until_idle(service: &CronService, id: &str) {
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        while service.is_running(id) {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn manual_execution_keeps_one_shot_and_routes_all_kinds_through_receipts() {
    for kind in ["reminder", "script", "agent"] {
        let (root, _, _) = fixture(0).await;
        let (sender, mut messages) = mpsc::channel(4);
        let service = CronService::new_with_options(
            root.paths.clone(),
            sender,
            Some("ops".into()),
            None,
            None,
        );
        let mut job = due_job(0);
        job.delete_after_run = true;
        job.payload.kind = kind.into();
        job.payload.account_id = Some("bot-b".into());
        job.payload.channel = Some("ws".into());
        job.payload.to = Some("manual:test".into());
        job.payload.deliver = true;
        job.payload.skill_name = Some("weather".into());
        service.add_job(job.clone()).await.unwrap();
        service.trigger(&job.id).await.unwrap().unwrap();
        let message = receive(&mut messages).await;
        assert_eq!(message.account_id.as_deref(), Some("bot-b"));
        assert_eq!(message.metadata["deliver_account_id"], "bot-b");
        assert_eq!(message.metadata["deliver_channel"], "ws");
        assert_eq!(message.metadata["deliver_to"], "manual:test");
        assert_eq!(message.metadata["route_agent_id"], "ops");
        match kind {
            "script" => {
                assert_eq!(message.metadata["forced_skill_name"], "weather");
                assert_eq!(message.metadata["skill_run_mode"], "cron");
            }
            "agent" => assert_eq!(message.metadata["cron_agent"], true),
            _ => assert_eq!(message.metadata["reminder"], true),
        }
        service.run_tick().await.unwrap();
        complete(&message);
        wait_until_idle(&service, &job.id).await;
        assert_eq!(service.list_jobs().await.len(), 1);
        let (result, ()) = tokio::join!(service.run_tick(), async {
            let scheduled = receive(&mut messages).await;
            assert!(service.trigger(&job.id).await.is_err());
            complete(&scheduled);
        });
        result.unwrap();
        assert!(service.list_jobs().await.is_empty());
        let runs = service.history().await.unwrap();
        assert_eq!(runs.len(), 2);
        assert!(!runs[0].manual && runs[1].manual);
    }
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
    assert_eq!(
        service.history().await.unwrap()[0].status,
        JobStatus::TimedOut
    );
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
