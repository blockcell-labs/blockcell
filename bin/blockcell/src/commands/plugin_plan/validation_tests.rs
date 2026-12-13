use super::{catalog::Descriptor, HostPluginPlan, PluginId, Scope, Selection};

static DESCRIPTORS: std::sync::LazyLock<[Descriptor; 2]> = std::sync::LazyLock::new(|| {
    let registered = super::registered_descriptors().unwrap();
    ["tools.data", "job.dream"]
        .map(|name| *registered.iter().find(|entry| entry.id == name).unwrap())
});

const DEPENDENT_DATA: Descriptor = Descriptor {
    id: "tools.data",
    scope: Scope::Agent,
    requires: &["job.dream"],
    contributions: &[],
    replacement: None,
};

const BASE_IDS: &[PluginId] = &[PluginId::TOOLS_DATA, PluginId::JOB_DREAM];

fn descriptors_with_data(data: Descriptor) -> Vec<Descriptor> {
    let mut descriptors = super::registered_descriptors().unwrap();
    let entry = descriptors
        .iter_mut()
        .find(|entry| entry.id == data.id)
        .unwrap();
    *entry = data;
    descriptors
}

#[test]
fn missing_public_factory_fails_before_selection() {
    let error = HostPluginPlan::compile_catalog(
        Selection::default(),
        Selection::default(),
        &[PluginId::JOB_DREAM],
        &[DESCRIPTORS[1]],
    )
    .unwrap_err()
    .to_string();
    assert!(
        error.contains("tools.data") && error.contains("factory"),
        "{error}"
    );
}

#[test]
fn duplicate_build_ids_are_rejected_instead_of_silently_deduplicated() {
    let error = HostPluginPlan::compile_available(
        Selection::default(),
        Selection::default(),
        &[PluginId::TOOLS_DATA, PluginId::TOOLS_DATA],
    )
    .unwrap_err()
    .to_string();
    for expected in ["plugins.available[1]", "tools.data", "duplicate"] {
        assert!(error.contains(expected), "{error:?} lacks {expected:?}");
    }
}

#[test]
fn descriptor_errors_are_reported_before_any_selection_or_assembly() {
    let duplicate = [DESCRIPTORS[0], DESCRIPTORS[0]];
    let error = HostPluginPlan::compile_catalog(
        Selection::default(),
        Selection::default(),
        &[PluginId::TOOLS_DATA],
        &duplicate,
    )
    .unwrap_err()
    .to_string();
    for expected in ["plugins.catalog", "tools.data", "duplicate"] {
        assert!(error.contains(expected), "{error:?} lacks {expected:?}");
    }
}

#[test]
fn descriptor_scope_cannot_drift_from_the_static_identity() {
    let descriptors = descriptors_with_data(Descriptor {
        scope: Scope::Process,
        ..DESCRIPTORS[0]
    });
    let error = HostPluginPlan::compile_catalog(
        Selection::default(),
        Selection::default(),
        BASE_IDS,
        &descriptors,
    )
    .unwrap_err()
    .to_string();
    for expected in [
        "plugins.catalog[tools.data].scope",
        "static plugin identity",
    ] {
        assert!(error.contains(expected), "{error:?} lacks {expected:?}");
    }
}

#[test]
fn compile_validates_hard_dependencies_with_distinct_build_and_selection_errors() {
    let descriptors = descriptors_with_data(DEPENDENT_DATA);
    for (available, host, reason) in [
        (
            &[PluginId::TOOLS_DATA][..],
            Selection::default(),
            "not compiled",
        ),
        (
            BASE_IDS,
            Selection {
                exclude: &["job.dream"],
                ..Default::default()
            },
            "not selected",
        ),
    ] {
        let error =
            HostPluginPlan::compile_catalog(host, Selection::default(), available, &descriptors)
                .unwrap_err()
                .to_string();
        for expected in ["plugins", "tools.data", "job.dream", reason] {
            assert!(error.contains(expected), "{error:?} lacks {expected:?}");
        }
    }
}

#[tokio::test]
async fn invalid_catalog_dependency_never_reaches_registry_construction_or_spawn() {
    let descriptors = descriptors_with_data(DEPENDENT_DATA);
    let factories = std::cell::Cell::new(0);
    let workers = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let result: anyhow::Result<()> = async {
        let host = HostPluginPlan::compile_catalog(
            Selection::default(),
            Selection::default(),
            &[PluginId::TOOLS_DATA],
            &descriptors,
        )?;
        let plan = host.agent("support", Selection::default())?;
        factories.set(factories.get() + 1);
        let registry = crate::commands::agent_catalog::build_agent_tool_registry(
            &plan,
            &blockcell_core::Config::default(),
            None,
        )
        .await?;
        workers.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        tokio::spawn(async move {
            drop(registry);
        })
        .await?;
        Ok(())
    }
    .await;
    let error = result.unwrap_err().to_string();
    assert!(
        error.contains("job.dream") && error.contains("not compiled"),
        "{error}"
    );
    assert_eq!(factories.get(), 0);
    assert_eq!(workers.load(std::sync::atomic::Ordering::SeqCst), 0);
}

#[test]
fn validated_plans_keep_dependencies_and_preserve_legacy_catalog_enumeration() {
    let descriptors = descriptors_with_data(DEPENDENT_DATA);
    let host = HostPluginPlan::compile_catalog(
        Selection::default(),
        Selection::default(),
        BASE_IDS,
        &descriptors,
    )
    .unwrap();
    assert_eq!(
        host.selected_ids().collect::<Vec<_>>(),
        ["tools.data", "job.dream"]
    );
    assert_eq!(
        host.validate_host_catalog().unwrap().ordered,
        ["job.dream", "tools.data"]
    );
    assert_eq!(host._process_validation.ordered, ["job.dream"]);
    let agent = host.agent("support", Selection::default()).unwrap();
    assert_eq!(agent._validation.ordered, ["job.dream", "tools.data"]);
    assert!(agent.contains(PluginId::TOOLS_DATA));
    assert!(!agent.contains(PluginId::JOB_DREAM));
}

#[tokio::test]
async fn unused_agent_dependencies_do_not_reject_narrowed_agents_but_host_execution_checks_them() {
    let descriptors = descriptors_with_data(DEPENDENT_DATA);
    let host = HostPluginPlan::compile_catalog(
        Selection {
            exclude: &["job.dream"],
            ..Default::default()
        },
        Selection {
            only: Some(&[]),
            ..Default::default()
        },
        BASE_IDS,
        &descriptors,
    )
    .unwrap();
    let agent = host.agent("support", Selection::default()).unwrap();
    assert!(!agent.contains(PluginId::TOOLS_DATA));
    assert!(agent._validation.ordered.is_empty());
    let error = crate::commands::agent_catalog::build_host_tool_registry(
        &host,
        &blockcell_core::Config::default(),
        None,
    )
    .await
    .err()
    .expect("host execution must validate its own effective catalog")
    .to_string();
    for expected in [
        "plugins.host_catalog",
        "tools.data",
        "job.dream",
        "not selected",
    ] {
        assert!(error.contains(expected), "{error:?} lacks {expected:?}");
    }
}
