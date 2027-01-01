//! Implementation-independent tool contracts. No builtin tools or host state live here.
use async_trait::async_trait;
use blockcell_core::{types::PermissionSet, Result};
pub use blockcell_runtime_api::*;
use serde_json::Value;
use std::{any::Any, sync::Arc};
pub mod admission;
pub mod base_packs;
pub mod evidence;
pub mod file_observation;
pub mod mcp;
pub mod patch;
pub mod plan;
pub mod registry;
pub mod runtime;
pub mod sandbox;
pub mod write_observer;
pub const MCP_SEARCH_TOOL_NAME: &str = "mcp_search_tools";

pub fn expand_path(path: &str, workspace: &std::path::Path) -> std::path::PathBuf {
    if path.starts_with("~/") {
        return blockcell_core::path_policy::expand_tilde(path);
    }
    let candidate = std::path::Path::new(path);
    if candidate.is_absolute() {
        candidate.to_path_buf()
    } else {
        workspace.join(path)
    }
}
pub use registry::*;
pub use runtime::*;

/// Host-owned catalog selection. The implementation must reject foreign bindings.
#[derive(Clone)]
pub struct ToolCatalog(Arc<dyn Any + Send + Sync>);
impl ToolCatalog {
    pub fn bind<T: Any + Send + Sync>(catalog: T) -> Self {
        Self(Arc::new(catalog))
    }
    pub fn downcast_ref<T: Any>(&self) -> Option<&T> {
        self.0.downcast_ref()
    }
}

#[async_trait]
pub trait Tool: Send + Sync {
    fn schema(&self) -> ToolSchema;
    /// Descriptive effects only; never used to authorize an operation.
    fn workspace_effect(&self, params: &Value) -> crate::evidence::WorkspaceEffect {
        use crate::evidence::WorkspaceEffect;
        if self.command_operation(params) == crate::evidence::CommandOperation::Opaque {
            return WorkspaceEffect::Unknown;
        }
        match self.execution_environment(params) {
            ExecutionEnvironment::InProcess
            | ExecutionEnvironment::Local
            | ExecutionEnvironment::Network => WorkspaceEffect::None,
            ExecutionEnvironment::WorkspaceWrite => WorkspaceEffect::Changed,
            ExecutionEnvironment::Shell | ExecutionEnvironment::FullAccess => {
                let read_only = self.command_operation(params)
                    == crate::evidence::CommandOperation::Launch
                    && params
                        .get("command")
                        .or_else(|| params.get("cmd"))
                        .and_then(Value::as_str)
                        .is_some_and(crate::evidence::is_plain_read_command);
                if read_only {
                    WorkspaceEffect::None
                } else {
                    WorkspaceEffect::Unknown
                }
            }
        }
    }
    /// Whether this tool accepts task/verification annotations for execution.
    fn accepts_execution_annotations(&self) -> bool {
        false
    }
    fn supports_verification(&self) -> bool {
        false
    }
    /// Declare command lifecycle independently of the audit environment. Script
    /// and delegation tools must return Opaque when their behavior is unknown.
    fn command_operation(&self, _params: &Value) -> crate::evidence::CommandOperation {
        if self.supports_verification() {
            crate::evidence::CommandOperation::Launch
        } else {
            crate::evidence::CommandOperation::None
        }
    }
    fn coding_exposure(&self) -> crate::base_packs::CodingExposure {
        crate::base_packs::CodingExposure::default()
    }
    fn validate(&self, params: &Value) -> Result<()>;
    fn required_permissions(&self, _params: &Value) -> PermissionSet {
        PermissionSet::new()
    }
    /// 重复执行同一调用是否安全。Runtime 据此决定失败或结果未知时能否自动重试；
    /// 未声明的工具按有副作用对待。
    fn idempotency(&self, _params: &Value) -> blockcell_core::Idempotency {
        blockcell_core::Idempotency::Unknown
    }
    /// 本次调用声明的执行环境；未声明的工具按进程内纯计算对待。仅用于审计，不触发准入。
    fn execution_environment(&self, _params: &Value) -> ExecutionEnvironment {
        ExecutionEnvironment::InProcess
    }
    /// 本次调用是否必须在执行前获得用户显式确认。与 [`Self::execution_environment`] 正交：
    /// 环境描述"在哪里运行"，本方法决定"是否需要用户点头"。未声明的工具按无需确认对待。
    fn requires_confirmation(&self, _params: &Value) -> bool {
        false
    }
    /// 本次调用的执行规格，由 `required_permissions`、`idempotency`、`execution_environment`
    /// 与 `requires_confirmation` 组成。
    fn execution_spec(&self, params: &Value) -> ToolExecutionSpec {
        ToolExecutionSpec {
            permissions: self.required_permissions(params),
            idempotency: self.idempotency(params),
            environment: self.execution_environment(params),
            requires_confirmation: self.requires_confirmation(params),
        }
    }
    /// Return an optional system-prompt rule describing how the LLM should use this tool.
    /// Each line should be a markdown list item starting with `- `.
    /// Return `None` (default) if the tool needs no special instructions.
    fn prompt_rule(&self, _ctx: &PromptContext) -> Option<String> {
        None
    }
    /// 工具自身声明的展示方式；agent 配置可在此基础上覆盖。不影响能否执行。
    fn presentation(&self) -> ToolPresentation {
        ToolPresentation::default()
    }
    async fn execute(&self, ctx: ToolContext, params: Value) -> Result<Value>;
    fn requires_parent_registry(&self) -> bool {
        false
    }
    async fn execute_in_catalog(
        &self,
        ctx: ToolContext,
        params: Value,
        _catalog: ToolCatalog,
    ) -> Result<Value> {
        self.execute(ctx, params).await
    }
}
