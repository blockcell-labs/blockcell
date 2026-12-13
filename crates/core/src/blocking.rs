//! Process-owned blocking work. A cancelled caller must not detach the real join.
use std::collections::BTreeMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex, OnceLock};
use std::task::{Context, Poll, Wake, Waker};
use std::time::Duration;
use tokio::task::JoinError;

#[derive(Clone, Default)]
pub struct OwnedBlockingTasks {
    tasks: Arc<Mutex<Ledger>>,
}

#[derive(Default)]
struct Ledger {
    next_id: u64,
    entries: BTreeMap<u64, Entry>,
}

struct Entry {
    runtime: tokio::runtime::Id,
    monitor: Arc<tokio::sync::Mutex<Monitor>>,
}

enum Monitor {
    // Not a spawned async task: shutting down the spawning runtime cannot
    // cancel this owner and drop the actual blocking JoinHandle.
    Running(Pin<Box<dyn Future<Output = Result<(), String>> + Send>>),
    Finished(Result<(), String>),
}

struct NoopWake;
impl Wake for NoopWake {
    fn wake(self: Arc<Self>) {}
}

#[derive(Debug, Default)]
pub struct BlockingDrainReport {
    pub completed: usize,
    pub failures: Vec<String>,
    pub pending: usize,
}

impl BlockingDrainReport {
    pub fn into_result(self) -> crate::Result<()> {
        if self.pending > 0 {
            return Err(crate::Error::Timeout(format!(
                "{} blocking tasks remain owned after drain; observed failures: {:?}",
                self.pending, self.failures,
            )));
        }
        if !self.failures.is_empty() {
            return Err(crate::Error::Other(format!(
                "Blocking task failures: {}",
                self.failures.join("; ")
            )));
        }
        Ok(())
    }
}

impl OwnedBlockingTasks {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn spawn<F, T>(
        &self,
        work: F,
    ) -> impl Future<Output = Result<T, JoinError>> + Send + 'static
    where
        F: FnOnce() -> T + Send + 'static,
        T: Send + 'static,
    {
        let snapshot: Vec<_> = {
            let ledger = self.tasks.lock().unwrap_or_else(|error| error.into_inner());
            ledger
                .entries
                .iter()
                .map(|(id, entry)| (*id, entry.monitor.clone()))
                .collect()
        };
        // Poll only completed monitors; never move a running join out of its owner.
        // Poll outside the ledger lock: delivering a cancelled caller's result
        // can run T::drop, which may reenter spawn on this same owner.
        // Failed jobs stay visible until a host drain reports them.
        let waker = Waker::from(Arc::new(NoopWake));
        let mut context = Context::from_waker(&waker);
        let mut succeeded = Vec::new();
        for (id, entry) in snapshot {
            let Ok(mut state) = entry.try_lock() else {
                continue;
            };
            if let Monitor::Running(join) = &mut *state {
                if let Poll::Ready(result) = join.as_mut().poll(&mut context) {
                    *state = Monitor::Finished(result);
                }
            }
            if matches!(&*state, Monitor::Finished(Ok(()))) {
                succeeded.push(id);
            }
        }
        {
            let mut ledger = self.tasks.lock().unwrap_or_else(|error| error.into_inner());
            for id in succeeded {
                ledger.entries.remove(&id);
            }
        }
        let (sender, receiver) = tokio::sync::oneshot::channel();
        // No await or user-result polling while synchronously enqueueing.
        let mut ledger = self.tasks.lock().unwrap_or_else(|error| error.into_inner());
        let id = ledger.next_id;
        ledger.next_id = ledger
            .next_id
            .checked_add(1)
            .expect("blocking task IDs exhausted");
        let blocking = tokio::task::spawn_blocking(work);
        let monitor = Box::pin(async move {
            let result = blocking.await;
            let status = result.as_ref().map(|_| ()).map_err(ToString::to_string);
            // T and the original JoinError move exactly once, with no Clone bound.
            // A cancelled receiver can cause T's destructor to run here. Keep
            // that panic reportable without unwinding the ledger's driver.
            match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let _ = sender.send(result);
            })) {
                Ok(()) => status,
                Err(_) => Err(match status {
                    Ok(()) => "blocking output destructor panicked".to_owned(),
                    Err(error) => format!("{error}; blocking output destructor panicked"),
                }),
            }
        });
        let entry = Arc::new(tokio::sync::Mutex::new(Monitor::Running(monitor)));
        ledger.entries.insert(
            id,
            Entry {
                runtime: tokio::runtime::Handle::current().id(),
                monitor: entry.clone(),
            },
        );
        drop(ledger);
        async move {
            // A caller drives the same ledger-owned future as drain. Dropping
            // this caller only releases the guard, never the underlying join.
            let _ = Self::drive(&entry).await;
            match receiver.await {
                Ok(result) => result,
                // Defensive fallback: normal completion always sends the raw
                // result, including the original blocking JoinError.
                Err(_) => tokio::spawn(async { panic!("blocking result monitor stopped") }).await,
            }
        }
    }

    pub fn pending_count(&self) -> usize {
        self.tasks
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .entries
            .len()
    }

    async fn drive(entry: &tokio::sync::Mutex<Monitor>) -> Result<(), String> {
        let mut state = entry.lock().await;
        if let Monitor::Running(join) = &mut *state {
            // Await by reference. Cancellation drops only this borrow/guard.
            let result = join.as_mut().await;
            *state = Monitor::Finished(result);
        }
        match &*state {
            Monitor::Finished(result) => result.clone(),
            Monitor::Running(_) => unreachable!(),
        }
    }

    pub async fn drain(&self, timeout: Duration) -> BlockingDrainReport {
        self.drain_scope(timeout, None).await
    }

    pub async fn drain_current_runtime(&self, timeout: Duration) -> BlockingDrainReport {
        self.drain_scope(timeout, Some(tokio::runtime::Handle::current().id()))
            .await
    }

    async fn drain_scope(
        &self,
        timeout: Duration,
        runtime: Option<tokio::runtime::Id>,
    ) -> BlockingDrainReport {
        let deadline = tokio::time::Instant::now() + timeout;
        let mut observed = BTreeMap::new();
        loop {
            let snapshot: Vec<_> = {
                let mut ledger = self.tasks.lock().unwrap_or_else(|error| error.into_inner());
                let snapshot: Vec<_> = ledger
                    .entries
                    .iter()
                    .filter(|(id, entry)| {
                        runtime.is_none_or(|scope| scope == entry.runtime)
                            && !observed.contains_key(*id)
                    })
                    .map(|(id, entry)| (*id, entry.monitor.clone()))
                    .collect();
                if snapshot.is_empty() {
                    return Self::finish_drain(&mut ledger, observed, runtime);
                }
                snapshot
            };
            for (id, entry) in snapshot {
                let result = tokio::time::timeout_at(deadline, Self::drive(&entry)).await;
                match result {
                    Ok(status) => {
                        observed.insert(id, status);
                    }
                    Err(_) => {
                        let mut ledger =
                            self.tasks.lock().unwrap_or_else(|error| error.into_inner());
                        return Self::finish_drain(&mut ledger, observed, runtime);
                    }
                }
            }
            // A new snapshot includes work submitted while earlier jobs drained.
        }
    }

    fn finish_drain(
        ledger: &mut Ledger,
        observed: BTreeMap<u64, Result<(), String>>,
        runtime: Option<tokio::runtime::Id>,
    ) -> BlockingDrainReport {
        let mut report = BlockingDrainReport::default();
        for (id, status) in observed {
            // Concurrent drains/reaping may already have consumed an observation.
            if ledger.entries.remove(&id).is_some() {
                report.completed += 1;
                if let Err(error) = status {
                    report.failures.push(error);
                }
            }
        }
        report.pending = ledger
            .entries
            .values()
            .filter(|entry| runtime.is_none_or(|scope| scope == entry.runtime))
            .count();
        report
    }
}

pub fn owned_tasks() -> &'static OwnedBlockingTasks {
    static TASKS: OnceLock<OwnedBlockingTasks> = OnceLock::new();
    TASKS.get_or_init(OwnedBlockingTasks::new)
}

pub fn spawn_blocking<F, T>(work: F) -> impl Future<Output = Result<T, JoinError>> + Send + 'static
where
    F: FnOnce() -> T + Send + 'static,
    T: Send + 'static,
{
    owned_tasks().spawn(work)
}

/// Drain process-owned blocking work. A timeout never discards pending joins.
pub async fn drain_pending(timeout: Duration) -> crate::Result<()> {
    owned_tasks().drain(timeout).await.into_result()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{mpsc, Arc};
    use tokio::sync::oneshot;

    fn blocked(
        owner: &OwnedBlockingTasks,
    ) -> (
        impl Future<Output = Result<usize, JoinError>> + Send + 'static,
        oneshot::Receiver<()>,
        mpsc::Sender<()>,
    ) {
        let (started_tx, started_rx) = oneshot::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let result = owner.spawn(move || {
            let _ = started_tx.send(());
            release_rx.recv_timeout(Duration::from_secs(5)).unwrap();
            37
        });
        (result, started_rx, release_tx)
    }

    async fn started(receiver: oneshot::Receiver<()>) {
        tokio::time::timeout(Duration::from_secs(3), receiver)
            .await
            .unwrap()
            .unwrap();
    }

    #[tokio::test]
    async fn caller_cancel_keeps_actual_blocking_join_until_release() {
        let owner = OwnedBlockingTasks::new();
        let (result, signal, release) = blocked(&owner);
        let caller = tokio::spawn(result);
        started(signal).await;
        caller.abort();
        assert!(caller.await.unwrap_err().is_cancelled());
        assert_eq!(owner.pending_count(), 1);
        let report = owner.drain(Duration::from_millis(20)).await;
        assert_eq!(report.pending, 1);
        assert!(matches!(
            report.into_result(),
            Err(crate::Error::Timeout(_))
        ));
        release.send(()).unwrap();
        let report = owner.drain(Duration::from_secs(3)).await;
        assert_eq!(report.completed, 1);
        assert_eq!(report.pending, 0);
        assert!(report.failures.is_empty());
    }

    #[tokio::test]
    async fn timeout_retains_join_for_a_later_drain_without_replaying_work() {
        let owner = OwnedBlockingTasks::new();
        let (result, signal, release) = blocked(&owner);
        started(signal).await;
        assert_eq!(owner.drain(Duration::from_millis(20)).await.pending, 1);
        assert_eq!(owner.pending_count(), 1);
        release.send(()).unwrap();
        assert_eq!(result.await.unwrap(), 37);
        let report = owner.drain(Duration::from_secs(3)).await;
        assert_eq!((report.completed, report.pending), (1, 0));
    }

    #[tokio::test]
    async fn cancelling_drain_keeps_its_borrowed_monitor_join_owned() {
        let owner = OwnedBlockingTasks::new();
        let (result, signal, release) = blocked(&owner);
        started(signal).await;
        let cloned = owner.clone();
        let drain = tokio::spawn(async move { cloned.drain(Duration::from_secs(3)).await });
        tokio::task::yield_now().await;
        drain.abort();
        assert!(drain.await.unwrap_err().is_cancelled());
        assert_eq!(owner.pending_count(), 1);
        release.send(()).unwrap();
        assert_eq!(result.await.unwrap(), 37);
        assert_eq!(owner.drain(Duration::from_secs(3)).await.pending, 0);
        assert_eq!(owner.pending_count(), 0);
    }

    #[tokio::test]
    async fn original_panic_joinerror_is_preserved_and_reported_to_host() {
        let owner = OwnedBlockingTasks::new();
        let error = owner
            .spawn(|| -> () { panic!("blocking-panic-fixture") })
            .await
            .unwrap_err();
        assert!(error.is_panic());
        let report = owner.drain(Duration::from_secs(3)).await;
        assert_eq!(report.completed, 1);
        assert_eq!(report.pending, 0);
        assert_eq!(report.failures.len(), 1);
        assert!(report.failures[0].contains("blocking-panic-fixture"));
        assert!(matches!(report.into_result(), Err(crate::Error::Other(_))));
    }

    #[tokio::test]
    async fn work_enqueued_during_drain_is_also_actually_joined() {
        let owner = OwnedBlockingTasks::new();
        let (first, signal, release_first) = blocked(&owner);
        started(signal).await;
        let cloned = owner.clone();
        let drain = tokio::spawn(async move { cloned.drain(Duration::from_secs(3)).await });
        tokio::task::yield_now().await;
        let (second, signal, release_second) = blocked(&owner);
        started(signal).await;
        release_first.send(()).unwrap();
        let report = owner.drain(Duration::from_millis(20)).await;
        assert!(report.pending >= 1);
        release_second.send(()).unwrap();
        assert_eq!(first.await.unwrap(), 37);
        assert_eq!(second.await.unwrap(), 37);
        let report = drain.await.unwrap();
        assert_eq!(report.pending, 0);
        assert_eq!(owner.pending_count(), 0);
    }

    #[tokio::test]
    async fn successful_entries_are_reaped_on_spawn_without_cloning_outputs() {
        let owner = OwnedBlockingTasks::new();
        let drops = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        struct Output(Arc<std::sync::atomic::AtomicUsize>);
        impl Drop for Output {
            fn drop(&mut self) {
                self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            }
        }
        for _ in 0..32 {
            let copy = drops.clone();
            let result = owner.spawn(move || Output(copy));
            assert!(owner.pending_count() >= 1);
            drop(result.await.unwrap());
            tokio::task::yield_now().await;
        }
        assert!(
            owner.pending_count() <= 2,
            "successful jobs cannot grow per turn"
        );
        assert_eq!(drops.load(std::sync::atomic::Ordering::SeqCst), 32);
        assert_eq!(owner.drain(Duration::from_secs(3)).await.pending, 0);
    }

    #[test]
    fn scoped_drain_does_not_consume_foreign_failures() {
        let owner = OwnedBlockingTasks::new();
        let runtime = || {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap()
        };
        let first = runtime();
        let second = runtime();
        first.block_on(async {
            assert!(owner.spawn(|| panic!("foreign failure")).await.is_err());
        });
        let unrelated = second.block_on(owner.drain_current_runtime(Duration::ZERO));
        assert_eq!((unrelated.pending, unrelated.completed), (0, 0));
        assert!(unrelated.failures.is_empty());
        let own = first.block_on(owner.drain_current_runtime(Duration::from_secs(1)));
        assert_eq!(own.failures.len(), 1);
        assert_eq!(owner.pending_count(), 0);
    }

    #[test]
    fn shutdown_of_origin_runtime_keeps_real_join_for_another_runtime() {
        let owner = OwnedBlockingTasks::new();
        let first = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let (started_tx, started_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let result = first.block_on(async {
            let result = owner.spawn(move || {
                started_tx.send(()).unwrap();
                release_rx.recv_timeout(Duration::from_secs(5)).unwrap();
                37
            });
            // Let any runtime-owned monitor actually start before shutdown.
            tokio::task::yield_now().await;
            result
        });
        started_rx.recv_timeout(Duration::from_secs(3)).unwrap();
        first.shutdown_timeout(Duration::ZERO);
        let second = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        second.block_on(async {
            let before_release = owner.drain(Duration::from_millis(20)).await;
            // Release before asserting so even the RED implementation terminates.
            release_tx.send(()).unwrap();
            assert_eq!(
                before_release.pending, 1,
                "runtime shutdown must not stand in for the actual blocking join"
            );
            assert!(before_release.failures.is_empty());
            let after_release = owner.drain(Duration::from_secs(3)).await;
            assert_eq!((after_release.completed, after_release.pending), (1, 0));
            assert!(after_release.failures.is_empty());
            assert_eq!(result.await.unwrap(), 37);
        });
    }
}
