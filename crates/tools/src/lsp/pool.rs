use super::session::Server;
use blockcell_core::{Error, Result};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use tokio::{
    sync::{Mutex, OwnedMutexGuard},
    time::Instant,
};

const MAX_SERVERS: usize = 4;
const IDLE_TIMEOUT: Duration = Duration::from_secs(300);
const FAILURE_WINDOW: Duration = Duration::from_secs(60);

#[derive(Clone, PartialEq, Eq)]
struct Key {
    root: PathBuf,
    program: PathBuf,
    #[cfg(unix)]
    directory: (u64, u64),
    #[cfg(not(unix))]
    created: Option<std::time::SystemTime>,
}

impl Key {
    fn new(root: &Path, program: &Path) -> Result<Self> {
        #[cfg(unix)]
        use std::os::unix::fs::MetadataExt;
        let metadata = root.symlink_metadata()?;
        if !metadata.is_dir() {
            return Err(Error::Validation(
                "LSP workspace is no longer a directory".into(),
            ));
        }
        Ok(Self {
            root: root.into(),
            program: program.into(),
            #[cfg(unix)]
            directory: (metadata.dev(), metadata.ino()),
            #[cfg(not(unix))]
            created: metadata.created().ok(),
        })
    }
}

#[derive(Default)]
pub(super) struct Pool {
    entries: Arc<Mutex<Vec<Entry>>>,
}

struct Entry {
    key: Key,
    slot: Arc<Mutex<Slot>>,
}

pub(super) struct Slot {
    pub server: Option<Server>,
    pub last_used: Instant,
    failures: u8,
}

impl Slot {
    pub fn cooling_down(&self) -> bool {
        self.failures >= 2 && self.last_used.elapsed() < FAILURE_WINDOW
    }

    pub fn failed(&mut self) {
        self.server = None;
        self.failures = if self.last_used.elapsed() < FAILURE_WINDOW {
            self.failures.saturating_add(1)
        } else {
            1
        };
        self.last_used = Instant::now();
    }

    pub fn store(&mut self, server: Server) {
        self.server = Some(server);
        self.failures = 0;
        self.last_used = Instant::now();
    }

    fn expired(&self) -> bool {
        if self.server.is_some() {
            self.last_used.elapsed() >= IDLE_TIMEOUT
        } else {
            self.failures == 0 || self.last_used.elapsed() >= FAILURE_WINDOW
        }
    }
}

impl Entry {
    fn idle(&self) -> bool {
        Arc::strong_count(&self.slot) == 1
    }

    fn expired(&self) -> bool {
        self.idle() && self.slot.try_lock().is_ok_and(|slot| slot.expired())
    }
}

impl Pool {
    pub async fn checkout(&self, root: &Path, program: &Path) -> Result<OwnedMutexGuard<Slot>> {
        let key = Key::new(root, program)?;
        let mut entries = self.entries.lock().await;
        let slot = if let Some(index) = entries.iter().position(|entry| entry.key == key) {
            entries.remove(index).slot
        } else {
            if entries.len() >= MAX_SERVERS {
                let index = entries.iter().position(Entry::idle).ok_or_else(|| {
                    Error::Tool("All LSP servers are busy; retry or use find_references".into())
                })?;
                entries.remove(index);
            }
            if entries.is_empty() {
                self.start_reaper();
            }
            Arc::new(Mutex::new(Slot {
                server: None,
                last_used: Instant::now(),
                failures: 0,
            }))
        };
        entries.push(Entry {
            key: key.clone(),
            slot: slot.clone(),
        });
        drop(entries);
        let mut guard = slot.lock_owned().await;
        if Key::new(root, program)? != key {
            guard.server = None;
            return Err(Error::Validation(
                "LSP workspace changed while queued".into(),
            ));
        }
        if guard.expired() {
            guard.server = None;
            guard.failures = 0;
        }
        Ok(guard)
    }

    fn start_reaper(&self) {
        let entries = Arc::downgrade(&self.entries);
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_secs(30)).await;
                let Some(entries) = entries.upgrade() else {
                    break;
                };
                let mut entries = entries.lock().await;
                entries.retain(|entry| !entry.expired());
                if entries.is_empty() {
                    break;
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn serializes_matching_queries_without_blocking_other_projects_or_servers() {
        let pool = Pool::default();
        let first = tempfile::tempdir().unwrap();
        let second = tempfile::tempdir().unwrap();
        let program = Path::new("clangd");
        let active = pool.checkout(first.path(), program).await.unwrap();
        let mut waiting = Box::pin(pool.checkout(first.path(), program));
        assert!(futures::poll!(&mut waiting).is_pending());
        let other = pool.checkout(second.path(), program).await.unwrap();
        let rust = pool
            .checkout(first.path(), Path::new("rust-analyzer"))
            .await
            .unwrap();
        assert_eq!(pool.entries.lock().await.len(), 3);
        drop(active);
        let next = waiting.await.unwrap();
        assert!(!pool.entries.lock().await.iter().any(Entry::expired));
        drop((next, other, rust));
        assert!(pool.entries.lock().await.iter().all(Entry::expired));
    }

    #[tokio::test]
    async fn failures_survive_reaping_but_do_not_block_other_projects_or_future_probes() {
        let pool = Pool::default();
        let first = tempfile::tempdir().unwrap();
        let second = tempfile::tempdir().unwrap();
        let program = Path::new("pyright-langserver");
        pool.checkout(first.path(), program).await.unwrap().failed();
        assert!(!pool.entries.lock().await[0].expired());
        let mut slot = pool.checkout(first.path(), program).await.unwrap();
        assert!(!slot.cooling_down());
        slot.failed();
        drop(slot);
        assert!(!pool
            .checkout(second.path(), program)
            .await
            .unwrap()
            .cooling_down());
        assert!(!pool
            .checkout(first.path(), Path::new("clangd"))
            .await
            .unwrap()
            .cooling_down());
        let mut slot = pool.checkout(first.path(), program).await.unwrap();
        assert!(slot.cooling_down());
        slot.last_used -= FAILURE_WINDOW;
        drop(slot);
        let mut slot = pool.checkout(first.path(), program).await.unwrap();
        slot.failed();
        assert!(!slot.cooling_down());
    }

    #[tokio::test]
    async fn capacity_never_evicts_busy_servers() {
        let pool = Pool::default();
        let root = tempfile::tempdir().unwrap();
        let mut active = Vec::new();
        for index in 0..MAX_SERVERS {
            let program = format!("server-{index}");
            active.push(
                pool.checkout(root.path(), Path::new(&program))
                    .await
                    .unwrap(),
            );
        }
        assert!(pool.checkout(root.path(), Path::new("next")).await.is_err());
        active.pop();
        let _next = pool.checkout(root.path(), Path::new("next")).await.unwrap();
        assert_eq!(pool.entries.lock().await.len(), MAX_SERVERS);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn replaced_workspace_does_not_inherit_the_previous_server() {
        let pool = Pool::default();
        let parent = tempfile::tempdir().unwrap();
        let root = parent.path().join("project");
        std::fs::create_dir(&root).unwrap();
        let first = pool.checkout(&root, Path::new("clangd")).await.unwrap();
        let mut queued = Box::pin(pool.checkout(&root, Path::new("clangd")));
        assert!(futures::poll!(&mut queued).is_pending());
        std::fs::rename(&root, parent.path().join("old")).unwrap();
        std::fs::create_dir(&root).unwrap();
        let second = pool.checkout(&root, Path::new("clangd")).await.unwrap();
        assert_eq!(pool.entries.lock().await.len(), 2);
        drop((first, second));
        assert!(queued.await.is_err());
    }
}
