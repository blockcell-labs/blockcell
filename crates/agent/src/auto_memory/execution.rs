//! Host adapter for the restricted Memory extraction execution port.

use crate::forked::{
    build_forked_tool_schemas, create_auto_mem_can_use_tool, create_memory_file_can_use_tool,
    run_forked_agent, CacheSafeParams, ForkedAgentParams,
};
use blockcell_core::types::ChatMessage;
use blockcell_memory::extraction::{
    MemoryExtractionOutcome, MemoryExtractionRequest, MemoryExtractionRunError,
    MemoryExtractionRunner, MemoryExtractionScope,
};

pub(crate) struct AgentMemoryExtractionRunner;

#[async_trait::async_trait]
impl MemoryExtractionRunner for AgentMemoryExtractionRunner {
    async fn run(
        &self,
        request: MemoryExtractionRequest,
    ) -> Result<MemoryExtractionOutcome, MemoryExtractionRunError> {
        let (directory, can_use_tool, source, label, tools) = match request.scope {
            MemoryExtractionScope::AutoDirectory {
                memory_type,
                directory,
            } => {
                let gate = create_auto_mem_can_use_tool(&directory);
                (
                    directory,
                    gate,
                    "auto_memory",
                    memory_type.name(),
                    vec!["exec".to_string(), "shell".to_string()],
                )
            }
            MemoryExtractionScope::SessionFile { directory, file } => {
                let gate = create_memory_file_can_use_tool(&file);
                (
                    directory,
                    gate,
                    "session_memory",
                    "session_memory",
                    vec![
                        "exec".to_string(),
                        "read_file".to_string(),
                        "list_dir".to_string(),
                        "grep".to_string(),
                        "glob".to_string(),
                        "write_file".to_string(),
                    ],
                )
            }
        };
        let cache = CacheSafeParams {
            system_prompt: request.system_prompt,
            model: request.model,
            fork_context_messages: request.context_messages,
            ..Default::default()
        };
        let params = ForkedAgentParams::builder()
            .provider_pool(request.provider_pool)
            .tool_executor(request.tool_executor)
            .working_dir(directory)
            .prompt_messages(vec![ChatMessage::user(&request.prompt)])
            .cache_safe_params(cache)
            .can_use_tool(can_use_tool)
            .query_source(source)
            .fork_label(label)
            .max_turns(1)
            .skip_transcript(true)
            .tool_schemas(build_forked_tool_schemas(&tools))
            .build()
            .map_err(|error| MemoryExtractionRunError::Build(error.to_string()))?;
        let result = run_forked_agent(params).await?;
        Ok(MemoryExtractionOutcome {
            total_usage: result.total_usage,
            had_tool_error: result.had_tool_error,
        })
    }
}
