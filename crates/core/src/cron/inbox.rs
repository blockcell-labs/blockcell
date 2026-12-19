use crate::file_store::{atomic_write, ExclusiveFileLock};
use crate::{Paths, Result};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

const LIMIT: usize = 100;

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Reminder {
    pub id: String,
    pub job_id: String,
    pub name: String,
    pub message: String,
    pub created_at_ms: i64,
    pub unread: bool,
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Inbox {
    pub revision: String,
    pub items: Vec<Reminder>,
}

pub fn read(paths: &Paths) -> Result<Inbox> {
    match std::fs::read(paths.cron_dir().join("inbox.json")) {
        Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Inbox::default()),
        Err(error) => Err(error.into()),
    }
}

fn update(paths: &Paths, change: impl FnOnce(&mut Vec<Reminder>) -> bool) -> Result<Inbox> {
    let dir = paths.cron_dir();
    let _lock = ExclusiveFileLock::acquire(&dir.join("inbox.json.lock"))?;
    let mut inbox = read(paths)?;
    if change(&mut inbox.items) {
        inbox.revision = Uuid::new_v4().to_string();
        atomic_write(&dir.join("inbox.json"), &serde_json::to_vec(&inbox)?)?;
    }
    Ok(inbox)
}

pub fn deliver(paths: &Paths, job_id: String, name: String, message: String) -> Result<()> {
    let reminder = Reminder {
        id: Uuid::new_v4().to_string(),
        job_id,
        name,
        message,
        created_at_ms: chrono::Utc::now().timestamp_millis(),
        unread: true,
    };
    update(paths, |items| {
        items.insert(0, reminder);
        items.truncate(LIMIT);
        true
    })?;
    Ok(())
}

pub fn mark_read(paths: &Paths, ids: &[String]) -> Result<Inbox> {
    update(paths, |items| {
        let mut changed = false;
        for item in items {
            if item.unread && ids.contains(&item.id) {
                item.unread = false;
                changed = true;
            }
        }
        changed
    })
}
