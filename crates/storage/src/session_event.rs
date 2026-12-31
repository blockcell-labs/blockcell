//! Append-only Session Event Log（Phase A：transcript 仍是主存储，runtime 额外产生 SessionEvent）。
//!
//! - 存储格式是带 `schema_version` 的 JSON envelope，事件类型使用稳定字符串名，
//!   不依赖 Rust enum 的内部表示；
//! - 每个会话一个 `session_events/<stem>.jsonl` 文件，`seq` 在文件锁内单调递增；
//! - 消费方（Ghost / Replay / Evaluation）通过 [`SessionEventReader`] 读取，
//!   未来可替换为 SQLite / 远程存储而不影响调用方。

use crate::file_lock::lock_exclusive;
use blockcell_core::{Paths, Result};
use chrono::{DateTime, Utc};
use serde_json::Value;
use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::path::Path;
use tracing::debug;

pub use blockcell_runtime_api::session_event::{
    NewSessionEvent, SessionEvent, SessionEventKind, SessionEventLog, SessionEventLogFactory,
    SessionEventLogHandle, SessionEventReader, SessionEventWriter, MAX_PAYLOAD_STRING_CHARS,
    SESSION_EVENT_RETENTION_DAYS, SESSION_EVENT_SCHEMA_VERSION,
};

/// 基于 JSONL 侧车文件的事件日志。
#[derive(Clone)]
pub struct JsonlSessionEventLog {
    paths: Paths,
}

impl JsonlSessionEventLog {
    pub fn new(paths: Paths) -> Self {
        Self { paths }
    }

    pub fn window(
        &self,
        session_id: &str,
        after: Option<u64>,
        before: Option<u64>,
        limit: usize,
    ) -> Result<Vec<SessionEvent>> {
        let path = self.paths.session_events_file(session_id);
        let file = match File::open(&path) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(error.into()),
        };
        let last = last_seq(&path)?;
        let end = before.map_or(last, |seq| last.min(seq.saturating_sub(1)));
        let cursor = after.unwrap_or_else(|| end.saturating_sub(limit as u64));
        if cursor >= end || limit == 0 {
            return Ok(Vec::new());
        }
        let mut high = file.metadata()?.len();
        let mut low = 0;
        let mut reader = BufReader::new(file);
        let mut line = Vec::new();
        while cursor > 0 && high - low > 32 * 1024 {
            let mid = low + (high - low) / 2;
            reader.seek(SeekFrom::Start(mid))?;
            reader.skip_until(b'\n')?;
            line.clear();
            reader.read_until(b'\n', &mut line)?;
            match serde_json::from_slice::<SessionEvent>(&line) {
                Ok(row) if row.seq <= cursor => low = reader.stream_position()?.min(high),
                Ok(_) => high = mid,
                Err(_) if line.is_empty() => high = mid,
                Err(_) => break,
            }
        }
        reader.seek(SeekFrom::Start(low))?;
        let mut rows = Vec::new();
        for line in reader.split(b'\n') {
            let Ok(event) = serde_json::from_slice::<SessionEvent>(&line?) else {
                continue;
            };
            if event.seq > end {
                break;
            }
            if event.seq > cursor && event.session_id == session_id {
                rows.push(event);
                if rows.len() == limit {
                    break;
                }
            }
        }
        Ok(rows)
    }

    /// 删除最后写入时间早于 `max_age` 的会话事件日志，返回删除的日志数。
    pub fn cleanup_older_than(&self, max_age: std::time::Duration) -> Result<usize> {
        let dir = self.paths.session_events_dir();
        let Ok(entries) = std::fs::read_dir(&dir) else {
            return Ok(0);
        };
        let Some(cutoff) = std::time::SystemTime::now().checked_sub(max_age) else {
            return Ok(0);
        };
        let mut removed = 0;
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|ext| ext.to_str()) != Some("jsonl") {
                continue;
            }
            let _lock = lock_exclusive(&path)?;
            // 持锁后重新检查，避免删除刚被追加写入的日志
            let expired = std::fs::metadata(&path)
                .and_then(|meta| meta.modified())
                .is_ok_and(|modified| modified < cutoff);
            if expired && std::fs::remove_file(&path).is_ok() {
                removed += 1;
            }
            // 锁文件保留：unlink 会破坏互斥（详见 file_lock::lock_path_for）。
        }
        Ok(removed)
    }
}

/// 一个会话事件日志的概要，用于列出可回放的会话。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionEventLogInfo {
    pub session_id: String,
    pub modified: DateTime<Utc>,
}

impl JsonlSessionEventLog {
    /// 列出所有会话事件日志，最近写入的在前。会话 id 取自日志首条事件。
    pub fn list_sessions(&self) -> Result<Vec<SessionEventLogInfo>> {
        let Ok(entries) = std::fs::read_dir(self.paths.session_events_dir()) else {
            return Ok(Vec::new());
        };
        let mut sessions = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|ext| ext.to_str()) != Some("jsonl") {
                continue;
            }
            let first_line = BufReader::new(File::open(&path)?)
                .lines()
                .map_while(std::result::Result::ok)
                .find(|line| !line.trim().is_empty());
            let Some(session_id) = first_line
                .and_then(|line| serde_json::from_str::<SessionEvent>(&line).ok())
                .map(|event| event.session_id)
            else {
                continue;
            };
            let modified = entry.metadata()?.modified()?.into();
            sessions.push(SessionEventLogInfo {
                session_id,
                modified,
            });
        }
        sessions.sort_by_key(|session| std::cmp::Reverse(session.modified));
        Ok(sessions)
    }
}

impl SessionEventWriter for JsonlSessionEventLog {
    fn append(&self, session_id: &str, event: NewSessionEvent) -> Result<SessionEvent> {
        let path = self.paths.session_events_file(session_id);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let _lock = lock_exclusive(&path)?;

        let record = SessionEvent {
            schema_version: SESSION_EVENT_SCHEMA_VERSION,
            seq: last_seq(&path)? + 1,
            session_id: session_id.to_string(),
            timestamp: Utc::now(),
            turn_id: event.turn_id,
            step: event.step,
            kind: event.kind,
            payload: truncate_payload(event.payload),
        };
        let mut file = OpenOptions::new().create(true).append(true).open(&path)?;
        writeln!(file, "{}", serde_json::to_string(&record)?)?;
        Ok(record)
    }
}

impl SessionEventReader for JsonlSessionEventLog {
    fn read(&self, session_id: &str) -> Result<Vec<SessionEvent>> {
        let path = self.paths.session_events_file(session_id);
        if !path.exists() {
            return Ok(Vec::new());
        }
        let mut events = Vec::new();
        for line in BufReader::new(File::open(&path)?).lines() {
            let line = line?;
            if line.trim().is_empty() {
                continue;
            }
            match serde_json::from_str::<SessionEvent>(&line) {
                Ok(event) => events.push(event),
                Err(error) => debug!(error = %error, "Skipping unreadable session event line"),
            }
        }
        Ok(events)
    }
}

impl SessionEventLog for JsonlSessionEventLog {
    fn cleanup_older_than(&self, max_age: std::time::Duration) -> Result<usize> {
        JsonlSessionEventLog::cleanup_older_than(self, max_age)
    }
}

/// 读取文件最后一条完整事件的 seq；只读取文件尾部，避免每次追加都扫描全量日志。
fn last_seq(path: &Path) -> Result<u64> {
    const TAIL_BYTES: u64 = 256 * 1024;
    let Ok(mut file) = File::open(path) else {
        return Ok(0);
    };
    let len = file.metadata()?.len();
    let start = len.saturating_sub(TAIL_BYTES);
    file.seek(SeekFrom::Start(start))?;
    let mut tail = Vec::new();
    file.read_to_end(&mut tail)?;
    let text = String::from_utf8_lossy(&tail);
    let lines: Vec<&str> = text.lines().collect();
    // 从尾部截断读取时第一行可能不完整，解析失败即跳过
    for line in lines.iter().rev() {
        if let Some(seq) = serde_json::from_str::<Value>(line)
            .ok()
            .and_then(|value| value.get("seq").and_then(Value::as_u64))
        {
            return Ok(seq);
        }
    }
    if start == 0 {
        return Ok(0);
    }
    // 极端情况下尾部窗口内没有完整行：回退到全量扫描
    let mut last = 0;
    for line in BufReader::new(File::open(path)?).lines() {
        if let Some(seq) = serde_json::from_str::<Value>(&line?)
            .ok()
            .and_then(|value| value.get("seq").and_then(Value::as_u64))
        {
            last = seq;
        }
    }
    Ok(last)
}

fn truncate_payload(value: Value) -> Value {
    match value {
        Value::String(text) if text.chars().count() > MAX_PAYLOAD_STRING_CHARS => {
            let total = text.chars().count();
            let kept: String = text.chars().take(MAX_PAYLOAD_STRING_CHARS).collect();
            Value::String(format!(
                "{kept}...<truncated {} chars>",
                total - MAX_PAYLOAD_STRING_CHARS
            ))
        }
        Value::Array(items) => Value::Array(items.into_iter().map(truncate_payload).collect()),
        Value::Object(map) => Value::Object(
            map.into_iter()
                .map(|(key, value)| (key, truncate_payload(value)))
                .collect(),
        ),
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::file_lock::lock_path_for;
    use serde_json::json;

    fn log() -> (tempfile::TempDir, JsonlSessionEventLog) {
        let dir = tempfile::tempdir().expect("tempdir");
        let paths = Paths::with_base(dir.path().to_path_buf());
        (dir, JsonlSessionEventLog::new(paths))
    }

    fn event(kind: SessionEventKind, payload: Value) -> NewSessionEvent {
        NewSessionEvent {
            turn_id: Some("t1".into()),
            step: None,
            kind,
            payload,
        }
    }

    #[test]
    fn trajectory_window_seeks_to_sequence_without_losing_boundaries() {
        let (_dir, log) = log();
        let key = "ws:window";
        assert!(log.window(key, None, None, 2).unwrap().is_empty());
        for index in 1..=12 {
            log.append(
                key,
                event(
                    SessionEventKind::StepStart,
                    json!({"value":"测".repeat(index * 470)}),
                ),
            )
            .unwrap();
            if index == 6 {
                writeln!(
                    OpenOptions::new()
                        .append(true)
                        .open(log.paths.session_events_file(key))
                        .unwrap(),
                    "bad row"
                )
                .unwrap();
            }
        }
        let page = |after, before, limit| {
            log.window(key, after, before, limit)
                .unwrap()
                .into_iter()
                .map(|row| row.seq)
                .collect::<Vec<_>>()
        };
        assert_eq!(page(None, None, 3), [10, 11, 12]);
        assert_eq!(page(None, Some(10), 4), [6, 7, 8, 9]);
        assert_eq!(page(Some(5), None, 2), [6, 7]);
        assert_eq!(page(None, Some(2), 5), [1]);
        assert!(page(Some(12), None, 1).is_empty());
        for seq in 1..=12 {
            assert_eq!(page(Some(seq - 1), None, 1), [seq]);
        }
    }

    #[test]
    fn list_sessions_reports_original_session_ids_newest_first() {
        let (_dir, log) = log();
        assert!(log.list_sessions().unwrap().is_empty());
        log.append("ws:chat/1", event(SessionEventKind::TurnStart, json!({})))
            .unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        log.append("cli:default", event(SessionEventKind::TurnStart, json!({})))
            .unwrap();

        let ids: Vec<String> = log
            .list_sessions()
            .unwrap()
            .into_iter()
            .map(|info| info.session_id)
            .collect();
        assert_eq!(ids, vec!["cli:default", "ws:chat/1"]);
    }

    #[test]
    fn appends_with_monotonic_seq_and_reads_back() {
        let (_dir, log) = log();
        let first = log
            .append("cli:a", event(SessionEventKind::TurnStart, json!({})))
            .unwrap();
        let second = log
            .append(
                "cli:a",
                event(SessionEventKind::UserMessage, json!({"content": "hi"})),
            )
            .unwrap();
        log.append("cli:b", event(SessionEventKind::TurnStart, json!({})))
            .unwrap();

        assert_eq!((first.seq, second.seq), (1, 2));
        let events = log.read("cli:a").unwrap();
        assert_eq!(events.len(), 2);
        assert_eq!(events[1].kind, SessionEventKind::UserMessage);
        assert_eq!(events[1].schema_version, SESSION_EVENT_SCHEMA_VERSION);
        assert_eq!(log.read_since("cli:a", 1).unwrap(), vec![events[1].clone()]);
        assert_eq!(log.read("cli:b").unwrap()[0].seq, 1);
    }

    #[test]
    fn combined_runtime_port_preserves_jsonl_types_and_retention() {
        let (_dir, concrete) = log();
        let path = concrete.paths.session_events_file("cli:port");
        let log: SessionEventLogHandle = std::sync::Arc::new(concrete);
        let event: blockcell_runtime_api::session_event::NewSessionEvent =
            event(SessionEventKind::UserMessage, json!({"content":"port"}));
        let record: SessionEvent = log.append("cli:port", event).unwrap();
        assert_eq!(record.seq, 1);
        assert_eq!(log.read_since("cli:port", 0).unwrap(), vec![record]);
        let stale = std::time::SystemTime::now() - std::time::Duration::from_secs(40 * 86_400);
        File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(stale)
            .unwrap();
        assert_eq!(
            log.cleanup_older_than(std::time::Duration::from_secs(30 * 86_400))
                .unwrap(),
            1
        );
        assert!(!path.exists());
        assert!(lock_path_for(&path).exists());
    }

    #[test]
    fn stores_stable_kind_names_and_truncates_large_strings() {
        let (dir, log) = log();
        let big = "x".repeat(MAX_PAYLOAD_STRING_CHARS + 10);
        log.append(
            "cli:a",
            event(SessionEventKind::ToolResult, json!({"result": big})),
        )
        .unwrap();

        let raw = std::fs::read_to_string(
            Paths::with_base(dir.path().to_path_buf()).session_events_file("cli:a"),
        )
        .unwrap();
        assert!(raw.contains("\"kind\":\"tool/result\""));
        assert!(raw.contains("<truncated 10 chars>"));
    }

    #[test]
    fn cleanup_removes_only_expired_logs() {
        let (_dir, log) = log();
        log.append("cli:old", event(SessionEventKind::TurnStart, json!({})))
            .unwrap();
        log.append("cli:new", event(SessionEventKind::TurnStart, json!({})))
            .unwrap();
        let old_path = log.paths.session_events_file("cli:old");
        let stale = std::time::SystemTime::now() - std::time::Duration::from_secs(40 * 86_400);
        File::options()
            .write(true)
            .open(&old_path)
            .unwrap()
            .set_modified(stale)
            .unwrap();

        let removed = log
            .cleanup_older_than(std::time::Duration::from_secs(
                SESSION_EVENT_RETENTION_DAYS * 86_400,
            ))
            .unwrap();

        assert_eq!(removed, 1);
        assert!(!old_path.exists());
        // 锁文件是长期存在的同步锚点，清理时保留（见 file_lock::lock_path_for）
        assert!(lock_path_for(&old_path).exists());
        assert_eq!(log.read("cli:new").unwrap().len(), 1);
    }

    #[test]
    fn seq_continues_after_large_tail() {
        let (_dir, log) = log();
        for _ in 0..40 {
            log.append(
                "cli:a",
                event(
                    SessionEventKind::ToolResult,
                    json!({"result": "y".repeat(MAX_PAYLOAD_STRING_CHARS)}),
                ),
            )
            .unwrap();
        }
        let next = log
            .append("cli:a", event(SessionEventKind::TurnEnd, json!({})))
            .unwrap();
        assert_eq!(next.seq, 41);
    }
}
