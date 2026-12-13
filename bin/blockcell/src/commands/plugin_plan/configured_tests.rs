use super::*;
use blockcell_core::Config;
use serde_json::json;

fn config(value: serde_json::Value) -> Config {
    serde_json::from_value(value).unwrap()
}

#[test]
fn channel_catalog_matches_config_and_host_build_selection() -> Result<()> {
    let channels: Vec<_> = blockcell_channels::channel_plugin_catalog().collect();
    let declared: BTreeSet<_> = PUBLIC_PLUGINS
        .iter()
        .copied()
        .filter(|(name, _)| name.starts_with("channel."))
        .collect();
    assert_eq!(
        declared,
        channels
            .iter()
            .map(|info| (info.id, Scope::Process))
            .collect()
    );
    let host = HostPluginPlan::all_compiled()?;
    assert_eq!(
        host.selected_channels(),
        channels
            .iter()
            .filter(|info| info.compiled)
            .map(|info| info.channel)
            .collect::<Vec<_>>()
    );
    for info in channels {
        let id = PluginId::Process(info.id);
        assert_eq!(host.contains(id), info.compiled);
        let only = config(json!({"plugins":{"only":[info.id]}}));
        let exclude = config(json!({"plugins":{"exclude":[info.id]}}));
        if !info.compiled {
            assert_eq!(
                host.decision(id).state,
                diagnostics::SelectionState::NotCompiled
            );
            for value in [only, exclude] {
                let error = HostPluginPlan::from_config(&value).unwrap_err().to_string();
                assert!(
                    error.contains(info.id) && error.contains("unavailable"),
                    "{error}"
                );
            }
            continue;
        }
        let selected = host.restricted_by_config(&only)?;
        assert_eq!(selected.selected_channels(), [info.channel]);
        assert_eq!(
            selected.selected_process_ids().collect::<Vec<_>>(),
            [info.id]
        );
        let agent = selected.agent("support", Selection::default())?;
        assert!(!agent.contains(id));
        assert_eq!(
            agent.decision(id).state,
            diagnostics::SelectionState::OutsideAgentScope
        );
        let ids = [info.id];
        let local = Selection {
            only: Some(&ids),
            exclude: &[],
        };
        let error = selected.agent("support", local).unwrap_err().to_string();
        assert!(error.contains("process plugin"), "{error}");
        let narrowed = host.restricted_by_config(&exclude)?;
        assert!(!narrowed.selected_channels().contains(&info.channel));
        assert!(narrowed
            .restricted_by_config(&only)?
            .selected_channels()
            .is_empty());
    }
    Ok(())
}

#[test]
fn explicit_channel_requests_fail_in_a_build_without_channels() {
    for field in ["only", "exclude"] {
        let ids = &["channel.telegram"][..];
        let selection = Selection {
            only: (field == "only").then_some(ids),
            exclude: if field == "exclude" { ids } else { &[] },
        };
        let error = HostPluginPlan::compile_available(selection, Selection::default(), &[])
            .unwrap_err()
            .to_string();
        assert_eq!(
            error,
            format!("plugins.{field}[0]: plugin 'channel.telegram' is unavailable in this build")
        );
    }
}

#[tokio::test]
async fn strict_catalog_survives_projection_and_further_restriction() -> Result<()> {
    let permissive = Config::default();
    for (value, expected) in [
        (json!({"plugins":{"only":[]}}), vec![]),
        (
            json!({"agents":{"defaults":{"plugins":{"only":[]}}}}),
            vec![],
        ),
        (
            json!({"agents":{"list":[{"id":"default","plugins":{"only":["tools.data"]}}]}}),
            vec!["data_process"],
        ),
    ] {
        let config = config(value);
        let host = HostPluginPlan::all_compiled()?.restricted_by_config(&config)?;
        let plan = host
            .configured_agent("default", Selection::default())?
            .restricted_by_config(&permissive, "default")?;
        assert!(!plan.contains(PluginId::Agent("tools.mcp")));
        let registry =
            crate::commands::agent_catalog::build_agent_tool_registry(&plan, &permissive, None)
                .await?;
        assert_eq!(registry.tool_names(), expected);
        assert_eq!(registry.evaluation_view().tool_names(), expected);
    }
    Ok(())
}

#[tokio::test]
async fn configured_host_and_local_agent_select_actual_registries() -> Result<()> {
    for (value, host_data, a_data, b_data, host_legacy, a_legacy, b_legacy) in [
        (
            json!({"agents":{"list":[{"id":"a"},{"id":"b","plugins":{"only":[]}}]}}),
            true,
            true,
            false,
            true,
            true,
            false,
        ),
        (
            json!({"plugins":{"only":[]},"agents":{"list":[{"id":"a"},{"id":"b"}]}}),
            false,
            false,
            false,
            false,
            false,
            false,
        ),
        (
            json!({"agents":{"defaults":{"plugins":{"only":[]}},"list":[{"id":"a"},{"id":"b"}]}}),
            true,
            false,
            false,
            true,
            false,
            false,
        ),
    ] {
        let config = config(value);
        let host = HostPluginPlan::from_config(&config)?;
        let registry =
            crate::commands::agent_catalog::build_host_tool_registry(&host, &config, None).await?;
        assert_eq!(registry.get("data_process").is_some(), host_data);
        assert_eq!(registry.get("read_file").is_some(), host_legacy);
        if !host_data && !host_legacy {
            assert!(registry.tool_names().is_empty());
        }
        for (id, expected, legacy) in [("a", a_data, a_legacy), ("b", b_data, b_legacy)] {
            let plan = host.configured_agent(id, Selection::default())?;
            let registry = crate::commands::agent_catalog::build_agent_tool_registry(
                &plan,
                &config.config_for_agent(id).unwrap(),
                None,
            )
            .await?;
            assert_eq!(registry.get("data_process").is_some(), expected, "{id}");
            assert_eq!(registry.get("read_file").is_some(), legacy, "{id}");
            if !expected && !legacy {
                assert!(registry.tool_names().is_empty());
            }
        }
    }
    Ok(())
}

#[tokio::test]
async fn explicit_public_only_constructs_exact_catalog_instead_of_legacy_minus_data() -> Result<()>
{
    for (only, expected) in [
        (json!([]), Vec::<String>::new()),
        (json!(["job.dream"]), vec![]),
        (json!(["tools.data"]), vec!["data_process".to_owned()]),
    ] {
        let config = config(json!({"plugins":{"only":only}}));
        let host = HostPluginPlan::from_config(&config)?;
        let registry =
            crate::commands::agent_catalog::build_host_tool_registry(&host, &config, None).await?;
        assert_eq!(registry.tool_names(), expected);
        let plan = host.configured_agent("default", Selection::default())?;
        let registry =
            crate::commands::agent_catalog::build_agent_tool_registry(&plan, &config, None).await?;
        assert_eq!(registry.tool_names(), expected);
    }
    Ok(())
}

#[test]
fn explicit_test_plan_cannot_restore_root_defaults_or_local_exclusions() -> Result<()> {
    for value in [
        json!({"plugins":{"exclude":["tools.data"]}}),
        json!({"agents":{"defaults":{"plugins":{"only":[]}}}}),
        json!({"agents":{"list":[{"id":"default","plugins":{"only":[]}}]}}),
    ] {
        let config = config(value);
        let injected = HostPluginPlan::all_compiled()?;
        let plan = injected.restricted_by_config(&config)?.configured_agent(
            "default",
            Selection {
                only: Some(&["tools.data"]),
                exclude: &[],
            },
        )?;
        assert!(!plan.contains(PluginId::TOOLS_DATA));
        let independent = injected
            .agent("default", Selection::default())?
            .restricted_by_config(&config, "default")?;
        assert!(!independent.contains(PluginId::TOOLS_DATA));
    }
    let restricted = HostPluginPlan::compile(
        Selection {
            only: Some(&[]),
            exclude: &[],
        },
        Selection::default(),
    )?;
    let configured = restricted.restricted_by_config(&Config::default())?;
    assert!(!configured.contains(PluginId::TOOLS_DATA));
    assert!(!configured.contains(PluginId::JOB_DREAM));
    Ok(())
}

#[test]
fn configured_agents_are_bound_to_the_host_snapshot() -> Result<()> {
    let mut root = config(json!({"agents":{"list":[
        {"id":"ops","plugins":{"exclude":["tools.data"]}},
        {"id":"offline","enabled":false}
    ]}}));
    let host = HostPluginPlan::from_config(&root)?;
    root.agents.list[0].plugins.exclude.clear();
    assert!(!host
        .configured_agent("ops", Selection::default())?
        .contains(PluginId::TOOLS_DATA));
    assert!(host
        .configured_agent("offline", Selection::default())
        .is_err());
    assert!(host
        .configured_agent("missing", Selection::default())
        .is_err());
    assert!(HostPluginPlan::from_config(&root)?
        .configured_agent("ops", Selection::default())?
        .contains(PluginId::TOOLS_DATA));
    Ok(())
}

#[test]
fn configured_validation_precedes_intersection_and_snapshot_is_immutable() -> Result<()> {
    let invalid = config(
        json!({"plugins":{"only":[]},"agents":{"defaults":{"plugins":{"only":["tools.data"]}}}}),
    );
    assert!(HostPluginPlan::from_config(&invalid).is_err());
    let mut config = Config::default();
    let snapshot = HostPluginPlan::from_config(&config)?;
    config.plugins.only = Some(vec![]);
    assert!(snapshot.contains(PluginId::TOOLS_DATA));
    assert!(!HostPluginPlan::from_config(&config)?.contains(PluginId::TOOLS_DATA));
    Ok(())
}

#[test]
fn projected_agent_config_does_not_revalidate_an_unrelated_siblings_explicit_only() -> Result<()> {
    let root = config(json!({"agents":{"list":[
        {"id":"a","plugins":{"only":[]}},
        {"id":"b","plugins":{"only":["tools.data"]}}
    ]}}));
    let host = HostPluginPlan::from_config(&root)?;
    for (id, expected) in [("a", false), ("b", true)] {
        let projection = root.config_for_agent(id).unwrap();
        let plan = host
            .agent(id, Selection::default())?
            .restricted_by_config(&projection, id)?;
        assert_eq!(plan.contains(PluginId::TOOLS_DATA), expected);
    }
    Ok(())
}
