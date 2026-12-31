//! Physical cursor persistence and complete atomic merge transactions.
use blockcell_runtime_api::extraction_cursor::{CursorRecord, CursorSnapshot, CursorStoreOps};
use once_cell::sync::Lazy;
use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    sync::Arc,
};

/// 进程内游标文件锁，防止同一进程内并发 merge_and_save 丢更新。
///
/// 每个 cursor 文件路径对应一个 Arc<Mutex<()>>，确保 read-merge-write 在进程内串行化。
/// 使用 Arc 以便 clone 后释放外层 HashMap 锁，避免生命周期冲突。
/// 跨进程并发由唯一临时文件名 + 原子 rename 自然处理。
static CURSOR_FILE_LOCKS: Lazy<std::sync::Mutex<HashMap<PathBuf, Arc<std::sync::Mutex<()>>>>> =
    Lazy::new(|| std::sync::Mutex::new(HashMap::new()));

/// 跨进程文件锁（RAII）
///
/// 使用 `OpenOptions::new().create_new(true)` 原子创建锁文件，
/// 确保同一时刻只有一个进程能持有锁。
///
/// - `create_new` 在所有平台上都是原子的：文件不存在时创建，已存在时返回错误
/// - 锁文件内容为持有锁的 PID，便于诊断残留锁
/// - Drop 时删除锁文件，释放锁
/// - 如果锁文件已存在，短暂等待后重试
pub struct CrossProcessLock {
    lock_path: PathBuf,
}

impl CrossProcessLock {
    /// 最大重试次数
    const MAX_RETRIES: usize = 30;
    /// 重试间隔（毫秒）
    const RETRY_INTERVAL_MS: u64 = 200;

    /// 获取跨进程锁
    ///
    /// 尝试创建锁文件，若已存在则等待并重试。
    /// 只有当锁文件中记录的 PID 已不存在时，才清理残留锁。
    /// 活进程持有的锁不会被强制删除，避免中断合法的 read-merge-write。
    pub fn acquire(lock_path: &Path) -> std::io::Result<Self> {
        for attempt in 0..Self::MAX_RETRIES {
            match Self::try_create_lock(lock_path) {
                Ok(()) => {
                    return Ok(Self {
                        lock_path: lock_path.to_path_buf(),
                    })
                }
                Err(_) => {
                    // 锁文件已存在，检查持有进程是否已退出
                    if Self::is_holder_dead(lock_path) {
                        tracing::debug!(
                            attempt,
                            path = %lock_path.display(),
                            "[cursor] 锁文件持有进程已退出，清理残留锁"
                        );
                        let _ = std::fs::remove_file(lock_path);
                        // 立即重试，不等待
                        continue;
                    }
                    // 活进程持锁，等待后重试
                    if attempt < Self::MAX_RETRIES - 1 {
                        std::thread::sleep(std::time::Duration::from_millis(
                            Self::RETRY_INTERVAL_MS,
                        ));
                    }
                }
            }
        }

        // 重试耗尽且锁持有进程仍存活，返回错误而非强制删除
        tracing::warn!(
            path = %lock_path.display(),
            "[cursor] 跨进程锁获取超时，锁持有进程仍存活"
        );
        Err(std::io::Error::new(
            std::io::ErrorKind::WouldBlock,
            format!(
                "跨进程锁获取超时: 另一个进程仍在持有锁 ({})",
                lock_path.display()
            ),
        ))
    }

    /// 尝试原子创建锁文件
    fn try_create_lock(lock_path: &Path) -> std::io::Result<()> {
        use std::io::Write;
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(lock_path)?;
        // 写入 PID 便于诊断
        write!(file, "{}", std::process::id())?;
        Ok(())
    }

    /// 检查锁文件持有进程是否已退出
    ///
    /// 仅通过 PID 存活检测判断：PID 不存在 → 持有进程已退出，锁可安全清理。
    /// 不使用时间判断，因为活进程持锁时间长短不能说明锁是残留的。
    fn is_holder_dead(lock_path: &Path) -> bool {
        if let Ok(content) = std::fs::read_to_string(lock_path) {
            if let Ok(pid) = content.trim().parse::<u32>() {
                return !is_pid_alive(pid);
            }
        }
        // 无法读取 PID，保守地认为进程仍存活
        false
    }
}

impl Drop for CrossProcessLock {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.lock_path);
    }
}

/// 检查指定 PID 的进程是否仍存活
///
/// ## 频繁调用的说明
///
/// 此函数在跨进程锁的获取循环中被调用（最多 30 次，间隔 200ms）。
/// 每次调用都会生成子进程（`kill -0` / `tasklist`），理论上开销不低。
///
/// ### 为什么没有添加 TTL 缓存？
///
/// 添加缓存会引入以下复杂度：
/// - 需要线程安全的静态缓存 + TTL 过期机制
/// - 缓存可能返回过期结果，导致误判残留锁或活锁
/// - 在此场景（最多 30 次/6 秒）下，子进程开销可忽略
///
/// ### 优化方向
///
/// 如果未来需要优化，可以考虑：
/// 1. 在锁获取循环内简单缓存本次结果（不跨重试）
/// 2. 仅在第一次检查到 PID 存活后缓存，避免重复创建子进程
fn is_pid_alive(pid: u32) -> bool {
    #[cfg(not(windows))]
    use std::process::Command;

    #[cfg(unix)]
    {
        // kill -0 <pid> 不发送信号，仅检查进程是否存在
        Command::new("kill")
            .args(["-0", &pid.to_string()])
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false)
    }

    #[cfg(windows)]
    {
        // 使用 tasklist 检查进程是否存在
        blockcell_core::background::command("tasklist")
            .args(["/FI", &format!("PID eq {pid}"), "/NH"])
            .output()
            .map(|o| {
                let stdout = String::from_utf8_lossy(&o.stdout);
                stdout.contains(&pid.to_string())
            })
            .unwrap_or(false)
    }

    #[cfg(not(any(unix, windows)))]
    {
        // 未知平台，假设进程仍存活（保守策略）
        let _ = (pid, Command::new(""));
        true
    }
}

#[derive(Debug, Clone)]
pub struct LocalCursorStore {
    cursor_file_path: PathBuf,
}
impl LocalCursorStore {
    pub fn new(config_dir: &Path) -> Self {
        Self {
            cursor_file_path: config_dir.join("memory").join(".cursors.json"),
        }
    }
    /// 加载游标状态
    pub fn load(&self) -> std::io::Result<CursorSnapshot> {
        let mut cursors = HashMap::new();
        if let Ok(content) = fs::read_to_string(&self.cursor_file_path) {
            if let Ok(manager) = serde_json::from_str::<CursorSnapshot>(&content) {
                cursors = manager.cursors;
            } else {
                // JSON 解析失败，备份损坏文件后使用默认值
                tracing::warn!(
                    path = %self.cursor_file_path.display(),
                    "[cursor] Failed to parse cursor file, backing up and using defaults"
                );
                // 备份损坏的文件，避免数据永久丢失
                // Note: with_extension replaces only the last extension part.
                // For ".cursors.json", we want ".cursors.json.bak", so use "json.bak".
                let backup_path = self.cursor_file_path.with_extension("json.bak");
                if let Err(e) = fs::rename(&self.cursor_file_path, &backup_path) {
                    tracing::warn!(
                        error = %e,
                        "[cursor] Failed to backup corrupted cursor file"
                    );
                }
            }
        }
        Ok(CursorSnapshot {
            cursors,
            cursor_file_path: self.cursor_file_path.clone(),
        })
    }

    /// 保存游标状态（通过跨进程锁保护）
    ///
    /// 使用与 merge_and_save() 相同的进程内 Mutex + 跨进程锁文件保护，
    /// 先读取磁盘最新状态再写入，避免覆盖其他进程已写入的 cursor。
    pub fn save(&self, snapshot: &CursorSnapshot) -> std::io::Result<()> {
        // The lock file lives beside the cursor. Create the directory before
        // acquiring it so a first write cannot mistake NotFound for contention.
        if let Some(parent) = self.cursor_file_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        // 获取该 cursor 文件路径对应的进程内锁
        let file_lock = {
            let mut locks = CURSOR_FILE_LOCKS
                .lock()
                .expect("[cursor] CURSOR_FILE_LOCKS 不应被 poison");
            locks
                .entry(self.cursor_file_path.clone())
                .or_insert_with(|| Arc::new(std::sync::Mutex::new(())))
                .clone()
        };

        let _guard = file_lock
            .lock()
            .expect("[cursor] cursor 文件锁不应被 poison");

        // 跨进程锁文件路径
        let lock_path = self.cursor_file_path.with_extension("lock");

        // 尝试获取跨进程锁
        let _lock_guard = CrossProcessLock::acquire(&lock_path)?;

        // 读取磁盘上的最新状态（其他进程可能已写入）
        let mut cursors = snapshot.cursors.clone();
        if let Ok(content) = std::fs::read_to_string(&self.cursor_file_path) {
            if let Ok(disk_manager) = serde_json::from_str::<CursorSnapshot>(&content) {
                // 合并：磁盘上的条目优先，但保留内存中独有的条目
                for (key, value) in disk_manager.cursors {
                    cursors.entry(key).or_insert(value);
                }
            }
        }

        // 序列化合并后的状态
        let content = serde_json::to_string_pretty(&CursorSnapshot {
            cursors,
            cursor_file_path: self.cursor_file_path.clone(),
        })?;

        if let Some(parent) = self.cursor_file_path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        crate::checkpoint_write::atomic_write(&self.cursor_file_path, content.as_bytes())?;

        Ok(())
    }

    /// Merge a single cursor update with the latest on-disk state, then save.
    ///
    /// 使用进程内 Mutex + 跨进程锁文件保护 read-merge-write 周期：
    /// - 进程内 Mutex 串行化同进程的并发调用
    /// - 跨进程锁文件使用 `create_new` 原子创建，确保同一时刻只有一个进程
    ///   能进入 read-merge-write 周期
    /// - 锁文件路径: `<cursor_file>.lock`，内容为持有锁的 PID
    /// - 最多重试 30 次，每次间隔 200ms（总计约 6 秒）
    /// - 仅当锁持有进程已退出时才清理残留锁，活进程锁不会被强制删除
    pub fn merge_and_save(
        &self,
        snapshot: &CursorSnapshot,
        cursor: CursorRecord,
    ) -> std::io::Result<CursorSnapshot> {
        let mut cursors = snapshot.cursors.clone();
        if let Some(parent) = self.cursor_file_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        // 获取该 cursor 文件路径对应的进程内锁
        let file_lock = {
            let mut locks = CURSOR_FILE_LOCKS
                .lock()
                .expect("[cursor] CURSOR_FILE_LOCKS 不应被 poison");
            locks
                .entry(self.cursor_file_path.clone())
                .or_insert_with(|| Arc::new(std::sync::Mutex::new(())))
                .clone()
        };

        let _guard = file_lock
            .lock()
            .expect("[cursor] cursor 文件锁不应被 poison");

        // 跨进程锁文件路径
        let lock_path = self.cursor_file_path.with_extension("lock");

        // 尝试获取跨进程锁
        let _lock_guard = CrossProcessLock::acquire(&lock_path)?;

        // 读取磁盘上的最新状态并合并
        if let Ok(content) = std::fs::read_to_string(&self.cursor_file_path) {
            if let Ok(disk_manager) = serde_json::from_str::<CursorSnapshot>(&content) {
                cursors = disk_manager.cursors;
            }
        }

        // 应用当前更新
        cursors.insert(cursor.memory_type.name().to_string(), cursor);

        // 写入
        let content = serde_json::to_string_pretty(&CursorSnapshot {
            cursors: cursors.clone(),
            cursor_file_path: self.cursor_file_path.clone(),
        })?;
        if let Some(parent) = self.cursor_file_path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        crate::checkpoint_write::atomic_write(&self.cursor_file_path, content.as_bytes())?;

        Ok(CursorSnapshot {
            cursors,
            cursor_file_path: self.cursor_file_path.clone(),
        })
    }
}
impl CursorStoreOps for LocalCursorStore {
    fn load(&self) -> std::io::Result<CursorSnapshot> {
        LocalCursorStore::load(self)
    }
    fn save(&self, snapshot: &CursorSnapshot) -> std::io::Result<()> {
        LocalCursorStore::save(self, snapshot)
    }
    fn merge_and_save(
        &self,
        snapshot: &CursorSnapshot,
        cursor: CursorRecord,
    ) -> std::io::Result<CursorSnapshot> {
        LocalCursorStore::merge_and_save(self, snapshot, cursor)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use blockcell_runtime_api::file_memory::MemoryType;

    fn empty_snapshot(path: PathBuf) -> CursorSnapshot {
        CursorSnapshot {
            cursors: HashMap::new(),
            cursor_file_path: path,
        }
    }

    #[test]
    fn concurrent_cursor_merges_keep_all_memory_types_and_selected_path() {
        let dir = tempfile::tempdir().unwrap();
        let store = LocalCursorStore::new(&dir.path().join("selected"));
        let barrier = Arc::new(std::sync::Barrier::new(4));
        let threads: Vec<_> = MemoryType::all()
            .into_iter()
            .enumerate()
            .map(|(index, kind)| {
                let store = store.clone();
                let barrier = barrier.clone();
                let forged = dir.path().join("decoy/.cursors.json");
                std::thread::spawn(move || {
                    let mut record = CursorRecord::new(kind);
                    record.last_message_count = index + 10;
                    barrier.wait();
                    store
                        .merge_and_save(&empty_snapshot(forged), record)
                        .unwrap();
                })
            })
            .collect();
        for thread in threads {
            thread.join().unwrap();
        }
        let loaded = store.load().unwrap();
        assert_eq!(loaded.cursors.len(), 4);
        for (index, kind) in MemoryType::all().into_iter().enumerate() {
            assert_eq!(loaded.cursors[kind.name()].last_message_count, index + 10);
        }
        assert_eq!(loaded.cursor_file_path, store.cursor_file_path);
        assert!(!dir.path().join("decoy").exists());
    }

    #[test]
    fn save_preserves_foreign_disk_keys_and_original_memory_precedence() {
        let dir = tempfile::tempdir().unwrap();
        let store = LocalCursorStore::new(dir.path());
        let mut disk = empty_snapshot(PathBuf::new());
        let mut user = CursorRecord::new(MemoryType::User);
        user.last_message_count = 30;
        disk.cursors.insert("user".into(), user.clone());
        disk.cursors
            .insert("project".into(), CursorRecord::new(MemoryType::Project));
        store.save(&disk).unwrap();
        let mut memory = empty_snapshot(PathBuf::new());
        user.last_message_count = 40;
        memory.cursors.insert("user".into(), user);
        store.save(&memory).unwrap();
        let loaded = store.load().unwrap();
        assert_eq!(loaded.cursors.len(), 2);
        assert_eq!(loaded.cursors["user"].last_message_count, 40);
    }

    #[test]
    fn corrupt_cursor_load_preserves_backup_and_uses_empty_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let store = LocalCursorStore::new(dir.path());
        std::fs::create_dir_all(store.cursor_file_path.parent().unwrap()).unwrap();
        std::fs::write(&store.cursor_file_path, "{broken cursor json").unwrap();
        assert!(store.load().unwrap().cursors.is_empty());
        assert_eq!(
            std::fs::read_to_string(store.cursor_file_path.with_extension("json.bak")).unwrap(),
            "{broken cursor json"
        );
    }
}
