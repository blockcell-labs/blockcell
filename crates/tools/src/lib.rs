pub mod agent;
pub mod agent_status;
pub mod alert_rule;
pub mod app_control;
pub mod audio_transcribe;
pub mod base_packs;
mod bounded_io;
pub mod browser;
mod builtin_plugins;
pub mod camera;
pub mod chart_generate;
pub mod code_search;
pub mod community_hub;
pub mod context_remaining;
pub mod cron;
pub mod data_process;
pub mod email;
pub mod encrypt;
pub mod evidence;
pub mod evolution_workflow;
pub mod exec;
pub mod exec_jobs;
pub mod exec_local;
pub mod exec_skill_script;
pub mod execution_env;
pub mod file_ops;
pub mod fork_executor;
pub mod fs;
pub mod fs_backend;
mod patch;
mod outline;
mod lsp;
pub mod fuzzy_match;
pub mod html_to_md;
pub mod http_request;
pub mod image_understand;
pub mod knowledge_forget;
pub mod knowledge_graph;
pub mod mcp;
pub mod memory;
pub mod memory_maintenance;
pub mod message;
pub const NAPCAT_COMPILED: bool = cfg!(feature = "napcat");
#[cfg(feature = "napcat")]
pub mod napcat;
pub mod network_monitor;
pub mod ocr;
pub mod office;
pub mod office_write;
pub mod plan;
mod plugin_project;
pub mod presentation;
mod process;
pub mod registry;
pub mod registry_builder;
pub mod sandbox;
pub mod security_scan;
pub mod send_message;
pub mod session_recall;
pub mod session_search;
pub mod shell_actions;
pub mod shell_executor;
pub mod shell_session;
pub mod skill_manage;
pub mod skills;
pub mod spawn;
pub(crate) mod ssrf;
pub mod stream_subscribe;
pub mod subagent;
pub mod system_info;
pub mod tasks;
pub mod termux_api;
pub mod toggle_manage;
pub mod tool_guard;
pub mod tool_search;
pub mod tts;
pub mod verification;
pub mod video_process;
pub mod web;

#[cfg(test)]
use blockcell_core::types::PermissionSet;
use std::path::{Path, PathBuf};

pub use blockcell_runtime_api::{
    AgentRuntimeHandle, AgentTypeRegistryHandle, AgentTypeRegistryOps, CapabilityRegistryHandle,
    CapabilityRegistryOps, ConfirmedMemoryEntry, CoreEvolutionHandle, CoreEvolutionOps,
    EventEmitterHandle, EvolutionWorkflowStoreHandle, EvolutionWorkflowStoreOps,
    ExecutionEnvironment, GhostMemoryLifecycleOps, MemoryFileStoreHandle, MemoryFileStoreOps,
    MemoryStoreHandle, MemoryStoreOps, OutboundSender, PromptContext, ResponseCacheHandle,
    ResponseCacheOps, RuntimeHandle, SessionSearchHandle, SessionSearchOps, SkillFileStoreHandle,
    SkillFileStoreOps, SkillMutexGuard, SkillMutexHandle, SkillMutexOps, SystemEventEmitter,
    TaskManagerHandle, TaskManagerOps, ToolContext, ToolDefinition, ToolExecutionSpec,
    ToolPresentation, ToolPresentationConfig, ToolSchema, ToolVisibility,
};
pub use registry::{
    BuiltinToolCatalog, ScopedTool, ToolCapabilityOrigin, ToolRegistry, ToolScopeView,
};
pub use registry_builder::{
    build_tool_registry_for_agent_config, build_tool_registry_for_agent_config_with_catalog,
    build_tool_registry_with_all_mcp, build_tool_registry_with_all_mcp_with_catalog,
};

/// Truncate a string to at most `max_chars` characters, respecting UTF-8 char boundaries.
/// Returns a borrowed slice if no truncation needed, or an owned String if truncated.
pub fn safe_truncate(s: &str, max_chars: usize) -> &str {
    if s.chars().count() <= max_chars {
        return s;
    }
    // 找到第 max_chars 个字符的字节边界
    let end = s
        .char_indices()
        .nth(max_chars)
        .map(|(i, _)| i)
        .unwrap_or(s.len());
    &s[..end]
}

/// Resolve a tool-supplied path against the workspace.
///
/// This is the single definition of tool-side path expansion; the runtime mirrors
/// it in `path_security::resolve_path` when it extracts path accesses for policy
/// checks, so the two must stay identical:
///
/// - `~/rest` expands to `$HOME/rest` (a bare `~` or `~foo` is **not** home-relative,
///   it is workspace-relative — matching shell semantics where `~foo` means user
///   `foo`, not a path under the current user's home).
/// - absolute paths pass through unchanged.
/// - everything else is joined onto `workspace`.
///
/// Do not hand-roll another copy of this in a tool module: P3-018 was caused by
/// six drifting implementations disagreeing about `~foo`.
pub fn expand_path(path: &str, workspace: &Path) -> PathBuf {
    if let Some(relative) = path.strip_prefix("~/") {
        if let Some(home) = dirs::home_dir() {
            return home.join(relative);
        }
    }
    let candidate = Path::new(path);
    if candidate.is_absolute() {
        return candidate.to_path_buf();
    }
    workspace.join(path)
}

/// Escape a value for interpolation into a single- or double-quoted Python string
/// literal. External input must never be spliced into generated Python source raw.
pub fn escape_python_string(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 8);
    for ch in value.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '\'' => out.push_str("\\'"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() => out.push_str(&format!("\\x{:02x}", c as u32)),
            c => out.push(c),
        }
    }
    out
}

/// Reduce an externally supplied file name to a single safe path component.
///
/// Strips directory separators and traversal segments; falls back to `file` when
/// nothing usable remains. Used for media/attachment names that originate from IM
/// platforms or LLM tool arguments.
pub fn safe_file_name(value: &str) -> String {
    let normalized = value.replace('\\', "/");
    let base = normalized.rsplit('/').next().unwrap_or("").trim();
    let cleaned: String = base
        .chars()
        .map(|c| if c.is_control() { '_' } else { c })
        .collect();
    if cleaned.is_empty() || cleaned == "." || cleaned == ".." {
        "file".to_string()
    } else {
        cleaned
    }
}

#[cfg(test)]
mod escaping_tests {
    use super::*;

    #[test]
    fn python_literals_cannot_be_broken_out_of() {
        assert_eq!(escape_python_string("a'b"), "a\\'b");
        assert_eq!(escape_python_string("a\"b"), "a\\\"b");
        assert_eq!(escape_python_string("a\\b"), "a\\\\b");
        assert_eq!(escape_python_string("a\nb"), "a\\nb");
        assert_eq!(
            escape_python_string("zh',__import__('os')"),
            "zh\\',__import__(\\'os\\')"
        );
    }

    #[test]
    fn file_names_are_reduced_to_one_component() {
        assert_eq!(
            safe_file_name("../../.ssh/authorized_keys"),
            "authorized_keys"
        );
        assert_eq!(safe_file_name("C:\\temp\\evil.sh"), "evil.sh");
        assert_eq!(safe_file_name(".."), "file");
        assert_eq!(safe_file_name(""), "file");
        assert_eq!(safe_file_name("报告.pdf"), "报告.pdf");
    }
}

pub use blockcell_tool_api::Tool;
pub mod file_observation;
pub mod runtime_adapter;
pub mod workspace_isolation;
