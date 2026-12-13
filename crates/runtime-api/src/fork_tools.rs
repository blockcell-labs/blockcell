//! Shared forked tool permissions, scope, errors, and execution port.

use std::path::{Path, PathBuf};
use std::sync::Arc;

#[allow(deprecated)]
use crate::{MemoryFileStoreHandle, MemoryStoreHandle, SkillFileStoreHandle, SkillMutexHandle};

/// 工具权限决策
#[derive(Debug, Clone)]
pub enum ToolPermission {
    /// 允许执行
    Allow,
    /// 拒绝执行，附带原因
    Deny { message: String },
}

/// 工具权限检查函数类型
///
/// 接收工具名称和输入参数，返回权限决策。
pub type CanUseToolFn = Arc<dyn Fn(&str, &serde_json::Value) -> ToolPermission + Send + Sync>;

/// A file or directory that a typed agent is allowed to modify.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceScopeEntry {
    pub path: PathBuf,
    pub recursive: bool,
}

impl WorkspaceScopeEntry {
    pub fn file(path: PathBuf) -> Self {
        Self {
            path,
            recursive: false,
        }
    }

    pub fn directory(path: PathBuf) -> Self {
        Self {
            path,
            recursive: true,
        }
    }

    pub fn allows(&self, path: &Path) -> bool {
        path == self.path || (self.recursive && path.starts_with(&self.path))
    }
}

/// Forked Agent 错误
#[derive(Debug, thiserror::Error)]
pub enum ForkedAgentError {
    #[error("LLM provider error: {0}")]
    ProviderError(String),

    #[error("Tool execution error: {0}")]
    ToolError(String),

    #[error("Max turns exceeded")]
    MaxTurnsExceeded,

    #[error("No provider available")]
    NoProviderAvailable,

    #[error("Aborted: {0}")]
    Aborted(String),

    #[error("IO error: {0}")]
    Io(#[from] std::io::Error),

    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),

    #[error("Tool not supported in forked mode: {0}")]
    ToolNotSupported(String),
}

/// Owned inputs for one forked tool invocation.
#[allow(deprecated)]
pub struct ForkToolRequest {
    pub name: String,
    pub input: serde_json::Value,
    pub can_use_tool: CanUseToolFn,
    pub disallowed_tools: Vec<String>,
    pub memory_store: Option<MemoryStoreHandle>,
    pub memory_file_store: Option<MemoryFileStoreHandle>,
    pub skill_file_store: Option<SkillFileStoreHandle>,
    pub skills_dir: Option<PathBuf>,
    pub external_skills_dirs: Vec<PathBuf>,
    pub skill_mutex: Option<SkillMutexHandle>,
    pub working_dir: Option<PathBuf>,
    pub workspace_scope: Vec<WorkspaceScopeEntry>,
    /// Reports each policy denial with its original tool name and reason.
    pub denial_observer: Option<Arc<dyn Fn(&str, &str) + Send + Sync>>,
}

/// Execution port shared by forked agents and tool implementations.
///
/// Implementations are trusted to enforce the request's security constraints;
/// receiving a request through this port does not grant permission to execute it.
/// They must honor `disallowed_tools` and `can_use_tool`, report every policy
/// denial through `denial_observer` when present, and preserve path and symlink
/// isolation, workspace scope checks, write guards, and shell sandbox constraints.
/// An unavailable executor or unsupported operation must not fall back to an
/// empty or allow-all policy, bypass these checks, or silently succeed without
/// execution. Unsupported operations must retain the documented tool behavior.
#[async_trait::async_trait]
pub trait ForkToolExecutor: Send + Sync {
    /// Resolve and read a preloaded skill using the host's exact lookup rules.
    fn preloaded_skill_document(
        &self,
        _name: &str,
        _skills_dir: &Path,
        _external_dirs: &[PathBuf],
    ) -> Result<Option<String>, ForkedAgentError> {
        Err(ForkedAgentError::ToolError(
            "Fork skill document backend is not configured".into(),
        ))
    }

    /// Validate final arguments before dispatch, including custom executors.
    /// Missing admission is an error, never implicit permission.
    fn validate_inputs(
        &self,
        _name: &str,
        _input: &serde_json::Value,
        _working_dir: &Option<PathBuf>,
        _workspace_scope: &[WorkspaceScopeEntry],
    ) -> Result<(), ForkedAgentError> {
        Err(ForkedAgentError::ToolError(
            "Fork tool admission is not configured".into(),
        ))
    }

    async fn execute(&self, request: ForkToolRequest) -> Result<String, ForkedAgentError>;
}

pub type ForkToolExecutorHandle = Arc<dyn ForkToolExecutor>;

/// Standalone forks must explicitly install their host tool backend.
pub struct UnavailableForkToolExecutor;
#[async_trait::async_trait]
impl ForkToolExecutor for UnavailableForkToolExecutor {
    async fn execute(&self, _request: ForkToolRequest) -> Result<String, ForkedAgentError> {
        Err(ForkedAgentError::ToolError(
            "Fork tool executor is not configured".into(),
        ))
    }
}
