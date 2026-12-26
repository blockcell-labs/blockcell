//! Host execution adapter; compact summary policy belongs to Memory.
use blockcell_core::types::ChatMessage;
use blockcell_memory::compact::summary::{CompactError, CompactSummary, CompactSummaryResult};
use blockcell_model_api::ProviderPool;
use std::sync::Arc;

pub async fn generate_compact_summary(
    provider_pool: Arc<ProviderPool>,
    system_prompt: Arc<String>,
    model: &str,
    messages: Vec<ChatMessage>,
    max_output_tokens: u32,
) -> Result<CompactSummaryResult, CompactError> {
    use crate::forked::{
        create_compact_can_use_tool, run_forked_agent, CacheSafeParams, ForkedAgentParams,
    };
    use blockcell_memory::compact::NO_TOOLS_PREAMBLE;

    // 构建 Compact Prompt
    let compact_prompt = CompactSummary::generate_compact_prompt();

    // 创建 CacheSafeParams
    let cache_safe_params = CacheSafeParams {
        system_prompt,
        model: model.to_string(),
        fork_context_messages: messages,
        ..Default::default()
    };

    // 使用 Builder 模式构建 ForkedAgentParams
    // 这确保必需参数（provider_pool）在编译时被验证
    let params = ForkedAgentParams::builder()
        .provider_pool(provider_pool)
        .prompt_messages(vec![
            ChatMessage::system(NO_TOOLS_PREAMBLE),
            ChatMessage::user(&compact_prompt),
        ])
        .cache_safe_params(cache_safe_params)
        .can_use_tool(create_compact_can_use_tool())
        .query_source("compact")
        .fork_label("compact_summary")
        .max_turns(1)
        .max_output_tokens(max_output_tokens)
        .skip_transcript(true)
        .build()
        .map_err(|e| CompactError::ForkedAgent(e.to_string()))?;

    // 运行 Forked Agent
    let result = run_forked_agent(params)
        .await
        .map_err(|e| CompactError::ForkedAgent(e.to_string()))?;

    // 解析结果
    let summary = blockcell_memory::compact::summary::parse_summary_from_messages(&result.messages)
        .map_err(|error| {
            tracing::warn!(
                %error,
                messages = result.messages.len(),
                output_tokens = result.total_usage.output_tokens,
                visible_bytes = result.final_content.as_deref().map_or(0, str::len),
                "[compact] unusable summary response"
            );
            error
        })?;

    tracing::info!(
        input_tokens = result.total_usage.input_tokens,
        output_tokens = result.total_usage.output_tokens,
        cache_read_tokens = result.total_usage.cache_read_input_tokens,
        cache_creation_tokens = result.total_usage.cache_creation_input_tokens,
        summary_tokens = summary.total_tokens(),
        "[compact] summary generated"
    );

    Ok(CompactSummaryResult {
        summary,
        input_tokens: result.total_usage.input_tokens,
        output_tokens: result.total_usage.output_tokens,
        cache_read_tokens: result.total_usage.cache_read_input_tokens,
        cache_creation_tokens: result.total_usage.cache_creation_input_tokens,
    })
}
