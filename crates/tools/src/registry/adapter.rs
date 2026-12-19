use super::*;
use crate::base_packs::CodingExposure;
use crate::{ExecutionEnvironment, PromptContext};
use blockcell_tool_api::{ToolCatalog, ToolRegistryOps, ToolScopeGuard, ToolSearchOps};
impl ToolRegistryOps for ToolRegistry {
    fn clone_registry(&self) -> Box<dyn ToolRegistryOps> {
        Box::new(self.clone())
    }
    fn known_tool_names(&self) -> Vec<String> {
        BuiltinToolCatalog::known_tool_names()
            .map(str::to_owned)
            .collect()
    }
    fn is_excluded_builtin(&self, name: &str) -> bool {
        ToolRegistry::is_excluded_builtin(self, name)
    }
    fn builtin_catalog(&self) -> ToolCatalog {
        ToolCatalog::bind(ToolRegistry::builtin_catalog(self))
    }
    fn tool_search(&self) -> &dyn ToolSearchOps {
        ToolRegistry::tool_search(self)
    }
    fn evaluation_view(&self) -> blockcell_tool_api::ToolRegistry {
        (ToolRegistry::evaluation_view(self)).into()
    }
    fn register(&mut self, tool: Arc<dyn Tool>) {
        ToolRegistry::register(self, tool)
    }
    fn register_host_granted(&mut self, tool: Arc<dyn Tool>) {
        ToolRegistry::register_host_granted(self, tool)
    }
    fn register_mcp(&mut self, tool: Arc<dyn Tool>, model_hidden: bool) {
        ToolRegistry::register_mcp(self, tool, model_hidden)
    }
    fn capability_grants(&self) -> HashMap<String, ToolCapabilityOrigin> {
        ToolRegistry::capability_grants(self)
    }
    fn live_mcp_grant(&self, name: &str) -> Option<bool> {
        if blockcell_tool_api::mcp::disabled_for_turn(name) {
            return Some(false);
        }
        self.live_snapshot().map(|snapshot| {
            !self.tools.contains_key(name) && snapshot.capability_origins.contains_key(name)
        })
    }
    fn register_model_hidden(&mut self, tool: Arc<dyn Tool>) {
        ToolRegistry::register_model_hidden(self, tool)
    }
    fn register_scoped(&self, target: ScopeTarget, tool: Arc<dyn Tool>) -> ToolScopeGuard {
        Box::new(ToolRegistry::register_scoped(self, target, tool))
    }
    fn insert_scoped(&self, target: ScopeTarget, tool: Arc<dyn Tool>) -> ScopeId {
        ToolRegistry::insert_scoped(self, target, tool)
    }
    fn unregister_scoped(&self, id: ScopeId) -> bool {
        ToolRegistry::unregister_scoped(self, id)
    }
    fn scoped_tool_names(&self) -> Vec<String> {
        ToolRegistry::scoped_tool_names(self)
    }
    fn set_scope_view(&mut self, view: ToolScopeView) {
        ToolRegistry::set_scope_view(self, view)
    }
    fn scope_view(&self) -> &ToolScopeView {
        ToolRegistry::scope_view(self)
    }
    fn set_presentation_overrides(&mut self, overrides: HashMap<String, ToolPresentationConfig>) {
        ToolRegistry::set_presentation_overrides(self, overrides)
    }
    fn presentation(&self, name: &str) -> Option<ToolPresentation> {
        ToolRegistry::presentation(self, name)
    }
    fn full_model_schema(&self, name: &str) -> Option<Value> {
        ToolRegistry::full_model_schema(self, name)
    }
    fn tool_search_entries(&self, names: &[String]) -> Vec<ToolSearchEntry> {
        ToolRegistry::tool_search_entries(self, names)
    }
    fn sort_model_schemas(&self, schemas: &mut [Value]) {
        ToolRegistry::sort_model_schemas(self, schemas)
    }
    fn coding_exposure(&self, name: &str) -> CodingExposure {
        ToolRegistry::coding_exposure(self, name)
    }
    fn get_coding_schemas(&self, names: &[&str]) -> Vec<Value> {
        ToolRegistry::get_coding_schemas(self, names)
    }
    fn get_tiered_schemas_core_only(&self, names: &[&str], core_tools: &[&str]) -> Vec<Value> {
        ToolRegistry::get_tiered_schemas_core_only(self, names, core_tools)
    }
    fn get(&self, name: &str) -> Option<Arc<dyn Tool>> {
        ToolRegistry::get(self, name)
    }
    fn get_tool_schemas(&self) -> Vec<Value> {
        ToolRegistry::get_tool_schemas(self)
    }
    fn get_filtered_schemas(&self, names: &[&str]) -> Vec<Value> {
        ToolRegistry::get_filtered_schemas(self, names)
    }
    fn get_tiered_schemas(&self, names: &[&str], core_tools: &[&str]) -> Vec<Value> {
        ToolRegistry::get_tiered_schemas(self, names, core_tools)
    }
    fn tool_names(&self) -> Vec<String> {
        ToolRegistry::tool_names(self)
    }
    fn model_visible_tool_names(&self) -> Vec<String> {
        ToolRegistry::model_visible_tool_names(self)
    }
    fn is_model_hidden(&self, name: &str) -> bool {
        ToolRegistry::is_model_hidden(self, name)
    }
    fn get_prompt_rules(&self, names: &[&str], ctx: &PromptContext) -> Vec<String> {
        ToolRegistry::get_prompt_rules(self, names, ctx)
    }
    fn definition(&self, name: &str, params: &Value) -> Option<ToolDefinition> {
        ToolRegistry::definition(self, name, params)
    }
    fn idempotency(&self, name: &str, params: &Value) -> blockcell_core::Idempotency {
        ToolRegistry::idempotency(self, name, params)
    }
    fn execution_environment(&self, name: &str, params: &Value) -> ExecutionEnvironment {
        ToolRegistry::execution_environment(self, name, params)
    }
    fn requires_confirmation(&self, name: &str, params: &Value) -> bool {
        ToolRegistry::requires_confirmation(self, name, params)
    }
    fn prepare_execution(
        &self,
        name: &str,
        ctx: ToolContext,
        params: Value,
    ) -> Result<PreparedToolCall> {
        ToolRegistry::prepare_execution(self, name, ctx, params)
    }
}
impl From<ToolRegistry> for blockcell_tool_api::ToolRegistry {
    fn from(registry: ToolRegistry) -> Self {
        Self::from_backend(Box::new(registry))
    }
}
impl ToolSearchOps for ToolSearchTool {
    fn set_catalog(&self, key: &str, entries: Vec<ToolSearchEntry>) {
        self.set_catalog(key, entries)
    }
    fn activate_schema(&self, key: &str, name: &str) {
        self.activate_schema(key, name)
    }
    fn activated_schemas(&self, key: &str) -> Vec<String> {
        self.activated_schemas(key)
    }
}
