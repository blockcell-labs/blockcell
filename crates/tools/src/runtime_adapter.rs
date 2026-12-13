use crate::Tool;
use blockcell_core::{
    config::{ExecConfig, ToolBasePack},
    types::PermissionSet,
    Config, Result,
};
use blockcell_tool_api::{
    admission::ToolPathAccess,
    evidence::VerificationIntent,
    sandbox::{SandboxBackend, SandboxPolicy},
    JobTurnLease, ToolCatalog, ToolRegistry, ToolRuntime,
};
use serde_json::Value;
use std::path::{Path, PathBuf};

fn local_catalog(binding: &ToolCatalog) -> Result<crate::BuiltinToolCatalog> {
    binding
        .downcast_ref::<crate::BuiltinToolCatalog>()
        .cloned()
        .ok_or_else(|| blockcell_core::Error::Tool("Foreign tool catalog binding".into()))
}

/// Host implementation; all sessions and registries retain their existing owners.
pub struct LocalToolRuntime;
impl ToolRuntime for LocalToolRuntime {
    fn independent_child_registry_with_config(
        &self,
        catalog: &ToolCatalog,
        grant: &std::collections::HashSet<String>,
        config: &ExecConfig,
    ) -> Result<ToolRegistry> {
        let catalog = local_catalog(catalog)?.for_independent_child(grant);
        Ok(crate::ToolRegistry::with_configured_exec_and_catalog(config, catalog).into())
    }
    fn background_review_registry_for(&self, parent: &ToolCatalog) -> Result<ToolRegistry> {
        Ok(local_catalog(parent)?
            .for_background_review()
            .build()
            .into())
    }
    fn global_core_tool_names(&self) -> &'static [&'static str] {
        crate::registry::GLOBAL_CORE_TOOL_NAMES
    }
    fn coding_default_tool_names(&self) -> &'static [&'static str] {
        crate::base_packs::CODING_DEFAULT_TOOL_NAMES
    }
    fn base_pack_tool_names(&self, pack: ToolBasePack) -> Vec<&'static str> {
        crate::base_packs::tool_names(pack)
    }
    fn native_backend(&self, policy: SandboxPolicy) -> SandboxBackend {
        crate::sandbox::native_backend(policy)
    }
    fn resolve_exec_policy(&self, config: &ExecConfig) -> Result<SandboxPolicy> {
        crate::exec::ExecTool::resolve_config_policy(config)
    }
    fn session_cwd(&self, id: &str) -> Option<Option<PathBuf>> {
        crate::shell_session::session_cwd(id)
    }
    fn session_sandbox_policy(&self, id: &str) -> Option<SandboxPolicy> {
        crate::shell_session::session_sandbox_policy(id)
    }
    fn preview_session_stdin(&self, id: &str, chunk: &str) -> String {
        crate::shell_session::preview_session_stdin(id, chunk)
    }
    fn normalize_shell_args(&self, args: Value) -> Value {
        crate::shell_session::normalize_shell_args(args)
    }
    fn canonical_shell_args(&self, name: &str, args: &Value) -> Option<Value> {
        crate::shell_actions::canonical_shell_args(name, args)
    }
    fn requires_human_confirmation(&self, command: &str) -> bool {
        crate::tool_guard::requires_human_confirmation(command)
    }
    fn dangerous_operation_items(&self, name: &str, args: &Value) -> Vec<String> {
        crate::tool_guard::dangerous_operation_items(name, args)
    }
    fn extract_file_tool_paths(&self, name: &str, args: &Value) -> Option<Vec<ToolPathAccess>> {
        crate::tool_guard::extract_file_tool_paths(name, args)
    }
    fn resolve_script_path(&self, dir: &Path, relative: &str) -> Result<PathBuf> {
        crate::exec_local::resolve_script_path(dir, relative)
    }
    fn script_runner_description(&self, args: &Value, path: &Path) -> String {
        crate::exec_local::script_runner_description(args, path)
    }
    fn command_intent(&self, args: &Value) -> Option<VerificationIntent> {
        crate::verification::command_intent(args)
    }
    fn command_intent_with_policy(
        &self,
        args: &Value,
        policy: &blockcell_core::config::VerificationConfig,
        pipefail: bool,
    ) -> Option<VerificationIntent> {
        crate::verification::command_intent_with_policy(args, policy, pipefail)
    }
    fn command_rejection_reason(&self, args: &Value) -> Option<&'static str> {
        crate::verification::command_rejection_reason(args)
    }
    fn violates_verification_prohibition(&self, tool: &dyn Tool, args: &Value) -> bool {
        crate::verification::violates_verification_prohibition(tool, args)
    }
    fn prohibited_execution_hint(&self) -> &'static str {
        crate::verification::PROHIBITED_EXECUTION_HINT
    }
    fn job_turn_lease(&self, source: &str, persisted: &str) -> JobTurnLease {
        Box::new(crate::exec_jobs::JobTurnGuard::new(source, persisted))
    }
    fn take_finished_job_notifications(&self, key: &str) -> Vec<String> {
        crate::exec_jobs::take_finished_job_notifications(key)
    }
    fn take_changed_plan_context(&self, key: &str) -> Option<String> {
        crate::plan::take_changed_plan_context(key)
    }
    fn render_plan_for_recovery(&self, key: &str) -> Option<String> {
        crate::plan::render_plan_for_recovery(key)
    }
    fn retain_configured_web_tools(&self, names: &mut Vec<String>, config: &Config) {
        crate::web::retain_configured_tools(names, config)
    }
    fn napcat_user_permissions(
        &self,
        config: &Config,
        sender: Option<&str>,
        chat: &str,
    ) -> PermissionSet {
        #[cfg(feature = "napcat")]
        {
            crate::napcat::build_napcat_user_permissions(&config.channels.napcat, sender, chat)
        }
        #[cfg(not(feature = "napcat"))]
        {
            let _ = (config, sender, chat);
            PermissionSet::new().with_permission("channel:napcat")
        }
    }
}
