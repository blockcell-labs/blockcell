use blockcell_core::{Error, Result};

use blockcell_core::blocking::OwnedBlockingTasks;
use std::sync::OnceLock;
use std::time::Duration;

fn owned_tasks() -> &'static OwnedBlockingTasks {
    static TASKS: OnceLock<OwnedBlockingTasks> = OnceLock::new();
    TASKS.get_or_init(OwnedBlockingTasks::new)
}

async fn run_owned<T: Send + 'static>(operation: impl FnOnce() -> T + Send + 'static) -> Result<T> {
    owned_tasks()
        .spawn(operation)
        .await
        .map_err(|error| Error::Other(format!("blocking storage task panicked: {error}")))
}

pub async fn drain_pending(budget: Duration) -> Result<()> {
    owned_tasks().drain(budget).await.into_result()
}

pub async fn drain_current_runtime(budget: Duration) -> Result<()> {
    owned_tasks()
        .drain_current_runtime(budget)
        .await
        .into_result()
}

#[cfg(test)]
mod acceptance_lifecycle_tests;

/// Run a `blockcell_core::Result`-returning blocking operation on a blocking
/// thread.
pub async fn run_blocking<T, F>(f: F) -> Result<T>
where
    F: FnOnce() -> Result<T> + Send + 'static,
    T: Send + 'static,
{
    run_owned(f).await?
}

/// Run a `std::io::Result`-returning blocking operation on a blocking thread.
pub async fn run_blocking_io<T, F>(f: F) -> std::io::Result<T>
where
    F: FnOnce() -> std::io::Result<T> + Send + 'static,
    T: Send + 'static,
{
    run_owned(f).await.map_err(std::io::Error::other)?
}
