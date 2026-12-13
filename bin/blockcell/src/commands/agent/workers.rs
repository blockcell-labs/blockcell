use super::super::runtime_jobs::JobCriticality;
use super::super::worker_supervisor::{drain_blocking_operations, with_cleanup, WorkerSupervisor};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use std::time::Duration;
use tokio::sync::{broadcast, mpsc};
use tokio::task::JoinHandle;

pub(super) struct AgentWorkers {
    shutdown: broadcast::Sender<()>,
    handles: WorkerSupervisor,
    stopping: Arc<AtomicBool>,
    pub(super) input_stop: Arc<AtomicBool>,
    failure_tx: mpsc::UnboundedSender<String>,
    failures: mpsc::UnboundedReceiver<String>,
}

impl AgentWorkers {
    pub(super) fn new(shutdown: broadcast::Sender<()>) -> Self {
        let (failure_tx, failures) = mpsc::unbounded_channel();
        Self {
            shutdown,
            handles: WorkerSupervisor::default(),
            stopping: Arc::default(),
            input_stop: Arc::default(),
            failure_tx,
            failures,
        }
    }

    pub(super) fn track(&mut self, handle: JoinHandle<()>) {
        self.handles.track(format!("agent:{}", handle.id()), handle);
    }

    pub(super) fn track_job(
        &mut self,
        name: &str,
        criticality: JobCriticality,
        handle: JoinHandle<()>,
    ) {
        match criticality {
            JobCriticality::Critical => {
                self.handles
                    .track_critical(name.into(), handle, &self.failure_tx, &self.stopping)
            }
            JobCriticality::Optional => self.handles.track(name.into(), handle),
        }
    }

    pub(super) async fn wait_for_input(&mut self, mut input: JoinHandle<()>) -> anyhow::Result<()> {
        tokio::select! {
            biased;
            Some(failure) = self.failures.recv() => {
                self.input_stop.store(true, Ordering::Release);
                self.handles.track("stdin".into(), input);
                Err(anyhow::anyhow!(failure))
            }
            result = &mut input => result.map_err(anyhow::Error::from),
        }
    }

    pub(super) async fn finish(self, result: anyhow::Result<()>) -> anyhow::Result<()> {
        self.finish_with_budget(result, Duration::from_secs(3))
            .await
    }

    async fn finish_with_budget(
        mut self,
        result: anyhow::Result<()>,
        budget: Duration,
    ) -> anyhow::Result<()> {
        if let Err(error) = &result {
            tracing::error!(%error, "Agent entry failed");
        }
        self.stopping.store(true, Ordering::Release);
        let _ = self.shutdown.send(());
        super::shutdown::drain(std::mem::take(&mut self.handles), budget).await;
        with_cleanup(result, drain_blocking_operations(budget).await)
    }
}

impl Drop for AgentWorkers {
    fn drop(&mut self) {
        self.stopping.store(true, Ordering::Release);
        self.input_stop.store(true, Ordering::Release);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;
    use tokio::sync::oneshot;

    struct DropGuard(Arc<AtomicUsize>);

    impl Drop for DropGuard {
        fn drop(&mut self) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }

    #[tokio::test]
    async fn critical_process_job_exit_stops_input_and_preserves_failure() {
        for panics in [false, true] {
            let (sender, mut shutdown) = broadcast::channel(1);
            let mut workers = AgentWorkers::new(sender);
            workers.track_job(
                "fixture",
                JobCriticality::Critical,
                tokio::spawn(async move {
                    assert!(!panics, "fixture crashed");
                }),
            );
            let stop = workers.input_stop.clone();
            let (done, joined) = oneshot::channel();
            let input = tokio::spawn(async move {
                shutdown.recv().await.unwrap();
                done.send(stop.load(Ordering::Acquire)).unwrap();
            });
            let result =
                tokio::time::timeout(Duration::from_secs(2), workers.wait_for_input(input))
                    .await
                    .unwrap();
            let error = workers.finish(result).await.unwrap_err();
            assert!(joined.await.unwrap());
            assert!(error.to_string().contains("Critical task 'fixture'"));
            assert_eq!(error.to_string().contains("fixture crashed"), panics);
        }
    }

    #[tokio::test]
    async fn optional_process_job_panic_does_not_stop_input() {
        let (sender, _) = broadcast::channel(1);
        let mut workers = AgentWorkers::new(sender);
        let task = tokio::spawn(async { panic!("optional fixture") });
        let status = task.abort_handle();
        workers.track_job("fixture", JobCriticality::Optional, task);
        let input = tokio::spawn(async move {
            while !status.is_finished() {
                tokio::task::yield_now().await;
            }
        });
        workers.wait_for_input(input).await.unwrap();
        assert!(!workers.input_stop.load(Ordering::Acquire));
        workers.finish(Ok(())).await.unwrap();
    }

    #[tokio::test]
    async fn cancelling_finish_aborts_worker_after_its_next_poll() {
        let (sender, mut receiver) = broadcast::channel(1);
        let mut workers = AgentWorkers::new(sender);
        let (ready, started) = oneshot::channel();
        let (alive, mut exited) = oneshot::channel::<()>();
        let (release, gate) = oneshot::channel::<()>();
        let worker = tokio::spawn(async move {
            let _alive = alive;
            ready.send(()).unwrap();
            let _ = gate.await;
        });
        let status = worker.abort_handle();
        workers.track(worker);
        started.await.unwrap();
        let (entered, waiting) = oneshot::channel();
        let cleaner = tokio::spawn(async move {
            let finish = workers.finish(Ok(()));
            tokio::pin!(finish);
            assert!(futures::poll!(&mut finish).is_pending());
            entered.send(()).unwrap();
            finish.await
        });
        waiting.await.unwrap();
        assert_eq!(receiver.try_recv(), Ok(()));

        cleaner.abort();
        assert!(cleaner.await.unwrap_err().is_cancelled());

        let outcome = tokio::time::timeout(Duration::from_secs(2), &mut exited).await;
        if outcome.is_err() {
            let still_alive = !status.is_finished() && !release.is_closed();
            status.abort();
            tokio::time::timeout(Duration::from_secs(2), exited)
                .await
                .expect("fixture abort must eventually drop the worker")
                .unwrap_err();
            panic!("cancelled finish detached its worker; worker still alive: {still_alive}");
        }
        outcome.unwrap().unwrap_err();
        assert!(status.is_finished());
        assert!(release.is_closed());
    }

    #[tokio::test]
    async fn dropping_unpolled_finish_keeps_workers_drop_protection() {
        let (sender, mut receiver) = broadcast::channel(1);
        let mut workers = AgentWorkers::new(sender);
        let (ready, started) = oneshot::channel();
        let (alive, exited) = oneshot::channel::<()>();
        let worker = tokio::spawn(async move {
            let _alive = alive;
            ready.send(()).unwrap();
            std::future::pending::<()>().await;
        });
        let status = worker.abort_handle();
        workers.track(worker);
        started.await.unwrap();

        drop(workers.finish(Ok(())));

        tokio::time::timeout(Duration::from_secs(2), exited)
            .await
            .expect("dropping an unpolled finish must eventually abort its worker")
            .unwrap_err();
        assert!(status.is_finished());
        assert_eq!(
            receiver.try_recv(),
            Err(broadcast::error::TryRecvError::Closed)
        );
    }

    #[tokio::test]
    async fn successful_finish_joins_panicking_worker() {
        let (sender, _) = broadcast::channel(1);
        let mut workers = AgentWorkers::new(sender);
        let dropped = Arc::new(AtomicUsize::new(0));
        let guard = DropGuard(dropped.clone());
        let worker = tokio::spawn(async move {
            let _guard = guard;
            panic!("finish fixture panic");
        });
        let status = worker.abort_handle();
        workers.track(worker);

        tokio::time::timeout(Duration::from_secs(2), workers.finish(Ok(())))
            .await
            .expect("a worker panic must not interrupt finish")
            .unwrap();

        assert!(status.is_finished());
        assert_eq!(dropped.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn startup_error_preserves_original_source_and_sends_shutdown_once() {
        let (sender, mut receiver) = broadcast::channel(4);
        let mut workers = AgentWorkers::new(sender.clone());
        let dropped = Arc::new(AtomicUsize::new(0));
        let guard = DropGuard(dropped.clone());
        let (observed, observation) = oneshot::channel();
        let worker = tokio::spawn(async move {
            let _guard = guard;
            receiver.recv().await.unwrap();
            observed.send(receiver.try_recv()).unwrap();
        });
        let status = worker.abort_handle();
        workers.track(worker);
        let error =
            anyhow::Error::new(std::io::Error::from_raw_os_error(13)).context("startup fixture");
        let source = error.downcast_ref::<std::io::Error>().unwrap() as *const std::io::Error;

        let returned = workers.finish(Err(error)).await.unwrap_err();

        assert_eq!(returned.to_string(), "startup fixture");
        assert!(std::ptr::eq(
            source,
            returned.downcast_ref::<std::io::Error>().unwrap()
        ));
        assert_eq!(
            observation.await.unwrap(),
            Err(broadcast::error::TryRecvError::Empty)
        );
        assert!(status.is_finished());
        assert_eq!(dropped.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn zero_budget_aborts_and_joins_stuck_worker_before_returning() {
        let (sender, mut receiver) = broadcast::channel(4);
        let mut workers = AgentWorkers::new(sender);
        let dropped = Arc::new(AtomicUsize::new(0));
        let guard = DropGuard(dropped.clone());
        let (ready, started) = oneshot::channel();
        let worker = tokio::spawn(async move {
            let _guard = guard;
            ready.send(()).unwrap();
            std::future::pending::<()>().await;
        });
        let status = worker.abort_handle();
        workers.track(worker);
        started.await.unwrap();

        tokio::time::timeout(
            Duration::from_secs(2),
            workers.finish_with_budget(Ok(()), Duration::ZERO),
        )
        .await
        .expect("zero-budget finish must complete within two seconds")
        .unwrap();

        assert!(status.is_finished());
        assert_eq!(dropped.load(Ordering::SeqCst), 1);
        assert_eq!(receiver.try_recv(), Ok(()));
        assert_eq!(
            receiver.try_recv(),
            Err(broadcast::error::TryRecvError::Closed)
        );
    }

    #[tokio::test]
    async fn successful_finish_waits_for_all_workers_to_exit() {
        let (sender, _) = broadcast::channel(4);
        let mut workers = AgentWorkers::new(sender.clone());
        let dropped = Arc::new(AtomicUsize::new(0));
        let mut statuses = Vec::new();
        let mut releases = Vec::new();
        let mut observations = Vec::new();
        for _ in 0..3 {
            let mut receiver = sender.subscribe();
            let guard = DropGuard(dropped.clone());
            let (release, gate) = oneshot::channel();
            let (observed, observation) = oneshot::channel();
            let worker = tokio::spawn(async move {
                let _guard = guard;
                receiver.recv().await.unwrap();
                gate.await.unwrap();
                observed.send(receiver.try_recv()).unwrap();
            });
            statuses.push(worker.abort_handle());
            workers.track(worker);
            releases.push(release);
            observations.push(observation);
        }

        let finish = workers.finish(Ok(()));
        tokio::pin!(finish);
        assert!(futures::poll!(&mut finish).is_pending());
        assert_eq!(dropped.load(Ordering::SeqCst), 0);
        for release in releases {
            release.send(()).unwrap();
        }
        finish.await.unwrap();

        assert!(statuses.iter().all(|status| status.is_finished()));
        assert_eq!(dropped.load(Ordering::SeqCst), 3);
        for observation in observations {
            assert_eq!(
                observation.await.unwrap(),
                Err(broadcast::error::TryRecvError::Empty)
            );
        }
    }

    #[tokio::test]
    async fn startup_error_without_workers_or_receivers_is_returned() {
        let (sender, _) = broadcast::channel(1);
        let workers = AgentWorkers::new(sender);

        let error = workers
            .finish(Err(anyhow::anyhow!("startup without workers")))
            .await
            .unwrap_err();

        assert_eq!(error.to_string(), "startup without workers");
    }

    #[tokio::test]
    async fn success_without_workers_or_receivers_is_returned() {
        let (sender, _) = broadcast::channel(1);

        AgentWorkers::new(sender).finish(Ok(())).await.unwrap();
    }

    #[tokio::test]
    async fn dropping_unfinished_workers_requests_abort() {
        let (sender, _) = broadcast::channel(1);
        let mut workers = AgentWorkers::new(sender);
        let (ready, started) = oneshot::channel();
        let (alive, exited) = oneshot::channel::<()>();
        let worker = tokio::spawn(async move {
            let _alive = alive;
            ready.send(()).unwrap();
            std::future::pending::<()>().await;
        });
        let abort = worker.abort_handle();
        workers.track(worker);
        started.await.unwrap();

        drop(workers);

        tokio::time::timeout(Duration::from_secs(2), exited)
            .await
            .expect("dropped workers must eventually be aborted")
            .unwrap_err();
        assert!(abort.is_finished());
    }
}
