use super::super::worker_supervisor::{ShutdownReport, WorkerSupervisor};
use std::time::Duration;

pub(super) async fn drain(workers: WorkerSupervisor, budget: Duration) {
    let ShutdownReport {
        total,
        aborted,
        failed,
    } = workers.drain(budget).await;
    tracing::info!(total, aborted, failed, "Agent shutdown complete");
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;
    use tokio::sync::oneshot;
    use tokio::task::JoinHandle;

    fn wait_for_tasks(
        handles: Vec<JoinHandle<()>>,
        budget: Duration,
    ) -> impl std::future::Future<Output = ()> {
        let mut workers = WorkerSupervisor::default();
        for handle in handles {
            workers.track(format!("fixture:{}", handle.id()), handle);
        }
        drain(workers, budget)
    }

    struct DropGuard(Arc<AtomicUsize>);

    impl Drop for DropGuard {
        fn drop(&mut self) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }

    async fn pending_task(dropped: Arc<AtomicUsize>) -> JoinHandle<()> {
        let (ready, started) = oneshot::channel();
        let task = tokio::spawn(async move {
            let _guard = DropGuard(dropped);
            ready.send(()).unwrap();
            std::future::pending::<()>().await;
        });
        started.await.unwrap();
        task
    }

    #[tokio::test]
    async fn dropping_unpolled_cleanup_aborts_owned_tasks() {
        let dropped = Arc::new(AtomicUsize::new(0));
        let task = pending_task(dropped.clone()).await;
        drop(wait_for_tasks(vec![task], Duration::from_secs(60)));
        tokio::task::yield_now().await;
        assert_eq!(dropped.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn cancelling_cleanup_aborts_all_owned_tasks_after_their_next_poll() {
        let mut tasks = Vec::new();
        let mut exits = Vec::new();
        let mut releases = Vec::new();
        for _ in 0..3 {
            let (ready, started) = oneshot::channel();
            let (alive, exited) = oneshot::channel::<()>();
            let (release, gate) = oneshot::channel::<()>();
            tasks.push(tokio::spawn(async move {
                let _alive = alive;
                ready.send(()).unwrap();
                let _ = gate.await;
            }));
            started.await.unwrap();
            exits.push(exited);
            releases.push(release);
        }
        let statuses: Vec<_> = tasks.iter().map(JoinHandle::abort_handle).collect();
        let (entered, waiting) = oneshot::channel();
        let cleaner = tokio::spawn(async move {
            let cleanup = wait_for_tasks(tasks, Duration::from_secs(60));
            tokio::pin!(cleanup);
            assert!(futures::poll!(&mut cleanup).is_pending());
            entered.send(()).unwrap();
            cleanup.await;
        });
        waiting.await.unwrap();

        cleaner.abort();
        assert!(cleaner.await.unwrap_err().is_cancelled());

        for (mut exited, status) in exits.into_iter().zip(&statuses) {
            let outcome = tokio::time::timeout(Duration::from_secs(2), &mut exited).await;
            if outcome.is_err() {
                let still_alive = !status.is_finished();
                for status in &statuses {
                    status.abort();
                }
                tokio::time::timeout(Duration::from_secs(2), exited)
                    .await
                    .expect("fixture abort must eventually drop the worker")
                    .unwrap_err();
                panic!("cancelled cleanup detached a worker; worker still alive: {still_alive}");
            }
            outcome.unwrap().unwrap_err();
        }
        assert!(statuses.iter().all(|status| status.is_finished()));
        assert!(releases.iter().all(oneshot::Sender::is_closed));
    }

    #[tokio::test]
    async fn empty_task_list_completes_without_waiting_for_the_budget() {
        let cleanup = wait_for_tasks(Vec::new(), Duration::from_secs(60));
        tokio::pin!(cleanup);

        assert!(futures::poll!(&mut cleanup).is_ready());
    }

    #[tokio::test]
    async fn waits_for_the_last_tracked_task_to_exit() {
        let (first_done, first_exited) = oneshot::channel();
        let first = tokio::spawn(async move { first_done.send(()).unwrap() });
        let (release, gate) = oneshot::channel::<()>();
        let last = tokio::spawn(async move { gate.await.unwrap() });
        let last_status = last.abort_handle();
        first_exited.await.unwrap();

        let wait = wait_for_tasks(vec![first, last], Duration::from_secs(3));
        tokio::pin!(wait);
        assert!(futures::poll!(&mut wait).is_pending());
        release.send(()).unwrap();
        wait.await;
        assert!(last_status.is_finished());
    }

    #[tokio::test]
    async fn zero_budget_aborts_and_joins_unfinished_task_before_returning() {
        let dropped = Arc::new(AtomicUsize::new(0));
        let task = pending_task(dropped.clone()).await;
        let status = task.abort_handle();

        tokio::time::timeout(
            Duration::from_secs(2),
            wait_for_tasks(vec![task], Duration::ZERO),
        )
        .await
        .expect("zero-budget cancellation must finish within two seconds");

        assert!(status.is_finished());
        assert_eq!(dropped.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn timeout_aborts_all_pending_tasks_and_completes_their_destructors() {
        let dropped = Arc::new(AtomicUsize::new(0));
        let mut tasks = Vec::new();
        let mut statuses = Vec::new();
        for _ in 0..4 {
            let task = pending_task(dropped.clone()).await;
            statuses.push(task.abort_handle());
            tasks.push(task);
        }

        tokio::time::timeout(
            Duration::from_secs(2),
            wait_for_tasks(tasks, Duration::from_millis(10)),
        )
        .await
        .expect("all pending tasks must be cancelled within two seconds");

        assert!(statuses.iter().all(|status| status.is_finished()));
        assert_eq!(dropped.load(Ordering::SeqCst), 4);
    }

    #[tokio::test]
    async fn panicking_task_does_not_prevent_other_tasks_from_being_reclaimed() {
        let dropped = Arc::new(AtomicUsize::new(0));
        let first = pending_task(dropped.clone()).await;
        let panic_dropped = dropped.clone();
        let panicked = tokio::spawn(async move {
            let _guard = DropGuard(panic_dropped);
            panic!("shutdown fixture panic");
        });
        let last = pending_task(dropped.clone()).await;
        let statuses = [
            first.abort_handle(),
            panicked.abort_handle(),
            last.abort_handle(),
        ];

        tokio::time::timeout(
            Duration::from_secs(2),
            wait_for_tasks(vec![first, panicked, last], Duration::from_millis(10)),
        )
        .await
        .expect("a task panic must not interrupt cancellation of other tasks");

        assert!(statuses.iter().all(|status| status.is_finished()));
        assert_eq!(dropped.load(Ordering::SeqCst), 3);
    }
}
