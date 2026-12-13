use super::util::{
    format_bytes, format_chars, generate_preview, sanitize_session_key, sanitize_tool_use_id,
};
use std::path::PathBuf;

use blockcell_runtime_api::tool_results::ToolResultStoreOps;

/// 工具结果存储子目录名
pub const TOOL_RESULTS_SUBDIR: &str = "tool-results";

/// 持久化结果信息
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct PersistedToolResult {
    /// 持久化文件路径
    pub filepath: PathBuf,
    /// 原始内容大小（字节数，content.len()）
    pub original_size_bytes: usize,
    /// 是否为 JSON 格式（数组内容）
    pub is_json: bool,
    /// 预览内容
    pub preview: String,
    /// 是否有更多内容被截断
    pub has_more: bool,
    /// 可召回引用 ID，格式为 `tool:{sanitized_tool_use_id}`
    /// session_recall 工具通过此 ID 恢复完整输出
    pub tool_ref: String,
}

/// 持久化失败的错误结果
#[derive(Debug, Clone)]
pub struct PersistToolResultError {
    pub error: String,
}

/// 持久化输出标签
pub const PERSISTED_OUTPUT_TAG: &str = "<persisted-output>";
pub const PERSISTED_OUTPUT_CLOSING_TAG: &str = "</persisted-output>";

/// 内存保留标签（当磁盘持久化失败时使用）
pub const MEMORY_FALLBACK_TAG: &str = "<memory-fallback>";
pub const MEMORY_FALLBACK_CLOSING_TAG: &str = "</memory-fallback>";

/// 磁盘持久化失败时的警告消息
pub const DISK_PERSIST_FAILED_WARNING: &str =
    "Warning: Disk persistence failed. Content preserved in memory preview.";

/// 构建内存 fallback 替换消息（当磁盘持久化失败时）
///
/// 包含预览内容，告知用户磁盘持久化失败但数据已通过预览保留。
pub(super) fn build_memory_fallback_message(
    content: &str,
    tool_use_id: &str,
    preview_size_chars: usize,
) -> String {
    // 清理 tool_use_id 以防止换行符注入到日志/显示中
    let safe_tool_use_id = sanitize_tool_use_id(tool_use_id);

    let (preview, has_more) = generate_preview(content, preview_size_chars);

    let mut message = format!(
        "{}\n{}\n\nTool ID: {}\nPreview (first {}):\n{}",
        MEMORY_FALLBACK_TAG,
        DISK_PERSIST_FAILED_WARNING,
        safe_tool_use_id,
        format_chars(preview_size_chars),
        preview
    );
    if has_more {
        message.push_str("\n... (content truncated due to disk error)");
    }
    message.push('\n');
    message.push_str(MEMORY_FALLBACK_CLOSING_TAG);
    message
}

/// 构建大结果消息（含可召回 tool: 引用）
///
/// 生成的 stub 包含 `tool:{id}` 格式的引用，用户可通过
/// `session_recall(id="tool:{id}")` 恢复完整输出。
pub fn build_large_tool_result_message(
    result: &PersistedToolResult,
    preview_size_chars: usize,
) -> String {
    let mut message = format!(
        "{}\nOutput too large ({}). Full output saved to: {}\n\
         Tool ID: {}\n\
         Recall with: session_recall(id=\"{}\")\n\n",
        PERSISTED_OUTPUT_TAG,
        format_bytes(result.original_size_bytes),
        result.filepath.display(),
        result.tool_ref,
        result.tool_ref,
    );
    message.push_str(&format!(
        "Preview (first {}):\n{}",
        format_chars(preview_size_chars),
        result.preview
    ));
    if result.has_more {
        message.push_str("\n...\n");
    } else {
        message.push('\n');
    }
    message.push_str(PERSISTED_OUTPUT_CLOSING_TAG);
    message
}

/// 持久化工具结果到磁盘
///
/// 统一写入 `.tool_results/` 目录，与 `try_persist_large_tool_result` 使用相同的
/// 路径格式，确保 `session_recall` 工具可通过 `tool:{id}` 恢复完整输出。
/// 每次调用生成唯一 UUID 后缀，防止重复 tool_use_id 导致文件覆盖。
pub async fn persist_tool_result(
    content: &str,
    tool_use_id: &str,
    session_key: &str,
    store: &dyn ToolResultStoreOps,
    preview_size_chars: usize,
) -> Result<PersistedToolResult, PersistToolResultError> {
    let safe_tool_use_id = sanitize_tool_use_id(tool_use_id);
    let safe_session_key = sanitize_session_key(session_key);
    let call_uuid = uuid::Uuid::new_v4().simple().to_string();
    let output_file = store
        .persist(content, &safe_session_key, &safe_tool_use_id, &call_uuid)
        .await
        .map_err(|error| PersistToolResultError {
            error: error.to_string(),
        })?;
    let (preview, has_more) = generate_preview(content, preview_size_chars);
    Ok(PersistedToolResult {
        filepath: output_file,
        original_size_bytes: content.len(),
        is_json: content.trim_start().starts_with('['),
        preview,
        has_more,
        tool_ref: format!("tool:{safe_tool_use_id}:{call_uuid}"),
    })
}

/// 清理 `.tool_results/` 目录中的过期条目。
///
/// ## 清理策略
/// - **TTL 过期**：移除修改时间超过 `max_age_days` 的条目（默认 7 天）
/// - **每会话上限**：每个会话目录最多保留 `max_entries_per_session` 个条目（默认 50），
///   超出部分按修改时间最早的优先删除
/// - **空目录清理**：清理后为空的会话目录一并删除
///
/// ## 参数
/// - `workspace_dir`: 工作区根目录
/// - `max_age_days`: 条目最大保留天数
/// - `max_entries_per_session`: 每个会话目录最大条目数
///
/// ## 返回值
/// `(removed_entries, removed_dirs)` — 删除的条目目录数和会话目录数
pub async fn cleanup_tool_results(
    store: &dyn ToolResultStoreOps,
    max_age_days: i64,
    max_entries_per_session: usize,
) -> (usize, usize) {
    store.cleanup(max_age_days, max_entries_per_session).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::response_cache::PREVIEW_SIZE_CHARS;

    struct SelectedStore {
        calls: std::sync::Mutex<Vec<(String, String, String)>>,
        fail: bool,
    }

    #[async_trait::async_trait]
    impl ToolResultStoreOps for SelectedStore {
        async fn recall(
            &self,
            _: &str,
            _: &str,
            _: Option<&str>,
        ) -> std::io::Result<Option<String>> {
            Err(std::io::Error::other(
                "this write fixture does not support recall",
            ))
        }
        async fn persist(
            &self,
            content: &str,
            session: &str,
            tool: &str,
            invocation: &str,
        ) -> std::io::Result<PathBuf> {
            self.calls.lock().unwrap().push((
                content.into(),
                session.into(),
                format!("tool:{tool}:{invocation}"),
            ));
            if self.fail {
                Err(std::io::Error::other("selected-store-error"))
            } else {
                Ok(PathBuf::from("/selected-backend/output.txt"))
            }
        }
        async fn cleanup(&self, _: i64, _: usize) -> (usize, usize) {
            (0, 0)
        }
    }

    #[tokio::test]
    async fn selected_backend_owns_output_location_and_recall_keys() {
        let store = SelectedStore {
            calls: Default::default(),
            fail: false,
        };
        let result = persist_tool_result("原始🦀\r\n", "call.1", "cli:a", &store, 2)
            .await
            .unwrap();
        assert_eq!(
            result.filepath,
            PathBuf::from("/selected-backend/output.txt")
        );
        let calls = store.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].0, "原始🦀\r\n");
        assert_eq!(calls[0].1, sanitize_session_key("cli:a"));
        assert_eq!(calls[0].2, result.tool_ref);
        assert!(
            build_large_tool_result_message(&result, 2).contains("/selected-backend/output.txt")
        );
    }

    #[tokio::test]
    async fn failed_selected_backend_keeps_existing_preview_fallback() {
        let store = SelectedStore {
            calls: Default::default(),
            fail: true,
        };
        let message = crate::response_cache::process_tool_result(
            "large original content",
            "call",
            "cli:a",
            &crate::response_cache::ContentReplacementState::default(),
            1,
            &store,
            5,
        )
        .await
        .unwrap();
        assert!(message.starts_with(MEMORY_FALLBACK_TAG));
        assert!(!message.contains(PERSISTED_OUTPUT_TAG));
        assert_eq!(store.calls.lock().unwrap().len(), 1);
    }

    #[test]
    fn test_build_large_tool_result_message() {
        let result = PersistedToolResult {
            filepath: PathBuf::from("/path/to/file.json"),
            original_size_bytes: 100_000,
            is_json: true,
            preview: "preview content".to_string(),
            has_more: true,
            tool_ref: "tool:call_abc123:a1b2c3d4e5f6a7b8".to_string(),
        };

        let message = build_large_tool_result_message(&result, PREVIEW_SIZE_CHARS);
        assert!(message.starts_with(PERSISTED_OUTPUT_TAG));
        assert!(message.ends_with(PERSISTED_OUTPUT_CLOSING_TAG));
        assert!(message.contains("97.7 KB"));
        assert!(message.contains("preview content"));
        // 验证 stub 包含可召回的 tool: 引用（含 UUID 后缀用于精确定位）
        assert!(message.contains("Tool ID: tool:call_abc123:a1b2c3d4e5f6a7b8"));
        assert!(message.contains("session_recall(id=\"tool:call_abc123:a1b2c3d4e5f6a7b8\")"));
    }
}
