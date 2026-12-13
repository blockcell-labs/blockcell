use std::fmt;
use tokio::task::JoinHandle;

#[derive(Debug)]
pub(crate) struct LlmFailure(pub(crate) String);

impl fmt::Display for LlmFailure {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl std::error::Error for LlmFailure {}

pub(super) struct OutputTask {
    handle: Option<JoinHandle<()>>,
}

impl OutputTask {
    pub(super) fn new(handle: JoinHandle<()>) -> Self {
        Self {
            handle: Some(handle),
        }
    }

    pub(super) async fn abort_and_join<T>(
        mut self,
        result: anyhow::Result<T>,
    ) -> anyhow::Result<T> {
        if let Some(handle) = self.handle.as_ref() {
            handle.abort();
        }
        if let Some(handle) = self.handle.take() {
            let _ = handle.await;
        }
        result
    }
}

impl Drop for OutputTask {
    fn drop(&mut self) {
        if let Some(handle) = self.handle.as_ref() {
            handle.abort();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{LlmFailure, OutputTask};
    use std::sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    };

    struct Dropped(Arc<AtomicBool>);

    impl Drop for Dropped {
        fn drop(&mut self) {
            self.0.store(true, Ordering::SeqCst);
        }
    }

    async fn output_task() -> (OutputTask, Arc<AtomicBool>) {
        let dropped = Arc::new(AtomicBool::new(false));
        let guard = Dropped(dropped.clone());
        let (ready_tx, ready_rx) = tokio::sync::oneshot::channel();
        let task = tokio::spawn(async move {
            let _guard = guard;
            ready_tx.send(()).unwrap();
            std::future::pending::<()>().await;
        });
        ready_rx.await.unwrap();
        (OutputTask::new(task), dropped)
    }

    #[tokio::test]
    async fn success_joins_output_before_returning() {
        let (task, dropped) = output_task().await;
        assert_eq!(task.abort_and_join(Ok(42)).await.unwrap(), 42);
        assert!(dropped.load(Ordering::SeqCst));
    }

    #[tokio::test]
    async fn ordinary_error_preserves_source_after_joining_output() {
        let (task, dropped) = output_task().await;
        let source = std::io::Error::other("message processing failed");
        let error = task
            .abort_and_join::<()>(Err(anyhow::Error::new(source).context("turn failed")))
            .await
            .unwrap_err();
        assert!(dropped.load(Ordering::SeqCst));
        assert_eq!(
            error.downcast_ref::<std::io::Error>().unwrap().to_string(),
            "message processing failed"
        );
        assert_eq!(error.to_string(), "turn failed");
    }

    #[tokio::test]
    async fn llm_failure_remains_typed_after_joining_output() {
        let (task, dropped) = output_task().await;
        let error = task
            .abort_and_join::<()>(Err(LlmFailure("HTTP_STATUS=400".into()).into()))
            .await
            .unwrap_err();
        assert!(dropped.load(Ordering::SeqCst));
        assert_eq!(
            error.downcast_ref::<LlmFailure>().unwrap().to_string(),
            "HTTP_STATUS=400"
        );
    }

    #[tokio::test]
    async fn cancelled_cleanup_still_requests_output_abort() {
        let (task, dropped) = output_task().await;
        drop(task.abort_and_join(Ok(())));
        tokio::time::timeout(std::time::Duration::from_secs(2), async {
            while !dropped.load(Ordering::SeqCst) {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("cancelled cleanup must still abort the output task");
    }

    #[tokio::test]
    async fn output_panic_does_not_replace_original_error() {
        let task = tokio::spawn(async { panic!("output failed") });
        while !task.is_finished() {
            tokio::task::yield_now().await;
        }
        let error = OutputTask::new(task)
            .abort_and_join::<()>(Err(LlmFailure("provider failed".into()).into()))
            .await
            .unwrap_err();
        assert!(error.is::<LlmFailure>());
    }
}
