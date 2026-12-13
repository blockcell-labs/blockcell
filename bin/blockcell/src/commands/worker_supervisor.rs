use std::sync::{atomic::AtomicBool, Arc};
use std::time::Duration;
use tokio::sync::mpsc;
use tokio::task::{AbortHandle, JoinHandle};
use tracing::{error, info, warn};

pub(super) fn report_critical_task_exit(
    failure_tx: &mpsc::UnboundedSender<String>,
    shutting_down: &AtomicBool,
    task_name: &str,
    error: Option<String>,
) {
    use std::sync::atomic::Ordering;

    if shutting_down.load(Ordering::Acquire) {
        return;
    }
    let message = match error {
        Some(error) => format!("Critical task '{task_name}' failed: {error}"),
        None => format!("Critical task '{task_name}' stopped unexpectedly"),
    };
    error!(task = %task_name, message = %message);
    let _ = failure_tx.send(message);
}

#[derive(Clone, Copy)]
pub(super) enum WorkerKind {
    Critical,
    ChannelListener,
}

pub(super) fn supervise_workers(
    kind: WorkerKind,
    handles: impl IntoIterator<Item = (String, JoinHandle<()>)>,
    failure_tx: &mpsc::UnboundedSender<String>,
    shutting_down: &Arc<AtomicBool>,
) -> Vec<(String, TrackedWorker)> {
    handles
        .into_iter()
        .map(|(name, handle)| {
            let abort = handle.abort_handle();
            let label = name.clone();
            let failure_tx = failure_tx.clone();
            let shutting_down = Arc::clone(shutting_down);
            let monitor = tokio::spawn(async move {
                let error = match (kind, handle.await) {
                    (WorkerKind::ChannelListener, Ok(())) => {
                        info!(listener = %label, "Channel listener stopped normally");
                        return;
                    }
                    (WorkerKind::Critical, Ok(())) => None,
                    (_, Err(error)) => Some(error.to_string()),
                };
                report_critical_task_exit(&failure_tx, &shutting_down, &label, error);
            });
            (
                name,
                TrackedWorker {
                    join: monitor,
                    abort,
                },
            )
        })
        .collect()
}

#[derive(Debug)]
pub(super) struct TrackedWorker {
    pub(super) join: JoinHandle<()>,
    pub(super) abort: AbortHandle,
}

impl From<JoinHandle<()>> for TrackedWorker {
    fn from(join: JoinHandle<()>) -> Self {
        let abort = join.abort_handle();
        Self { join, abort }
    }
}

#[derive(Default)]
pub(super) struct WorkerSupervisor {
    workers: Vec<(String, TrackedWorker)>,
}

impl WorkerSupervisor {
    pub(super) fn new(workers: Vec<(String, TrackedWorker)>) -> Self {
        Self { workers }
    }

    pub(super) fn track(&mut self, name: String, handle: JoinHandle<()>) {
        self.workers.push((name, handle.into()));
    }

    pub(super) fn track_critical(
        &mut self,
        name: String,
        handle: JoinHandle<()>,
        failure_tx: &mpsc::UnboundedSender<String>,
        stopping: &Arc<AtomicBool>,
    ) {
        self.workers.extend(supervise_workers(
            WorkerKind::Critical,
            [(name, handle)],
            failure_tx,
            stopping,
        ));
    }

    pub(super) async fn drain(mut self, budget: Duration) -> ShutdownReport {
        let mut report = ShutdownReport {
            total: self.workers.len(),
            ..Default::default()
        };
        let (targets, joins): (Vec<_>, Vec<_>) = self
            .workers
            .iter_mut()
            .map(|(name, worker)| ((name.as_str(), &worker.abort), &mut worker.join))
            .unzip();
        let joined = futures::future::join_all(joins);
        tokio::pin!(joined);
        let results = match tokio::time::timeout(budget, &mut joined).await {
            Ok(results) => results,
            Err(_) => {
                for (name, target) in &targets {
                    if !target.is_finished() {
                        warn!(task = %name, "Task did not exit in graceful window, aborting");
                        target.abort();
                        report.aborted += 1;
                    }
                }
                joined.await
            }
        };
        for ((name, _), result) in targets.into_iter().zip(results) {
            if let Err(error) = result {
                if !error.is_cancelled() {
                    error!(task = %name, %error, "Task panicked during shutdown");
                    report.failed += 1;
                }
            }
        }
        report
    }
}

impl Drop for WorkerSupervisor {
    fn drop(&mut self) {
        for (name, worker) in &self.workers {
            if !worker.abort.is_finished() {
                warn!(task = %name, "Entry dropped before its workers stopped; aborting");
                worker.abort.abort();
            }
        }
    }
}

#[derive(Default)]
pub(super) struct ShutdownReport {
    pub(super) total: usize,
    pub(super) aborted: usize,
    pub(super) failed: usize,
}

pub(super) async fn drain_blocking_operations(budget: Duration) -> anyhow::Result<()> {
    let (scheduler, core) = tokio::join!(
        blockcell_scheduler::blocking::drain_current_runtime(budget),
        blockcell_core::blocking::owned_tasks().drain_current_runtime(budget),
    );
    match (scheduler, core.into_result()) {
        (Ok(()), Ok(())) => Ok(()),
        (Err(error), Ok(())) | (Ok(()), Err(error)) => Err(error.into()),
        (Err(scheduler), Err(core)) => Err(anyhow::Error::from(scheduler)
            .context(format!("Core blocking cleanup also failed: {core}"))),
    }
}

pub(super) fn with_cleanup(
    result: anyhow::Result<()>,
    cleanup: anyhow::Result<()>,
) -> anyhow::Result<()> {
    match (result, cleanup) {
        (Err(error), Err(cleanup)) => {
            Err(error.context(format!("blocking shutdown failed: {cleanup:#}")))
        }
        (result, Ok(())) => result,
        (Ok(()), cleanup) => cleanup,
    }
}
