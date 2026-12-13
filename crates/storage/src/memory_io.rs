//! Local physical memory resources; extraction and recovery decisions stay in Agent.
use blockcell_core::{session_file_stem, Paths};
use blockcell_runtime_api::{file_memory::LegacyMemoryEditLocation, memory_io::*};
use std::{
    fs,
    io::{self, Write},
    path::PathBuf,
};

pub struct LocalMemoryIo {
    workspace_dir: PathBuf,
    config_dir: PathBuf,
}

impl LocalMemoryIo {
    pub fn new(workspace_dir: PathBuf, config_dir: PathBuf) -> Self {
        Self {
            workspace_dir,
            config_dir,
        }
    }
    pub fn from_paths(paths: &Paths) -> Self {
        Self::new(paths.base.clone(), paths.base.clone())
    }
    fn session_dir(&self, id: &str) -> PathBuf {
        self.workspace_dir
            .join("sessions")
            .join(session_file_stem(id))
    }
    fn summary(&self, id: &str) -> PathBuf {
        self.session_dir(id).join("memory.md")
    }
    fn extraction_path(&self, key: &ExtractionKey, journal: bool) -> io::Result<PathBuf> {
        let name = if journal {
            ".extraction_journal"
        } else {
            ".extraction_pending"
        };
        match key {
            ExtractionKey::Session(id) => Ok(self.session_dir(id).join(name)),
            ExtractionKey::Auto(kind)
                if !kind.is_empty()
                    && !kind.contains(['/', '\\'])
                    && kind != "."
                    && kind != ".." =>
            {
                Ok(self.config_dir.join(format!("{name}.{kind}")))
            }
            _ => Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid extraction resource name",
            )),
        }
    }
}

fn read_optional(path: &std::path::Path) -> io::Result<Option<String>> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}
fn remove_optional(path: &std::path::Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}
fn atomic_text(path: &std::path::Path, text: &[u8]) -> io::Result<()> {
    // Preserve the original Agent write helper and best-effort parent setup:
    // permissions, Windows backup recovery and reported write errors differ
    // from core's durable file-store replacement.
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    crate::checkpoint_write::atomic_write(path, text)
}

impl MemoryIoOps for LocalMemoryIo {
    fn is_process_alive(&self, pid: u32) -> bool {
        if pid == std::process::id() {
            return true;
        }
        #[cfg(unix)]
        {
            std::path::Path::new(&format!("/proc/{pid}")).exists()
        }
        #[cfg(not(unix))]
        {
            let _ = pid;
            false
        }
    }
    fn cursor_store(&self) -> blockcell_runtime_api::extraction_cursor::CursorStoreHandle {
        std::sync::Arc::new(crate::extraction_cursor::LocalCursorStore::new(
            &self.config_dir,
        ))
    }
    fn session_summary_exists(&self, id: &str) -> io::Result<bool> {
        self.summary(id).try_exists()
    }
    fn read_session_summary(&self, id: &str) -> io::Result<Option<String>> {
        read_optional(&self.summary(id))
    }
    fn ensure_session_summary(&self, id: &str, template: &str) -> io::Result<String> {
        let path = self.summary(id);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(file) => {
                drop(file);
                fs::write(&path, template)?;
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
        fs::read_to_string(path)
    }
    fn session_edit_location(&self, id: &str) -> blockcell_core::Result<LegacyMemoryEditLocation> {
        Ok(LegacyMemoryEditLocation {
            file: self.summary(id),
            directory: self.session_dir(id),
        })
    }
    fn write_session_summary(&self, id: &str, content: &str) -> io::Result<()> {
        fs::write(self.summary(id), content)
    }
    fn backup_session_summary(&self, id: &str, content: &str) -> io::Result<()> {
        fs::write(self.summary(id).with_extension("md.bak"), content)
    }
    fn read_session_template(&self) -> io::Result<Option<String>> {
        read_optional(&self.config_dir.join("session-memory/config/template.md"))
    }
    fn load_session_progress(&self, id: &str) -> io::Result<Option<SessionMemoryProgress>> {
        read_optional(&self.session_dir(id).join(".session_memory_state.json"))?
            .map(|text| {
                serde_json::from_str(&text)
                    .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
            })
            .transpose()
    }
    fn save_session_progress(&self, id: &str, progress: &SessionMemoryProgress) -> io::Result<()> {
        atomic_text(
            &self.session_dir(id).join(".session_memory_state.json"),
            &serde_json::to_vec_pretty(progress)?,
        )
    }
    fn claim_extraction(&self, key: &ExtractionKey, timestamp_ms: Option<u64>) -> io::Result<bool> {
        let path = self.extraction_path(key, false)?;
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)
        {
            Ok(mut file) => {
                if let Some(timestamp) = timestamp_ms {
                    let _ = write!(file, "{timestamp}");
                }
                Ok(true)
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Ok(false),
            Err(e) => Err(e),
        }
    }
    fn extraction_marker_exists(&self, key: &ExtractionKey) -> io::Result<bool> {
        self.extraction_path(key, false)?.try_exists()
    }
    fn extraction_marker(
        &self,
        key: &ExtractionKey,
    ) -> io::Result<Option<ExtractionMarkerSnapshot>> {
        let path = self.extraction_path(key, false)?;
        match fs::metadata(&path) {
            Ok(meta) => Ok(Some(ExtractionMarkerSnapshot {
                modified: meta.modified().ok(),
                timestamp_ms: fs::read_to_string(&path)
                    .ok()
                    .and_then(|s| s.trim().parse().ok()),
            })),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    }
    fn clear_extraction_marker(&self, key: &ExtractionKey) -> io::Result<()> {
        remove_optional(&self.extraction_path(key, false)?)
    }
    fn extraction_journal_exists(&self, key: &ExtractionKey) -> io::Result<bool> {
        self.extraction_path(key, true)?.try_exists()
    }
    fn read_extraction_journal(
        &self,
        key: &ExtractionKey,
    ) -> io::Result<Option<ExtractionJournal>> {
        // Old journals may omit task metadata. Owner/time observations must
        // remain usable even when unrelated optional fields are malformed.
        read_optional(&self.extraction_path(key, true)?)?
            .map(|text| {
                let value: serde_json::Value = serde_json::from_str(&text)
                    .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
                Ok(ExtractionJournal {
                    task_type: value
                        .get("task_type")
                        .and_then(|v| v.as_str())
                        .unwrap_or_default()
                        .to_owned(),
                    session_id: value
                        .get("session_id")
                        .and_then(|v| v.as_str())
                        .map(str::to_owned),
                    memory_type: value
                        .get("memory_type")
                        .and_then(|v| v.as_str())
                        .map(str::to_owned),
                    message_count: value
                        .get("message_count")
                        .and_then(|v| v.as_u64())
                        .unwrap_or_default() as usize,
                    started_at: value
                        .get("started_at")
                        .and_then(|v| v.as_str())
                        .unwrap_or_default()
                        .to_owned(),
                    owner_pid: value.get("owner_pid").and_then(|v| v.as_u64()),
                })
            })
            .transpose()
    }
    fn write_extraction_journal(
        &self,
        key: &ExtractionKey,
        journal: &ExtractionJournal,
    ) -> io::Result<()> {
        atomic_text(
            &self.extraction_path(key, true)?,
            &serde_json::to_vec_pretty(journal)?,
        )
    }
    fn clear_extraction_journal(&self, key: &ExtractionKey) -> io::Result<()> {
        remove_optional(&self.extraction_path(key, true)?)
    }
    fn list_auto_extraction_journals(&self) -> io::Result<Vec<ExtractionKey>> {
        Ok(fs::read_dir(&self.config_dir)?
            .flatten()
            .filter_map(|entry| {
                entry
                    .file_name()
                    .to_str()
                    .and_then(|name| name.strip_prefix(".extraction_journal."))
                    .map(|suffix| ExtractionKey::Auto(suffix.to_owned()))
            })
            .collect())
    }
    fn set_session_active(&self, id: &str, timestamp: Option<&str>) -> io::Result<()> {
        let path = self.session_dir(id).join(".active");
        if let Some(timestamp) = timestamp {
            fs::create_dir_all(self.session_dir(id))?;
            fs::write(path, timestamp)
        } else {
            remove_optional(&path)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Barrier};

    #[test]
    fn marker_claim_is_exclusive_across_independent_backend_handles() {
        let root = tempfile::tempdir().unwrap();
        let barrier = Arc::new(Barrier::new(8));
        let handles: Vec<_> = (0..8)
            .map(|_| {
                let barrier = barrier.clone();
                let base = root.path().to_path_buf();
                std::thread::spawn(move || {
                    let io = LocalMemoryIo::new(base.clone(), base);
                    barrier.wait();
                    io.claim_extraction(&ExtractionKey::Session("cli:claim".into()), Some(1234))
                        .unwrap()
                })
            })
            .collect();
        assert_eq!(
            handles
                .into_iter()
                .map(|handle| handle.join().unwrap())
                .filter(|claimed| *claimed)
                .count(),
            1
        );
        let io = LocalMemoryIo::new(root.path().to_path_buf(), root.path().to_path_buf());
        assert_eq!(
            io.extraction_marker(&ExtractionKey::Session("cli:claim".into()))
                .unwrap()
                .unwrap()
                .timestamp_ms,
            Some(1234)
        );
    }

    #[test]
    fn old_journal_owner_survives_missing_or_malformed_unrelated_metadata() {
        let root = tempfile::tempdir().unwrap();
        let io = LocalMemoryIo::new(root.path().to_path_buf(), root.path().to_path_buf());
        let key = ExtractionKey::Auto("old_type".into());
        fs::write(
            root.path().join(".extraction_journal.old_type"),
            format!(
                r#"{{"owner_pid":{},"message_count":"legacy","started_at":"bad-time"}}"#,
                std::process::id()
            ),
        )
        .unwrap();
        let journal = io.read_extraction_journal(&key).unwrap().unwrap();
        assert_eq!(journal.owner_pid, Some(std::process::id() as u64));
        assert_eq!(io.list_auto_extraction_journals().unwrap(), vec![key]);
        assert!(io
            .claim_extraction(&ExtractionKey::Auto("../outside".into()), None)
            .is_err());
        assert!(!root.path().join("outside").exists());
    }
}
