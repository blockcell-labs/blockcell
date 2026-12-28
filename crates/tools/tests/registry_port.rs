//! Exercise the real implementation through the implementation-independent port.
//! Registration provenance is checked here; full Agent admission is tested separately.
use async_trait::async_trait;
use blockcell_core::{scope::ScopeTarget, Result};
use blockcell_tool_api::{
    Tool, ToolCapabilityOrigin, ToolCatalog, ToolContext, ToolRegistry as RegistryPort,
    ToolRuntime, ToolSchema, ToolScopeView,
};
use blockcell_tools::{BuiltinToolCatalog, ToolRegistry};
use serde_json::{json, Value};
use std::sync::Arc;

struct Probe(&'static str);

#[async_trait]
impl Tool for Probe {
    fn schema(&self) -> ToolSchema {
        ToolSchema {
            name: self.0.into(),
            description: "Registry port identity probe".into(),
            parameters: json!({"type": "object"}),
        }
    }

    fn validate(&self, _params: &Value) -> Result<()> {
        Ok(())
    }

    async fn execute(&self, _ctx: ToolContext, params: Value) -> Result<Value> {
        Ok(params)
    }
}

fn probe(name: &'static str) -> Arc<dyn Tool> {
    Arc::new(Probe(name))
}

fn view(agent: &str, session: &str) -> ToolScopeView {
    ToolScopeView {
        agent_id: agent.into(),
        session_id: session.into(),
        candidate_id: Some("candidate-alpha".into()),
    }
}

#[test]
fn into_port_preserves_real_implementations_visibility_and_grant_provenance() {
    let mut registry = ToolRegistry::new();
    let ordinary = probe("ordinary__name_is_not_an_mcp_grant");
    let granted = probe("host_granted");
    let hidden = probe("model_hidden");
    let mcp = probe("fixture__visible");
    let hidden_mcp = probe("fixture__hidden");
    registry.register(ordinary.clone());
    registry.register_host_granted(granted.clone());
    registry.register_model_hidden(hidden.clone());
    registry.register_mcp(mcp.clone(), false);
    registry.register_mcp(hidden_mcp.clone(), true);
    let expected_grants = registry.capability_grants();
    let expected_visible = registry.model_visible_tool_names();
    let port: RegistryPort = registry.into();

    assert_eq!(port.capability_grants(), expected_grants);
    assert_eq!(port.capability_grants().len(), 3);
    assert_eq!(
        port.capability_grants()["host_granted"],
        ToolCapabilityOrigin::HostGrant
    );
    assert_eq!(
        port.capability_grants()["fixture__visible"],
        ToolCapabilityOrigin::McpAllowlist
    );
    assert_eq!(
        port.capability_grants()["fixture__hidden"],
        ToolCapabilityOrigin::McpAllowlist
    );
    assert!(!port
        .capability_grants()
        .contains_key("ordinary__name_is_not_an_mcp_grant"));
    assert!(!port.capability_grants().contains_key("model_hidden"));
    assert_eq!(port.model_visible_tool_names(), expected_visible);
    assert!(port.is_model_hidden("model_hidden"));
    assert!(port.is_model_hidden("fixture__hidden"));
    assert!(!port.is_model_hidden("fixture__visible"));
    for (name, implementation) in [
        ("ordinary__name_is_not_an_mcp_grant", ordinary),
        ("host_granted", granted),
        ("model_hidden", hidden),
        ("fixture__visible", mcp),
        ("fixture__hidden", hidden_mcp),
    ] {
        assert!(
            Arc::ptr_eq(&port.get(name).unwrap(), &implementation),
            "{name}"
        );
        assert!(port.full_model_schema(name).is_some(), "{name}");
    }
}

#[test]
fn port_mutations_do_not_retain_stale_grants_or_infer_mcp_from_a_name() {
    let mut port: RegistryPort = ToolRegistry::new().into();
    port.register_host_granted(probe("replaceable"));
    assert_eq!(
        port.capability_grants()["replaceable"],
        ToolCapabilityOrigin::HostGrant
    );
    port.register(probe("replaceable"));
    assert!(!port.capability_grants().contains_key("replaceable"));
    port.register_mcp(probe("fixture__replaceable"), true);
    assert_eq!(
        port.capability_grants()["fixture__replaceable"],
        ToolCapabilityOrigin::McpAllowlist
    );
    assert!(port.is_model_hidden("fixture__replaceable"));
    port.register_model_hidden(probe("fixture__replaceable"));
    assert!(!port
        .capability_grants()
        .contains_key("fixture__replaceable"));
    assert!(port.is_model_hidden("fixture__replaceable"));
}

#[test]
fn boxed_scope_guard_revokes_registration_in_original_and_cloned_port() {
    let mut port: RegistryPort = ToolRegistry::new().into();
    port.set_scope_view(view("alpha", "alpha:thread"));
    let guard = port.register_scoped(ScopeTarget::Session("alpha:thread".into()), probe("scoped"));
    let clone = port.clone();
    let mut other = port.clone();
    other.set_scope_view(view("beta", "beta:thread"));
    for visible in [&port, &clone] {
        assert!(visible.get("scoped").is_some());
        assert_eq!(
            visible.capability_grants()["scoped"],
            ToolCapabilityOrigin::ScopedRegistration
        );
        assert!(visible
            .scoped_tool_names()
            .iter()
            .any(|name| name == "scoped"));
    }
    assert!(other.get("scoped").is_none());
    assert!(!other.capability_grants().contains_key("scoped"));
    drop(guard);
    for revoked in [&port, &clone, &other] {
        assert!(revoked.get("scoped").is_none());
        assert!(revoked.full_model_schema("scoped").is_none());
        assert!(!revoked.capability_grants().contains_key("scoped"));
        assert!(!revoked
            .scoped_tool_names()
            .iter()
            .any(|name| name == "scoped"));
    }
}

#[test]
fn clone_and_evaluation_keep_excluded_catalog_and_independent_scope_views() {
    let mut registry = BuiltinToolCatalog::default()
        .without_packages(&["tools.data"])
        .empty();
    registry.set_scope_view(view("alpha", "alpha:thread"));
    let mut port: RegistryPort = registry.into();
    let guard = port.register_scoped(ScopeTarget::Agent("alpha".into()), probe("agent_only"));
    let mut clone = port.clone();
    assert_eq!(clone.scope_view(), port.scope_view());
    clone.set_scope_view(view("beta", "beta:thread"));
    assert_eq!(port.scope_view(), &view("alpha", "alpha:thread"));
    assert!(port.get("agent_only").is_some());
    assert!(clone.get("agent_only").is_none());
    let mut evaluation = port.evaluation_view();
    assert_eq!(evaluation.scope_view(), port.scope_view());
    assert!(evaluation.get("agent_only").is_some());
    for restricted in [&mut port, &mut clone, &mut evaluation] {
        assert!(restricted.is_excluded_builtin("data_process"));
        restricted.register_host_granted(probe("data_process"));
        let excluded = restricted.register_scoped(ScopeTarget::Global, probe("data_process"));
        assert!(restricted.get("data_process").is_none());
        assert!(!restricted.capability_grants().contains_key("data_process"));
        let binding = restricted.builtin_catalog();
        let catalog = binding.downcast_ref::<BuiltinToolCatalog>().unwrap();
        assert!(!catalog.selected_package_ids().contains(&"tools.data"));
        drop(excluded);
    }
    drop(guard);
    assert!(port.get("agent_only").is_none());
    assert!(evaluation.get("agent_only").is_none());
}

#[test]
fn independent_child_catalog_cannot_restore_denied_tools_on_rebuild() {
    let runtime = blockcell_tools::runtime_adapter::LocalToolRuntime;
    let parent = BuiltinToolCatalog::from_package_ids(&[
        "tools.agents",
        "tools.filesystem",
        "tools.execution",
        "tools.scheduler",
    ])
    .unwrap();
    let child = runtime
        .independent_child_registry_with_config(
            &ToolCatalog::bind(parent),
            &[
                "list_tasks".into(),
                "read_file".into(),
                "exec".into(),
                "spawn".into(),
            ]
            .into(),
            &Default::default(),
        )
        .unwrap();
    let binding = child.builtin_catalog();
    let catalog = binding.downcast_ref::<BuiltinToolCatalog>().unwrap();
    let rebuilt = catalog.build();
    for denied in [
        "spawn",
        "agent",
        "cron",
        "grep",
        "write_file",
        "exec_local",
        "tool_search",
    ] {
        assert!(child.get(denied).is_none());
        assert!(rebuilt.get(denied).is_none(), "restored {denied}");
    }
    assert_eq!(rebuilt.tool_names(), child.tool_names());
    assert!(!catalog.selected_package_ids().contains(&"tools.scheduler"));
    assert!(child.get("list_tasks").is_some());
    assert!(child.get("exec").is_some());
    assert!(child.get("read_file").is_some());
}

#[test]
fn review_and_spawn_profiles_intersect_without_restoring_packages() {
    let runtime = blockcell_tools::runtime_adapter::LocalToolRuntime;
    let empty = ToolCatalog::bind(BuiltinToolCatalog::from_package_ids(&[]).unwrap());
    assert!(runtime
        .background_review_registry_for(&empty)
        .unwrap()
        .tool_names()
        .is_empty());
    assert!(runtime
        .background_review_registry_for(&ToolCatalog::bind(42))
        .is_err());
    let memory =
        ToolCatalog::bind(BuiltinToolCatalog::from_package_ids(&["tools.memory"]).unwrap());
    let review = runtime.background_review_registry_for(&memory).unwrap();
    assert_eq!(review.tool_names(), ["memory_manage", "session_search"]);
    let config = Default::default();
    let spawn = runtime
        .independent_child_registry_with_config(&memory, &["memory_manage".into()].into(), &config)
        .unwrap();
    for narrowed in [
        runtime
            .background_review_registry_for(&spawn.builtin_catalog())
            .unwrap(),
        runtime
            .independent_child_registry_with_config(
                &review.builtin_catalog(),
                &["memory_manage".into()].into(),
                &config,
            )
            .unwrap(),
    ] {
        assert_eq!(narrowed.tool_names(), ["memory_manage"]);
        let binding = narrowed.builtin_catalog();
        let catalog = binding.downcast_ref::<BuiltinToolCatalog>().unwrap();
        assert_eq!(catalog.build().tool_names(), narrowed.tool_names());
    }
}

#[test]
fn spawn_keeps_parent_execution_policy_without_exposing_other_exec_tools() {
    let runtime = blockcell_tools::runtime_adapter::LocalToolRuntime;
    let config = blockcell_core::config::ExecConfig {
        sandbox_policy: Some("full-access".into()),
        ..Default::default()
    };
    let catalog = BuiltinToolCatalog::from_package_ids(&["tools.execution"]).unwrap();
    let parent = ToolRegistry::with_configured_exec_and_catalog(&config, catalog.clone());
    let child = runtime
        .independent_child_registry_with_config(
            &ToolCatalog::bind(catalog),
            &["exec".into()].into(),
            &config,
        )
        .unwrap();
    assert_eq!(child.tool_names(), ["exec"]);
    assert_eq!(
        child.execution_environment("exec", &json!({})),
        blockcell_tools::ExecutionEnvironment::FullAccess
    );
    assert_eq!(
        child.execution_environment("exec", &json!({})),
        parent.execution_environment("exec", &json!({}))
    );
}

#[test]
fn local_adapter_rejects_foreign_catalog_and_accepts_restricted_port_binding() {
    let runtime = blockcell_tools::runtime_adapter::LocalToolRuntime;
    let foreign = ToolCatalog::bind("unrelated catalog implementation".to_owned());
    let config = Default::default();
    match runtime.independent_child_registry_with_config(&foreign, &Default::default(), &config) {
        Err(error) => assert!(error.to_string().contains("Foreign tool catalog binding")),
        Ok(_) => panic!("a foreign catalog must not recover a default local registry"),
    }
    let port: RegistryPort = BuiltinToolCatalog::from_package_ids(&[])
        .unwrap()
        .empty()
        .into();
    let child = runtime
        .independent_child_registry_with_config(
            &port.builtin_catalog(),
            &Default::default(),
            &config,
        )
        .unwrap();
    assert!(child.is_excluded_builtin("data_process"));
    assert!(child.tool_names().is_empty());
}
