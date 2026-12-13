use super::diagnostics::SelectionState;
use super::*;

#[test]
fn host_and_agent_decisions_match_their_effective_sets() -> Result<()> {
    for excluded in [&[][..], &["tools.data"][..], &["job.dream"][..]] {
        let host = HostPluginPlan::compile(
            Selection {
                only: None,
                exclude: excluded,
            },
            Selection::default(),
        )?;
        let agent = host.agent("support", Selection::default())?;
        for id in super::public_ids() {
            assert_eq!(
                host.decision(id).state == SelectionState::Selected,
                host.contains(id)
            );
            assert_eq!(
                agent.decision(id).state == SelectionState::Selected,
                agent.contains(id)
            );
        }
        assert_eq!(
            agent.decision(PluginId::JOB_DREAM).state,
            SelectionState::OutsideAgentScope
        );
    }
    Ok(())
}

#[test]
fn child_decisions_preserve_the_first_exclusion_and_do_not_mutate_host() -> Result<()> {
    for (host_excluded, defaults_excluded, expected_path) in [
        (true, false, "plugins.exclude[0]"),
        (false, true, "agents.defaults.plugins.exclude[0]"),
        (false, false, "agents.list[support].plugins.exclude[0]"),
    ] {
        let host = HostPluginPlan::compile(
            Selection {
                only: None,
                exclude: if host_excluded { &["tools.data"] } else { &[] },
            },
            Selection {
                only: None,
                exclude: if defaults_excluded {
                    &["tools.data"]
                } else {
                    &[]
                },
            },
        )?;
        let before = host.decision(PluginId::TOOLS_DATA).clone();
        let agent = host.agent(
            "support",
            Selection {
                only: None,
                exclude: &["tools.data"],
            },
        )?;
        assert_eq!(
            agent.decision(PluginId::TOOLS_DATA).state,
            SelectionState::Excluded {
                path: expected_path.to_owned(),
            }
        );
        let other = host.agent("research", Selection::default())?;
        assert_eq!(
            other.contains(PluginId::TOOLS_DATA),
            !host_excluded && !defaults_excluded
        );
        assert_eq!(host.decision(PluginId::TOOLS_DATA), &before);
    }
    Ok(())
}

#[test]
fn plans_own_diagnostic_paths_after_selection_inputs_are_dropped() -> Result<()> {
    let host = HostPluginPlan::all_compiled()?;
    let agent = {
        let id = String::from("support");
        let data = String::from("tools.data");
        let excluded = [data.as_str()];
        host.agent(
            &id,
            Selection {
                only: None,
                exclude: &excluded,
            },
        )?
    };
    assert_eq!(
        agent.decision(PluginId::TOOLS_DATA).state,
        SelectionState::Excluded {
            path: "agents.list[support].plugins.exclude[0]".to_owned(),
        }
    );
    let host = {
        let data = String::from("tools.data");
        let excluded = [data.as_str()];
        HostPluginPlan::compile(
            Selection {
                only: None,
                exclude: &excluded,
            },
            Selection::default(),
        )?
    };
    assert_eq!(
        host.decision(PluginId::TOOLS_DATA).state,
        SelectionState::Excluded {
            path: "plugins.exclude[0]".to_owned(),
        }
    );
    Ok(())
}

#[test]
fn unavailable_build_ids_keep_their_reason_in_agent_plans() -> Result<()> {
    let host = HostPluginPlan::compile_available(
        Selection::default(),
        Selection::default(),
        &[PluginId::TOOLS_DATA],
    )?;
    let agent = host.agent("support", Selection::default())?;
    assert_eq!(
        host.decision(PluginId::JOB_DREAM).state,
        SelectionState::NotCompiled
    );
    assert_eq!(
        agent.decision(PluginId::JOB_DREAM).state,
        SelectionState::NotCompiled
    );
    Ok(())
}
