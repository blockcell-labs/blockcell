//! Atomic task JSON records. Recovery state transitions are Agent policy.
use blockcell_runtime_api::task_record::{
    TaskInfo, TaskRecord, TaskRecordIter, TaskRecordStoreOps,
};
use std::{
    fs, io,
    path::{Path, PathBuf},
};

pub struct LocalTaskRecordStore {
    directory: PathBuf,
}

impl LocalTaskRecordStore {
    pub fn new(workspace_dir: &Path) -> Self {
        Self {
            directory: workspace_dir.join(".blockcell/tasks"),
        }
    }
    pub fn from_paths(paths: &blockcell_core::Paths) -> Self {
        Self::new(&paths.workspace())
    }
    fn record_path(&self, id: &str) -> io::Result<PathBuf> {
        if id.is_empty() || id.contains(['/', '\\']) || id == "." || id == ".." {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid task record id",
            ));
        }
        Ok(self.directory.join(format!("{id}.json")))
    }
}

impl TaskRecordStoreOps for LocalTaskRecordStore {
    fn save(&self, task: &TaskInfo) -> io::Result<()> {
        let path = self.record_path(&task.id)?;
        fs::create_dir_all(&self.directory)?;
        crate::checkpoint_write::atomic_write(&path, &serde_json::to_vec_pretty(task)?)
    }
    fn list(&self) -> io::Result<TaskRecordIter> {
        let entries = match fs::read_dir(&self.directory) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Ok(Box::new(std::iter::empty()))
            }
            Err(error) => return Err(error),
        };
        Ok(Box::new(entries.filter_map(|entry| {
            let entry = match entry { Ok(entry) => entry, Err(error) => return Some(Err(error)) };
            let path = entry.path();
            if path.extension().is_none_or(|extension| extension != "json") { return None; }
            match fs::read_to_string(&path).and_then(|text|serde_json::from_str::<TaskInfo>(&text).map_err(|error|io::Error::new(io::ErrorKind::InvalidData,error))) {
                Ok(task) => {
                    path.file_stem().and_then(|id| id.to_str()).map(|record_id|Ok(TaskRecord { record_id: record_id.to_owned(), task }))
                },
                Err(error) => { tracing::warn!(%error, path = %path.display(), "Skipping invalid persisted task"); None },
            }
        })))
    }
    fn remove(&self, task_id: &str) -> io::Result<()> {
        match fs::remove_file(self.record_path(task_id)?) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            result => result,
        }
    }
}
