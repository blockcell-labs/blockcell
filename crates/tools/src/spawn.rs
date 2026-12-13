use async_trait::async_trait;
use blockcell_core::{Error, Result};
use serde_json::{json, Value};

use crate::{Tool, ToolContext, ToolSchema};

pub struct SpawnTool;

#[async_trait]
impl Tool for SpawnTool {
    fn command_operation(&self, _params: &Value) -> crate::evidence::CommandOperation {
        crate::evidence::CommandOperation::Opaque
    }
    fn schema(&self) -> ToolSchema {
        ToolSchema {
            name: "spawn".to_string(),
            description: "Spawn a background sub-agent to execute a skill or long-running task. \
                **Preferred usage**: set `skill_name` to run a named skill (e.g. stock_analysis, crypto_tracker) — \
                the sub-agent will route that skill through the unified skill kernel. \
                Use `task` (text description) only when no matching skill exists. \
                DO NOT use spawn if you can answer the user directly — only for async workloads that should not block the current reply.".to_string(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "skill_name": {
                        "type": "string",
                        "description": "Name of a skill to execute (e.g. 'stock_analysis', 'crypto_tracker'). \
                            When set, the sub-agent forces that skill name and runs the normal skill flow. \
                            PREFERRED over task description when a matching skill exists."
                    },
                    "params": {
                        "type": "object",
                        "description": "Parameters to pass to the skill (when skill_name is set). \
                            E.g. {\"query\": \"云天化\", \"user_query\": \"分析云天化涨停原因\", \"symbol\": \"600096\"}"
                    },
                    "task": {
                        "type": "string",
                        "description": "Task description for the sub-agent (used when no skill_name is given)"
                    },
                    "label": {
                        "type": "string",
                        "description": "Optional label for identifying this task"
                    }
                },
                "required": []
            }),
        }
    }

    fn prompt_rule(&self, _ctx: &crate::PromptContext) -> Option<String> {
        Some("- **`spawn` 互斥原则**: `spawn` 只用于用户明确要求后台执行、或任务需要数分钟以上的真正异步场景。**禁止**在同一轮对话中既直接回复用户又 spawn 子任务做同样的事——二者必须二选一：能直接回答就直接回答，不能直接回答才 spawn 并告知用户「正在后台处理」。".to_string())
    }

    fn validate(&self, params: &Value) -> Result<()> {
        let has_skill = params
            .get("skill_name")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .is_some();
        let has_task = params
            .get("task")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .is_some();
        if !has_skill && !has_task {
            return Err(Error::Validation(
                "Either 'skill_name' or 'task' is required".to_string(),
            ));
        }
        Ok(())
    }

    async fn execute(&self, ctx: ToolContext, params: Value) -> Result<Value> {
        // ===== 检查 spawn 权限（防御性检查，与 AgentTool 保持一致） =====
        if !ctx.can_spawn_subagent() {
            return Ok(json!({
                "error": "Cannot spawn subagent",
                "reason": "ForkChild 和 ONE_SHOT Agent 不能继续 spawn 子 Agent",
                "hint": "请直接使用工具 (Read, Grep, Write, Edit)"
            }));
        }

        let skill_name = params
            .get("skill_name")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty());

        let (task, label) = if let Some(skill) = skill_name {
            // Skill-based spawn: pass only the skill name plus user-facing query text.
            // The subagent runtime then routes through the normal unified skill kernel.
            let skill_params = params.get("params").cloned().unwrap_or(json!({}));
            let label = params
                .get("label")
                .and_then(|v| v.as_str())
                .unwrap_or(skill);
            let user_query = skill_params
                .get("user_query")
                .or_else(|| skill_params.get("query"))
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let mut task = format!("__SKILL_EXEC__:{}:{}", skill, user_query);
            // If 'task' is also provided, append as additional context so it isn't silently dropped
            if let Some(extra) = params
                .get("task")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
            {
                task = format!("{}\n[additional context]: {}", task, extra);
            }
            (task, label)
        } else {
            let task = params["task"].as_str().unwrap_or("");
            let label = params
                .get("label")
                .and_then(|v| v.as_str())
                .unwrap_or("subagent");
            (task.to_owned(), label)
        };
        let runtime = ctx
            .runtime_handle
            .as_ref()
            .ok_or_else(|| Error::Tool("Subagent provider unavailable".into()))?;
        let handle = runtime
            .subagents()
            .spawn(
                blockcell_runtime_api::subagent::SubagentRequest::independent(task, label.into()),
            )
            .await?;
        Ok(json!({"task_id": handle.id(), "label": label, "status": "running"}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use blockcell_core::Config;
    use blockcell_runtime_api::subagent::*;
    use serde_json::json;
    use std::path::PathBuf;
    use std::sync::{Arc, Mutex};

    #[derive(Clone)]
    struct CaptureProvider {
        captured_task: Arc<Mutex<Option<String>>>,
    }

    impl blockcell_runtime_api::RuntimeHandle for CaptureProvider {
        fn subagents(&self) -> Arc<dyn SubagentProvider> {
            Arc::new(self.clone())
        }
        fn context_window_snapshot(&self, _: &str) -> blockcell_core::ContextWindowSnapshot {
            unreachable!()
        }
    }

    #[async_trait]
    impl SubagentProvider for CaptureProvider {
        fn name(&self) -> &'static str {
            "capture"
        }
        async fn spawn(&self, request: SubagentRequest) -> Result<Box<dyn SubagentHandle>> {
            assert_eq!(request.kind, SubagentKind::Independent);
            assert_eq!(request.permissions.tools, ToolGrant::Independent);
            *self.captured_task.lock().unwrap() = Some(request.prompt);
            Ok(Box::new(Captured(SubagentLineage {
                agent_id: "task".into(),
                parent_session_id: "session".into(),
                parent_agent_id: None,
            })))
        }
    }

    struct Captured(SubagentLineage);
    #[async_trait]
    impl SubagentHandle for Captured {
        fn id(&self) -> &str {
            &self.0.agent_id
        }
        fn lineage(&self) -> &SubagentLineage {
            &self.0
        }
        async fn status(&self) -> SubagentStatus {
            SubagentStatus::Running
        }
        async fn cancel(&self) {}
        async fn result(&self) -> Result<String> {
            unreachable!()
        }
    }

    #[test]
    fn test_spawn_schema() {
        let tool = SpawnTool;
        let schema = tool.schema();
        assert_eq!(schema.name, "spawn");
    }

    #[test]
    fn test_spawn_validate() {
        let tool = SpawnTool;
        // task only
        assert!(tool.validate(&json!({"task": "do something"})).is_ok());
        // skill_name only
        assert!(tool
            .validate(&json!({"skill_name": "stock_analysis"}))
            .is_ok());
        // both
        assert!(tool
            .validate(&json!({"skill_name": "stock_analysis", "task": "fallback"}))
            .is_ok());
        // neither — error
        assert!(tool.validate(&json!({})).is_err());
        // empty strings — error
        assert!(tool
            .validate(&json!({"skill_name": "", "task": ""}))
            .is_err());
    }

    #[tokio::test]
    async fn test_spawn_execute_formats_skill_task_without_legacy_params_blob() {
        let captured_task = Arc::new(Mutex::new(None));
        let tool = SpawnTool;
        let ctx = ToolContext {
            workspace: PathBuf::from("/tmp/workspace"),
            sandbox_writable_roots: None,
            base: PathBuf::from("/tmp/blockcell"),
            builtin_skills_dir: None,
            active_skill_dir: None,
            session_key: "cli:test".to_string(),
            channel: "cli".to_string(),
            account_id: None,
            sender_id: None,
            sender_role: None,
            chat_id: "chat-1".to_string(),
            config: Config::default(),
            permissions: blockcell_core::types::PermissionSet::new(),
            task_manager: None,
            memory_store: None,
            memory_file_store: None,
            ghost_memory_lifecycle: None,
            skill_file_store: None,
            session_search: None,
            outbound_tx: None,
            runtime_handle: Some(Arc::new(CaptureProvider {
                captured_task: Arc::clone(&captured_task),
            })),
            capability_registry: None,
            core_evolution: None,
            event_emitter: None,
            channel_contacts_file: None,
            channel_contacts: None,
            response_cache: None,
            tool_results: None,
            agent_identity: Some(blockcell_core::AgentIdentity::lead(
                "test-agent".to_string(),
                "lead".to_string(),
            )),
            skill_mutex: None,
            agent_type_registry: None,
            evolution_workflow_store: None,
        };

        tool.execute(
            ctx,
            json!({
                "skill_name": "weather",
                "params": {
                    "user_query": "北京天气"
                }
            }),
        )
        .await
        .expect("spawn should succeed");

        assert_eq!(
            captured_task.lock().expect("capture lock").as_deref(),
            Some("__SKILL_EXEC__:weather:北京天气")
        );
    }

    #[tokio::test]
    async fn test_spawn_rejected_for_fork_child() {
        let captured_task = Arc::new(Mutex::new(None));
        let tool = SpawnTool;
        let ctx = ToolContext {
            workspace: PathBuf::from("/tmp/workspace"),
            sandbox_writable_roots: None,
            base: PathBuf::from("/tmp/blockcell"),
            builtin_skills_dir: None,
            active_skill_dir: None,
            session_key: "cli:test".to_string(),
            channel: "cli".to_string(),
            account_id: None,
            sender_id: None,
            sender_role: None,
            chat_id: "chat-1".to_string(),
            config: Config::default(),
            permissions: blockcell_core::types::PermissionSet::new(),
            task_manager: None,
            memory_store: None,
            memory_file_store: None,
            ghost_memory_lifecycle: None,
            skill_file_store: None,
            session_search: None,
            outbound_tx: None,
            runtime_handle: Some(Arc::new(CaptureProvider {
                captured_task: Arc::clone(&captured_task),
            })),
            capability_registry: None,
            core_evolution: None,
            event_emitter: None,
            channel_contacts_file: None,
            channel_contacts: None,
            response_cache: None,
            tool_results: None,
            agent_identity: Some(blockcell_core::AgentIdentity::fork_child(
                "fork-1".to_string(),
                "parent-session".to_string(),
            )),
            skill_mutex: None,
            agent_type_registry: None,
            evolution_workflow_store: None,
        };

        let result = tool
            .execute(
                ctx,
                json!({
                    "skill_name": "weather",
                    "params": {
                        "user_query": "北京天气"
                    }
                }),
            )
            .await
            .expect("spawn execute should return Ok");

        // ForkChild should be rejected — result is a JSON error, not a spawn
        assert!(result.get("error").is_some());
        assert_eq!(result["error"].as_str(), Some("Cannot spawn subagent"));
        assert!(captured_task.lock().expect("capture lock").is_none());
    }
}
