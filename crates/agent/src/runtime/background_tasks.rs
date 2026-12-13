use std::time::Duration;
use tokio::task::{AbortHandle, JoinHandle};

#[derive(Default)]
pub(super) struct LoopTasks(std::sync::Mutex<Vec<JoinHandle<()>>>);

impl LoopTasks {
    pub(super) fn supervise(
        &self,
        manager: crate::TaskManager,
        id: String,
        handle: JoinHandle<()>,
    ) {
        self.reap();
        let guard = AbortOnDrop(vec![handle.abort_handle()]);
        self.adopt([tokio::spawn(async move {
            let _guard = guard;
            if let Err(error) = handle.await {
                if error.is_cancelled() {
                    let _ = manager.set_cancelled(&id, "Task aborted").await;
                } else {
                    manager
                        .try_fail(&id, &format!("Task panicked: {error}"))
                        .await;
                }
            }
        })]);
    }

    fn take(&self) -> Vec<JoinHandle<()>> {
        std::mem::take(&mut *self.0.lock().unwrap_or_else(|error| error.into_inner()))
    }

    pub(super) fn adopt(&self, incoming: impl IntoIterator<Item = JoinHandle<()>>) {
        self.0
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .extend(incoming);
    }

    pub(super) fn reap(&self) {
        use futures::FutureExt;
        let mut tasks = self.take();
        tasks.retain_mut(|task| {
            if !task.is_finished() {
                return true;
            }
            match task.now_or_never() {
                Some(Err(error)) => {
                    tracing::warn!(%error, "Message background task failed");
                    false
                }
                Some(Ok(())) => false,
                None => true,
            }
        });
        self.adopt(tasks);
    }

    pub(super) async fn finish(&self) {
        drain(self.take(), Duration::from_secs(30)).await;
    }
}

impl Drop for LoopTasks {
    fn drop(&mut self) {
        for task in self.take() {
            task.abort();
        }
    }
}

pub(super) struct MessageRuntime {
    pub(super) runtime: super::AgentRuntime,
    pub(super) owner: std::sync::Arc<LoopTasks>,
}

impl Drop for MessageRuntime {
    fn drop(&mut self) {
        self.owner
            .adopt(self.runtime.background_task_handles.drain(..));
    }
}

struct AbortOnDrop(Vec<AbortHandle>);

impl AbortOnDrop {
    fn abort_unfinished(&self) {
        for handle in &self.0 {
            if !handle.is_finished() {
                handle.abort();
            }
        }
    }
}

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.abort_unfinished();
    }
}

pub(super) fn drain(
    handles: Vec<JoinHandle<()>>,
    budget: Duration,
) -> impl std::future::Future<Output = ()> {
    let guard = AbortOnDrop(handles.iter().map(JoinHandle::abort_handle).collect());
    async move {
        let joined = futures::future::join_all(handles);
        tokio::pin!(joined);
        let results =
            match tokio::time::timeout(budget, &mut joined).await {
                Ok(results) => results,
                Err(_) => {
                    tracing::warn!(grace_secs = budget.as_secs(),
                    "Background task drain exceeded its grace period; cancelling unfinished tasks");
                    guard.abort_unfinished();
                    joined.await
                }
            };
        for result in results {
            if let Err(error) = result {
                if !error.is_cancelled() {
                    tracing::warn!(%error, "Background task failed during drain");
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::sync::oneshot;

    struct DropSignal(Option<oneshot::Sender<()>>);

    impl Drop for DropSignal {
        fn drop(&mut self) {
            if let Some(sender) = self.0.take() {
                let _ = sender.send(());
            }
        }
    }

    async fn pending_task() -> (JoinHandle<()>, oneshot::Receiver<()>) {
        let (ready, started) = oneshot::channel();
        let (sender, dropped) = oneshot::channel();
        let handle = tokio::spawn(async move {
            let _guard = DropSignal(Some(sender));
            ready.send(()).unwrap();
            std::future::pending::<()>().await;
        });
        started.await.unwrap();
        (handle, dropped)
    }

    #[tokio::test]
    async fn expired_drain_cancels_and_joins_every_owned_task() {
        let (first, first_drop) = pending_task().await;
        let (second, second_drop) = pending_task().await;
        tokio::time::timeout(
            Duration::from_secs(2),
            drain(vec![first, second], Duration::ZERO),
        )
        .await
        .unwrap();
        assert_eq!(first_drop.now_or_never(), Some(Ok(())));
        assert_eq!(second_drop.now_or_never(), Some(Ok(())));
    }

    #[tokio::test]
    async fn cancelling_drain_aborts_tasks_after_the_next_runtime_poll() {
        let (handle, dropped) = pending_task().await;
        {
            let waiting = drain(vec![handle], Duration::from_secs(60));
            tokio::pin!(waiting);
            assert!(futures::poll!(&mut waiting).is_pending());
        }
        tokio::time::timeout(Duration::from_secs(2), dropped)
            .await
            .unwrap()
            .unwrap();
    }

    #[tokio::test]
    async fn dropping_unpolled_drain_still_cancels_owned_tasks() {
        let (handle, dropped) = pending_task().await;
        drop(drain(vec![handle], Duration::from_secs(60)));
        tokio::time::timeout(Duration::from_secs(2), dropped)
            .await
            .unwrap()
            .unwrap();
    }

    #[tokio::test]
    async fn drain_preserves_normal_task_completion() {
        let (finished, result) = oneshot::channel();
        let handle = tokio::spawn(async move {
            finished.send(42).unwrap();
        });
        drain(vec![handle], Duration::from_secs(2)).await;
        assert_eq!(result.await.unwrap(), 42);
    }

    use futures::FutureExt;
}
