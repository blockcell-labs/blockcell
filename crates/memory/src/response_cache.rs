// Import memory_event macro for Layer 1 metrics
use crate::memory_event;

/// 默认可缓存最小字符数（低于此数不缓存）
const DEFAULT_CACHEABLE_MIN_CHARS: usize = 800;

const LOG_TARGET: &str = module_path!();

pub mod answer_cache;
pub mod budget;
pub mod persistence;
pub mod replacement_state;
pub mod util;
pub use answer_cache::ResponseCache;
pub use budget::{
    apply_budget, apply_budget_async, collect_tool_result_candidates, ToolResultCandidate,
};
use persistence::build_memory_fallback_message;
pub use persistence::{
    build_large_tool_result_message, cleanup_tool_results, persist_tool_result,
    PersistToolResultError, PersistedToolResult, DISK_PERSIST_FAILED_WARNING,
    MEMORY_FALLBACK_CLOSING_TAG, MEMORY_FALLBACK_TAG, PERSISTED_OUTPUT_CLOSING_TAG,
    PERSISTED_OUTPUT_TAG, TOOL_RESULTS_SUBDIR,
};
pub use replacement_state::{
    ContentReplacementRecord, ContentReplacementState, MAX_REPLACEMENT_ENTRIES,
};
pub use util::{generate_preview, sanitize_session_key, sanitize_tool_use_id};

/// ResponseCache 配置参数
///
/// 封装 Layer1Config 中的缓存相关字段，用于替代硬编码常量。
/// 当从 Layer1Config 构造时，使用用户配置值；当使用 Default 时，回退到硬编码常量。
#[derive(Debug, Clone)]
pub struct ResponseCacheConfig {
    /// 单个工具结果的最大字符数（超过此值触发持久化）
    pub max_result_size_chars: usize,
    /// 每会话最大缓存条目数
    pub cache_max_per_session: usize,
    /// 可缓存最小字符数（低于此数不缓存）
    pub cacheable_min_chars: usize,
    /// 预览大小（以字符为单位）
    pub preview_size_chars: usize,
    /// 消息级别工具结果上限（字符数）
    pub max_tool_results_per_message_chars: usize,
    /// 内容替换最大条目数
    pub max_replacement_entries: usize,
}

impl Default for ResponseCacheConfig {
    fn default() -> Self {
        Self {
            max_result_size_chars: DEFAULT_MAX_RESULT_SIZE_CHARS,
            cache_max_per_session: default_l1_cache_max(),
            cacheable_min_chars: DEFAULT_CACHEABLE_MIN_CHARS,
            preview_size_chars: default_l1_preview_size(),
            max_tool_results_per_message_chars: default_l1_max_per_message(),
            max_replacement_entries: default_l1_max_replacement(),
        }
    }
}

/// Default value functions matching Layer1Config defaults
fn default_l1_cache_max() -> usize {
    10
}
fn default_l1_preview_size() -> usize {
    2_000
}
fn default_l1_max_per_message() -> usize {
    150_000
}
fn default_l1_max_replacement() -> usize {
    1_000
}

impl From<&blockcell_core::config::Layer1Config> for ResponseCacheConfig {
    fn from(c: &blockcell_core::config::Layer1Config) -> Self {
        Self {
            max_result_size_chars: c.max_result_size_chars,
            cache_max_per_session: c.cache_max_per_session,
            cacheable_min_chars: c.cacheable_min_chars,
            preview_size_chars: c.preview_size_chars,
            max_tool_results_per_message_chars: c.max_tool_results_per_message_chars,
            max_replacement_entries: c.max_replacement_entries,
        }
    }
}

// ============================================================================
// Layer 1: 工具结果存储
// ============================================================================

/// 预览大小（字符数）— 仅用作 Default 回退值，运行时使用 Layer1Config.preview_size_chars
pub const PREVIEW_SIZE_CHARS: usize = 2000;

/// 默认最大结果大小 (~50KB) — 仅用作 Default 回退值，运行时使用 Layer1Config.max_result_size_chars
pub const DEFAULT_MAX_RESULT_SIZE_CHARS: usize = 50_000;

/// 消息级别上限 (~150KB) — 仅用作 Default 回退值，运行时使用 Layer1Config.max_tool_results_per_message_chars
pub const MAX_TOOL_RESULTS_PER_MESSAGE_CHARS: usize = 150_000;

/// 清理标记消息
pub const TIME_BASED_MC_CLEARED_MESSAGE: &str = "[Old tool result content cleared]";

/// 图片/文档 token 估算上限
pub const IMAGE_MAX_TOKEN_SIZE: usize = 2000;

// ============================================================================
// Layer 1: 单个工具结果处理
// ============================================================================

/// 第一层：处理单个工具结果
///
/// 如果内容超过阈值，持久化到磁盘并返回替换消息。
/// 如果内容在阈值内，返回 None（无需处理）。
///
/// ## 状态冻结原则
/// - 一旦决定持久化某个工具结果，该决定永不改变
/// - 替换内容存储在 `state.replacements` 中，保证缓存一致性
pub async fn process_tool_result(
    content: &str,
    tool_use_id: &str,
    session_key: &str,
    state: &ContentReplacementState,
    threshold: usize,
    store: &dyn blockcell_runtime_api::tool_results::ToolResultStoreOps,
    preview_size_chars: usize,
) -> Option<String> {
    // 检查是否已经处理过
    if state.is_seen(tool_use_id) {
        // 返回之前的决定
        return state.get_replacement(tool_use_id).map(|s| {
            memory_event!(layer1, replacement_frozen, tool_use_id, s.len());
            s.to_string()
        });
    }

    // 检查内容大小
    if content.len() <= threshold {
        return None;
    }

    // 需要持久化
    match persist_tool_result(content, tool_use_id, session_key, store, preview_size_chars).await {
        Ok(result) => {
            memory_event!(
                layer1,
                preview_generated,
                tool_use_id,
                result.original_size_bytes
            );
            let message = build_large_tool_result_message(&result, preview_size_chars);
            Some(message)
        }
        Err(e) => {
            // 磁盘持久化失败，使用内存 fallback
            tracing::error!(
                tool_use_id = %tool_use_id,
                error = %e.error,
                "[process_tool_result] Failed to persist, using memory fallback"
            );
            let fallback_message =
                build_memory_fallback_message(content, tool_use_id, preview_size_chars);
            Some(fallback_message)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_process_tool_result_small() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let state = ContentReplacementState::default();
            let content = "small content".to_string();
            let workspace = std::path::Path::new("/tmp/test");

            let result = process_tool_result(
                &content,
                "tool-1",
                "test-session", // session_key
                &state,
                DEFAULT_MAX_RESULT_SIZE_CHARS,
                &blockcell_storage::tool_results::LocalToolResultStore::new(
                    workspace.to_path_buf(),
                ),
                PREVIEW_SIZE_CHARS,
            )
            .await;

            // 小内容不需要持久化
            assert!(result.is_none());
        });
    }
}
