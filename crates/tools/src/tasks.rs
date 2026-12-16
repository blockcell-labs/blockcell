use async_trait::async_trait;
use blockcell_core::{Error, Result};
use serde_json::{json, Value};

use crate::{Tool, ToolContext, ToolSchema};

/// Separate task-domain errors from invocation errors at the tool boundary.
fn task_tool_output(mut task: Value) -> Value {
    if let Some(object) = task.as_object_mut() {
        if let Some(error) = object.remove("error") {
            object.insert("task_error".to_string(), error);
        }
    }
    task
}

/// Tool for listing and querying background tasks.
pub struct ListTasksTool;

#[async_trait]
impl Tool for ListTasksTool {
    fn schema(&self) -> ToolSchema {
        ToolSchema {
            name: "list_tasks".to_string(),
            description: "List background tasks (subagent jobs). Shows task status, progress, and results. task_error contains the task's failure or cancellation reason, not a tool invocation failure; invocation failures are returned separately as errors. Use this when the user asks about ongoing work or task progress.".to_string(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "wait_ms": {
                        "type":"integer", "minimum":0, "maximum":90000,
                        "description":"Desktop project: wait up to this many milliseconds for this turn's delegated tasks before listing. Use 0 for immediate status."
                    },
                    "task_id": {
                        "type": "string",
                        "description": "Optional: get details for a specific task by ID"
                    },
                    "status": {
                        "type": "string",
                        "enum": ["queued", "running", "completed", "failed", "cancelled", "all"],
                        "description": "Filter by status (default: all)"
                    }
                },
                "required": []
            }),
        }
    }

    fn validate(&self, _params: &Value) -> Result<()> {
        Ok(())
    }

    async fn execute(&self, ctx: ToolContext, params: Value) -> Result<Value> {
        let tm = ctx
            .task_manager
            .as_ref()
            .ok_or_else(|| Error::Tool("Task manager not available".to_string()))?;

        // If a specific task_id is requested
        if let Some(task_id) = params.get("task_id").and_then(|v| v.as_str()) {
            return match tm.get_task_json(task_id).await {
                Some(task) => Ok(task_tool_output(task)),
                None => Err(Error::NotFound(format!("Task not found: {}", task_id))),
            };
        }

        // List tasks with optional status filter
        let status_filter = params.get("status").and_then(|v| v.as_str()).and_then(|s| {
            if s == "all" {
                None
            } else {
                Some(s.to_string())
            }
        });

        let mut tasks = tm.list_tasks_json(status_filter).await;
        if let Some(entries) = tasks.as_array_mut() {
            for task in entries {
                *task = task_tool_output(task.take());
            }
        }
        let summary = tm.summary_json().await;

        Ok(json!({
            "summary": summary,
            "tasks": tasks
        }))
    }
}

/// Cancels tasks through the standard policy, admission and audit pipeline.
pub struct CancelTaskTool;

#[async_trait]
impl Tool for CancelTaskTool {
    fn schema(&self) -> ToolSchema {
        ToolSchema {
            name: "cancel_task".to_string(),
            description: "Cancel a queued or running background task owned by this conversation. Stops execution; inspect its cancelled status with list_tasks. task_error contains the task's failure or cancellation reason, not a tool invocation failure; invocation failures are returned separately as errors.".to_string(),
            parameters: json!({
                "type": "object",
                "properties": {"task_id": {"type": "string", "minLength": 1}},
                "required": ["task_id"],
                "additionalProperties": false
            }),
        }
    }

    fn validate(&self, params: &Value) -> Result<()> {
        if params
            .get("task_id")
            .and_then(Value::as_str)
            .is_none_or(|id| id.trim().is_empty())
        {
            return Err(Error::Validation(
                "A non-empty task_id is required".to_string(),
            ));
        }
        Ok(())
    }

    async fn execute(&self, ctx: ToolContext, params: Value) -> Result<Value> {
        self.validate(&params)?;
        let manager = ctx
            .task_manager
            .as_ref()
            .ok_or_else(|| Error::Tool("Task manager not available".to_string()))?;
        let task_id = params["task_id"].as_str().unwrap();
        manager.cancel_task(task_id).await?;
        manager
            .get_task_json(task_id)
            .await
            .map(task_tool_output)
            .ok_or_else(|| Error::NotFound(format!("Task not found: {}", task_id)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::TaskManagerOps;
    use serde_json::json;
    use std::sync::{Arc, Mutex};

    struct FakeTaskManager {
        tasks: Mutex<Vec<Value>>,
    }

    #[async_trait]
    impl TaskManagerOps for FakeTaskManager {
        async fn list_tasks_json(&self, status_filter: Option<String>) -> Value {
            Value::Array(
                self.tasks
                    .lock()
                    .unwrap()
                    .iter()
                    .filter(|task| {
                        status_filter
                            .as_deref()
                            .is_none_or(|status| task["status"] == status)
                    })
                    .cloned()
                    .collect(),
            )
        }

        async fn get_task_json(&self, task_id: &str) -> Option<Value> {
            self.tasks
                .lock()
                .unwrap()
                .iter()
                .find(|task| task["id"] == task_id)
                .cloned()
        }

        async fn summary_json(&self) -> Value {
            json!({"queued": 0, "running": 0, "completed": 0, "failed": 1,
                "cancelled": 1, "total": 2})
        }

        async fn cancel_task(&self, task_id: &str) -> Result<()> {
            if task_id == "forbidden" {
                return Err(Error::PermissionDenied(
                    "Task belongs to another conversation".into(),
                ));
            }
            let mut tasks = self.tasks.lock().unwrap();
            let task = tasks
                .iter_mut()
                .find(|task| task["id"] == task_id)
                .ok_or_else(|| Error::NotFound(format!("Task not found: {}", task_id)))?;
            task["status"] = json!("cancelled");
            task["error"] = json!("Cancelled by user");
            Ok(())
        }

        async fn send_message(&self, _task_id: &str, _message: String) -> Result<()> {
            unreachable!("task tools do not send messages")
        }

        async fn is_one_shot_task(&self, _task_id: &str) -> bool {
            unreachable!("task tools do not inspect one-shot policy")
        }

        fn register_shell_process(&self, _session_id: &str, _pid: u32) {
            unreachable!("task tools do not register shell processes")
        }

        fn unregister_shell_process(&self, _session_id: &str) {
            unreachable!("task tools do not unregister shell processes")
        }
    }

    fn task_record(status: &str, error: Value) -> Value {
        json!({
            "id": status,
            "label": "background work",
            "task": "Inspect a fixture",
            "status": status,
            "created_at": "2026-12-11T00:00:00Z",
            "started_at": "2026-12-11T00:00:01Z",
            "completed_at": "2026-12-11T00:00:02Z",
            "progress": "partial progress",
            "result": {"error": "nested result data", "items": [1, 2]},
            "error": error,
            "agent_id": "worker",
            "agent_type": "general",
            "one_shot": false,
            "origin_channel": "test",
            "origin_chat_id": "chat"
        })
    }

    fn context(manager: Arc<FakeTaskManager>) -> ToolContext {
        ToolContext {
            workspace: Default::default(),
            sandbox_writable_roots: None,
            base: Default::default(),
            builtin_skills_dir: None,
            active_skill_dir: None,
            session_key: "task-tests".into(),
            channel: "test".into(),
            account_id: None,
            sender_id: None,
            sender_role: None,
            chat_id: "chat".into(),
            config: Default::default(),
            permissions: Default::default(),
            task_manager: Some(manager),
            memory_store: None,
            memory_file_store: None,
            ghost_memory_lifecycle: None,
            skill_file_store: None,
            session_search: None,
            outbound_tx: None,
            capability_registry: None,
            core_evolution: None,
            event_emitter: None,
            channel_contacts_file: None,
            channel_contacts: None,
            response_cache: None,
            tool_results: None,
            runtime_handle: None,
            agent_identity: None,
            skill_mutex: None,
            agent_type_registry: None,
            evolution_workflow_store: None,
        }
    }

    fn assert_task_output(output: Value, mut expected: Value) {
        let error = expected.as_object_mut().unwrap().remove("error").unwrap();
        assert!(
            output.get("error").is_none(),
            "domain error is not a call error"
        );
        assert_eq!(output["task_error"], error);
        expected["task_error"] = error;
        assert_eq!(output, expected, "all other task fields must be preserved");
    }

    #[tokio::test]
    async fn test_query_terminal_tasks_normalizes_domain_error() {
        for (status, error) in [
            ("cancelled", json!("Cancelled by user")),
            ("failed", json!("Worker failed")),
            ("completed", Value::Null),
        ] {
            let record = task_record(status, error);
            let manager = Arc::new(FakeTaskManager {
                tasks: Mutex::new(vec![record.clone()]),
            });
            let output = ListTasksTool
                .execute(context(manager.clone()), json!({"task_id": status}))
                .await
                .expect("querying a terminal task must succeed");
            assert_task_output(output, record.clone());
            assert_eq!(manager.get_task_json(status).await, Some(record));
        }
    }

    #[tokio::test]
    async fn test_cancel_task_normalizes_domain_error() {
        let record = task_record("running", Value::Null);
        let manager = Arc::new(FakeTaskManager {
            tasks: Mutex::new(vec![record]),
        });
        let output = CancelTaskTool
            .execute(context(manager.clone()), json!({"task_id": "running"}))
            .await
            .expect("cancellation must succeed");
        let stored = manager.get_task_json("running").await.unwrap();
        assert_eq!(stored["status"], "cancelled");
        assert_eq!(stored["error"], "Cancelled by user");
        assert_task_output(output, stored);
    }

    #[tokio::test]
    async fn test_list_tasks_normalizes_entries_and_preserves_summary() {
        let records = vec![
            task_record("cancelled", json!("Cancelled by user")),
            task_record("failed", json!("Worker failed")),
        ];
        let manager = Arc::new(FakeTaskManager {
            tasks: Mutex::new(records.clone()),
        });
        for status in ["all", "failed"] {
            let output = ListTasksTool
                .execute(context(manager.clone()), json!({"status": status}))
                .await
                .unwrap();
            assert_eq!(output["summary"], manager.summary_json().await);
            let expected: Vec<_> = records
                .iter()
                .filter(|task| status == "all" || task["status"] == status)
                .collect();
            let tasks = output["tasks"].as_array().unwrap();
            assert_eq!(tasks.len(), expected.len());
            for (task, record) in tasks.iter().zip(expected) {
                assert_task_output(task.clone(), record.clone());
            }
        }
        assert_eq!(manager.list_tasks_json(None).await, json!(records));
    }

    #[tokio::test]
    async fn test_missing_and_forbidden_tasks_remain_errors() {
        let manager = Arc::new(FakeTaskManager {
            tasks: Mutex::new(vec![]),
        });
        for task_id in ["missing", "forbidden"] {
            let query = ListTasksTool
                .execute(context(manager.clone()), json!({"task_id": task_id}))
                .await;
            assert!(matches!(query, Err(Error::NotFound(_))));
            let cancellation = CancelTaskTool
                .execute(context(manager.clone()), json!({"task_id": task_id}))
                .await;
            if task_id == "forbidden" {
                assert!(matches!(cancellation, Err(Error::PermissionDenied(_))));
            } else {
                assert!(matches!(cancellation, Err(Error::NotFound(_))));
            }
        }
    }

    #[test]
    fn test_list_tasks_schema() {
        let tool = ListTasksTool;
        let schema = tool.schema();
        assert_eq!(schema.name, "list_tasks");
    }

    #[test]
    fn test_list_tasks_validate() {
        let tool = ListTasksTool;
        assert!(tool.validate(&json!({})).is_ok());
        assert!(tool.validate(&json!({"task_id": "abc"})).is_ok());
        assert!(tool.validate(&json!({"status": "running"})).is_ok());
    }
}
