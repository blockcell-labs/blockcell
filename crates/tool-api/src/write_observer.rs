use blockcell_core::Result;
use std::{future::Future, path::Path, sync::Arc};

pub type Observer = Arc<dyn Fn(&Path, &str) -> Result<()> + Send + Sync>;

tokio::task_local! {
    static OBSERVER: Observer;
}

pub async fn scope<F: Future>(observer: Observer, future: F) -> F::Output {
    OBSERVER.scope(observer, future).await
}

pub fn validate(path: &Path, text: &str) -> Result<()> {
    OBSERVER
        .try_with(|observer| observer(path, text))
        .unwrap_or(Ok(()))
}
