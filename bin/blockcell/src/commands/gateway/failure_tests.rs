use super::*;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;
use tokio::sync::oneshot;

struct FailureWorkerLifetime(Arc<AtomicUsize>);

impl Drop for FailureWorkerLifetime {
    fn drop(&mut self) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}

struct PanicWitness(Arc<AtomicUsize>);

impl Drop for PanicWitness {
    fn drop(&mut self) {
        if std::thread::panicking() {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }
}

fn supervised_startup_workers(
    startup: StartupWorkers,
    failures: &mpsc::UnboundedSender<String>,
    stopping: &Arc<AtomicBool>,
) -> Vec<(String, TrackedWorker)> {
    let (critical, channel, plain) = startup.into_roles();
    let mut workers = supervise_workers(WorkerKind::Critical, critical, failures, stopping);
    workers.extend(supervise_workers(
        WorkerKind::ChannelListener,
        channel,
        failures,
        stopping,
    ));
    workers.extend(
        plain
            .into_iter()
            .map(|(name, worker)| (name, TrackedWorker::from(worker))),
    );
    workers
}

#[tokio::test]
async fn plain_worker_panic_leaves_critical_worker_alive_until_shutdown_and_drain() {
    tokio::time::timeout(Duration::from_secs(5), async {
        let stopping = Arc::new(AtomicBool::new(false));
        let (shutdown, shutdown_rx) = broadcast::channel::<()>(1);
        let mut startup = StartupWorkers::new(Arc::clone(&stopping), shutdown.clone());
        let critical_drops = Arc::new(AtomicUsize::new(0));
        let plain_drops = Arc::new(AtomicUsize::new(0));
        let critical_lifetime = FailureWorkerLifetime(Arc::clone(&critical_drops));
        let plain_lifetime = FailureWorkerLifetime(Arc::clone(&plain_drops));
        let (ready_tx, ready_rx) = oneshot::channel();
        let critical = tokio::spawn(async move {
            let _lifetime = critical_lifetime;
            let _shutdown_rx = shutdown_rx;
            ready_tx.send(()).unwrap();
            std::future::pending::<()>().await;
        });
        let critical_status = critical.abort_handle();
        startup.track(WorkerRole::Critical, "critical:pending", critical);
        let plain = tokio::spawn(async move {
            let _lifetime = plain_lifetime;
            panic!("optional worker fixture panic");
        });
        let plain_status = plain.abort_handle();
        startup.track(WorkerRole::Plain, "plain:panic", plain);
        let (failure_tx, mut failures) = mpsc::unbounded_channel();
        let mut workers = supervised_startup_workers(startup, &failure_tx, &stopping);
        ready_rx.await.unwrap();

        let plain_index = workers
            .iter()
            .position(|(name, _)| name == "plain:panic")
            .unwrap();
        let (_, plain) = workers.remove(plain_index);
        assert!(plain.join.await.unwrap_err().is_panic());
        assert!(plain_status.is_finished());
        assert_eq!(plain_drops.load(Ordering::SeqCst), 1);
        assert_eq!(failures.try_recv(), Err(mpsc::error::TryRecvError::Empty));
        assert!(!critical_status.is_finished());
        assert_eq!(critical_drops.load(Ordering::SeqCst), 0);
        assert_eq!(workers.len(), 1);
        assert!(!workers[0].1.join.is_finished());
        assert!(!workers[0].1.abort.is_finished());

        stopping.store(true, Ordering::Release);
        assert_eq!(shutdown.send(()).unwrap(), 1);
        drain_workers(workers, Duration::ZERO).await;
        assert!(critical_status.is_finished());
        assert_eq!(critical_drops.load(Ordering::SeqCst), 1);
        assert_eq!(plain_drops.load(Ordering::SeqCst), 1);
        assert_eq!(failures.try_recv(), Err(mpsc::error::TryRecvError::Empty));
        drop(failure_tx);
        assert_eq!(
            failures.try_recv(),
            Err(mpsc::error::TryRecvError::Disconnected)
        );
    })
    .await
    .expect("plain panic or critical worker reclamation timed out");
}

async fn assert_role_exit(role: WorkerRole, panics: bool, shutting_down: bool) {
    tokio::time::timeout(Duration::from_secs(5), async {
        let stopping = Arc::new(AtomicBool::new(false));
        let (shutdown, _) = broadcast::channel::<()>(1);
        let mut startup = StartupWorkers::new(Arc::clone(&stopping), shutdown.clone());
        let drops = Arc::new(AtomicUsize::new(0));
        let panic_drops = Arc::new(AtomicUsize::new(0));
        let lifetime = FailureWorkerLifetime(Arc::clone(&drops));
        let panic_witness = PanicWitness(Arc::clone(&panic_drops));
        let (release_tx, release_rx) = oneshot::channel();
        let worker = tokio::spawn(async move {
            let _lifetime = lifetime;
            let _panic_witness = panic_witness;
            release_rx.await.unwrap();
            assert!(!panics, "role worker fixture panic");
        });
        let status = worker.abort_handle();
        startup.track(role, "role:fixture", worker);
        let (failure_tx, mut failures) = mpsc::unbounded_channel();
        let workers = supervised_startup_workers(startup, &failure_tx, &stopping);
        if shutting_down {
            stopping.store(true, Ordering::Release);
            let _ = shutdown.send(());
        }
        release_tx.send(()).unwrap();
        drain_workers(workers, Duration::from_secs(1)).await;
        assert!(status.is_finished());
        assert_eq!(drops.load(Ordering::SeqCst), 1);
        assert_eq!(panic_drops.load(Ordering::SeqCst), usize::from(panics));
        if panics && !shutting_down {
            let failure = failures.try_recv().expect("panic must reach failure queue");
            assert!(failure.starts_with("Critical task 'role:fixture' failed: "));
            assert!(failure.contains("role worker fixture panic"));
        }
        assert_eq!(failures.try_recv(), Err(mpsc::error::TryRecvError::Empty));
        drop(failure_tx);
        assert_eq!(
            failures.try_recv(),
            Err(mpsc::error::TryRecvError::Disconnected)
        );
    })
    .await
    .expect("worker exit classification or reclamation timed out");
}

#[tokio::test]
async fn critical_and_channel_panics_report_failure_before_shutdown() {
    for role in [WorkerRole::Critical, WorkerRole::Channel] {
        assert_role_exit(role, true, false).await;
    }
}

#[tokio::test]
async fn critical_and_channel_panics_are_suppressed_during_shutdown() {
    for role in [WorkerRole::Critical, WorkerRole::Channel] {
        assert_role_exit(role, true, true).await;
    }
}

#[tokio::test]
async fn channel_normal_return_does_not_report_failure() {
    assert_role_exit(WorkerRole::Channel, false, false).await;
}
