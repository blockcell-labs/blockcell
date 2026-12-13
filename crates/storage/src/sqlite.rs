use blockcell_core::{Error, Result};
use rusqlite::{Connection, ErrorCode, OpenFlags, TransactionBehavior};
use std::path::Path;
use std::time::{Duration, Instant};

pub(crate) fn open(
    path: &Path,
    label: &str,
    initialize: impl FnOnce(&Connection) -> Result<()>,
) -> Result<Connection> {
    if let Some(parent) = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        std::fs::create_dir_all(parent)?;
    }
    let failure = |error| Error::Storage(format!("Failed to initialize {label}: {error}"));
    let mut conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_WRITE
            | OpenFlags::SQLITE_OPEN_CREATE
            | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )
    .map_err(failure)?;
    let timeout = Duration::from_secs(5);
    conn.busy_timeout(timeout).map_err(failure)?;
    conn.pragma_update(None, "foreign_keys", true)
        .map_err(failure)?;
    let start = Instant::now();
    loop {
        match conn.execute_batch("PRAGMA journal_mode=WAL;") {
            Ok(()) => break,
            Err(error)
                if error.sqlite_error_code() == Some(ErrorCode::DatabaseBusy)
                    && start.elapsed() < timeout =>
            {
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(error) => return Err(failure(error)),
        }
    }
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(failure)?;
    initialize(&tx)?;
    tx.commit().map_err(failure)?;
    Ok(conn)
}
