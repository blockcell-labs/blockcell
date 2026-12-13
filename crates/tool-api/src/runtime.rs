//! Host-owned tool operations. Admission and confirmation remain runtime decisions.
use crate::{
    admission::ToolPathAccess,
    evidence::VerificationIntent,
    sandbox::{SandboxBackend, SandboxPolicy},
    Tool, ToolCatalog, ToolRegistry,
};
use blockcell_core::{
    config::{ExecConfig, ToolBasePack},
    types::PermissionSet,
    Config, Result,
};
use serde_json::Value;
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};
pub type ToolRuntimeHandle = Arc<dyn ToolRuntime>;
pub type JobTurnLease = Box<dyn Send + Sync>;
pub const BACKGROUND_REVIEW_TOOLS: &[&str] = &["memory_manage", "session_search", "skill_view"];
pub trait ToolRuntime: Send + Sync {
    fn independent_child_registry_with_config(
        &self,
        catalog: &ToolCatalog,
        grant: &std::collections::HashSet<String>,
        config: &ExecConfig,
    ) -> Result<ToolRegistry>;
    fn background_review_registry_for(&self, parent: &ToolCatalog) -> Result<ToolRegistry>;
    fn global_core_tool_names(&self) -> &'static [&'static str];
    fn coding_default_tool_names(&self) -> &'static [&'static str];
    fn base_pack_tool_names(&self, pack: ToolBasePack) -> Vec<&'static str>;
    fn native_backend(&self, policy: SandboxPolicy) -> SandboxBackend;
    fn resolve_exec_policy(&self, config: &ExecConfig) -> Result<SandboxPolicy>;
    fn session_cwd(&self, id: &str) -> Option<Option<PathBuf>>;
    fn session_sandbox_policy(&self, id: &str) -> Option<SandboxPolicy>;
    fn preview_session_stdin(&self, id: &str, chunk: &str) -> String;
    fn normalize_shell_args(&self, args: Value) -> Value;
    fn canonical_shell_args(&self, name: &str, args: &Value) -> Option<Value>;
    fn requires_human_confirmation(&self, command: &str) -> bool;
    fn dangerous_operation_items(&self, name: &str, args: &Value) -> Vec<String>;
    fn extract_file_tool_paths(&self, name: &str, args: &Value) -> Option<Vec<ToolPathAccess>>;
    fn resolve_script_path(&self, dir: &Path, relative: &str) -> Result<PathBuf>;
    fn script_runner_description(&self, args: &Value, path: &Path) -> String;
    fn command_intent(&self, args: &Value) -> Option<VerificationIntent>;
    fn command_intent_with_policy(
        &self,
        args: &Value,
        policy: &blockcell_core::config::VerificationConfig,
        pipefail: bool,
    ) -> Option<VerificationIntent>;
    fn command_rejection_reason(&self, args: &Value) -> Option<&'static str>;
    fn violates_verification_prohibition(&self, tool: &dyn Tool, args: &Value) -> bool;
    fn prohibited_execution_hint(&self) -> &'static str;
    fn job_turn_lease(&self, source: &str, persisted: &str) -> JobTurnLease;
    fn take_finished_job_notifications(&self, key: &str) -> Vec<String>;
    fn take_changed_plan_context(&self, key: &str) -> Option<String>;
    fn render_plan_for_recovery(&self, key: &str) -> Option<String>;
    fn retain_configured_web_tools(&self, names: &mut Vec<String>, config: &Config);
    fn napcat_user_permissions(
        &self,
        config: &Config,
        sender: Option<&str>,
        chat: &str,
    ) -> PermissionSet;
}
