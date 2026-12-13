//! Session Memory 提取器
//!
//! 定义触发条件和提取逻辑。

use super::template::validate_session_memory;
use crate::extraction::{MemoryExtractionRequest, MemoryExtractionRunner, MemoryExtractionScope};
use crate::memory_event;
use blockcell_core::types::ChatMessage;
use blockcell_model_api::ProviderPool;
use blockcell_runtime_api::fork_tools::ForkToolExecutorHandle;
use blockcell_runtime_api::memory_io::MemoryIoHandle;
use std::path::Path;
use std::sync::Arc;

use super::policy::estimate_message_tokens;
pub use super::policy::{
    count_tool_calls_since, should_extract_memory, ExtractionError, SessionMemoryConfig,
    SessionMemoryState,
};

/// 执行 Session Memory 提取
///
/// ## 参数
/// - `provider_pool`: LLM Provider 池（必需）
/// - `system_prompt`: 系统提示
/// - `model`: 模型名称
/// - `messages`: 消息历史
/// - `memory_path`: Memory 文件路径
/// - `current_memory`: 当前 Memory 内容
/// - `template`: Memory 模板
/// - `max_section_length`: Section 最大 token 数（可配置）
///
/// ## 验证
/// 提取完成后验证文件完整性，检查所有必需的 section headers 和 description lines。
#[allow(clippy::too_many_arguments)]
pub async fn extract_session_memory(
    provider_pool: Arc<ProviderPool>,
    system_prompt: &str,
    model: &str,
    messages: Vec<ChatMessage>,
    session_id: &str,
    memory_io: MemoryIoHandle,
    fork_executor: ForkToolExecutorHandle,
    current_memory: &str,
    template: &str,
    max_section_length: usize,
    runner: &dyn MemoryExtractionRunner,
) -> Result<(), ExtractionError> {
    let location = memory_io
        .session_edit_location(session_id)
        .map_err(|error| ExtractionError::Validation(error.to_string()))?;
    let memory_path = location.file.as_path();
    let memory_directory = location.directory.clone();
    // 保存原始内容用于后续变更检测
    let original_content = current_memory.to_string();

    // 记录 Layer 3 提取开始事件
    let message_count = messages.len();
    let token_estimate = estimate_message_tokens(&messages);
    memory_event!(
        layer3,
        extraction_started,
        memory_path.to_string_lossy().as_ref(),
        message_count,
        token_estimate
    );

    // 构建更新提示
    let user_prompt = build_session_memory_update_prompt(
        current_memory,
        memory_path,
        template,
        max_section_length,
    );

    let result = runner
        .run(MemoryExtractionRequest {
            provider_pool,
            tool_executor: fork_executor,
            context_messages: messages,
            system_prompt: Arc::new(system_prompt.to_string()),
            model: model.to_string(),
            prompt: user_prompt,
            scope: MemoryExtractionScope::SessionFile {
                directory: memory_directory,
                file: memory_path.to_path_buf(),
            },
        })
        .await
        .map_err(|error| {
            memory_event!(layer3, extraction_completed, false, 0, 0);
            ExtractionError::ForkedAgent(error.to_string())
        })?;

    // 工具调用失败（权限拒绝、old_string not found 等）时不应视为提取成功
    if result.had_tool_error {
        tracing::warn!(
            memory_path = %memory_path.display(),
            "[session_memory] forked agent had tool errors, extraction skipped"
        );
        // 回滚到提取前的内容，避免部分写入的损坏文件残留
        let rollback_content = if !original_content.is_empty() {
            &original_content
        } else {
            template
        };
        if let Err(rollback_err) = write_summary(&memory_io, session_id, rollback_content).await {
            tracing::error!(
                memory_path = %memory_path.display(),
                error = %rollback_err,
                "[session_memory] 工具错误后回滚记忆文件失败！数据可能已损坏"
            );
        }
        memory_event!(
            layer3,
            extraction_completed,
            false,
            result.total_usage.input_tokens + result.total_usage.output_tokens,
            0
        );
        return Err(ExtractionError::ForkedAgent(
            "Forked agent had tool execution errors".to_string(),
        ));
    }

    let token_cost = result.total_usage.input_tokens + result.total_usage.output_tokens;

    tracing::info!(
        input_tokens = result.total_usage.input_tokens,
        output_tokens = result.total_usage.output_tokens,
        cache_hit_rate = result.total_usage.cache_hit_rate(),
        "[session_memory] extraction completed"
    );

    // 验证提取结果
    let updated_content = read_summary(&memory_io, session_id)
        .await
        .map_err(|e| ExtractionError::Validation(format!("Failed to read memory file: {}", e)))?;

    let validation = validate_session_memory(&updated_content);

    if !validation.is_valid {
        // 验证失败，记录警告
        tracing::warn!(
            missing_sections = ?validation.missing_sections,
            malformed_descriptions = ?validation.malformed_descriptions,
            memory_path = %memory_path.display(),
            "[session_memory] LLM output validation failed"
        );

        // 如果验证失败，尝试恢复原始内容（如果原始内容有效）
        if !current_memory.is_empty() {
            let original_validation = validate_session_memory(current_memory);
            if original_validation.is_valid {
                tracing::info!(
                    memory_path = %memory_path.display(),
                    "[session_memory] Restoring original content due to validation failure"
                );
                write_summary(&memory_io, session_id, current_memory)
                    .await
                    .map_err(|e| {
                        ExtractionError::Validation(format!("Failed to restore memory file: {}", e))
                    })?;
            } else {
                // 原始内容和 LLM 输出都无效，使用模板重置
                // 先备份原始文件以便用户手动恢复
                let backup_path = memory_path.with_extension("md.bak");
                if let Err(e) = backup_summary(&memory_io, session_id, current_memory).await {
                    tracing::warn!(
                        backup_path = %backup_path.display(),
                        error = %e,
                        "[session_memory] Failed to create backup before reset"
                    );
                } else {
                    tracing::info!(
                        backup_path = %backup_path.display(),
                        "[session_memory] Created backup before reset"
                    );
                }
                tracing::warn!(
                    memory_path = %memory_path.display(),
                    "[session_memory] Both LLM output and original content invalid, resetting to template"
                );
                write_summary(&memory_io, session_id, template)
                    .await
                    .map_err(|e| {
                        ExtractionError::Validation(format!(
                            "Failed to reset memory file to template: {}",
                            e
                        ))
                    })?;
            }
        } else if !template.is_empty() {
            // 无原始内容，使用模板重置
            tracing::warn!(
                memory_path = %memory_path.display(),
                "[session_memory] No original content and LLM output invalid, resetting to template"
            );
            write_summary(&memory_io, session_id, template)
                .await
                .map_err(|e| {
                    ExtractionError::Validation(format!(
                        "Failed to reset memory file to template: {}",
                        e
                    ))
                })?;
        }

        // 记录提取失败事件（验证失败）
        memory_event!(layer3, extraction_completed, false, token_cost, 0);

        return Err(ExtractionError::Validation(format!(
            "Missing sections: {}, Malformed descriptions: {}",
            validation.missing_sections.join(", "),
            validation.malformed_descriptions.join(", ")
        )));
    }

    tracing::debug!(
        memory_path = %memory_path.display(),
        "[session_memory] Validation passed"
    );

    // 注意：内容变更检测使用写入前后的文件内容快照进行比较。
    // 同一记忆类型的并发提取受冷却机制（cooldown）保护，
    // 因此 TOCTOU 竞态在实际运行中不会发生。
    // 检测内容是否发生了变化
    // "无变化"是正常情况（LLM 判断无需修改），应视为成功并推进游标，
    // 否则调用方不会更新 token/消息游标，阈值持续满足导致反复触发。
    if updated_content == original_content {
        tracing::info!(
            memory_path = %memory_path.display(),
            "[session_memory] Extraction produced no changes (normal no-op)"
        );
        // 记录提取成功事件（无变更但非失败）
        memory_event!(layer3, extraction_completed, true, token_cost, 0);
        return Ok(());
    }

    // 计算 sections 数量用于指标
    let sections_count = updated_content.matches("\n## ").count() as u64;
    // 记录提取成功事件
    memory_event!(
        layer3,
        extraction_completed,
        true,
        token_cost,
        sections_count
    );

    Ok(())
}

/// 构建更新提示
fn build_session_memory_update_prompt(
    current_memory: &str,
    memory_path: &Path,
    template: &str,
    max_section_length: usize,
) -> String {
    format!(
        r#"Update the session memory file at {}.

## Current Memory Content:
{}

## Instructions:
- Review the conversation and update the memory file
- NEVER modify section headers (lines starting with #)
- NEVER modify italic description lines (lines starting and ending with _)
- ONLY update content below the description lines
- Keep each section under {} tokens
- Preserve all important information from the conversation

Focus on:
1. Current State - What's being worked on right now
2. Files and Functions - Important files and their purposes
3. Errors & Corrections - Errors encountered and fixes
4. Worklog - Brief step-by-step record

Use the edit_file tool to update the memory file."#,
        memory_path.display(),
        if current_memory.is_empty() {
            template
        } else {
            current_memory
        },
        max_section_length,
    )
}

/// 设置 Session Memory 文件
pub use super::setup_session_memory_file;

async fn read_summary(memory_io: &MemoryIoHandle, session_id: &str) -> std::io::Result<String> {
    let memory_io = memory_io.clone();
    let session_id = session_id.to_string();
    blockcell_core::blocking::spawn_blocking(move || memory_io.read_session_summary(&session_id))
        .await
        .map_err(std::io::Error::other)??
        .ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "Session memory file is absent",
            )
        })
}

async fn write_summary(
    memory_io: &MemoryIoHandle,
    session_id: &str,
    content: &str,
) -> std::io::Result<()> {
    let memory_io = memory_io.clone();
    let session_id = session_id.to_string();
    let content = content.to_string();
    blockcell_core::blocking::spawn_blocking(move || {
        memory_io.write_session_summary(&session_id, &content)
    })
    .await
    .map_err(std::io::Error::other)?
}
async fn backup_summary(
    memory_io: &MemoryIoHandle,
    session_id: &str,
    content: &str,
) -> std::io::Result<()> {
    let memory_io = memory_io.clone();
    let session_id = session_id.to_string();
    let content = content.to_string();
    blockcell_core::blocking::spawn_blocking(move || {
        memory_io.backup_session_summary(&session_id, &content)
    })
    .await
    .map_err(std::io::Error::other)?
}
