use blockcell_core::Result;
use std::{future::Future, path::Path, sync::Arc};

pub type Observer = Arc<dyn Fn(&Path, &str) -> Result<()> + Send + Sync>;
pub type Finish = Box<dyn FnOnce() -> Result<()> + Send>;
pub type Tracker = Arc<dyn Fn(&[(&Path, Option<&str>)]) -> Result<Finish> + Send + Sync>;

tokio::task_local! {
    static OBSERVER: Observer;
    static TRACKER: Tracker;
}

pub async fn tracked<F: Future>(tracker: Tracker, future: F) -> F::Output {
    TRACKER.scope(tracker, future).await
}

pub async fn begin(files: &[(&Path, Option<&str>)]) -> Result<Option<Finish>> {
    let Ok(tracker) = TRACKER.try_with(Arc::clone) else {
        return Ok(None);
    };
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(2);
    loop {
        match tracker(files) {
            Err(blockcell_core::Error::Io(error))
                if error.kind() == std::io::ErrorKind::WouldBlock
                    && tokio::time::Instant::now() < deadline =>
            {
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
            result => return result.map(Some),
        }
    }
}

pub fn finish(pending: Option<Finish>) -> Result<()> {
    if let Some(commit) = pending {
        commit()?;
    }
    Ok(())
}

pub async fn scope<F: Future>(observer: Observer, future: F) -> F::Output {
    OBSERVER.scope(observer, future).await
}

pub fn validate(path: &Path, text: &str) -> Result<()> {
    OBSERVER
        .try_with(|observer| observer(path, text))
        .unwrap_or(Ok(()))
}
