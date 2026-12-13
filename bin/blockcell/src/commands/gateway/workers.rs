use super::*;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;
use tokio::sync::oneshot;

struct WorkerLifetime(Arc<AtomicUsize>);

impl Drop for WorkerLifetime {
    fn drop(&mut self) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}

#[tokio::test]
async fn drain_waits_for_cooperative_worker() {
    for monitored in [false, true] {
        cooperative_worker_is_joined(monitored).await;
    }
}

async fn cooperative_worker_is_joined(monitored: bool) {
    let (shutdown, stopping) = oneshot::channel();
    let dropped = Arc::new(AtomicUsize::new(0));
    let lifetime = WorkerLifetime(Arc::clone(&dropped));
    let worker = tokio::spawn(async move {
        let _lifetime = lifetime;
        stopping.await.unwrap();
    });
    let status = worker.abort_handle();
    let (failure_tx, mut failures) = mpsc::unbounded_channel();
    let handles = vec![("cooperative".into(), worker)];
    let handles = if monitored {
        supervise_workers(
            WorkerKind::Critical,
            handles,
            &failure_tx,
            &Arc::new(AtomicBool::new(true)),
        )
    } else {
        handles
            .into_iter()
            .map(|(name, worker)| (name, TrackedWorker::from(worker)))
            .collect()
    };
    drop(failure_tx);
    tokio::join!(biased;
        drain_workers(handles, Duration::from_secs(1)),
        async { shutdown.send(()).unwrap() },
    );
    assert!(status.is_finished());
    assert_eq!(dropped.load(Ordering::SeqCst), 1);
    assert_eq!(
        failures.try_recv(),
        Err(mpsc::error::TryRecvError::Disconnected)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn expired_drain_joins_direct_and_monitored_workers_before_returning() {
    let direct_dropped = Arc::new(AtomicUsize::new(0));
    let inner_dropped = Arc::new(AtomicUsize::new(0));
    let tails = Arc::new(AtomicUsize::new(0));
    let direct_lifetime = WorkerLifetime(Arc::clone(&direct_dropped));
    let direct_tail = Arc::clone(&tails);
    let (direct_release, direct_wait) = oneshot::channel::<()>();
    let (direct_started, direct_ready) = oneshot::channel();
    let direct = tokio::spawn(async move {
        let _lifetime = direct_lifetime;
        direct_started.send(()).unwrap();
        if direct_wait.await.is_ok() {
            direct_tail.fetch_add(1, Ordering::SeqCst);
        }
    });
    let direct_status = direct.abort_handle();
    let inner_lifetime = WorkerLifetime(Arc::clone(&inner_dropped));
    let inner_tail = Arc::clone(&tails);
    let (inner_release, inner_wait) = oneshot::channel::<()>();
    let (inner_started, inner_ready) = oneshot::channel();
    let inner = tokio::spawn(async move {
        let _lifetime = inner_lifetime;
        inner_started.send(()).unwrap();
        if inner_wait.await.is_ok() {
            inner_tail.fetch_add(1, Ordering::SeqCst);
        }
    });
    let inner_status = inner.abort_handle();
    let (failure_tx, mut failures) = mpsc::unbounded_channel();
    let mut handles = supervise_workers(
        WorkerKind::Critical,
        vec![("runtime:fixture".into(), inner)],
        &failure_tx,
        &Arc::new(AtomicBool::new(true)),
    );
    handles.push(("runtime:fixture".into(), TrackedWorker::from(direct)));
    assert_eq!(handles.len(), 2);
    assert!(handles.iter().all(|(name, _)| name == "runtime:fixture"));
    drop(failure_tx);

    tokio::time::timeout(Duration::from_secs(5), async move {
        direct_ready.await.unwrap();
        inner_ready.await.unwrap();
        drain_workers(handles, Duration::ZERO).await;

        let direct_finished_at_return = direct_status.is_finished();
        let inner_finished_at_return = inner_status.is_finished();
        let direct_dropped_at_return = direct_dropped.load(Ordering::SeqCst);
        let inner_dropped_at_return = inner_dropped.load(Ordering::SeqCst);
        let direct_result = direct_release.send(());
        let inner_result = inner_release.send(());
        assert!(direct_finished_at_return);
        assert!(inner_finished_at_return);
        assert_eq!(direct_dropped_at_return, 1);
        assert_eq!(inner_dropped_at_return, 1);
        assert!(direct_result.is_err());
        assert!(inner_result.is_err());
        assert_eq!(
            failures.try_recv(),
            Err(mpsc::error::TryRecvError::Disconnected)
        );
        tokio::task::yield_now().await;
        assert_eq!(tails.load(Ordering::SeqCst), 0);
    })
    .await
    .expect("timed out waiting for expired drain or worker completion");
}

#[tokio::test]
async fn drained_monitors_preserve_exit_classification() {
    for shutting_down in [false, true] {
        for kind in [WorkerKind::Critical, WorkerKind::ChannelListener] {
            for panics in [false, true] {
                let (failure_tx, mut failures) = mpsc::unbounded_channel();
                let worker = tokio::spawn(async move {
                    assert!(!panics, "worker classification fixture panic");
                });
                let handles = supervise_workers(
                    kind,
                    vec![("fixture".into(), worker)],
                    &failure_tx,
                    &Arc::new(AtomicBool::new(shutting_down)),
                );
                drop(failure_tx);
                drain_workers(handles, Duration::from_secs(1)).await;
                let message = failures.recv().await;
                if shutting_down || (!panics && matches!(kind, WorkerKind::ChannelListener)) {
                    assert_eq!(message, None);
                } else if panics {
                    let message = message.unwrap();
                    assert!(message.starts_with("Critical task 'fixture' failed: "));
                    assert!(message.contains("worker classification fixture panic"));
                } else {
                    assert_eq!(
                        message.as_deref(),
                        Some("Critical task 'fixture' stopped unexpectedly")
                    );
                }
                assert_eq!(failures.recv().await, None);
            }
        }
    }
}
