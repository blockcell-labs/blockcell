//! Dream helpers for blocking file and lock operations.

/// Run a `std::io::Result`-returning blocking operation on a blocking thread.
pub(crate) async fn run_blocking_io<T, F>(f: F) -> std::io::Result<T>
where
    F: FnOnce() -> std::io::Result<T> + Send + 'static,
    T: Send + 'static,
{
    blockcell_core::blocking::spawn_blocking(f)
        .await
        .map_err(|e| std::io::Error::other(format!("blocking lock task panicked: {e}")))?
}
