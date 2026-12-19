use super::*;

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunRecord {
    pub id: String,
    pub job_id: String,
    pub manual: bool,
    #[serde(default)]
    pub retry_number: u8,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_retry_at_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scheduled_at_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<String>,
    pub started_at_ms: i64,
    pub duration_ms: u64,
    pub status: JobStatus,
    pub error: Option<String>,
}

fn read(paths: &Paths) -> Result<Vec<RunRecord>> {
    match std::fs::read(paths.cron_dir().join("runs.json")) {
        Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => Err(error.into()),
    }
}

impl CronService {
    pub async fn history(&self) -> Result<Vec<RunRecord>> {
        let paths = self.paths.clone();
        crate::blocking::run_blocking(move || read(&paths)).await
    }
}

pub(super) fn append(paths: &Paths, record: RunRecord) -> Result<()> {
    let dir = paths.cron_dir();
    let _lock = ExclusiveFileLock::acquire(&dir.join("runs.json.lock"))?;
    let mut records = read(paths)?;
    records.insert(0, record);
    records.truncate(200);
    atomic_write(&dir.join("runs.json"), &serde_json::to_vec(&records)?)?;
    Ok(())
}
