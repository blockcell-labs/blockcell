use super::{OriginScopedTaskManager, TaskInfo, TaskManager, TaskOrigin, TaskStatus};
use async_trait::async_trait;
use blockcell_core::Error;
use blockcell_runtime_api::TaskManagerOps;
use serde_json::{json, Value};

impl OriginScopedTaskManager {
    pub fn new(inner: TaskManager, origin: TaskOrigin) -> Self {
        Self { inner, origin }
    }

    async fn get_owned_task(&self, task_id: &str) -> Option<TaskInfo> {
        self.inner
            .get_task(task_id)
            .await
            .filter(|task| task.belongs_to_origin(&self.origin))
    }
}

fn parse_task_status(status: &str) -> Option<TaskStatus> {
    match status {
        "queued" => Some(TaskStatus::Queued),
        "running" => Some(TaskStatus::Running),
        "completed" => Some(TaskStatus::Completed),
        "failed" => Some(TaskStatus::Failed),
        "cancelled" => Some(TaskStatus::Cancelled),
        _ => None,
    }
}

fn task_list_json(tasks: &[TaskInfo]) -> Value {
    Value::Array(tasks.iter().map(task_summary_json).collect())
}

fn status_counts_json(
    queued: usize,
    running: usize,
    completed: usize,
    failed: usize,
    cancelled: usize,
) -> Value {
    json!({
        "queued": queued,
        "running": running,
        "completed": completed,
        "failed": failed,
        "cancelled": cancelled,
        "total": queued + running + completed + failed + cancelled
    })
}

fn task_summary_json(t: &TaskInfo) -> Value {
    json!({
        "id": t.id,
        "label": t.label,
        "task": t.task_description,
        "status": t.status.to_string(),
        "created_at": t.created_at.to_rfc3339(),
        "started_at": t.started_at.map(|d| d.to_rfc3339()),
        "completed_at": t.completed_at.map(|d| d.to_rfc3339()),
        "progress": t.progress,
        "result": t.result,
        "error": t.error,
        "agent_id": t.agent_id,
        "agent_type": t.agent_type,
        "one_shot": t.one_shot,
    })
}

fn task_detail_json(t: &TaskInfo) -> Value {
    let mut value = task_summary_json(t);
    if let Some(object) = value.as_object_mut() {
        object.insert("origin_channel".to_string(), json!(t.origin_channel));
        object.insert("origin_chat_id".to_string(), json!(t.origin_chat_id));
    }
    value
}

#[async_trait]
impl TaskManagerOps for OriginScopedTaskManager {
    async fn cancel_task(&self, task_id: &str) -> Result<(), Error> {
        let task = self
            .get_owned_task(task_id)
            .await
            .ok_or_else(|| Error::NotFound(format!("Task not found: {}", task_id)))?;
        if task.status == TaskStatus::Cancelled {
            return Ok(());
        }
        self.inner.cancel_task(task_id).await
    }

    async fn list_tasks_json(&self, status_filter: Option<String>) -> Value {
        let filter = status_filter.as_deref().and_then(parse_task_status);
        let tasks = self
            .inner
            .list_tasks_for_origin(&self.origin, filter.as_ref())
            .await;
        task_list_json(&tasks)
    }

    async fn get_task_json(&self, task_id: &str) -> Option<Value> {
        self.get_owned_task(task_id)
            .await
            .as_ref()
            .map(task_detail_json)
    }

    async fn summary_json(&self) -> Value {
        let (queued, running, completed, failed) =
            self.inner.summary_for_origin(&self.origin).await;
        let cancelled = self
            .inner
            .list_tasks_for_origin(&self.origin, Some(&TaskStatus::Cancelled))
            .await
            .len();
        status_counts_json(queued, running, completed, failed, cancelled)
    }

    async fn send_message(&self, task_id: &str, message: String) -> Result<(), Error> {
        if self.get_owned_task(task_id).await.is_none() {
            return Err(Error::NotFound(format!("Task not found: {}", task_id)));
        }
        self.inner.send_message(task_id, message).await
    }

    async fn is_one_shot_task(&self, task_id: &str) -> bool {
        self.get_owned_task(task_id)
            .await
            .is_some_and(|task| task.one_shot)
    }

    fn register_shell_process(&self, session_id: &str, pid: u32) {
        self.inner.register_shell_process(session_id, pid);
    }

    fn unregister_shell_process(&self, session_id: &str) {
        self.inner.unregister_shell_process(session_id);
    }
}

#[async_trait]
impl TaskManagerOps for TaskManager {
    async fn cancel_task(&self, task_id: &str) -> Result<(), Error> {
        TaskManager::cancel_task(self, task_id).await
    }

    async fn list_tasks_json(&self, status_filter: Option<String>) -> Value {
        let filter = status_filter.as_deref().and_then(parse_task_status);
        let tasks = self.list_tasks(filter.as_ref()).await;
        task_list_json(&tasks)
    }

    async fn get_task_json(&self, task_id: &str) -> Option<Value> {
        self.get_task(task_id).await.as_ref().map(task_detail_json)
    }

    async fn summary_json(&self) -> Value {
        let (queued, running, completed, failed_with_cancelled) = self.summary().await;
        let cancelled = self.list_tasks(Some(&TaskStatus::Cancelled)).await.len();
        let failed = failed_with_cancelled.saturating_sub(cancelled);
        status_counts_json(queued, running, completed, failed, cancelled)
    }

    async fn send_message(&self, task_id: &str, message: String) -> Result<(), Error> {
        self.send_message(task_id, message).await
    }

    async fn is_one_shot_task(&self, task_id: &str) -> bool {
        self.is_one_shot_task(task_id).await
    }

    fn register_shell_process(&self, session_id: &str, pid: u32) {
        self.register_shell_process(session_id, pid);
    }

    fn unregister_shell_process(&self, session_id: &str) {
        self.unregister_shell_process(session_id);
    }
}
