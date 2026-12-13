use super::OwnedBlockingTasks;
use std::{
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
    time::Duration,
};

async fn blocking_fixture() -> (
    Arc<OwnedBlockingTasks>,
    tokio::task::JoinHandle<()>,
    std::sync::mpsc::Sender<()>,
    Arc<AtomicUsize>,
) {
    let owner = Arc::new(OwnedBlockingTasks::default());
    let (release, wait) = std::sync::mpsc::channel();
    let (started, ready) = tokio::sync::oneshot::channel();
    let effects = Arc::new(AtomicUsize::new(0));
    let worker = tokio::spawn({
        let owner = owner.clone();
        let effects = effects.clone();
        async move {
            let joined = owner.spawn(move || {
                started.send(()).unwrap();
                wait.recv_timeout(Duration::from_secs(3)).unwrap();
                effects.fetch_add(1, Ordering::SeqCst);
            });
            joined.await.unwrap();
        }
    });
    ready.await.unwrap();
    (owner, worker, release, effects)
}

#[tokio::test]
async fn drain_joins_running_synchronous_work_before_returning() {
    let (owner, worker, release, effects) = blocking_fixture().await;
    let early = tokio::time::timeout(
        Duration::from_millis(50),
        owner.drain(Duration::from_secs(2)),
    )
    .await;
    release.send(()).unwrap();
    worker.await.unwrap();
    owner
        .drain(Duration::from_secs(2))
        .await
        .into_result()
        .unwrap();
    assert!(
        early.is_err(),
        "drain returned before the synchronous closure ended"
    );
    assert_eq!(effects.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn cancelled_async_caller_leaves_actual_join_owned_by_the_drain() {
    let (owner, worker, release, effects) = blocking_fixture().await;
    worker.abort();
    assert!(worker.await.unwrap_err().is_cancelled());
    let early = tokio::time::timeout(
        Duration::from_millis(50),
        owner.drain(Duration::from_secs(2)),
    )
    .await;
    release.send(()).unwrap();
    owner
        .drain(Duration::from_secs(2))
        .await
        .into_result()
        .unwrap();
    assert!(
        early.is_err(),
        "cancelled caller detached its running synchronous operation"
    );
    assert_eq!(effects.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn timed_out_drain_reports_unfinished_work_and_keeps_ownership_for_retry() {
    let (owner, worker, release, effects) = blocking_fixture().await;
    worker.abort();
    let _ = worker.await;
    let expired = owner.drain(Duration::ZERO).await;
    release.send(()).unwrap();
    owner
        .drain(Duration::from_secs(2))
        .await
        .into_result()
        .unwrap();
    assert!(
        expired.pending == 1,
        "unfinished synchronous work was reported as reclaimed"
    );
    assert_eq!(effects.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn cancelled_caller_does_not_hide_blocking_worker_panic() {
    let owner = OwnedBlockingTasks::default();
    let joined = owner.spawn(|| panic!("blocking ownership panic fixture"));
    drop(joined);
    let result = owner.drain(Duration::from_secs(2)).await;
    assert!(
        result.failures.len() == 1,
        "drain silently lost a blocking worker panic"
    );
}

#[tokio::test]
async fn panic_submitted_during_drain_is_reported_by_the_next_snapshot() {
    let (owner, worker, release, effects) = blocking_fixture().await;
    let drain = owner.drain(Duration::from_secs(2));
    tokio::pin!(drain);
    assert!(futures::poll!(&mut drain).is_pending());
    let joined = owner.spawn(|| panic!("concurrent blocking panic fixture"));
    assert!(joined.await.is_err());
    release.send(()).unwrap();
    worker.await.unwrap();
    assert!(
        drain.await.failures.len() == 1,
        "drain erased a new panic absent from its completed snapshot"
    );
    assert_eq!(effects.load(Ordering::SeqCst), 1);
    // The failed join was observed, so it must not poison future drains.
    owner
        .drain(Duration::from_secs(2))
        .await
        .into_result()
        .unwrap();
}

async fn real_wrapper(io: bool) {
    let (release, wait) = std::sync::mpsc::channel();
    let (started, ready) = tokio::sync::oneshot::channel();
    let effects = Arc::new(AtomicUsize::new(0));
    let observed = effects.clone();
    let worker = tokio::spawn(async move {
        let operation = move || {
            started.send(()).unwrap();
            wait.recv_timeout(Duration::from_secs(3)).unwrap();
            observed.fetch_add(1, Ordering::SeqCst);
        };
        if io {
            super::run_blocking_io(move || {
                operation();
                Ok(())
            })
            .await
            .unwrap();
        } else {
            super::run_blocking(move || {
                operation();
                Ok(())
            })
            .await
            .unwrap();
        }
    });
    ready.await.unwrap();
    worker.abort();
    assert!(worker.await.unwrap_err().is_cancelled());
    let early = tokio::time::timeout(
        Duration::from_millis(50),
        super::drain_current_runtime(Duration::from_secs(2)),
    )
    .await;
    release.send(()).unwrap();
    super::drain_current_runtime(Duration::from_secs(2))
        .await
        .unwrap();
    assert!(
        early.is_err(),
        "production wrapper lost ownership after caller cancellation"
    );
    assert_eq!(effects.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn production_result_wrapper_retains_cancelled_work_until_join() {
    real_wrapper(false).await;
}

#[tokio::test]
async fn production_io_wrapper_retains_cancelled_work_until_join() {
    real_wrapper(true).await;
}
