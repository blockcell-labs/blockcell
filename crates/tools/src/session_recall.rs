use crate::{Tool, ToolContext, ToolSchema};
use async_trait::async_trait;
use blockcell_core::Result;
use serde_json::{json, Value};

/// 通过缓存 ID 检索之前缓存的助手响应（列表/表格）。
///
/// 当 LLM 返回长编号列表或表格时，运行时会缓存完整内容
/// 并用包含 ref_id 的紧凑存根替换历史条目。
/// 当用户引用特定条目时，调用此工具获取完整内容。
///
/// ## 当前范围
/// 此工具恢复缓存的助手响应（assistant response cache），
/// 也支持通过 `tool:{id}` 格式的 ID 恢复磁盘持久化的大工具输出（`<persisted-output>` 存根）。
pub struct SessionRecallTool;

#[async_trait]
impl Tool for SessionRecallTool {
    fn schema(&self) -> ToolSchema {
        ToolSchema {
            name: "session_recall".to_string(),
            description: "从当前会话缓存中取回之前返回的完整列表/表格内容。\
                当历史消息中出现 [已缓存N条结果，ID: ref:XXXXXX] 时，使用此工具获取完整内容。\
                也支持通过 `tool:{id}` 格式的 ID 恢复磁盘持久化的大工具输出（`<persisted-output>` 存根）。\
                场景：用户询问某个列表的第N条、要求展示完整结果、引用之前搜索/查询的数据。"
                .to_string(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "id": {
                        "type": "string",
                        "description": "缓存内容的ID，格式为 ref:XXXXXX 或直接输入 XXXXXX（8位十六进制），\
                            也支持 tool:{id} 格式恢复持久化工具输出"
                    }
                },
                "required": ["id"]
            }),
        }
    }

    fn validate(&self, params: &Value) -> Result<()> {
        if params.get("id").and_then(|v| v.as_str()).is_none() {
            return Err(blockcell_core::Error::Tool(
                "session_recall: 缺少必填参数 'id'".to_string(),
            ));
        }
        Ok(())
    }

    fn prompt_rule(&self, _ctx: &crate::PromptContext) -> Option<String> {
        Some(
            "- **session_recall**: 当历史消息中出现 `[已缓存N条结果，ID: ref:XXXXXX]` 时，\
            调用此工具传入对应ID即可取回完整列表内容。\
            也支持 `tool:{id}` 格式恢复已持久化的工具输出（`<persisted-output>` 存根）。\
            用户说「第X条是什么」「完整列表」「显示全部」时优先调用此工具。"
                .to_string(),
        )
    }

    async fn execute(&self, ctx: ToolContext, params: Value) -> Result<Value> {
        let id = params
            .get("id")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_string();

        if id.is_empty() {
            return Ok(json!({
                "error": "缺少参数 id",
                "hint": "请提供缓存ID，例如: ref:a3f8c21e 或 tool:tool-xxx"
            }));
        }

        // 检查是否是持久化工具结果 ID
        if let Some(tool_id) = id.strip_prefix("tool:") {
            // 路径安全验证：拒绝包含路径遍历字符的 tool_id
            if tool_id.is_empty()
                || tool_id.contains("..")
                || tool_id.contains('/')
                || tool_id.contains('\\')
                || tool_id.contains('\0')
            {
                return Ok(json!({
                    "tool_id": tool_id,
                    "error": "无效的 tool_id，包含不安全字符",
                    "status": "invalid"
                }));
            }
            let Some(store) = ctx.tool_results.as_ref() else {
                return Ok(json!({
                    "tool_id": tool_id,
                    "error": "持久化工具输出后端不可用",
                    "status": "backend_unavailable"
                }));
            };

            // 对 session_key 做与写入侧 (response_cache::sanitize_session_key) 相同的清洗：
            // 前缀保留 48 字符 ascii 字母数字 + -_，附加 SHA-256 64 位哈希后缀保证唯一性
            // 防止不同会话（如 "a.b" 和 "a-b"）映射到同一目录
            // 直接复用 blockcell_core::stable_hash_session_key，保证与写入侧算法一致
            let session_id: String = {
                let clean: String = ctx
                    .session_key
                    .chars()
                    .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
                    .take(48)
                    .collect();
                let hash_suffix = blockcell_core::stable_hash_session_key(&ctx.session_key);
                if clean.is_empty() {
                    format!("session_{hash_suffix}")
                } else {
                    format!("{clean}_{hash_suffix}")
                }
            };

            // New references require an exact UUID. An invalid or expired
            // invocation must not silently return another turn's output.
            let found_content = if tool_id.contains(':') {
                match tool_id.rsplit_once(':') {
                    Some((base_id, uuid)) if !base_id.is_empty() && !uuid.is_empty() => store
                        .recall(&session_id, base_id, Some(uuid))
                        .await
                        .ok()
                        .flatten(),
                    _ => None,
                }
            } else {
                store
                    .recall(&session_id, tool_id, None)
                    .await
                    .ok()
                    .flatten()
            };
            // Preserve the tool's existing best-effort not_found response on
            // read failures, without trying another backend or global directory.

            return match found_content {
                Some(content) => Ok(json!({
                    "tool_id": tool_id,
                    "content": content,
                    "status": "found"
                })),
                None => Ok(json!({
                    "tool_id": tool_id,
                    "error": "未找到持久化工具输出，可能已被清理",
                    "status": "not_found"
                })),
            };
        }

        let cache = match &ctx.response_cache {
            Some(c) => c,
            None => {
                return Ok(json!({
                    "error": "响应缓存不可用",
                    "hint": "当前会话未启用响应缓存"
                }));
            }
        };

        let result_json = cache.recall_json(&ctx.session_key, &id);
        // Parse and return as Value so it doesn't get double-encoded
        Ok(serde_json::from_str(&result_json).unwrap_or_else(|_| json!({"raw": result_json})))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn context(
        workspace: &std::path::Path,
        store: Option<blockcell_runtime_api::tool_results::ToolResultStoreHandle>,
    ) -> ToolContext {
        ToolContext {
            workspace: workspace.to_path_buf(),
            sandbox_writable_roots: None,
            base: workspace.to_path_buf(),
            builtin_skills_dir: None,
            active_skill_dir: None,
            session_key: "cli:a.b".into(),
            channel: "cli".into(),
            account_id: None,
            sender_id: None,
            sender_role: None,
            chat_id: "chat".into(),
            config: blockcell_core::Config::default(),
            permissions: blockcell_core::types::PermissionSet::new(),
            task_manager: None,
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
            tool_results: store,
            runtime_handle: None,
            agent_identity: None,
            skill_mutex: None,
            agent_type_registry: None,
            evolution_workflow_store: None,
        }
    }

    fn session_directory(key: &str) -> String {
        let prefix: String = key
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
            .take(48)
            .collect();
        format!("{prefix}_{}", blockcell_core::stable_hash_session_key(key))
    }

    #[tokio::test]
    async fn selected_backend_recall_preserves_uuid_and_session_isolation() {
        use blockcell_runtime_api::tool_results::ToolResultStoreOps;
        use blockcell_storage::tool_results::LocalToolResultStore;
        let root = tempfile::tempdir().unwrap();
        let selected = std::sync::Arc::new(LocalToolResultStore::new(root.path().join("selected")));
        let decoy = LocalToolResultStore::new(root.path().join("runtime"));
        let session = session_directory("cli:a.b");
        selected
            .persist("original🦀\r\n", &session, "call", "first")
            .await
            .unwrap();
        selected
            .persist("second invocation", &session, "call", "second")
            .await
            .unwrap();
        decoy
            .persist("wrong local result", &session, "call", "first")
            .await
            .unwrap();
        let ctx = context(&root.path().join("runtime"), Some(selected));
        let result = SessionRecallTool
            .execute(ctx.clone(), json!({"id":"tool:call:first"}))
            .await
            .unwrap();
        assert_eq!(result["status"], "found");
        assert_eq!(result["content"], "original🦀\r\n");
        let missing = SessionRecallTool
            .execute(ctx.clone(), json!({"id":"tool:call:missing"}))
            .await
            .unwrap();
        assert_eq!(
            missing["status"], "not_found",
            "exact UUID must never fall back to another invocation"
        );
        let mut other = ctx;
        other.session_key = "cli:ab".into();
        let isolated = SessionRecallTool
            .execute(other, json!({"id":"tool:call:first"}))
            .await
            .unwrap();
        assert_eq!(
            isolated["status"], "not_found",
            "identical sanitized prefixes must remain isolated by raw-session hash"
        );
    }

    #[tokio::test]
    async fn absent_backend_never_reads_local_tool_results() {
        use blockcell_runtime_api::tool_results::ToolResultStoreOps;
        let root = tempfile::tempdir().unwrap();
        let local =
            blockcell_storage::tool_results::LocalToolResultStore::new(root.path().to_path_buf());
        local
            .persist(
                "must not read",
                &session_directory("cli:a.b"),
                "call",
                "first",
            )
            .await
            .unwrap();
        let result = SessionRecallTool
            .execute(context(root.path(), None), json!({"id":"tool:call:first"}))
            .await
            .unwrap();
        assert_eq!(result["status"], "backend_unavailable");
        assert!(result.get("content").is_none());
    }

    #[test]
    fn test_schema() {
        let tool = SessionRecallTool;
        let schema = tool.schema();
        assert_eq!(schema.name, "session_recall");
        assert!(schema.parameters.get("properties").is_some());
    }

    #[test]
    fn test_validate_ok() {
        let tool = SessionRecallTool;
        assert!(tool.validate(&json!({"id": "ref:a1b2c3d4"})).is_ok());
    }

    #[test]
    fn test_validate_missing_id() {
        let tool = SessionRecallTool;
        assert!(tool.validate(&json!({})).is_err());
    }
}
