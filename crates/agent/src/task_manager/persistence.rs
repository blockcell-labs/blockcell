//! Task recovery and retention policy; physical records belong to the selected backend.
use super::{is_terminal_status, TaskInfo, TaskManager, TaskStatus};
use chrono::Utc;
use std::path::Path;
#[cfg(test)]
use std::path::PathBuf;
use std::{sync::Arc, time::Duration};
use tokio::{sync::broadcast, task::JoinHandle};

impl TaskManager {
    #[cfg(test)]
    pub(super) fn tasks_dir(workspace_dir: &Path) -> PathBuf {
        workspace_dir.join(".blockcell/tasks")
    }

    pub(super) async fn persist_task_record(&self, task: &TaskInfo) {
        let Some(store) = self.record_store.clone() else {
            return;
        };
        let guard = self.supervisor.write_guard(&task.id).await;
        let Some(task) = self.get_task(&task.id).await else {
            return;
        };
        let id = task.id.clone();
        match blockcell_core::blocking::spawn_blocking(move || {
            let _guard = guard;
            store.save(&task)
        })
        .await
        {
            Ok(Ok(())) => {}
            Ok(Err(error)) => {
                tracing::warn!(%error, task_id = %id, "Failed to persist task record")
            }
            Err(error) => tracing::warn!(%error, task_id = %id, "Task persistence worker failed"),
        }
    }

    pub(super) async fn remove_task_record(&self, task_id: &str) {
        let Some(store) = self.record_store.clone() else {
            return;
        };
        let guard = self.supervisor.write_guard(task_id).await;
        let id = task_id.to_owned();
        match blockcell_core::blocking::spawn_blocking(move || {
            let _guard = guard;
            store.remove(&id)
        })
        .await
        {
            Ok(Ok(())) => {}
            Ok(Err(error)) => tracing::warn!(%error, task_id, "Failed to remove task record"),
            Err(error) => tracing::warn!(%error, task_id, "Task removal worker failed"),
        }
    }

    /// The selected backend owns resource location. The legacy workspace argument
    /// remains for caller compatibility and never selects a filesystem fallback.
    pub async fn restore_from_disk(&self, workspace_dir: &Path) -> usize {
        self.restore_from_disk_with_limit(workspace_dir, 1000).await
    }

    pub(super) async fn restore_from_disk_with_limit(
        &self,
        _workspace_dir: &Path,
        max_restore_tasks: usize,
    ) -> usize {
        let Some(store) = self.record_store.clone() else {
            tracing::warn!("Task record recovery requires an explicitly selected backend");
            return 0;
        };
        let mut records = match blockcell_core::blocking::spawn_blocking(move || store.list()).await
        {
            Ok(Ok(records)) => records,
            Ok(Err(error)) => {
                tracing::warn!(%error, "Failed to list persisted tasks");
                return 0;
            }
            Err(error) => {
                tracing::warn!(%error, "Task recovery worker failed");
                return 0;
            }
        };
        let mut count = 0;
        let mut limit_warned = false;
        loop {
            let next = blockcell_core::blocking::spawn_blocking(move || {
                let next = records.next();
                (records, next)
            })
            .await;
            let (remaining, record) = match next {
                Ok((remaining, Some(Ok(record)))) => (remaining, record),
                Ok((_, None)) => break,
                Ok((_, Some(Err(error)))) => {
                    tracing::warn!(%error, "Failed to enumerate task record");
                    break;
                }
                Err(error) => {
                    tracing::warn!(%error, "Task recovery worker failed");
                    break;
                }
            };
            records = remaining;
            let task = record.task;
            if is_terminal_status(&task.status) {
                self.remove_task_record(&record.record_id).await;
            } else if count < max_restore_tasks {
                // Recovery has no execution scheduler; unfinished records must
                // become visible Failed tasks rather than immortal queued work.
                let mut restored_task = task.clone();
                restored_task.status = TaskStatus::Failed;
                restored_task.started_at = None;
                restored_task.completed_at = Some(Utc::now());
                restored_task.progress = None;
                restored_task.result = None;
                restored_task.notified = false;
                restored_task.restored_after_restart = true;
                restored_task.error = Some(
                    "Task restored from disk after restart; not re-executed automatically"
                        .to_owned(),
                );
                self.tasks
                    .lock()
                    .await
                    .insert(task.id.clone(), restored_task.clone());
                self.persist_task_record(&restored_task).await;
                count += 1;
                tracing::info!(task_id = %task.id, agent_type = ?task.agent_type, "Restored unfinished task");
            } else if !limit_warned {
                limit_warned = true;
                tracing::warn!(
                    limit = max_restore_tasks,
                    "未完成任务恢复数量超过限制，额外任务保持在磁盘"
                );
            }
        }
        count
    }

    pub async fn cleanup_task_file(&self, _workspace_dir: &Path, task_id: &str) {
        self.remove_task_record(task_id).await;
    }

    /// 启动定期清理循环
    ///
    /// 每 60 秒清理 evict_after 已过期的任务，同时删除对应的 JSON 文件。
    /// agent 和 gateway 启动时都应调用。
    ///
    /// # Example
    /// ```rust,ignore
    /// let task_manager = Arc::new(TaskManager::new());
    /// let workspace_dir = paths.workspace();
    /// let cleanup_shutdown_rx = shutdown_tx.subscribe();
    /// task_manager.clone().spawn_cleanup_loop(&workspace_dir, cleanup_shutdown_rx);
    /// ```
    pub fn spawn_cleanup_loop(
        self: Arc<Self>,
        workspace_dir: &Path,
        mut shutdown_rx: broadcast::Receiver<()>,
    ) -> JoinHandle<()> {
        let workspace_dir = workspace_dir.to_path_buf();
        tokio::spawn(async move {
            let mut interval = tokio::time::interval(Duration::from_secs(60));
            loop {
                tokio::select! {
                    _ = interval.tick() => {
                        self.cleanup_evicted_tasks(&workspace_dir).await;
                        tracing::debug!("Completed eviction cleanup cycle");
                    }
                    _ = shutdown_rx.recv() => {
                        tracing::info!("cleanup_loop shutting down");
                        break;
                    }
                }
            }
        })
    }

    /// 清理过期任务（evict_after 已过）
    ///
    /// 同时清理对应的 JSON 持久化文件。
    pub async fn cleanup_evicted_tasks(&self, workspace_dir: &Path) {
        let now = Utc::now();
        let evicted_ids: Vec<String> = {
            let mut tasks = self.tasks.lock().await;
            let ids: Vec<String> = tasks
                .iter()
                .filter(|(_, t)| {
                    is_terminal_status(&t.status) && t.evict_after.is_some_and(|dt| dt <= now)
                })
                .map(|(id, _)| id.clone())
                .collect();
            // 从内存中移除
            for id in &ids {
                tasks.remove(id);
            }
            ids
        };

        // 清理对应的 message_queues 条目，防止内存泄漏
        if !evicted_ids.is_empty() {
            let mut queues = match self.message_queues.lock() {
                Ok(guard) => guard,
                Err(poisoned) => poisoned.into_inner(),
            };
            for id in &evicted_ids {
                queues.remove(id);
            }
        }
        if !evicted_ids.is_empty() {
            let mut tokens = match self.supervisor.tokens.lock() {
                Ok(guard) => guard,
                Err(poisoned) => poisoned.into_inner(),
            };
            for id in &evicted_ids {
                tokens.remove(id);
            }
        }

        // 清理对应的 JSON 文件
        for task_id in evicted_ids {
            self.cleanup_task_file(workspace_dir, &task_id).await;
        }
    }
}
