//! Local JSON persistence; merging, acknowledgement and flush policy stay in Agent.
use blockcell_core::system_event::SummaryItem;
use blockcell_runtime_api::summary_queue::SummaryQueuePersistenceOps;
use std::io;
use std::path::PathBuf;

pub struct JsonSummaryQueuePersistence {
    path: PathBuf,
}

impl JsonSummaryQueuePersistence {
    /// Construction is lazy. Loading is explicit and reports corrupt/unreadable data.
    pub fn new(path: PathBuf) -> Self {
        Self { path }
    }
}

impl SummaryQueuePersistenceOps for JsonSummaryQueuePersistence {
    fn load(&self) -> io::Result<Vec<SummaryItem>> {
        let content = match std::fs::read(&self.path) {
            Ok(content) => content,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(error),
        };
        serde_json::from_slice(&content)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
    }

    fn save(&self, items: &[SummaryItem]) -> io::Result<()> {
        let bytes = serde_json::to_vec_pretty(items).map_err(io::Error::other)?;
        blockcell_core::file_store::atomic_write(&self.path, &bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_queue_is_empty_but_corrupt_or_unreadable_is_an_error() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("queue.json");
        let backend = JsonSummaryQueuePersistence::new(path.clone());
        assert!(backend.load().unwrap().is_empty());
        std::fs::write(&path, "not-json").unwrap();
        assert_eq!(
            backend.load().unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        std::fs::remove_file(&path).unwrap();
        std::fs::create_dir(&path).unwrap();
        assert!(backend.load().is_err());
    }

    #[test]
    fn empty_queue_roundtrips_and_save_errors_are_not_silently_discarded() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("selected/queue.json");
        let backend = JsonSummaryQueuePersistence::new(path.clone());
        backend.save(&[]).unwrap();
        assert!(JsonSummaryQueuePersistence::new(path)
            .load()
            .unwrap()
            .is_empty());
        let blocked = temp.path().join("blocked");
        std::fs::write(&blocked, "not a directory").unwrap();
        assert!(JsonSummaryQueuePersistence::new(blocked.join("queue.json"))
            .save(&[])
            .is_err());
    }
}
