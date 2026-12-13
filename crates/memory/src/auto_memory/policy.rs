//! Auto-memory extraction policy, independent of model execution.

use super::cursor::ExtractionCursorManager;
use super::MemoryType;
use blockcell_core::types::ChatMessage;

pub fn build_message_content_signature(messages: &[ChatMessage]) -> String {
    let mut content = String::new();
    for message in messages {
        content.push_str(&message.role);
        content.push('\n');
        if let Some(text) = message.content.as_str() {
            content.push_str(text);
        } else {
            content.push_str(&message.content.to_string());
        }
        content.push('\n');
    }
    content
}

/// 提取结果
/// Auto Memory 配置（从 Layer5Config 派生）
#[derive(Debug, Clone)]
pub struct AutoMemoryConfig {
    /// 触发提取的最小消息数
    pub min_messages_for_extraction: usize,
    /// 提取冷却消息数
    pub extraction_cooldown_messages: usize,
    /// 记忆文件最大 token 数
    pub max_memory_file_tokens: usize,
    /// 鎻愬彇鏃堕棿鍐峰嵈闃堝€硷紙绉掞級
    pub extraction_time_cooldown_secs: u64,
    /// 鍐呭鍙樺寲闃堝€硷紙瀛楃鏁帮級
    pub content_change_threshold: usize,
}

impl Default for AutoMemoryConfig {
    fn default() -> Self {
        use super::cursor::{CONTENT_CHANGE_THRESHOLD, TIME_COOLDOWN_SECS};
        Self {
            min_messages_for_extraction: super::MIN_MESSAGES_FOR_EXTRACTION,
            extraction_cooldown_messages: super::EXTRACTION_COOLDOWN_MESSAGES,
            max_memory_file_tokens: super::MAX_MEMORY_FILE_TOKENS,
            extraction_time_cooldown_secs: TIME_COOLDOWN_SECS,
            content_change_threshold: CONTENT_CHANGE_THRESHOLD,
        }
    }
}

impl From<blockcell_core::config::Layer5Config> for AutoMemoryConfig {
    fn from(c: blockcell_core::config::Layer5Config) -> Self {
        Self {
            min_messages_for_extraction: c.min_messages_for_extraction,
            extraction_cooldown_messages: c.extraction_cooldown_messages,
            max_memory_file_tokens: c.max_memory_file_tokens,
            extraction_time_cooldown_secs: c.extraction_time_cooldown_secs,
            content_change_threshold: c.content_change_threshold,
        }
    }
}

/// 检查是否应该提取自动记忆（使用配置参数）
pub fn should_extract_auto_memory_with_config(
    cursor_manager: &ExtractionCursorManager,
    current_message_count: usize,
    current_content: &str,
    config: &AutoMemoryConfig,
) -> Vec<MemoryType> {
    if current_message_count < config.min_messages_for_extraction {
        return Vec::new();
    }

    cursor_manager
        .all_cursors()
        .iter()
        .filter(|c| {
            matches!(
                c.should_extract_full(
                    current_message_count,
                    current_content,
                    config.extraction_cooldown_messages,
                    config.extraction_time_cooldown_secs,
                    true,
                    config.content_change_threshold,
                ),
                super::cursor::ExtractionDecision::Proceed
            )
        })
        .map(|c| c.memory_type)
        .collect()
}

/// 检查是否应该提取自动记忆（使用默认常量）
pub fn should_extract_auto_memory(
    cursor_manager: &ExtractionCursorManager,
    current_message_count: usize,
    current_content: &str,
) -> Vec<MemoryType> {
    should_extract_auto_memory_with_config(
        cursor_manager,
        current_message_count,
        current_content,
        &AutoMemoryConfig::default(),
    )
}

#[cfg(test)]
mod tests {
    use super::super::cursor::ExtractionCursor;
    use super::*;
    use std::path::Path;
    use uuid::Uuid;

    #[test]
    fn test_should_extract_auto_memory() {
        let manager = ExtractionCursorManager::new(Path::new("/config"));
        let content = "user\nremember that I prefer concise answers\n";

        // 消息数不足
        let types = should_extract_auto_memory(&manager, 5, content);
        assert!(types.is_empty());

        // 消息数足够
        let types = should_extract_auto_memory(&manager, 15, content);
        assert!(!types.is_empty());
        assert!(types.contains(&MemoryType::User));
    }

    #[test]
    fn test_should_extract_auto_memory_respects_content_change() {
        let mut manager = ExtractionCursorManager::new(Path::new("/config"));
        let content = "user\nremember that I prefer concise answers\n";
        let mut cursor = ExtractionCursor::new(MemoryType::User);
        cursor.update_with_content(Uuid::new_v4(), 10, content);
        manager.update_cursor(cursor);
        let config = AutoMemoryConfig {
            min_messages_for_extraction: 0,
            extraction_cooldown_messages: 5,
            max_memory_file_tokens: 4000,
            extraction_time_cooldown_secs: 0,
            content_change_threshold: 10,
        };

        let unchanged = should_extract_auto_memory_with_config(&manager, 20, content, &config);
        assert!(!unchanged.contains(&MemoryType::User));

        let changed = format!("{content}{}", "x".repeat(20));
        let changed_types = should_extract_auto_memory_with_config(&manager, 20, &changed, &config);
        assert!(changed_types.contains(&MemoryType::User));
    }

    #[test]
    fn test_should_extract_auto_memory_respects_time_cooldown() {
        let mut manager = ExtractionCursorManager::new(Path::new("/config"));
        let content = "user\nremember that I prefer concise answers\n";
        let mut cursor = ExtractionCursor::new(MemoryType::User);
        cursor.update_with_content(Uuid::new_v4(), 10, content);
        manager.update_cursor(cursor);
        let config = AutoMemoryConfig {
            min_messages_for_extraction: 0,
            extraction_cooldown_messages: 5,
            max_memory_file_tokens: 4000,
            extraction_time_cooldown_secs: 3600,
            content_change_threshold: 0,
        };

        let changed = format!("{content}{}", "x".repeat(20));
        let types = should_extract_auto_memory_with_config(&manager, 20, &changed, &config);
        assert!(!types.contains(&MemoryType::User));
    }
}
