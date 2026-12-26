use crate::file_lock::{lock_exclusive, lock_shared, write_atomically};
use blockcell_core::types::ChatMessage;
use blockcell_core::{session_file_stem, Paths, Result};
use blockcell_runtime_api::session::TurnHistory;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, BufWriter, Write};
use std::sync::atomic::{AtomicU64, Ordering};
use tracing::debug;

mod checkpoint;
mod pages;
use checkpoint::Checkpoint;
pub use pages::SessionPage;

static SESSION_WRITE_COUNTER: AtomicU64 = AtomicU64::new(0);

fn session_temp_path(path: &std::path::Path) -> std::path::PathBuf {
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("session.jsonl");
    let counter = SESSION_WRITE_COUNTER.fetch_add(1, Ordering::Relaxed);
    path.with_file_name(format!(
        ".{file_name}.tmp.{}.{}",
        std::process::id(),
        counter
    ))
}

#[cfg(windows)]
fn replace_session_file(
    temp_path: &std::path::Path,
    path: &std::path::Path,
) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{
        MoveFileExW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH,
    };

    let temp_wide: Vec<u16> = temp_path.as_os_str().encode_wide().chain(Some(0)).collect();
    let path_wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    let replaced = unsafe {
        MoveFileExW(
            temp_wide.as_ptr(),
            path_wide.as_ptr(),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    };
    if replaced == 0 {
        Err(std::io::Error::last_os_error())
    } else {
        Ok(())
    }
}

#[cfg(not(windows))]
fn replace_session_file(
    temp_path: &std::path::Path,
    path: &std::path::Path,
) -> std::io::Result<()> {
    std::fs::rename(temp_path, path)
}

fn write_session_bytes_atomically(path: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    write_stream(path, |writer| writer.write_all(bytes))
}

fn write_stream(
    path: &std::path::Path,
    write: impl FnOnce(&mut BufWriter<File>) -> std::io::Result<()>,
) -> std::io::Result<()> {
    let temp_path = session_temp_path(path);
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let file = options.open(&temp_path)?;
    let result = (|| {
        if let Ok(metadata) = std::fs::metadata(path) {
            std::fs::set_permissions(&temp_path, metadata.permissions())?;
        }

        let mut writer = BufWriter::new(file);
        write(&mut writer)?;
        writer.flush()?;
        writer.get_ref().sync_all()?;
        drop(writer);

        replace_session_file(&temp_path, path)?;

        #[cfg(unix)]
        if let Some(parent) = path.parent() {
            std::fs::File::open(parent)?.sync_all()?;
        }

        Ok(())
    })();

    if result.is_err() {
        let _ = std::fs::remove_file(&temp_path);
    }
    result
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "_type")]
enum SessionLine {
    #[serde(rename = "metadata")]
    Metadata {
        #[serde(default)]
        checkpoints: bool,
        created_at: String,
        updated_at: String,
        #[serde(default)]
        metadata: serde_json::Value,
    },
    #[serde(untagged)]
    Message(ChatMessage),
}

#[derive(Serialize, Deserialize)]
struct AppendState {
    #[serde(default)]
    checkpoint: Option<Checkpoint>,
    stamp: blockcell_jsonl::index::Stamp,
    count: Option<usize>,
    created_at: String,
    updated_at: String,
}

fn save_stats(
    path: &std::path::Path,
    created_at: &str,
    updated_at: &str,
    count: Option<usize>,
    checkpoint: Option<Checkpoint>,
) -> Result<()> {
    let stamp = blockcell_jsonl::index::Stamp::read(&mut File::open(path)?)?;
    let state = AppendState {
        checkpoint,
        stamp,
        count,
        created_at: created_at.into(),
        updated_at: updated_at.into(),
    };
    write_session_bytes_atomically(&path.with_extension("meta"), &serde_json::to_vec(&state)?)?;
    Ok(())
}

fn stats(path: &std::path::Path, file: &mut File) -> Option<AppendState> {
    let state: AppendState =
        serde_json::from_reader(File::open(path.with_extension("meta")).ok()?).ok()?;
    (state.stamp == blockcell_jsonl::index::Stamp::read(file).ok()?).then_some(state)
}

fn apply_draft(path: &std::path::Path, metadata: &mut Value) -> Result<()> {
    let Some(pending) = metadata
        .get_mut("pending_reply")
        .filter(|row| row.is_object())
    else {
        return Ok(());
    };
    let bytes = match std::fs::read(path.with_extension("draft")) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.into()),
    };
    let draft: Value = match serde_json::from_slice(&bytes) {
        Ok(draft) => draft,
        Err(error) => {
            tracing::warn!(%error, "Ignoring malformed reply draft; using saved session");
            return Ok(());
        }
    };
    if draft["turn_id"] == pending["turn_id"]
        && draft["after_id"] == pending["after_id"]
        && draft["text"].is_string()
    {
        pending["text"] = draft["text"].clone();
    }
    Ok(())
}

pub struct SessionStore {
    paths: Paths,
}

impl SessionStore {
    pub fn new(paths: Paths) -> Self {
        Self { paths }
    }

    pub fn list_session_keys(&self) -> Result<Vec<String>> {
        let entries = match std::fs::read_dir(self.paths.sessions_dir()) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(error.into()),
        };
        let mut keys = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|value| value.to_str()) != Some("jsonl") {
                continue;
            }
            let Some(stem) = path.file_stem().and_then(|value| value.to_str()) else {
                continue;
            };
            let id = blockcell_core::session_id_from_file_stem(stem);
            if let Ok(key) = blockcell_core::resolve_session_key_from_id(&id, [stem]) {
                keys.push(key);
            }
        }
        keys.sort();
        keys.dedup();
        Ok(keys)
    }

    pub fn load(&self, session_key: &str) -> Result<Vec<ChatMessage>> {
        self.load_snapshot(session_key)
            .map(|(messages, _)| messages)
    }

    pub fn load_snapshot(&self, session_key: &str) -> Result<(Vec<ChatMessage>, Value)> {
        let path = self.read_path(session_key);

        if !path.exists() {
            return Ok((Vec::new(), serde_json::json!({})));
        }

        let _lock = lock_shared(&path)?;
        self.read_snapshot(&path, File::open(&path)?)
    }

    fn read_snapshot(
        &self,
        path: &std::path::Path,
        file: File,
    ) -> Result<(Vec<ChatMessage>, Value)> {
        let reader = BufReader::new(file);
        let mut messages = Vec::new();
        let mut metadata = serde_json::json!({});

        for line in reader.lines() {
            let line = line?;
            if line.trim().is_empty() {
                continue;
            }

            match serde_json::from_str::<SessionLine>(&line) {
                Ok(SessionLine::Message(msg)) => {
                    messages.push(msg);
                }
                Ok(SessionLine::Metadata {
                    metadata: value, ..
                }) => metadata = value,
                Err(e) => {
                    debug!(error = %e, "Failed to parse session line, skipping");
                }
            }
        }

        apply_draft(path, &mut metadata)?;
        Ok((messages, metadata))
    }

    /// 读取 session 文件外层的时间戳（created_at, updated_at）
    ///
    /// 与 load_metadata() 不同，此方法返回的是 metadata 行外层的 created_at 和 updated_at，
    /// 而非 metadata 子对象内部的内容。Layer 2 时间触发轻量压缩需要 updated_at 来判断
    /// 会话是否长时间未更新。
    pub fn load_timestamps(&self, session_key: &str) -> Result<(Option<String>, Option<String>)> {
        let path = self.read_path(session_key);

        if !path.exists() {
            return Ok((None, None));
        }

        let mut file = File::open(&path)?;
        let state = stats(&path, &mut file);
        if let Some(state) = state.filter(|state| !state.created_at.is_empty()) {
            return Ok((Some(state.created_at), Some(state.updated_at)));
        }
        match checkpoint::recover_metadata(&mut file) {
            Ok(SessionLine::Metadata {
                created_at,
                updated_at,
                ..
            }) => Ok((Some(created_at), Some(updated_at))),
            _ => Ok((None, None)),
        }
    }

    pub fn load_metadata(&self, session_key: &str) -> Result<Value> {
        let path = self.read_path(session_key);

        if !path.exists() {
            return Ok(Value::Object(serde_json::Map::new()));
        }

        let mut metadata = self
            .read_metadata_line(&path)
            .map(|(_, metadata)| metadata)
            .unwrap_or_else(|| Value::Object(serde_json::Map::new()));
        apply_draft(&path, &mut metadata)?;
        Ok(metadata)
    }

    pub fn save(&self, session_key: &str, messages: &[ChatMessage]) -> Result<()> {
        let path = self.paths.session_file(session_key);

        // Ensure directory exists
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let _lock = lock_exclusive(&path)?;

        let now = chrono::Utc::now().to_rfc3339();

        // 保留原始 created_at：若文件已存在则从第一行读取，否则使用当前时间
        let (created_at, mut metadata) = if path.exists() {
            self.read_metadata_line(&path)
                .unwrap_or_else(|| (now.clone(), Value::Object(serde_json::Map::new())))
        } else {
            (now.clone(), Value::Object(serde_json::Map::new()))
        };

        apply_draft(&path, &mut metadata)?;
        self.write_session_file(&path, &created_at, &now, messages, &metadata)
    }

    pub fn save_with_metadata(
        &self,
        session_key: &str,
        messages: &[ChatMessage],
        metadata: &Value,
    ) -> Result<()> {
        self.save_history(session_key, messages, metadata, None)
    }

    fn save_history(
        &self,
        session_key: &str,
        messages: &[ChatMessage],
        metadata: &Value,
        snapshot: Option<&checkpoint::Prefix>,
    ) -> Result<()> {
        let path = self.paths.session_file(session_key);

        if let Some(parent) = path.parent().filter(|p| !p.exists()) {
            std::fs::create_dir_all(parent)?;
        }
        let _lock = lock_exclusive(&path)?;

        // 合并回合期间并发 append 的磁盘条目（如子代理结果投递）：
        // 内存快照整体覆盖会丢更新。以消息 id 定位"内存历史最后一条仍存在于
        // 磁盘的条目"（锚点），仅合并锚点**之后**、且未出现在新历史中的磁盘
        // 条目——锚点之前被压缩/删除的前缀不复活；无公共锚点（整体重写）时
        // 不合并，避免整段历史复活。与 append 共用同一把文件锁，读-改-写原子完成。
        if path.exists() && checkpoint::try_append(&path, messages, metadata, snapshot)? {
            return Ok(());
        }
        let mut suffix = Vec::new();
        if path.exists() && !messages.is_empty() {
            let incoming: std::collections::HashMap<&str, usize> = messages
                .iter()
                .enumerate()
                .filter_map(|(index, row)| Some((row.id.as_deref()?, index)))
                .collect();
            let mut file = File::open(&path)?;
            let size = file.metadata()?.len();
            let mut anchor = None;
            blockcell_jsonl::scan(&mut file, 0..size, |_, line| {
                let Ok(row) = serde_json::from_slice::<ChatMessage>(line) else {
                    return Ok(());
                };
                let Some(id) = row.id.as_deref() else {
                    return Ok(());
                };
                if let Some(&position) = incoming.get(id) {
                    if anchor.is_none_or(|last| last <= position) {
                        anchor = Some(position);
                        suffix.clear();
                    }
                } else if anchor.is_some() {
                    suffix.push(row);
                }
                Ok(())
            })?;
        }

        let now = chrono::Utc::now().to_rfc3339();
        let created_at = if path.exists() {
            self.read_created_at(&path).unwrap_or_else(|| now.clone())
        } else {
            now.clone()
        };

        self.write_session_rows(
            &path,
            &created_at,
            &now,
            messages.iter().chain(&suffix),
            metadata,
        )
    }

    /// 从 session 文件第一行读取 created_at 字段。
    fn read_created_at(&self, path: &std::path::Path) -> Option<String> {
        self.read_metadata_line(path)
            .map(|(created_at, _)| created_at)
    }

    fn read_metadata_line(&self, path: &std::path::Path) -> Option<(String, Value)> {
        let line = checkpoint::latest(path).ok()?;
        match line {
            SessionLine::Metadata {
                created_at,
                metadata,
                ..
            } => Some((created_at, metadata)),
            _ => None,
        }
    }

    fn read_path(&self, session_key: &str) -> std::path::PathBuf {
        // Legacy sanitization is lossy: ws:a_b and ws:a:b can share that
        // filename. Without an independently verified original key, neither a
        // missing current file nor a clear operation establishes ownership.
        // Leave ambiguous legacy files intact for an explicit backed-up copy
        // into the intended key's current path. Canonical legacy-compatible
        // keys such as ws:default:123 already use their original current path.
        self.paths.session_file(session_key)
    }

    pub fn append(&self, session_key: &str, message: &ChatMessage) -> Result<()> {
        let path = self.paths.session_file(session_key);

        // Ensure directory exists
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let _lock = lock_exclusive(&path)?;

        let now = chrono::Utc::now().to_rfc3339();
        if !path.exists() || path.metadata()?.len() == 0 {
            return self.write_session_file(
                &path,
                &now,
                &now,
                std::slice::from_ref(message),
                &serde_json::json!({}),
            );
        }
        let mut file = OpenOptions::new().read(true).append(true).open(&path)?;
        let mut reader = BufReader::new(&file);
        let mut header = String::new();
        reader.read_line(&mut header)?;
        let header = serde_json::from_str::<Value>(&header).unwrap_or_default();
        let created_at = header["created_at"].as_str().unwrap_or_default().to_owned();
        let mut bytes = serde_json::to_vec(message)?;
        bytes.push(b'\n');
        if bytes.len() > blockcell_jsonl::MAX_LINE {
            return Err(std::io::Error::new(
                std::io::ErrorKind::FileTooLarge,
                "session record too large",
            )
            .into());
        }
        let previous = pages::existing(&path, &mut file).ok();
        let state = stats(&path, &mut file);
        let count = previous
            .as_ref()
            .map(|index| index.header.extra[0] as usize)
            .or_else(|| state.as_ref()?.count);
        let mut checkpoint = state.and_then(|state| state.checkpoint);
        if let Some(checkpoint) = &mut checkpoint {
            checkpoint.push(message)?;
        }
        let current_metadata = if previous.is_some() && header["checkpoints"] == true {
            self.read_metadata_line(&path).map(|(_, metadata)| metadata)
        } else {
            None
        };
        blockcell_jsonl::append_bytes(&mut file, &bytes)?;
        if let Err(error) = save_stats(
            &path,
            &created_at,
            &now,
            count.and_then(|number| number.checked_add(1)),
            checkpoint,
        ) {
            tracing::warn!(%error,"Message committed, timestamp update failed");
        }
        if let Some(index) = previous {
            if let Err(error) = pages::extend(
                &path,
                &mut file,
                index,
                message,
                bytes.len() as u64,
                current_metadata.as_ref().unwrap_or(&header["metadata"]),
            ) {
                debug!(%error,"Session index will be rebuilt on demand");
            }
        }
        Ok(())
    }

    fn write_session_file(
        &self,
        path: &std::path::Path,
        created_at: &str,
        updated_at: &str,
        messages: &[ChatMessage],
        metadata: &Value,
    ) -> Result<()> {
        self.write_session_rows(path, created_at, updated_at, messages.iter(), metadata)
    }

    fn write_session_rows<'row>(
        &self,
        path: &std::path::Path,
        created_at: &str,
        updated_at: &str,
        messages: impl Iterator<Item = &'row ChatMessage>,
        metadata: &Value,
    ) -> Result<()> {
        let mut count = 0;
        let mut checkpoint = Checkpoint::default();
        let metadata_line = SessionLine::Metadata {
            checkpoints: true,
            created_at: created_at.to_string(),
            updated_at: updated_at.to_string(),
            metadata: metadata.clone(),
        };
        write_stream(path, |writer| {
            let mut line = Vec::new();
            let mut write_line = |line: &mut Vec<u8>| -> std::io::Result<()> {
                line.push(b'\n');
                if line.len() > blockcell_jsonl::MAX_LINE {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::FileTooLarge,
                        "session record too large",
                    ));
                }
                writer.write_all(line)?;
                line.clear();
                Ok(())
            };
            serde_json::to_writer(&mut line, &metadata_line)?;
            write_line(&mut line)?;
            for msg in messages {
                count += 1;
                checkpoint.push(msg)?;
                serde_json::to_writer(&mut line, msg)?;
                write_line(&mut line)?;
            }
            Ok(())
        })?;
        for extension in ["draft", "turns.idx", "outline"] {
            let _ = std::fs::remove_file(path.with_extension(extension));
        }
        if let Err(error) = save_stats(path, created_at, updated_at, Some(count), Some(checkpoint))
        {
            debug!(%error,"Cannot cache session statistics");
        }
        Ok(())
    }

    /// Clear session history by deleting the session file.
    /// Returns true if the file existed and was deleted, false if it didn't exist.
    /// 同时删除关联的 sidecar marker 文件（如 .dream_counted），保持生命周期一致。
    pub fn clear(&self, session_key: &str) -> Result<bool> {
        let path = self.paths.session_file(session_key);
        let _lock = lock_exclusive(&path)?;
        // 持事件日志自身的锁删除，避免与并发追加交错。
        // 不删除锁文件：锁文件是长期存在的同步锚点，unlink 会让新的加锁者创建新 inode
        // 并立即获得锁，从而绕过仍持有旧 inode 的调用方，破坏互斥
        // （详见 file_lock::lock_path_for 的说明）。
        let events_path = self.paths.session_events_file(session_key);
        let _events_lock = lock_exclusive(&events_path)?;
        let remove = |target: &std::path::Path| match std::fs::remove_file(target) {
            Ok(()) => Ok(true),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(error),
        };
        remove(&events_path)?;
        remove(&path.with_extension("dream_counted"))?;
        for extension in ["meta", "turns.idx", "outline", "idx"] {
            remove(&path.with_extension(extension))?;
        }
        let removed = remove(&path)?;
        remove(&path.with_extension("draft"))?;
        Ok(removed)
    }

    /// 原子标记会话已被 Dream 计数，使用独立 marker 文件 + create_new 实现并发安全。
    ///
    /// 返回 true 表示本次成功标记（应递增计数），false 表示已被其他 runtime 标记过。
    /// 解决 metadata save 的 TOCTOU 竞态：两个 runtime 可能同时读到 dream_counted=false，
    /// 都执行 save_with_metadata（File::create 覆盖写），导致重复递增。
    /// create_new(true) 保证只有一个调用者能成功创建文件。
    ///
    /// 迁移兼容：旧版本在 metadata 中存储 dream_counted=true（无 sidecar marker）。
    /// 首次遇到旧会话时，检测 metadata 中的标记，自动创建 sidecar 并返回 false（不重复计数）。
    pub fn mark_dream_counted(&self, session_key: &str) -> bool {
        let path = self.paths.session_file(session_key);
        let Ok(_lock) = lock_exclusive(&path) else {
            return false;
        };
        let marker_path = path.with_extension("dream_counted");

        if let Some(parent) = marker_path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }

        // create_new(true): 文件已存在返回 Err，只有一个调用者能成功
        let created = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&marker_path)
            .is_ok();

        if !created {
            // sidecar marker 已存在，说明已被计数过
            return false;
        }

        // sidecar 创建成功，但需要检查旧 metadata 是否已有 dream_counted=true
        // （从旧版本迁移的会话：metadata 有标记但无 sidecar）
        if let Ok(metadata) = self.load_metadata(session_key) {
            if metadata
                .get("dream_counted")
                .and_then(|v| v.as_bool())
                .unwrap_or(false)
            {
                // 旧版本已计过数，不重复计数
                debug!(
                    session_key = %session_key,
                    "[dream] 检测到旧版本 dream_counted metadata，sidecar 已创建但不重复计数"
                );
                return false;
            }
        }

        // 全新标记，应递增计数
        true
    }

    /// 清除 dream 计数 sidecar marker
    ///
    /// 当 `increment_dream_session_count` 失败时调用，
    /// 删除 marker 以便下次交互时重试递增，避免永久漏计。
    pub fn clear_dream_counted_marker(&self, session_key: &str) {
        let path = self.paths.session_file(session_key);
        let marker_path = path.with_extension("dream_counted");
        if marker_path.exists() {
            let _ = std::fs::remove_file(&marker_path);
        }
    }

    /// Set session display name in _meta.json, only if not already set.
    /// `content` is the user's first message; we take the first ~30 chars as the name.
    pub fn set_session_name_if_new(&self, session_key: &str, content: &str) -> Option<String> {
        let meta_path = self.paths.sessions_dir().join("_meta.json");
        let _lock = lock_exclusive(&meta_path).ok()?;
        let file_key = session_file_stem(session_key);

        let mut meta: serde_json::Map<String, serde_json::Value> = if meta_path.exists() {
            std::fs::read_to_string(&meta_path)
                .ok()
                .and_then(|s| serde_json::from_str(&s).ok())
                .unwrap_or_default()
        } else {
            serde_json::Map::new()
        };

        // Skip if already has a name
        if meta
            .get(&file_key)
            .and_then(|v| v.get("name"))
            .and_then(|v| v.as_str())
            .is_some()
        {
            return None;
        }

        // Take first ~30 chars (by char boundary), strip whitespace
        let trimmed = content.trim();
        let name: String = trimmed.chars().take(30).collect();
        let name = name.trim_end().to_string();
        let name = if trimmed.chars().count() > 30 {
            format!("{}…", name)
        } else {
            name
        };

        if name.is_empty() {
            return None;
        }

        meta.insert(file_key, serde_json::json!({ "name": name.clone() }));

        // Atomic replace: a crash mid-write must not truncate the shared
        // `_meta.json` and lose every session name.
        if let Err(error) = write_atomically(
            &meta_path,
            serde_json::to_string_pretty(&meta)
                .unwrap_or_default()
                .as_bytes(),
        ) {
            tracing::warn!(
                path = %meta_path.display(),
                error = %error,
                "Failed to persist session name metadata"
            );
            return None;
        }

        Some(name)
    }
}

// Delegate to the inherent methods so file locks, marker lifecycle and atomic
// replacement remain owned by the existing storage implementation.
impl blockcell_runtime_api::session::SessionStoreOps for SessionStore {
    fn list_session_keys(&self) -> Result<Vec<String>> {
        SessionStore::list_session_keys(self)
    }

    fn load(&self, session_key: &str) -> Result<Vec<ChatMessage>> {
        SessionStore::load(self, session_key)
    }

    fn load_snapshot(&self, session_key: &str) -> Result<(Vec<ChatMessage>, Value)> {
        SessionStore::load_snapshot(self, session_key)
    }

    fn load_turn(&self, session_key: &str) -> Result<(TurnHistory, Value)> {
        let path = self.read_path(session_key);
        if !path.exists() {
            return Ok((Vec::new().into(), serde_json::json!({})));
        }
        let _lock = lock_shared(&path)?;
        let mut file = File::open(&path)?;
        let state = stats(&path, &mut file);
        std::io::Seek::rewind(&mut file)?;
        let (rows, metadata) = self.read_snapshot(&path, file)?;
        let history = match state {
            Some(AppendState {
                count: Some(count),
                checkpoint: Some(saved),
                ..
            }) if count == rows.len() => {
                TurnHistory::from_snapshot(rows, checkpoint::Prefix::new(path, count, saved))
            }
            _ => rows.into(),
        };
        Ok((history, metadata))
    }

    fn save_turn(&self, session_key: &str, history: &TurnHistory, metadata: &Value) -> Result<()> {
        self.save_history(session_key, history, metadata, history.snapshot_token())
    }

    fn load_timestamps(&self, session_key: &str) -> Result<(Option<String>, Option<String>)> {
        SessionStore::load_timestamps(self, session_key)
    }

    fn load_metadata(&self, session_key: &str) -> Result<Value> {
        SessionStore::load_metadata(self, session_key)
    }

    fn save(&self, session_key: &str, messages: &[ChatMessage]) -> Result<()> {
        SessionStore::save(self, session_key, messages)
    }

    fn save_with_metadata(
        &self,
        session_key: &str,
        messages: &[ChatMessage],
        metadata: &Value,
    ) -> Result<()> {
        SessionStore::save_with_metadata(self, session_key, messages, metadata)
    }

    fn append(&self, session_key: &str, message: &ChatMessage) -> Result<()> {
        SessionStore::append(self, session_key, message)
    }

    fn update_reply_draft(&self, session_key: &str, turn_id: &str, text: &str) -> Result<()> {
        let path = self.paths.session_file(session_key);
        let _lock = lock_exclusive(&path)?;
        let Some((_, metadata)) = self.read_metadata_line(&path) else {
            return Ok(());
        };
        let pending = &metadata["pending_reply"];
        if pending["turn_id"].as_str() != Some(turn_id) {
            return Ok(());
        }
        let draft =
            serde_json::json!({"turn_id":turn_id,"after_id":pending["after_id"],"text":text});
        write_session_bytes_atomically(
            &path.with_extension("draft"),
            &serde_json::to_vec(&draft)?,
        )?;
        Ok(())
    }

    fn clear(&self, session_key: &str) -> Result<bool> {
        SessionStore::clear(self, session_key)
    }

    fn mark_dream_counted(&self, session_key: &str) -> bool {
        SessionStore::mark_dream_counted(self, session_key)
    }

    fn clear_dream_counted_marker(&self, session_key: &str) {
        SessionStore::clear_dream_counted_marker(self, session_key)
    }

    fn set_session_name_if_new(&self, session_key: &str, content: &str) -> Option<String> {
        SessionStore::set_session_name_if_new(self, session_key, content)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::file_lock::lock_path_for;
    use fs2::FileExt;
    use serde_json::json;
    use std::sync::mpsc;
    use std::time::Duration;
    use tempfile::TempDir;

    fn test_store() -> (SessionStore, TempDir) {
        let dir = TempDir::new().expect("temp dir");
        let paths = Paths::with_base(dir.path().to_path_buf());
        (SessionStore::new(paths), dir)
    }

    #[test]
    fn checkpoints_append_and_recover_latest_metadata_without_sidecars() {
        use blockcell_runtime_api::session::SessionStoreOps;
        let (store, _dir) = test_store();
        let key = "ws:checkpoints";
        let path = store.paths.session_file(key);
        let mut rows = vec![ChatMessage::user("hello")];
        store.save_with_metadata(key, &rows, &json!({})).unwrap();
        let original = std::fs::read(&path).unwrap();
        let generation = store.history_page(key, None, 1, false).unwrap().generation;
        rows.push(ChatMessage::assistant("done"));
        rows.push(ChatMessage::user("next"));
        let pending = json!({"pending_reply":{"turn_id":"t","after_id":rows[2].id}});
        store.save_with_metadata(key, &rows, &pending).unwrap();
        let checkpoint = std::fs::read(&path).unwrap();
        assert!(checkpoint.starts_with(&original));
        store.update_reply_draft(key, "t", "partial").unwrap();
        let page = store.history_page(key, None, 1, true).unwrap();
        assert_eq!(page.generation, generation);
        assert_eq!(page.messages[1].content, "partial");
        assert_eq!(page.offset, 2);
        rows.push(ChatMessage::assistant("final"));
        let complete = json!({"phase":"complete"});
        store.save_with_metadata(key, &rows, &complete).unwrap();
        assert!(std::fs::read(&path).unwrap().starts_with(&checkpoint));
        let page = store.history_page(key, None, 1, true).unwrap();
        assert_eq!(page.generation, generation);
        assert_eq!(page.messages.len(), 2);
        assert_eq!(page.messages[1].content, "final");
        let updated = store.load_timestamps(key).unwrap();
        std::fs::remove_file(path.with_extension("meta")).unwrap();
        assert_eq!(store.load_timestamps(key).unwrap(), updated);
        assert_eq!(SessionStore::message_count(&path).unwrap(), 4);
        store.append(key, &ChatMessage::user("third")).unwrap();
        for extension in ["meta", "turns.idx", "outline"] {
            std::fs::remove_file(path.with_extension(extension)).unwrap();
        }
        assert_eq!(store.load_metadata(key).unwrap(), complete);
        assert_eq!(store.load_snapshot(key).unwrap().1, complete);
        assert_eq!(SessionStore::message_count(&path).unwrap(), 5);
        assert_eq!(store.load_metadata(key).unwrap(), complete);
        assert_eq!(
            store
                .history_page(key, None, 3, false)
                .unwrap()
                .messages
                .len(),
            5
        );
        let before = std::fs::read(&path).unwrap();
        let mut recovered = store.load(key).unwrap();
        recovered.push(ChatMessage::assistant("third reply"));
        store
            .save_with_metadata(key, &recovered, &complete)
            .unwrap();
        assert!(std::fs::read(path).unwrap().starts_with(&before));
    }

    #[test]
    fn turn_snapshot_reuses_only_an_unchanged_prefix() {
        use blockcell_runtime_api::session::SessionStoreOps;
        let (store, _dir) = test_store();
        let key = "ws:prefix";
        store.save(key, &[ChatMessage::user("original")]).unwrap();
        let (mut history, meta) = store.load_turn(key).unwrap();
        assert_eq!(history.snapshot_len(), 1);
        history.push(ChatMessage::assistant("first"));
        store.save_turn(key, &history, &meta).unwrap();
        let mut edited = history.pop().unwrap();
        assert_eq!(history.snapshot_len(), 1);
        edited.content = json!("changed");
        history.push(edited);
        store.save_turn(key, &history, &meta).unwrap();
        assert_eq!(store.load(key).unwrap().last().unwrap().content, "changed");
        history[0].content = json!("same id edit");
        assert_eq!(history.snapshot_len(), 0);
        store.save_turn(key, &history, &meta).unwrap();
        assert_eq!(store.load(key).unwrap()[0].content, "same id edit");
        let (mut history, meta) = store.load_turn(key).unwrap();
        store
            .append(key, &ChatMessage::assistant("background"))
            .unwrap();
        history.push(ChatMessage::assistant("final"));
        store.save_turn(key, &history, &meta).unwrap();
        let saved = store.load(key).unwrap();
        assert_eq!(saved.len(), 4);
        assert_eq!(saved[2].content, "final");
        assert_eq!(saved[3].content, "background");
        history.truncate(1);
        assert_eq!(history.snapshot_len(), 0);
    }

    #[test]
    #[ignore]
    fn incremental_save_benchmark() {
        use blockcell_runtime_api::session::SessionStoreOps;
        let (store, _dir) = test_store();
        let key = "ws:write-bench";
        let path = store.paths.session_file(key);
        let payload = "x".repeat(16 * 1024);
        let mut rows = Vec::new();
        for number in 0..4096 {
            rows.push(ChatMessage::user(&format!("question {number}")));
            rows.push(ChatMessage::assistant(&payload));
        }
        store.save(key, &rows).unwrap();
        rows.push(ChatMessage::user("next"));
        let begin = std::time::Instant::now();
        store.save(key, &rows).unwrap();
        let full = begin.elapsed();
        let size = path.metadata().unwrap().len();
        drop(rows);
        let (mut rows, _) = store.load_turn(key).unwrap();
        assert_eq!(rows.snapshot_len(), rows.len());
        let initial = store.history_page(key, None, 1, false).unwrap();
        let mut timings = Vec::new();
        for step in 0..10 {
            rows.push(ChatMessage::assistant("answer"));
            let begin = std::time::Instant::now();
            store.save_turn(key, &rows, &json!({"step":step})).unwrap();
            timings.push(begin.elapsed());
        }
        timings.sort();
        let page = store.history_page(key, None, 1, false).unwrap();
        assert_eq!(initial.generation, page.generation);
        assert_eq!(page.messages.len(), 11);
        let delta = path.metadata().unwrap().len() - size;
        assert!(delta < 16 * 1024);
        println!(
            "bytes={size} full={full:?} incremental_median={:?} ten_saves_added={delta}",
            timings[5]
        );
    }

    #[test]
    fn same_id_edits_replace_history_and_metadata_only_saves_keep_the_prefix() {
        let (store, _dir) = test_store();
        let key = "ws:changed";
        let path = store.paths.session_file(key);
        let mut rows = vec![ChatMessage::user("before"), ChatMessage::assistant("ok")];
        store.save(key, &rows).unwrap();
        let original = std::fs::read(&path).unwrap();
        store
            .save_with_metadata(key, &rows, &json!({"phase":1}))
            .unwrap();
        assert!(std::fs::read(&path).unwrap().starts_with(&original));
        rows[0].content = json!("after");
        store
            .save_with_metadata(key, &rows, &json!({"phase":2}))
            .unwrap();
        assert_eq!(store.load(key).unwrap()[0].content, "after");
        assert_eq!(store.load_metadata(key).unwrap()["phase"], 2);
    }

    #[test]
    fn count_legacy_messages_without_header_and_reuse_cache() {
        let (store, _dir) = test_store();
        let path = store.paths.session_file("ws:legacy-count");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let row = serde_json::to_string(&ChatMessage::user("hello")).unwrap();
        std::fs::write(&path, format!("{row}\nnot-json\n\n{row}")).unwrap();
        assert_eq!(SessionStore::message_count(&path).unwrap(), 2);
        assert_eq!(SessionStore::cached_count(&path), Some(2));
        std::fs::write(&path, row).unwrap();
        assert_eq!(SessionStore::message_count(&path).unwrap(), 1);
    }

    #[test]
    fn reply_drafts_preserve_concurrent_appends_and_ignore_stale_turns() {
        use blockcell_runtime_api::session::SessionStoreOps;
        let (store, _dir) = test_store();
        let key = "ws:draft";
        let user = ChatMessage::user("hello");
        let meta = json!({"pending_reply":{"turn_id":"new","after_id":user.id}});
        store.save_with_metadata(key, &[user], &meta).unwrap();
        store
            .append(key, &ChatMessage::assistant("background"))
            .unwrap();
        store.update_reply_draft(key, "new", "draft").unwrap();
        store.update_reply_draft(key, "old", "stale").unwrap();
        let mut history = store.load(key).unwrap();
        let mut metadata = store.load_metadata(key).unwrap();
        for _ in 0..2 {
            blockcell_runtime_api::session::materialize_pending_reply(&mut history, &mut metadata);
        }
        assert_eq!(history.len(), 3);
        assert_eq!(history[1].content, "draft");
        assert_eq!(history[2].content, "background");
        let draft = store.paths.session_file(key).with_extension("draft");
        std::fs::write(&draft, b"{").unwrap();
        assert_eq!(store.load_snapshot(key).unwrap().1, meta);
        assert_eq!(std::fs::read(draft).unwrap(), b"{");
        store.clear(key).unwrap();
        store.update_reply_draft(key, "new", "late").unwrap();
        assert!(store.load(key).unwrap().is_empty());
    }

    #[test]
    #[ignore]
    fn indexed_history_benchmark() {
        let (store, _dir) = test_store();
        let key = "ws:bench";
        let path = store.paths.session_file(key);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mib = std::env::var("JSONL_MIB")
            .ok()
            .and_then(|value| value.parse::<usize>().ok())
            .unwrap_or(100);
        let mut writer = BufWriter::new(File::create(&path).unwrap());
        writeln!(
            writer,
            "{}",
            json!({"_type":"metadata","created_at":"then","updated_at":"now","metadata":{}})
        )
        .unwrap();
        let payload = "x".repeat(16 * 1024);
        for index in 0..mib * 64 {
            writeln!(
                writer,
                "{{\"role\":\"user\",\"id\":\"q{index}\",\"content\":\"question {index}\"}}"
            )
            .unwrap();
            writeln!(
                writer,
                "{{\"role\":\"assistant\",\"id\":\"a{index}\",\"content\":\"{payload}\"}}"
            )
            .unwrap();
        }
        drop(writer);
        let begin = std::time::Instant::now();
        if mib >= 4 {
            assert_eq!(
                store
                    .history_preview(key, 30)
                    .unwrap()
                    .unwrap()
                    .messages
                    .len(),
                60
            );
        }
        let preview = begin.elapsed();
        let begin = std::time::Instant::now();
        let page = store.history_page(key, None, 30, false).unwrap();
        assert_eq!(page.total as usize, mib * 64);
        let build = begin.elapsed();
        let mut durations = Vec::new();
        for index in 0..100 {
            let end = 30 + (index * 7919) % (mib * 64 - 29);
            let start = std::time::Instant::now();
            let page = store.history_page(key, Some(end), 30, false).unwrap();
            durations.push(start.elapsed());
            assert_eq!(page.messages.len(), 60);
            assert_eq!(page.messages[0].content, format!("question {}", end - 30));
        }
        durations.sort();
        println!(
            "bytes={} preview={preview:?} cold={build:?} warm_p95={:?}",
            path.metadata().unwrap().len(),
            durations[94]
        );
    }

    #[test]
    fn indexed_history_tracks_append_draft_and_rewrite() {
        use blockcell_runtime_api::session::SessionStoreOps;
        let (store, _dir) = test_store();
        let key = "ws:paging";
        let path = store.paths.session_file(key);
        let first = ChatMessage::user("第一轮");
        let metadata = json!({"pending_reply":{"turn_id":"active","after_id":first.id}});
        store.save_with_metadata(key, &[first], &metadata).unwrap();
        let bytes = std::fs::read(&path).unwrap();
        store.update_reply_draft(key, "active", "typing").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        let original = store.history_page(key, None, 1, true).unwrap();
        assert_eq!(original.messages[1].content, "typing");
        store.append(key, &ChatMessage::user("第二轮")).unwrap();
        assert!(std::fs::read(&path).unwrap().starts_with(&bytes));
        let latest = store.history_page(key, None, 1, true).unwrap();
        assert_eq!(latest.generation, original.generation);
        assert_eq!(latest.offset, 2);
        assert_eq!(latest.index[0]["question"], "第一轮");
        assert_eq!(latest.messages[0].content, "第二轮");
        assert_eq!(SessionStore::cached_count(&path), Some(2));
        assert_eq!(
            store.history_outline(key, Some(1), 1).unwrap().index,
            latest.index
        );
        std::fs::write(path.with_extension("outline"), "bad").unwrap();
        assert_eq!(
            store.history_outline(key, Some(1), 1).unwrap().index,
            latest.index
        );
        assert_eq!(
            store
                .history_page(key, Some(1), 1, false)
                .unwrap()
                .messages
                .len(),
            2
        );
        std::fs::write(path.with_extension("turns.idx"), "bad").unwrap();
        assert_eq!(store.history_page(key, None, 1, true).unwrap().offset, 2);
        store
            .save_with_metadata(key, &[ChatMessage::user("new")], &json!({}))
            .unwrap();
        assert_eq!(
            store
                .history_page(key, None, 2, true)
                .unwrap()
                .messages
                .len(),
            1
        );
        store.clear(key).unwrap();
        assert!(!path.with_extension("outline").exists());
    }

    #[test]
    fn failed_append_preserves_invalid_history() {
        let (store, _dir) = test_store();
        store.save("key", &[]).unwrap();
        let path = store.paths.session_file("key");
        std::fs::write(&path, [0xff]).unwrap();
        assert!(store.append("key", &ChatMessage::user("new")).is_err());
        assert_eq!(std::fs::read(path).unwrap(), [0xff]);
    }

    #[test]
    fn append_repairs_missing_line_break_and_preserves_metadata_extensions() {
        let (store, _dir) = test_store();
        store.save("key", &[]).unwrap();
        let path = store.paths.session_file("key");
        let header = json!({"_type":"metadata","created_at":"start","updated_at":"old","extra":42});
        let message = serde_json::to_string(&ChatMessage::user("first")).unwrap();
        std::fs::write(&path, format!("{header}\n{message}")).unwrap();
        store.append("key", &ChatMessage::user("next")).unwrap();
        assert_eq!(store.load("key").unwrap().len(), 2);
        let raw = std::fs::read_to_string(path).unwrap();
        let header: Value = serde_json::from_str(raw.lines().next().unwrap()).unwrap();
        assert_eq!(header["extra"], 42);
        assert_eq!(header["created_at"], "start");
        assert_eq!(header["updated_at"], "old");
        assert_ne!(
            store.load_timestamps("key").unwrap().1.as_deref(),
            Some("old")
        );
    }

    #[test]
    fn clear_fails_before_deleting_history_when_event_cleanup_fails() {
        let (store, _dir) = test_store();
        store.append("key", &ChatMessage::user("keep")).unwrap();
        std::fs::create_dir_all(store.paths.session_events_file("key")).unwrap();
        assert!(store.clear("key").is_err());
        assert_eq!(store.load("key").unwrap().len(), 1);
    }

    #[test]
    fn same_session_key_is_isolated_across_agents() {
        let (store, _dir) = test_store();
        let other = SessionStore::new(store.paths.for_agent("ops"));
        store.append("key", &ChatMessage::user("original")).unwrap();
        other.append("key", &ChatMessage::user("other")).unwrap();
        assert!(other.clear("key").unwrap());
        assert_eq!(store.load("key").unwrap()[0].content, json!("original"));
    }

    #[test]
    fn load_does_not_guess_legacy_ownership_from_a_colliding_filename() {
        let (store, _dir) = test_store();
        store
            .save("ws:a:b", &[ChatMessage::user("A sentinel")])
            .unwrap();

        assert!(store.load("ws:a_b").unwrap().is_empty());
        assert!(store
            .load_metadata("ws:a_b")
            .unwrap()
            .as_object()
            .unwrap()
            .is_empty());
        assert_eq!(store.load_timestamps("ws:a_b").unwrap(), (None, None));
        assert_eq!(
            store.load("ws:a:b").unwrap()[0].content,
            json!("A sentinel")
        );
    }

    #[test]
    fn clear_keeps_other_sessions_history_events_and_dream_marker() {
        let (store, _dir) = test_store();
        store
            .save("ws:a:b", &[ChatMessage::user("A sentinel")])
            .unwrap();
        store.save("ws:a_b", &[ChatMessage::user("B")]).unwrap();
        let a_path = store.paths.session_file("ws:a:b");
        let a_history = std::fs::read(&a_path).unwrap();
        let a_events = store.paths.session_events_file("ws:a:b");
        std::fs::create_dir_all(a_events.parent().unwrap()).unwrap();
        std::fs::write(&a_events, "A events sentinel").unwrap();
        let a_marker = a_path.with_extension("dream_counted");
        std::fs::write(&a_marker, "A marker sentinel").unwrap();

        assert!(store.clear("ws:a_b").unwrap());

        assert_eq!(std::fs::read(&a_path).unwrap(), a_history);
        assert_eq!(
            std::fs::read_to_string(&a_events).unwrap(),
            "A events sentinel"
        );
        assert_eq!(
            std::fs::read_to_string(&a_marker).unwrap(),
            "A marker sentinel"
        );
        assert!(store.load("ws:a_b").unwrap().is_empty());
    }

    #[test]
    fn automatic_names_use_the_complete_session_stem() {
        let (store, _dir) = test_store();
        for (key, title) in [
            ("ws:a:b", "colon"),
            ("ws:a_b", "underscore"),
            ("telegram:a:b", "channel"),
        ] {
            assert_eq!(
                store.set_session_name_if_new(key, title).as_deref(),
                Some(title)
            );
        }
        let metadata: Value = serde_json::from_slice(
            &std::fs::read(store.paths.sessions_dir().join("_meta.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(metadata[session_file_stem("ws:a:b")]["name"], "colon");
        assert_eq!(metadata[session_file_stem("ws:a_b")]["name"], "underscore");
        assert_eq!(
            metadata[session_file_stem("telegram:a:b")]["name"],
            "channel"
        );
    }

    #[test]
    fn clear_removes_session_event_log_and_keeps_lock_file() {
        use crate::session_event::{
            JsonlSessionEventLog, NewSessionEvent, SessionEventKind, SessionEventWriter,
        };

        let (store, dir) = test_store();
        let paths = Paths::with_base(dir.path().to_path_buf());
        store
            .save("cli:clear-events", &[ChatMessage::user("hi")])
            .unwrap();
        JsonlSessionEventLog::new(paths.clone())
            .append(
                "cli:clear-events",
                NewSessionEvent {
                    turn_id: None,
                    step: None,
                    kind: SessionEventKind::TurnStart,
                    payload: json!({}),
                },
            )
            .unwrap();
        let events_path = paths.session_events_file("cli:clear-events");
        assert!(events_path.exists());
        assert!(lock_path_for(&events_path).exists());

        assert!(store.clear("cli:clear-events").unwrap());

        assert!(!events_path.exists());
        // 锁文件保留：删除它会破坏互斥（见 file_lock::lock_path_for）
        assert!(lock_path_for(&events_path).exists());
    }

    #[test]
    fn load_keeps_unverified_legacy_sanitized_session_file() {
        let (store, dir) = test_store();
        let sessions_dir = dir.path().join("sessions");
        std::fs::create_dir_all(&sessions_dir).expect("sessions dir");
        let legacy_path = sessions_dir.join("ws_default_123.jsonl");
        let message = ChatMessage::user("legacy message");
        std::fs::write(
            &legacy_path,
            format!("{}\n", serde_json::to_string(&message).expect("serialize")),
        )
        .expect("write legacy session");

        let loaded = store.load("ws:default_123").expect("load legacy session");

        assert!(loaded.is_empty());
        assert!(legacy_path.exists());
        let compatible = store
            .load("ws:default:123")
            .expect("canonical compatible key");
        assert_eq!(compatible[0].content, serde_json::json!("legacy message"));
    }

    #[test]
    fn clear_keeps_unverified_legacy_sanitized_session_file() {
        let (store, dir) = test_store();
        let sessions_dir = dir.path().join("sessions");
        std::fs::create_dir_all(&sessions_dir).expect("sessions dir");
        let legacy_path = sessions_dir.join("ws_default_123.jsonl");
        std::fs::write(&legacy_path, "legacy").expect("write legacy session");

        assert!(!store
            .clear("ws:default_123")
            .expect("clear unverified legacy"));
        assert_eq!(std::fs::read_to_string(&legacy_path).unwrap(), "legacy");
    }

    #[test]
    fn append_waits_for_the_session_file_lock() {
        let (store, _dir) = test_store();
        let session_key = "ws:locked-chat";
        let path = store.paths.session_file(session_key);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let lock_path = path.with_file_name(format!(
            ".{}.lock",
            path.file_name().unwrap().to_string_lossy()
        ));
        let lock_file = OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .truncate(false)
            .open(lock_path)
            .unwrap();
        lock_file.lock_exclusive().unwrap();

        let (done_tx, done_rx) = mpsc::channel();
        let worker = std::thread::spawn(move || {
            let result = store.append(session_key, &ChatMessage::user("serialized"));
            done_tx.send(result).unwrap();
        });

        assert!(done_rx.recv_timeout(Duration::from_millis(100)).is_err());
        lock_file.unlock().unwrap();
        done_rx
            .recv_timeout(Duration::from_secs(2))
            .unwrap()
            .unwrap();
        worker.join().unwrap();
    }

    #[test]
    fn test_save_preserves_existing_session_metadata() {
        let (store, _dir) = test_store();
        let session_key = "ws:chat-1";
        let metadata = json!({
            "skill_state": {
                "last_skill": "deep_analysis",
                "mode": "chat"
            }
        });

        store
            .save_with_metadata(
                session_key,
                &[ChatMessage::user("查看上一级目录有哪些文件")],
                &metadata,
            )
            .expect("save with metadata");

        store
            .save(session_key, &[ChatMessage::user("查看 .env 的内容")])
            .expect("save messages while preserving metadata");

        let loaded = store
            .load_metadata(session_key)
            .expect("load metadata after save");
        assert_eq!(loaded["skill_state"]["last_skill"], "deep_analysis");
    }

    #[test]
    fn append_refreshes_metadata_updated_at() {
        let (store, _dir) = test_store();
        let session_key = "cli:append-ts";

        store
            .append(session_key, &ChatMessage::user("one"))
            .expect("first append");

        // 把 metadata.updated_at 拨到过去，模拟"最后活跃时间"陈旧
        let path = store.paths.session_file(session_key);
        let content = std::fs::read_to_string(&path).expect("read session");
        let mut lines: Vec<String> = content.lines().map(str::to_string).collect();
        let first: Value = serde_json::from_str(&lines[0]).expect("parse metadata line");
        lines[0] = serde_json::to_string(&json!({
            "_type": "metadata",
            "created_at": first["created_at"],
            "updated_at": "2000-01-01T00:00:00Z",
            "metadata": {}
        }))
        .expect("serialize metadata");
        std::fs::write(&path, format!("{}\n", lines.join("\n"))).expect("rewrite session");

        store
            .append(session_key, &ChatMessage::user("two"))
            .expect("second append");

        let (_created, updated) = store.load_timestamps(session_key).expect("load timestamps");
        let updated = updated.expect("updated_at present");
        assert_ne!(updated, "2000-01-01T00:00:00Z");
    }

    #[test]
    fn save_with_metadata_preserves_concurrently_appended_tagged_messages() {
        let (store, _dir) = test_store();
        let session_key = "cli:merge-appends";

        // 回合开始时的内存快照
        store
            .save(session_key, &[ChatMessage::user("hello")])
            .expect("seed session");

        // 回合开始时加载内存历史（id 与磁盘一致）
        let mut incoming = store.load(session_key).expect("load history");

        // 回合期间子代理结果投递：带稳定 id 的 append
        let mut subagent_msg = ChatMessage::assistant("subagent done");
        subagent_msg.id = Some("subagent-result:t1".to_string());
        store
            .append(session_key, &subagent_msg)
            .expect("concurrent append");

        // 回合结束：内存快照不含 append，整写时并发 append 必须被合并回来
        incoming.push(ChatMessage::assistant("turn response"));
        store
            .save_with_metadata(session_key, &incoming, &json!({}))
            .expect("turn-end save");

        let loaded = store.load(session_key).expect("load merged session");
        let contents: Vec<String> = loaded
            .iter()
            .map(|m| m.content.as_str().unwrap_or_default().to_string())
            .collect();
        assert_eq!(contents, vec!["hello", "turn response", "subagent done"]);

        // 压缩场景：内存历史丢弃旧前缀，仅保留尾部——被丢弃的前缀不复活
        let m1 = ChatMessage::user("a");
        let m2 = ChatMessage::user("b");
        store
            .save(session_key, &[m1, m2.clone()])
            .expect("seed compaction case");
        let compacted = vec![ChatMessage::assistant("summary"), m2];
        store
            .save_with_metadata(session_key, &compacted, &json!({}))
            .expect("compaction save");
        let loaded = store.load(session_key).expect("load compacted");
        let contents: Vec<String> = loaded
            .iter()
            .map(|m| m.content.as_str().unwrap_or_default().to_string())
            .collect();
        assert_eq!(contents, vec!["summary", "b"]);

        // 整体重写（内存历史与磁盘无公共 id）：磁盘条目不复活
        store
            .save_with_metadata(session_key, &[ChatMessage::user("fresh")], &json!({}))
            .expect("rewrite save");
        let loaded = store.load(session_key).expect("load rewritten");
        let contents: Vec<String> = loaded
            .iter()
            .map(|m| m.content.as_str().unwrap_or_default().to_string())
            .collect();
        assert_eq!(contents, vec!["fresh"]);
    }

    #[test]
    fn session_atomic_replacement_writes_complete_file_without_temp_residue() {
        let dir = TempDir::new().expect("temp dir");
        let path = dir.path().join("session.jsonl");
        std::fs::write(&path, "old").expect("write old session");

        write_session_bytes_atomically(&path, b"metadata\nmessage\n")
            .expect("atomic replacement should succeed");

        assert_eq!(std::fs::read(&path).unwrap(), b"metadata\nmessage\n");
        let entries: Vec<String> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().to_string())
            .collect();
        assert_eq!(entries, vec!["session.jsonl"]);
    }

    #[cfg(unix)]
    #[test]
    fn session_atomic_replacement_preserves_existing_permissions() {
        use std::os::unix::fs::PermissionsExt;

        let dir = TempDir::new().expect("temp dir");
        let path = dir.path().join("session.jsonl");
        std::fs::write(&path, "old").expect("write old session");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))
            .expect("set restrictive permissions");

        write_session_bytes_atomically(&path, b"new").expect("atomic replacement should succeed");

        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
}
