use std::{collections::HashMap, sync::Arc};
pub const GLOBAL_CORE_TOOL_NAMES: &[&str] = &[
    "memory_query",
    "memory_manage",
    "memory_upsert",
    "memory_forget",
    "knowledge_forget",
    "spawn",
    "agent",
    "list_tasks",
    "cancel_task",
    "agent_status",
    "list_skills",
    "skill_view",
    "skill_manage",
    "session_search",
    "cron",
    "toggle_manage",
    "web_fetch",
    "session_recall",
];

use crate::{base_packs::CodingExposure, Tool, ToolCatalog};
use blockcell_core::{
    scope::{ScopeId, ScopeTarget, ScopeView},
    Result,
};
use blockcell_runtime_api::{
    tool_execution::{dispatch_prepared_tool, PreparedToolCall},
    *,
};
use serde_json::Value;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ToolScopeView {
    pub agent_id: String,
    pub session_id: String,
    pub candidate_id: Option<String>,
}
impl ToolScopeView {
    pub fn as_view(&self) -> ScopeView<'_> {
        ScopeView {
            agent_id: &self.agent_id,
            session_id: &self.session_id,
            candidate_id: self.candidate_id.as_deref(),
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolCapabilityOrigin {
    HostGrant,
    ScopedRegistration,
    McpAllowlist,
}
#[derive(Clone)]
pub struct ToolSearchEntry {
    pub name: String,
    pub description: String,
}
pub trait ToolSearchOps: Send + Sync {
    fn set_catalog(&self, session_key: &str, entries: Vec<ToolSearchEntry>);
    fn activate_schema(&self, session_key: &str, name: &str);
    fn activated_schemas(&self, session_key: &str) -> Vec<String>;
}
/// Retains the implementation's registration until dropped.
pub type ToolScopeGuard = Box<dyn Send + Sync>;

pub trait ToolRegistryOps: Send + Sync {
    fn clone_registry(&self) -> Box<dyn ToolRegistryOps>;
    fn known_tool_names(&self) -> Vec<String>;
    fn is_excluded_builtin(&self, name: &str) -> bool;
    fn builtin_catalog(&self) -> ToolCatalog;
    fn tool_search(&self) -> &dyn ToolSearchOps;
    fn evaluation_view(&self) -> ToolRegistry;
    fn register(&mut self, tool: Arc<dyn Tool>);
    fn register_host_granted(&mut self, tool: Arc<dyn Tool>);
    fn register_mcp(&mut self, tool: Arc<dyn Tool>, model_hidden: bool);
    fn capability_grants(&self) -> HashMap<String, ToolCapabilityOrigin>;
    fn live_mcp_grant(&self, _name: &str) -> Option<bool> {
        None
    }
    fn register_model_hidden(&mut self, tool: Arc<dyn Tool>);
    fn register_scoped(&self, target: ScopeTarget, tool: Arc<dyn Tool>) -> ToolScopeGuard;
    fn insert_scoped(&self, target: ScopeTarget, tool: Arc<dyn Tool>) -> ScopeId;
    fn unregister_scoped(&self, id: ScopeId) -> bool;
    fn scoped_tool_names(&self) -> Vec<String>;
    fn set_scope_view(&mut self, view: ToolScopeView);
    fn scope_view(&self) -> &ToolScopeView;
    fn set_presentation_overrides(&mut self, overrides: HashMap<String, ToolPresentationConfig>);
    fn presentation(&self, name: &str) -> Option<ToolPresentation>;
    fn full_model_schema(&self, name: &str) -> Option<Value>;
    fn tool_search_entries(&self, names: &[String]) -> Vec<ToolSearchEntry>;
    fn sort_model_schemas(&self, schemas: &mut [Value]);
    fn coding_exposure(&self, name: &str) -> CodingExposure;
    fn get_coding_schemas(&self, names: &[&str]) -> Vec<Value>;
    fn get_tiered_schemas_core_only(&self, names: &[&str], core_tools: &[&str]) -> Vec<Value>;
    fn get(&self, name: &str) -> Option<Arc<dyn Tool>>;
    fn get_tool_schemas(&self) -> Vec<Value>;
    fn get_filtered_schemas(&self, names: &[&str]) -> Vec<Value>;
    fn get_tiered_schemas(&self, names: &[&str], core_tools: &[&str]) -> Vec<Value>;
    fn tool_names(&self) -> Vec<String>;
    fn model_visible_tool_names(&self) -> Vec<String>;
    fn is_model_hidden(&self, name: &str) -> bool;
    fn get_prompt_rules(&self, names: &[&str], ctx: &PromptContext) -> Vec<String>;
    fn definition(&self, name: &str, params: &Value) -> Option<ToolDefinition>;
    fn idempotency(&self, name: &str, params: &Value) -> blockcell_core::Idempotency;
    fn execution_environment(&self, name: &str, params: &Value) -> ExecutionEnvironment;
    fn requires_confirmation(&self, name: &str, params: &Value) -> bool;
    fn prepare_execution(
        &self,
        name: &str,
        ctx: ToolContext,
        params: Value,
    ) -> Result<PreparedToolCall>;
}
/// A view over one actual implementation registry, including its scope and search state.
pub struct ToolRegistry(Box<dyn ToolRegistryOps>);
impl Clone for ToolRegistry {
    fn clone(&self) -> Self {
        Self(self.0.clone_registry())
    }
}
impl ToolRegistry {
    pub fn from_backend(backend: Box<dyn ToolRegistryOps>) -> Self {
        Self(backend)
    }
    pub fn known_tool_names(&self) -> Vec<String> {
        self.0.known_tool_names()
    }
    pub fn is_excluded_builtin(&self, name: &str) -> bool {
        self.0.is_excluded_builtin(name)
    }
    pub fn builtin_catalog(&self) -> ToolCatalog {
        self.0.builtin_catalog()
    }
    pub fn tool_search(&self) -> &dyn ToolSearchOps {
        self.0.tool_search()
    }
    pub fn evaluation_view(&self) -> Self {
        self.0.evaluation_view()
    }
    pub fn register(&mut self, tool: Arc<dyn Tool>) {
        self.0.register(tool)
    }
    pub fn register_host_granted(&mut self, tool: Arc<dyn Tool>) {
        self.0.register_host_granted(tool)
    }
    pub fn register_mcp(&mut self, tool: Arc<dyn Tool>, model_hidden: bool) {
        self.0.register_mcp(tool, model_hidden)
    }
    pub fn capability_grants(&self) -> HashMap<String, ToolCapabilityOrigin> {
        self.0.capability_grants()
    }
    pub fn register_model_hidden(&mut self, tool: Arc<dyn Tool>) {
        self.0.register_model_hidden(tool)
    }
    pub fn register_scoped(&self, target: ScopeTarget, tool: Arc<dyn Tool>) -> ToolScopeGuard {
        self.0.register_scoped(target, tool)
    }
    pub fn insert_scoped(&self, target: ScopeTarget, tool: Arc<dyn Tool>) -> ScopeId {
        self.0.insert_scoped(target, tool)
    }
    pub fn unregister_scoped(&self, id: ScopeId) -> bool {
        self.0.unregister_scoped(id)
    }
    pub fn scoped_tool_names(&self) -> Vec<String> {
        self.0.scoped_tool_names()
    }
    pub fn set_scope_view(&mut self, view: ToolScopeView) {
        self.0.set_scope_view(view)
    }
    pub fn scope_view(&self) -> &ToolScopeView {
        self.0.scope_view()
    }
    pub fn set_presentation_overrides(
        &mut self,
        overrides: HashMap<String, ToolPresentationConfig>,
    ) {
        self.0.set_presentation_overrides(overrides)
    }
    pub fn presentation(&self, name: &str) -> Option<ToolPresentation> {
        self.0.presentation(name)
    }
    pub fn full_model_schema(&self, name: &str) -> Option<Value> {
        self.0.full_model_schema(name)
    }
    pub fn tool_search_entries(&self, names: &[String]) -> Vec<ToolSearchEntry> {
        self.0.tool_search_entries(names)
    }
    pub fn sort_model_schemas(&self, schemas: &mut [Value]) {
        self.0.sort_model_schemas(schemas)
    }
    pub fn coding_exposure(&self, name: &str) -> CodingExposure {
        self.0.coding_exposure(name)
    }
    pub fn get_coding_schemas(&self, names: &[&str]) -> Vec<Value> {
        self.0.get_coding_schemas(names)
    }
    pub fn get_tiered_schemas_core_only(&self, names: &[&str], core_tools: &[&str]) -> Vec<Value> {
        self.0.get_tiered_schemas_core_only(names, core_tools)
    }
    pub fn get(&self, name: &str) -> Option<Arc<dyn Tool>> {
        self.0.get(name)
    }
    pub fn get_tool_schemas(&self) -> Vec<Value> {
        self.0.get_tool_schemas()
    }
    pub fn get_filtered_schemas(&self, names: &[&str]) -> Vec<Value> {
        self.0.get_filtered_schemas(names)
    }
    pub fn get_tiered_schemas(&self, names: &[&str], core_tools: &[&str]) -> Vec<Value> {
        self.0.get_tiered_schemas(names, core_tools)
    }
    pub fn tool_names(&self) -> Vec<String> {
        self.0.tool_names()
    }
    pub fn model_visible_tool_names(&self) -> Vec<String> {
        self.0.model_visible_tool_names()
    }
    pub fn is_model_hidden(&self, name: &str) -> bool {
        self.0.is_model_hidden(name)
    }
    pub fn get_prompt_rules(&self, names: &[&str], ctx: &PromptContext) -> Vec<String> {
        self.0.get_prompt_rules(names, ctx)
    }
    pub fn definition(&self, name: &str, params: &Value) -> Option<ToolDefinition> {
        self.0.definition(name, params)
    }
    pub fn idempotency(&self, name: &str, params: &Value) -> blockcell_core::Idempotency {
        self.0.idempotency(name, params)
    }
    pub fn execution_environment(&self, name: &str, params: &Value) -> ExecutionEnvironment {
        self.0.execution_environment(name, params)
    }
    pub fn requires_confirmation(&self, name: &str, params: &Value) -> bool {
        self.0.requires_confirmation(name, params)
    }
    pub fn prepare_execution(
        &self,
        name: &str,
        ctx: ToolContext,
        params: Value,
    ) -> Result<PreparedToolCall> {
        self.0.prepare_execution(name, ctx, params)
    }
    pub async fn execute(&self, name: &str, ctx: ToolContext, params: Value) -> Result<Value> {
        dispatch_prepared_tool(self.prepare_execution(name, ctx, params)?).await
    }
}

impl ToolRegistryOps for ToolRegistry {
    fn clone_registry(&self) -> Box<dyn ToolRegistryOps> {
        self.0.clone_registry()
    }
    fn known_tool_names(&self) -> Vec<String> {
        self.0.known_tool_names()
    }
    fn is_excluded_builtin(&self, name: &str) -> bool {
        self.0.is_excluded_builtin(name)
    }
    fn builtin_catalog(&self) -> ToolCatalog {
        self.0.builtin_catalog()
    }
    fn tool_search(&self) -> &dyn ToolSearchOps {
        self.0.tool_search()
    }
    fn evaluation_view(&self) -> ToolRegistry {
        self.0.evaluation_view()
    }
    fn register(&mut self, tool: Arc<dyn Tool>) {
        self.0.register(tool)
    }
    fn register_host_granted(&mut self, tool: Arc<dyn Tool>) {
        self.0.register_host_granted(tool)
    }
    fn register_mcp(&mut self, tool: Arc<dyn Tool>, model_hidden: bool) {
        self.0.register_mcp(tool, model_hidden)
    }
    fn capability_grants(&self) -> HashMap<String, ToolCapabilityOrigin> {
        self.0.capability_grants()
    }
    fn live_mcp_grant(&self, name: &str) -> Option<bool> {
        self.0.live_mcp_grant(name)
    }
    fn register_model_hidden(&mut self, tool: Arc<dyn Tool>) {
        self.0.register_model_hidden(tool)
    }
    fn register_scoped(&self, target: ScopeTarget, tool: Arc<dyn Tool>) -> ToolScopeGuard {
        self.0.register_scoped(target, tool)
    }
    fn insert_scoped(&self, target: ScopeTarget, tool: Arc<dyn Tool>) -> ScopeId {
        self.0.insert_scoped(target, tool)
    }
    fn unregister_scoped(&self, id: ScopeId) -> bool {
        self.0.unregister_scoped(id)
    }
    fn scoped_tool_names(&self) -> Vec<String> {
        self.0.scoped_tool_names()
    }
    fn set_scope_view(&mut self, view: ToolScopeView) {
        self.0.set_scope_view(view)
    }
    fn scope_view(&self) -> &ToolScopeView {
        self.0.scope_view()
    }
    fn set_presentation_overrides(&mut self, overrides: HashMap<String, ToolPresentationConfig>) {
        self.0.set_presentation_overrides(overrides)
    }
    fn presentation(&self, name: &str) -> Option<ToolPresentation> {
        self.0.presentation(name)
    }
    fn full_model_schema(&self, name: &str) -> Option<Value> {
        self.0.full_model_schema(name)
    }
    fn tool_search_entries(&self, names: &[String]) -> Vec<ToolSearchEntry> {
        self.0.tool_search_entries(names)
    }
    fn sort_model_schemas(&self, schemas: &mut [Value]) {
        self.0.sort_model_schemas(schemas)
    }
    fn coding_exposure(&self, name: &str) -> CodingExposure {
        self.0.coding_exposure(name)
    }
    fn get_coding_schemas(&self, names: &[&str]) -> Vec<Value> {
        self.0.get_coding_schemas(names)
    }
    fn get_tiered_schemas_core_only(&self, names: &[&str], core_tools: &[&str]) -> Vec<Value> {
        self.0.get_tiered_schemas_core_only(names, core_tools)
    }
    fn get(&self, name: &str) -> Option<Arc<dyn Tool>> {
        self.0.get(name)
    }
    fn get_tool_schemas(&self) -> Vec<Value> {
        self.0.get_tool_schemas()
    }
    fn get_filtered_schemas(&self, names: &[&str]) -> Vec<Value> {
        self.0.get_filtered_schemas(names)
    }
    fn get_tiered_schemas(&self, names: &[&str], core_tools: &[&str]) -> Vec<Value> {
        self.0.get_tiered_schemas(names, core_tools)
    }
    fn tool_names(&self) -> Vec<String> {
        self.0.tool_names()
    }
    fn model_visible_tool_names(&self) -> Vec<String> {
        self.0.model_visible_tool_names()
    }
    fn is_model_hidden(&self, name: &str) -> bool {
        self.0.is_model_hidden(name)
    }
    fn get_prompt_rules(&self, names: &[&str], ctx: &PromptContext) -> Vec<String> {
        self.0.get_prompt_rules(names, ctx)
    }
    fn definition(&self, name: &str, params: &Value) -> Option<ToolDefinition> {
        self.0.definition(name, params)
    }
    fn idempotency(&self, name: &str, params: &Value) -> blockcell_core::Idempotency {
        self.0.idempotency(name, params)
    }
    fn execution_environment(&self, name: &str, params: &Value) -> ExecutionEnvironment {
        self.0.execution_environment(name, params)
    }
    fn requires_confirmation(&self, name: &str, params: &Value) -> bool {
        self.0.requires_confirmation(name, params)
    }
    fn prepare_execution(
        &self,
        name: &str,
        ctx: ToolContext,
        params: Value,
    ) -> Result<PreparedToolCall> {
        self.0.prepare_execution(name, ctx, params)
    }
}
