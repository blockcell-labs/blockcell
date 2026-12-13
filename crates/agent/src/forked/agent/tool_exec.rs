//! Compatibility entry points; concrete tool execution belongs to blockcell_tools.

use blockcell_runtime_api::fork_tools::{
    CanUseToolFn, ForkToolExecutorHandle, ForkToolRequest, ForkedAgentError, WorkspaceScopeEntry,
};
#[allow(deprecated)]
use blockcell_runtime_api::{
    MemoryFileStoreHandle, MemoryStoreHandle, SkillFileStoreHandle, SkillMutexHandle,
};
#[cfg(test)]
use blockcell_tools::fork_executor::LocalForkToolExecutor;
use std::path::PathBuf;
use std::sync::Arc;

// Keep existing agent helper tests on exactly the implementation used by tools.
#[cfg(test)]
pub(crate) use blockcell_tools::fork_executor::with_forked_shell_executor;
#[cfg(test)]
#[allow(unused_imports)]
pub(crate) use blockcell_tools::fork_executor::{
    build_view_response_for_skill, execute_shell_command, find_skill_dir_forked,
    is_dangerous_shell_command, list_dir_files, normalize_path_lexically, read_meta_json,
    resolve_forked_path, resolve_to_existing_ancestor, simple_glob_match, truncate_output,
    validate_edit_content, validate_path_safety, validate_skill_frontmatter,
};

/// Legacy entry point using the production local executor.
#[cfg(test)]
#[allow(dead_code, deprecated, clippy::too_many_arguments)]
pub(crate) async fn execute_forked_tool(
    tool_name: &str,
    input: &serde_json::Value,
    can_use_tool: &CanUseToolFn,
    disallowed_tools: &[String],
    memory_store: &Option<MemoryStoreHandle>,
    memory_file_store: &Option<MemoryFileStoreHandle>,
    skill_file_store: &Option<SkillFileStoreHandle>,
    skills_dir: &Option<PathBuf>,
    external_skills_dirs: &[PathBuf],
    skill_mutex: &Option<SkillMutexHandle>,
    working_dir: &Option<PathBuf>,
    workspace_scope: &[WorkspaceScopeEntry],
) -> Result<String, ForkedAgentError> {
    let executor: ForkToolExecutorHandle = Arc::new(LocalForkToolExecutor);
    execute_forked_tool_with_executor(
        &executor,
        tool_name,
        input,
        can_use_tool,
        disallowed_tools,
        memory_store,
        memory_file_store,
        skill_file_store,
        skills_dir,
        external_skills_dirs,
        skill_mutex,
        working_dir,
        workspace_scope,
    )
    .await
}

/// Adapts the legacy borrowed inputs to the injected execution port.
#[allow(deprecated, clippy::too_many_arguments)]
pub(crate) async fn execute_forked_tool_with_executor(
    executor: &ForkToolExecutorHandle,
    tool_name: &str,
    input: &serde_json::Value,
    can_use_tool: &CanUseToolFn,
    disallowed_tools: &[String],
    memory_store: &Option<MemoryStoreHandle>,
    memory_file_store: &Option<MemoryFileStoreHandle>,
    skill_file_store: &Option<SkillFileStoreHandle>,
    skills_dir: &Option<PathBuf>,
    external_skills_dirs: &[PathBuf],
    skill_mutex: &Option<SkillMutexHandle>,
    working_dir: &Option<PathBuf>,
    workspace_scope: &[WorkspaceScopeEntry],
) -> Result<String, ForkedAgentError> {
    executor
        .execute(ForkToolRequest {
            name: tool_name.to_owned(),
            input: input.clone(),
            can_use_tool: Arc::clone(can_use_tool),
            disallowed_tools: disallowed_tools.to_vec(),
            memory_store: memory_store.clone(),
            memory_file_store: memory_file_store.clone(),
            skill_file_store: skill_file_store.clone(),
            skills_dir: skills_dir.clone(),
            external_skills_dirs: external_skills_dirs.to_vec(),
            skill_mutex: skill_mutex.clone(),
            working_dir: working_dir.clone(),
            workspace_scope: workspace_scope.to_vec(),
            denial_observer: Some(Arc::new(|tool_name, message| {
                blockcell_memory::memory_event!(layer7, tool_denied, tool_name, message);
            })),
        })
        .await
}
