use super::*;
use crate::BuiltinToolCatalog;
use std::sync::atomic::{AtomicUsize, Ordering};

fn large_directory() -> Vec<BuiltinToolPackage> {
    static IDS: std::sync::LazyLock<Vec<String>> = std::sync::LazyLock::new(|| {
        (0..130)
            .map(|index| format!("tools.test.{index}"))
            .collect()
    });
    IDS.iter().map(|id| package!(id, |_| vec![], &[])).collect()
}

#[test]
fn large_directory_selects_more_than_64_without_aliasing() {
    let packages = large_directory();
    let ids: Vec<_> = packages[63..].iter().map(|package| package.id).collect();
    let selection = BuiltinToolCatalog::from_package_ids_in(&ids, &packages).unwrap();
    for (index, package) in packages.iter().enumerate() {
        assert_eq!(selection.includes_factory(package), index >= 63);
    }
}

#[test]
fn large_directory_rejects_duplicate_and_unknown_ids() {
    let packages = large_directory();
    let last = packages.last().unwrap().id;
    for (ids, reason) in [([last, last], "Duplicate"), ([last, "missing"], "Unknown")] {
        let error = BuiltinToolCatalog::from_package_ids_in(&ids, &packages).unwrap_err();
        assert!(matches!(error, blockcell_core::Error::Validation(message)
            if message.contains(reason) && message.contains(ids[1])));
    }
}

#[test]
fn large_directory_accepts_explicit_empty_selection() {
    let packages = large_directory();
    let selection = BuiltinToolCatalog::from_package_ids_in(&[], &packages).unwrap();
    assert!(!packages
        .iter()
        .any(|package| selection.includes_factory(package)));
}

#[test]
fn explicit_empty_stays_empty_when_rebuilt_or_evaluated() {
    let catalog = BuiltinToolCatalog::from_package_ids(&[]).unwrap();
    assert!(catalog.selected_package_ids().is_empty());
    let registry = catalog.build();
    assert!(registry.tool_names().is_empty());
    assert!(registry.builtin_catalog().build().tool_names().is_empty());
    for data in [true, false] {
        let view = registry.evaluation_without(if data { &[] } else { &["tools.data"] });
        assert!(view.tool_names().is_empty());
        assert!(view.builtin_catalog().build().tool_names().is_empty());
    }
}

#[test]
fn derived_catalog_cannot_restore_excluded_data_or_unselected_packages() {
    let parent = BuiltinToolCatalog::from_package_ids(&["tools.filesystem", "tools.data"])
        .unwrap()
        .build();
    let narrowed = parent.evaluation_without(&["tools.data"]);
    let derived = narrowed.evaluation_view();
    assert_eq!(
        derived.builtin_catalog().selected_package_ids(),
        ["tools.filesystem"]
    );
    assert_eq!(
        derived.builtin_catalog().build().tool_names(),
        narrowed.tool_names()
    );
    assert!(parent.get("data_process").is_some());
}

#[test]
fn selected_filesystem_does_not_restore_execution_learning_or_data_on_nested_build() {
    let registry = BuiltinToolCatalog::from_package_ids(&["tools.filesystem"])
        .unwrap()
        .build();
    let expected = vec![
        "apply_patch",
        "edit_file",
        "glob",
        "grep",
        "list_dir",
        "read_file",
        "write_file",
    ];
    assert_eq!(registry.tool_names(), expected);
    for data in [true, false] {
        let view = registry.evaluation_without(if data { &[] } else { &["tools.data"] });
        assert_eq!(view.tool_names(), expected);
        assert_eq!(view.builtin_catalog().build().tool_names(), expected);
        assert_eq!(
            view.builtin_catalog()
                .empty()
                .builtin_catalog()
                .build()
                .tool_names(),
            expected
        );
    }
}

#[test]
fn selection_is_order_independent_and_reports_only_selected_ids() {
    let left = BuiltinToolCatalog::from_package_ids(&["tools.web", "tools.filesystem"]).unwrap();
    let right = BuiltinToolCatalog::from_package_ids(&["tools.filesystem", "tools.web"]).unwrap();
    assert_eq!(
        left.selected_package_ids(),
        vec!["tools.filesystem", "tools.web"]
    );
    assert_eq!(left.selected_package_ids(), right.selected_package_ids());
    assert_eq!(left.build().tool_names(), right.build().tool_names());
}

#[test]
fn unknown_and_duplicate_package_ids_are_errors() {
    for ids in [
        &["tools.no-such-package"][..],
        &["tools.filesystem", "tools.filesystem"][..],
    ] {
        let error = BuiltinToolCatalog::from_package_ids(ids)
            .unwrap_err()
            .to_string();
        assert!(error.contains(ids.last().unwrap()), "{error}");
    }
    #[cfg(not(feature = "napcat"))]
    assert!(BuiltinToolCatalog::from_package_ids(&["tools.napcat.groups"]).is_err());
}

#[test]
fn filtering_precedes_factories_and_invalid_directory_constructs_nothing() {
    static SELECTED: AtomicUsize = AtomicUsize::new(0);
    static EXCLUDED: AtomicUsize = AtomicUsize::new(0);
    fn selected(_: &BuiltinToolContext) -> Vec<Arc<dyn Tool>> {
        SELECTED.fetch_add(1, Ordering::SeqCst);
        vec![]
    }
    fn excluded(_: &BuiltinToolContext) -> Vec<Arc<dyn Tool>> {
        EXCLUDED.fetch_add(1, Ordering::SeqCst);
        vec![]
    }
    let packages = [
        package!("tools.filesystem", selected, &[]),
        package!("tools.web", excluded, &[]),
    ];
    let empty = BuiltinToolCatalog::from_package_ids(&[]).unwrap();
    ToolRegistry::with_catalog_and_packages(empty, &packages).unwrap();
    assert_eq!(SELECTED.load(Ordering::SeqCst), 0);
    assert_eq!(EXCLUDED.load(Ordering::SeqCst), 0);
    let selected_only = BuiltinToolCatalog::from_package_ids(&["tools.filesystem"]).unwrap();
    ToolRegistry::with_catalog_and_packages(selected_only.clone(), &packages).unwrap();
    assert_eq!(SELECTED.load(Ordering::SeqCst), 1);
    assert_eq!(EXCLUDED.load(Ordering::SeqCst), 0);
    let duplicate = [packages[0], packages[0]];
    assert!(ToolRegistry::with_catalog_and_packages(selected_only, &duplicate).is_err());
    assert_eq!(
        SELECTED.load(Ordering::SeqCst),
        1,
        "invalid directory must fail before any factory"
    );
}

#[test]
fn compatibility_catalog_still_builds_every_available_package() {
    let catalog = BuiltinToolCatalog::default();
    assert_eq!(
        catalog.selected_package_ids(),
        BUILTIN_PACKAGES.iter().map(|p| p.id).collect::<Vec<_>>()
    );
    assert_eq!(
        catalog.build().tool_names(),
        ToolRegistry::with_defaults().tool_names()
    );
    let excluded = BuiltinToolCatalog::default()
        .without_packages(&["tools.data"])
        .build();
    assert!(excluded.get("read_file").is_some());
    assert!(excluded.get("data_process").is_none());
    assert!(!excluded
        .builtin_catalog()
        .selected_package_ids()
        .contains(&"tools.data"));
}

#[tokio::test]
async fn configured_agent_and_host_builders_preserve_empty_or_selected_catalog() {
    use crate::registry_builder::{
        build_tool_registry_for_agent_config_with_catalog,
        build_tool_registry_with_all_mcp_with_catalog,
    };
    let mut config = blockcell_core::Config::default();
    config.tools.exec.timeout = 31;
    let empty = BuiltinToolCatalog::from_package_ids(&[]).unwrap();
    assert!(
        build_tool_registry_for_agent_config_with_catalog(&config, None, empty.clone())
            .await
            .unwrap()
            .tool_names()
            .is_empty()
    );
    assert!(
        build_tool_registry_with_all_mcp_with_catalog(&config, None, empty)
            .await
            .unwrap()
            .tool_names()
            .is_empty()
    );
    let catalog = BuiltinToolCatalog::from_package_ids(&["tools.execution"]).unwrap();
    for registry in [
        build_tool_registry_for_agent_config_with_catalog(&config, None, catalog.clone())
            .await
            .unwrap(),
        build_tool_registry_with_all_mcp_with_catalog(&config, None, catalog)
            .await
            .unwrap(),
    ] {
        assert!(registry.get("read_file").is_none());
        assert!(registry.get("data_process").is_none());
        assert!(registry
            .get("exec")
            .unwrap()
            .schema()
            .description
            .contains("timeout of 31 seconds"));
        assert_eq!(
            registry.builtin_catalog().selected_package_ids(),
            vec!["tools.execution"]
        );
    }
}

#[test]
fn package_name_metadata_matches_each_actual_factory_without_duplicate_ownership() {
    let context = BuiltinToolContext::configured(None, Arc::default());
    let mut owners = std::collections::HashSet::new();
    for package in BUILTIN_PACKAGES {
        let actual: Vec<_> = (package.factory)(&context)
            .iter()
            .map(|tool| tool.schema().name)
            .collect();
        assert_eq!(
            actual.iter().map(String::as_str).collect::<Vec<_>>(),
            package.names,
            "{} name metadata must match its actual factory",
            package.id
        );
        for name in package.names {
            assert!(
                owners.insert(*name),
                "duplicate package ownership of {name}"
            );
        }
    }
}

#[test]
fn unselected_builtin_names_cannot_return_through_global_or_scoped_registration() {
    use blockcell_core::scope::ScopeTarget;
    struct CustomTool;
    #[async_trait::async_trait]
    impl Tool for CustomTool {
        fn schema(&self) -> crate::ToolSchema {
            crate::ToolSchema {
                name: "custom_extension".into(),
                description: "Custom extension".into(),
                parameters: serde_json::json!({"type":"object"}),
            }
        }
        fn validate(&self, _: &serde_json::Value) -> blockcell_core::Result<()> {
            Ok(())
        }
        async fn execute(
            &self,
            _: crate::ToolContext,
            _: serde_json::Value,
        ) -> blockcell_core::Result<serde_json::Value> {
            Ok(serde_json::json!({"custom":true}))
        }
    }
    let mut registry = BuiltinToolCatalog::from_package_ids(&[]).unwrap().build();
    assert!(registry.is_excluded_builtin("read_file"));
    assert!(registry.is_excluded_builtin("exec"));
    assert!(registry.is_excluded_builtin("memory_query"));
    for name in ["custom_extension", "remote__read_file", "read_file_typo"] {
        assert!(!registry.is_excluded_builtin(name));
    }
    let tool = Arc::new(crate::fs::ReadFileTool::default());
    registry.register(tool.clone());
    registry.register_host_granted(tool.clone());
    registry.register_mcp(tool.clone(), false);
    registry.register_model_hidden(tool.clone());
    let guard = registry.register_scoped(ScopeTarget::Global, tool.clone());
    let id = registry.insert_scoped(ScopeTarget::Global, tool);
    assert!(registry.tool_names().is_empty());
    assert!(registry.scoped_tool_names().is_empty());
    assert!(registry.capability_grants().is_empty());
    assert!(registry.presentation("read_file").is_none());
    assert!(registry.get("read_file").is_none());
    drop(guard);
    registry.unregister_scoped(id);
    let custom: Arc<dyn Tool> = Arc::new(CustomTool);
    registry.register_host_granted(custom);
    assert!(registry.get("custom_extension").is_some());
    assert_eq!(registry.capability_grants().len(), 1);
}
