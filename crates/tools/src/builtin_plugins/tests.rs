use super::*;
use blockcell_core::{config::ExecConfig, types::PermissionSet, Config, Result};
use serde_json::{json, Value};
use std::{collections::BTreeSet, path::Path};

const FIXTURE_NAME: &str = "static_package_fixture";
const FIXTURE_PERMISSION: &str = "fixture.execute";
const MARKER: &str = "package-fixture.json";

struct FixtureTool;

#[async_trait::async_trait]
impl Tool for FixtureTool {
    fn schema(&self) -> crate::ToolSchema {
        crate::ToolSchema {
            name: FIXTURE_NAME.into(),
            description: "Statically linked tool package fixture".into(),
            parameters: json!({
                "type": "object",
                "properties": {"value": {"type": "integer"}},
                "required": ["value"]
            }),
        }
    }

    fn validate(&self, params: &Value) -> Result<()> {
        if params["value"].as_i64().is_some() {
            Ok(())
        } else {
            Err(blockcell_core::Error::Tool(
                "fixture requires an integer value".into(),
            ))
        }
    }

    fn required_permissions(&self, _params: &Value) -> PermissionSet {
        PermissionSet::new().with_permission(FIXTURE_PERMISSION)
    }

    async fn execute(&self, ctx: crate::ToolContext, params: Value) -> Result<Value> {
        std::fs::write(ctx.workspace.join(MARKER), params.to_string())?;
        Ok(json!({"value": params["value"], "package": "tools.fixture"}))
    }
}

fn fixture_factory(_context: &BuiltinToolContext) -> Vec<Arc<dyn Tool>> {
    vec![Arc::new(FixtureTool)]
}

const FIXTURE_PACKAGE: BuiltinToolPackage =
    package!("tools.fixture", fixture_factory, &[FIXTURE_NAME]);

#[test]
fn every_package_exports_an_agent_descriptor() {
    let descriptors = crate::BuiltinToolCatalog::plugin_descriptors().unwrap();
    assert_eq!(descriptors.len(), BUILTIN_PACKAGES.len());
    for (descriptor, package) in descriptors.iter().zip(BUILTIN_PACKAGES) {
        assert_eq!(descriptor.id, package.id);
        assert_eq!(descriptor.scope, Scope::Agent);
    }
}

#[test]
fn conflicting_names_and_inconsistent_factories_fail_assembly() {
    let other = package!("tools.other", fixture_factory, &[FIXTURE_NAME]);
    assert!(crate::BuiltinToolCatalog::descriptors_for(&[FIXTURE_PACKAGE, other]).is_err());
    let wrong = package!("tools.wrong", fixture_factory, &["wrong"]);
    assert!(ToolRegistry::with_catalog_and_packages(Default::default(), &[wrong]).is_err());
}

#[test]
fn descriptor_discovery_validates_metadata_without_calling_factories() {
    fn never_construct(_: &BuiltinToolContext) -> Vec<Arc<dyn Tool>> {
        panic!("descriptor discovery called a factory")
    }
    const DESCRIPTOR: Descriptor = Descriptor {
        id: "tools.selectable",
        scope: Scope::Agent,
        requires: &[],
        contributions: &[Contribution::Tool("first"), Contribution::Tool("second")],
        replacement: None,
    };
    const SELECTABLE: BuiltinToolPackage =
        selectable_package(DESCRIPTOR, never_construct, &["second", "first"]);
    let discover = crate::BuiltinToolCatalog::descriptors_for;
    assert_eq!(SELECTABLE.id, DESCRIPTOR.id);
    assert_eq!(
        discover(&[FIXTURE_PACKAGE, SELECTABLE]).unwrap(),
        vec![FIXTURE_PACKAGE.descriptor, DESCRIPTOR]
    );
    assert!(discover(&[SELECTABLE, SELECTABLE]).is_err());
    for invalid in [
        Descriptor {
            scope: Scope::Process,
            ..DESCRIPTOR
        },
        Descriptor {
            contributions: &[Contribution::Tool("first")],
            ..DESCRIPTOR
        },
        Descriptor {
            contributions: &[Contribution::Tool("first"), Contribution::Port("second")],
            ..DESCRIPTOR
        },
        Descriptor {
            contributions: &[Contribution::Tool("first"), Contribution::Tool("first")],
            ..DESCRIPTOR
        },
    ] {
        let package = selectable_package(invalid, never_construct, SELECTABLE.names);
        let error = discover(&[package]).unwrap_err();
        assert!(error.to_string().contains(DESCRIPTOR.id));
    }
}

fn context(home: &Path) -> crate::ToolContext {
    crate::ToolContext {
        workspace: home.to_owned(),
        sandbox_writable_roots: None,
        base: home.to_owned(),
        builtin_skills_dir: None,
        active_skill_dir: None,
        session_key: "fixture:static-package".into(),
        channel: "cli".into(),
        account_id: None,
        sender_id: None,
        sender_role: None,
        chat_id: "static-package".into(),
        config: Config::default(),
        permissions: PermissionSet::new(),
        task_manager: None,
        memory_store: None,
        memory_file_store: None,
        ghost_memory_lifecycle: None,
        skill_file_store: None,
        session_search: None,
        outbound_tx: None,
        capability_registry: None,
        core_evolution: None,
        event_emitter: None,
        channel_contacts_file: None,
        channel_contacts: None,
        response_cache: None,
        tool_results: None,
        runtime_handle: None,
        agent_identity: None,
        skill_mutex: None,
        agent_type_registry: None,
        evolution_workflow_store: None,
    }
}

#[test]
fn static_package_ids_and_registration_order_are_explicit_and_unique() {
    let mut expected = vec![
        "tools.filesystem",
        "tools.planning",
        "tools.execution",
        "tools.discovery",
        "tools.web",
        "tools.messaging",
        "tools.agents",
        "tools.browser",
        "tools.scheduler",
        "tools.memory",
        "tools.skills",
        "tools.system",
        "tools.camera",
        "tools.apps",
        "tools.filesystem.operations",
        "tools.data",
        "tools.http",
        "tools.email",
        "tools.audio.transcription",
        "tools.charts",
        "tools.office",
        "tools.audio.speech",
        "tools.ocr",
        "tools.images",
        "tools.video",
        "tools.crypto",
        "tools.network",
        "tools.knowledge",
        "tools.streams",
        "tools.alerts",
        "tools.community",
        "tools.memory.maintenance",
        "tools.toggles",
        "tools.termux",
        "tools.sessions.recall",
    ];
    if cfg!(feature = "napcat") {
        expected.extend([
            "tools.napcat.groups",
            "tools.napcat.users",
            "tools.napcat.messages",
            "tools.napcat.extensions",
        ]);
    }
    let ids: Vec<_> = BUILTIN_PACKAGES.iter().map(|package| package.id).collect();
    assert_eq!(ids, expected);
    assert_eq!(
        ids.iter().copied().collect::<BTreeSet<_>>().len(),
        ids.len()
    );
}

#[tokio::test]
async fn additional_package_executes_without_implicit_capability_or_permission_grants() -> Result<()>
{
    let home = tempfile::tempdir()?;
    let mut packages = BUILTIN_PACKAGES.to_vec();
    packages.push(FIXTURE_PACKAGE);
    let ids: Vec<_> = packages
        .iter()
        .map(|package| package.id)
        .filter(|id| *id != "tools.data")
        .collect();
    let selected = crate::BuiltinToolCatalog::from_package_ids_in(&ids, &packages)?;
    let mut registry = ToolRegistry::with_catalog_and_packages(selected, &packages)?;
    let baseline = crate::BuiltinToolCatalog::default()
        .without_packages(&["tools.data"])
        .build();
    let mut expected = baseline.tool_names();
    expected.push(FIXTURE_NAME.into());
    expected.sort();
    assert_eq!(registry.tool_names(), expected);
    assert!(registry.get("data_process").is_none());
    assert!(registry.is_excluded_builtin("data_process"));
    assert!(registry.capability_grants().is_empty());
    assert_eq!(
        registry.full_model_schema(FIXTURE_NAME).unwrap()["function"]["parameters"],
        FixtureTool.schema().parameters
    );
    let ctx = context(home.path());
    let params = json!({"value": 27});
    let denied = registry
        .execute(FIXTURE_NAME, ctx.clone(), params.clone())
        .await
        .unwrap_err();
    assert!(denied.to_string().contains("Permission denied"));
    assert!(!home.path().join(MARKER).exists());

    let mut permitted = ctx.clone();
    permitted.permissions = PermissionSet::new().with_permission(FIXTURE_PERMISSION);
    assert_eq!(
        registry
            .execute(FIXTURE_NAME, permitted, params.clone())
            .await?,
        json!({"value": 27, "package": "tools.fixture"})
    );
    let recorded: Value = serde_json::from_slice(&std::fs::read(home.path().join(MARKER))?)?;
    assert_eq!(recorded, params);
    assert!(registry.capability_grants().is_empty());

    registry.register_host_granted(registry.get(FIXTURE_NAME).unwrap());
    assert_eq!(
        registry.capability_grants().get(FIXTURE_NAME),
        Some(&crate::ToolCapabilityOrigin::HostGrant)
    );
    let denied = registry
        .execute(FIXTURE_NAME, ctx, params)
        .await
        .unwrap_err();
    assert!(denied.to_string().contains("Permission denied"));
    Ok(())
}

#[tokio::test]
async fn execution_package_preserves_configured_instances_and_registry_search_state() -> Result<()>
{
    let home = tempfile::tempdir()?;
    let config = ExecConfig {
        timeout: 31,
        sandbox_policy: Some("full-access".into()),
        ..Default::default()
    };
    let registry = ToolRegistry::with_configured_exec_and_catalog(&config, Default::default());
    for name in ["exec", "exec_local", "exec_skill_script"] {
        let tool = registry.get(name).unwrap();
        assert_eq!(
            tool.execution_environment(&json!({"path": "probe.py"})),
            crate::ExecutionEnvironment::FullAccess
        );
    }
    assert!(registry
        .get("exec")
        .unwrap()
        .schema()
        .description
        .contains("timeout of 31 seconds"));
    let search = registry.get("tool_search").unwrap();
    let search_ptr = Arc::as_ptr(&search) as *const ();
    assert_eq!(
        search_ptr,
        registry.tool_search() as *const ToolSearchTool as *const ()
    );
    let ctx = context(home.path());
    registry.tool_search().set_catalog(
        &ctx.session_key,
        registry.tool_search_entries(&["read_file".into()]),
    );
    let found = registry
        .execute("tool_search", ctx, json!({"query": ""}))
        .await?;
    assert_eq!(found["matches"][0]["name"], "read_file");
    assert!(registry.capability_grants().is_empty());
    Ok(())
}
