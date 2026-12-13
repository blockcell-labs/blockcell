use blockcell_agent::forked::{
    build_forked_tool_schemas, create_dream_can_use_tool, run_forked_agent, CacheSafeParams,
    ForkedAgentParams,
};
use blockcell_core::types::ChatMessage;
use blockcell_memory::dream::{
    DreamOutcome, DreamRequest, DreamRunError, DreamRunner, DreamRunnerHandle,
};
use std::sync::Arc;

pub fn dream_runner() -> DreamRunnerHandle {
    Arc::new(HostDreamRunner)
}

struct HostDreamRunner;

#[async_trait::async_trait]
impl DreamRunner for HostDreamRunner {
    async fn run(&self, request: DreamRequest) -> Result<DreamOutcome, DreamRunError> {
        let result = run_forked_agent(dream_params(request)?).await?;
        Ok(DreamOutcome {
            total_usage: result.total_usage,
            had_tool_error: result.had_tool_error,
            truncated: result.truncated,
        })
    }
}

fn dream_params(request: DreamRequest) -> Result<ForkedAgentParams, DreamRunError> {
    ForkedAgentParams::builder()
        .tool_executor(crate::fork_tool_executor())
        .provider_pool(request.provider_pool)
        .prompt_messages(vec![ChatMessage::user(&request.prompt)])
        .cache_safe_params(CacheSafeParams::default())
        .can_use_tool(create_dream_can_use_tool(&request.memory_dir))
        .working_dir(request.memory_dir)
        .query_source("auto_dream")
        .fork_label("auto_dream")
        .max_turns(request.max_turns)
        .skip_transcript(true)
        .tool_schemas(build_forked_tool_schemas(&["exec".into(), "shell".into()]))
        .build()
        .map_err(|error| DreamRunError::Build(error.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use blockcell_agent::forked::{tool_names_from_schemas, ToolPermission};
    use blockcell_model_api::ProviderPool;
    use serde_json::json;
    use std::path::Path;

    fn request(staging: &Path) -> DreamRequest {
        DreamRequest {
            provider_pool: ProviderPool::from_entries(Vec::new()),
            prompt: "consolidate staging".into(),
            memory_dir: staging.to_path_buf(),
            max_turns: 3,
        }
    }

    #[test]
    fn dream_assembles_an_isolated_fork_with_the_requested_budget() {
        let _runner: DreamRunnerHandle = crate::dream_runner();
        let staging = tempfile::tempdir().unwrap();
        let request = request(staging.path());
        let pool = request.provider_pool.clone();
        let params = dream_params(request).unwrap();

        assert!(Arc::ptr_eq(params.provider_pool.as_ref().unwrap(), &pool));
        assert_eq!(params.prompt_messages.len(), 1);
        assert_eq!(params.prompt_messages[0].role, "user");
        assert_eq!(params.prompt_messages[0].content, "consolidate staging");
        assert_eq!(params.working_dir.as_deref(), Some(staging.path()));
        assert_eq!(params.max_turns, Some(3));
        assert_eq!(params.query_source, "auto_dream");
        assert_eq!(params.fork_label, "auto_dream");
        assert!(params.skip_transcript);
    }

    #[test]
    fn dream_restricts_file_access_to_staging_and_excludes_commands() {
        let root = tempfile::tempdir().unwrap();
        let staging = tempfile::tempdir_in(root.path()).unwrap();
        let params = dream_params(request(staging.path())).unwrap();
        let names = tool_names_from_schemas(&params.tool_schemas);
        assert!(names.iter().any(|name| name == "read_file"));
        for tool in ["exec", "shell"] {
            assert!(!names.iter().any(|name| name == tool));
            assert!(matches!(
                (params.can_use_tool)(tool, &json!({})),
                ToolPermission::Deny { .. }
            ));
        }

        let inside = json!({"file_path": staging.path().join("MEMORY.md")});
        let outside = json!({"file_path": root.path().join("MEMORY.md")});
        for tool in ["read_file", "write_file"] {
            assert!(matches!(
                (params.can_use_tool)(tool, &inside),
                ToolPermission::Allow
            ));
            assert!(matches!(
                (params.can_use_tool)(tool, &outside),
                ToolPermission::Deny { .. }
            ));
        }
    }
}
