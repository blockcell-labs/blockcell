use super::persistence::{
    build_large_tool_result_message, build_memory_fallback_message, persist_tool_result,
    MEMORY_FALLBACK_CLOSING_TAG, MEMORY_FALLBACK_TAG,
};
use super::replacement_state::ContentReplacementState;
use super::util::{format_chars, generate_preview};
use crate::memory_event;
use blockcell_core::types::ChatMessage;
use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};

/// 待处理的工具结果候选
#[derive(Debug, Clone)]
pub struct ToolResultCandidate {
    pub tool_use_id: String,
    pub content: String,
    pub size: usize,
}

/// 第二层：收集工具结果候选
///
/// 从消息中提取所有工具结果，计算总大小，返回需要处理的候选列表。
/// 使用场景：Query 循环开始时检查消息级别预算。
pub fn collect_tool_result_candidates(messages: &[ChatMessage]) -> Vec<ToolResultCandidate> {
    let mut candidates = Vec::new();

    for message in messages {
        if message.role != "tool" {
            continue;
        }

        let tool_call_id = match &message.tool_call_id {
            Some(id) => id.clone(),
            None => continue,
        };

        let content = match &message.content {
            serde_json::Value::String(s) => s.clone(),
            _ => continue,
        };

        let size = content.len();
        candidates.push(ToolResultCandidate {
            tool_use_id: tool_call_id,
            content,
            size,
        });
    }

    candidates
}

fn select_replacement_ids<'a>(
    candidates: &'a [ToolResultCandidate],
    state: &ContentReplacementState,
    total_size: usize,
    budget: usize,
) -> HashSet<&'a str> {
    let mut largest_first: Vec<_> = candidates.iter().collect();
    largest_first.sort_by_key(|candidate| Reverse(candidate.size));

    let mut selected_ids = HashSet::new();
    let mut remaining_size = total_size;
    for candidate in largest_first {
        if remaining_size <= budget {
            break;
        }
        if state.is_seen(&candidate.tool_use_id) {
            continue;
        }
        selected_ids.insert(candidate.tool_use_id.as_str());
        remaining_size = remaining_size.saturating_sub(candidate.size);
    }
    selected_ids
}

/// 第二层：应用预算限制
///
/// 如果工具结果总和超过预算，选择最大的未处理结果并生成内存预览。
/// 返回替换后的消息列表。
///
/// ## 参数
/// - `messages`: 原始消息列表
/// - `candidates`: 工具结果候选列表
/// - `state`: 内容替换状态（会被更新）
/// - `budget`: 消息级别预算
/// - `preview_size_chars`: 预览字符数限制
pub fn apply_budget(
    messages: &[ChatMessage],
    candidates: &[ToolResultCandidate],
    state: &mut ContentReplacementState,
    budget: usize,
    preview_size_chars: usize,
) -> Vec<ChatMessage> {
    // 计算总大小
    let total_size: usize = candidates.iter().map(|c| c.size).sum();

    // 如果未超预算，直接返回原消息
    if total_size <= budget {
        return messages.to_vec();
    }

    let selected_ids = select_replacement_ids(candidates, state, total_size, budget);
    if selected_ids.is_empty() {
        return messages.to_vec();
    }

    // 应用替换
    messages
        .iter()
        .map(|msg| {
            if msg.role != "tool" {
                return msg.clone();
            }

            let tool_call_id = match &msg.tool_call_id {
                Some(id) => id,
                None => return msg.clone(),
            };

            if selected_ids.contains(tool_call_id.as_str()) {
                // 标记为已处理
                state.mark_seen(tool_call_id.clone());

                // 同步路径无法执行磁盘持久化，使用 memory-fallback 标签
                // 而非 persisted-output，避免产生可通过 session_recall 召回的假象。
                // 如需真正的磁盘持久化，应使用 apply_budget_async。
                let content_preview = match &msg.content {
                    serde_json::Value::String(s) => {
                        let (preview, _has_more) = generate_preview(s, preview_size_chars);
                        preview
                    }
                    _ => String::new(),
                };
                let replacement = format!(
                    "{}\nOutput too large for inline display. Not persisted to disk; preview only.\n\nPreview (first {}):\n{}\n\n{}",
                    MEMORY_FALLBACK_TAG,
                    format_chars(preview_size_chars),
                    content_preview,
                    MEMORY_FALLBACK_CLOSING_TAG
                );

                state.set_replacement(tool_call_id.clone(), replacement.clone());

                let mut new_msg = msg.clone();
                new_msg.content = serde_json::Value::String(replacement);
                new_msg
            } else {
                msg.clone()
            }
        })
        .collect()
}

/// 异步版本：应用预算限制并持久化
///
/// 这是完整的第二层实现，包含实际的磁盘持久化操作。
pub async fn apply_budget_async(
    messages: &[ChatMessage],
    candidates: &[ToolResultCandidate],
    state: &mut ContentReplacementState,
    budget: usize,
    store: &dyn blockcell_runtime_api::tool_results::ToolResultStoreOps,
    session_key: &str,
    preview_size_chars: usize,
) -> Vec<ChatMessage> {
    // 计算总大小
    let total_size: usize = candidates.iter().map(|c| c.size).sum();

    // 如果未超预算，直接返回原消息
    if total_size <= budget {
        return messages.to_vec();
    }

    // 预算超限，记录 Layer 1 事件
    memory_event!(
        layer1,
        budget_exceeded,
        total_size,
        budget,
        candidates.len()
    );

    let selected_ids = select_replacement_ids(candidates, state, total_size, budget);
    if selected_ids.is_empty() {
        return messages.to_vec();
    }

    // 持久化并构建替换映射
    let mut replacements = HashMap::new();

    for candidate in candidates {
        if !selected_ids.contains(candidate.tool_use_id.as_str()) {
            continue;
        }

        match persist_tool_result(
            &candidate.content,
            &candidate.tool_use_id,
            session_key,
            store,
            preview_size_chars,
        )
        .await
        {
            Ok(result) => {
                // 记录 Layer 1 持久化事件
                memory_event!(
                    layer1,
                    persisted,
                    &candidate.tool_use_id,
                    result.original_size_bytes,
                    result.preview.len()
                );
                // 更新当前存储计数
                crate::metrics::get_memory_metrics()
                    .layer1
                    .increment_stored_count();
                let message = build_large_tool_result_message(&result, preview_size_chars);
                replacements.insert(candidate.tool_use_id.clone(), message);
            }
            Err(e) => {
                // 磁盘持久化失败，生成内存 fallback 替换消息
                // 这样可以：1) 压缩历史内容 2) 告知用户持久化失败 3) 通过预览保留关键信息
                tracing::error!(
                    target: super::LOG_TARGET,
                    tool_use_id = %candidate.tool_use_id,
                    error = %e.error,
                    "Failed to persist tool result to disk, using memory fallback"
                );

                let fallback_message = build_memory_fallback_message(
                    &candidate.content,
                    &candidate.tool_use_id,
                    preview_size_chars,
                );
                replacements.insert(candidate.tool_use_id.clone(), fallback_message);
            }
        }
    }

    // 应用替换
    messages
        .iter()
        .map(|msg| {
            if msg.role != "tool" {
                return msg.clone();
            }

            let tool_call_id = match &msg.tool_call_id {
                Some(id) => id,
                None => return msg.clone(),
            };

            if let Some(replacement) = replacements.get(tool_call_id) {
                state.mark_seen(tool_call_id.clone());
                state.set_replacement(tool_call_id.clone(), replacement.clone());

                let mut new_msg = msg.clone();
                new_msg.content = serde_json::Value::String(replacement.clone());
                new_msg
            } else {
                msg.clone()
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_collect_tool_result_candidates() {
        let messages = vec![
            ChatMessage::user("Hello"),
            ChatMessage::tool_result("call-1", "result 1"),
            ChatMessage::assistant("Hi"),
            ChatMessage::tool_result("call-2", "result 2 with more content"),
        ];

        let candidates = collect_tool_result_candidates(&messages);

        assert_eq!(candidates.len(), 2);
        assert_eq!(candidates[0].tool_use_id, "call-1");
        assert_eq!(candidates[1].tool_use_id, "call-2");
        assert!(candidates[1].size > candidates[0].size);
    }

    #[test]
    fn test_apply_budget_basic() {
        let messages = vec![
            ChatMessage::user("Hello"),
            ChatMessage::tool_result("call-1", &"x".repeat(60_000)),
            ChatMessage::tool_result("call-2", &"y".repeat(60_000)),
        ];

        let candidates = collect_tool_result_candidates(&messages);
        let mut state = ContentReplacementState::default();
        let budget = 100_000;

        let result = apply_budget(&messages, &candidates, &mut state, budget, 2000);

        // 应该触发替换
        assert!(state.is_seen("call-1") || state.is_seen("call-2"));
        // 消息数量保持一致
        assert_eq!(result.len(), 3);
    }
}
