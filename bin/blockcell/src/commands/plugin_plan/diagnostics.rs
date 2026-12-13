use std::collections::BTreeMap;

use super::{PluginId, PluginSet, Scope, Selection};

#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum SelectionState {
    Selected,
    NotCompiled,
    OutsideAgentScope,
    Excluded { path: String },
    NotIncluded { path: String },
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PluginDecision {
    pub id: &'static str,
    pub state: SelectionState,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ActivationState {
    SelectionDisabled,
    DomainDisabled,
    BackendUnavailable,
    Eligible,
}

impl ActivationState {
    pub fn code(&self) -> &'static str {
        match self {
            Self::SelectionDisabled => "selection_disabled",
            Self::DomainDisabled => "domain_disabled",
            Self::BackendUnavailable => "backend_unavailable",
            Self::Eligible => "eligible",
        }
    }
}

impl PluginDecision {
    pub fn activation(&self, domain_enabled: bool, backend_available: bool) -> ActivationState {
        if self.state != SelectionState::Selected {
            ActivationState::SelectionDisabled
        } else if !domain_enabled {
            ActivationState::DomainDisabled
        } else if !backend_available {
            ActivationState::BackendUnavailable
        } else {
            ActivationState::Eligible
        }
    }
}

pub(super) type DecisionMap = BTreeMap<PluginId, PluginDecision>;

pub(super) fn initial(available: &PluginSet) -> DecisionMap {
    super::known_ids(available)
        .map(|id| {
            let state = if available.contains(&id) {
                SelectionState::Selected
            } else {
                SelectionState::NotCompiled
            };
            (
                id,
                PluginDecision {
                    id: id.descriptor().0,
                    state,
                },
            )
        })
        .collect()
}

pub(super) fn narrow(
    parent: &DecisionMap,
    selected: &PluginSet,
    selection: Selection<'_>,
    path: &str,
    agent_scope: bool,
) -> DecisionMap {
    parent
        .iter()
        .map(|(&id, decision)| {
            let (name, scope) = id.descriptor();
            let state = match &decision.state {
                SelectionState::NotCompiled => SelectionState::NotCompiled,
                _ if agent_scope && scope == Scope::Process => SelectionState::OutsideAgentScope,
                state if *state != SelectionState::Selected => state.clone(),
                _ => {
                    if let Some(index) = selection
                        .exclude
                        .iter()
                        .position(|excluded| *excluded == name)
                    {
                        SelectionState::Excluded {
                            path: format!("{path}.exclude[{index}]"),
                        }
                    } else if selection.only.is_some_and(|only| !only.contains(&name)) {
                        SelectionState::NotIncluded {
                            path: format!("{path}.only"),
                        }
                    } else if selected.contains(&id) {
                        SelectionState::Selected
                    } else {
                        SelectionState::NotIncluded {
                            path: format!("{path}.only"),
                        }
                    }
                }
            };
            (id, PluginDecision { id: name, state })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(values: &[PluginId]) -> PluginSet {
        values.iter().copied().collect()
    }

    fn all() -> PluginSet {
        super::super::public_ids().collect()
    }

    #[test]
    fn initial_contains_only_known_ids_in_catalog_identity_order() {
        let decisions = initial(&ids(&[PluginId::TOOLS_DATA]));
        assert_eq!(decisions.len(), all().len());
        assert_eq!(
            decisions[&PluginId::TOOLS_DATA],
            PluginDecision {
                id: "tools.data",
                state: SelectionState::Selected,
            }
        );
        assert_eq!(
            decisions[&PluginId::JOB_DREAM],
            PluginDecision {
                id: "job.dream",
                state: SelectionState::NotCompiled,
            }
        );
        assert_eq!(
            decisions
                .values()
                .map(|decision| decision.id)
                .collect::<Vec<_>>(),
            all().iter().map(|id| id.descriptor().0).collect::<Vec<_>>()
        );
    }

    #[test]
    fn absent_only_and_empty_exclude_preserve_parent_selection() {
        let available = all();
        let parent = initial(&available);
        assert_eq!(
            narrow(&parent, &available, Selection::default(), "plugins", false),
            parent
        );
        let selection = Selection {
            only: None,
            exclude: &[],
        };
        assert_eq!(
            narrow(&parent, &available, selection, "plugins", false),
            parent
        );
    }

    #[test]
    fn empty_only_and_omitted_ids_report_current_only_path() {
        let parent = initial(&all());
        let empty = narrow(
            &parent,
            &PluginSet::new(),
            Selection {
                only: Some(&[]),
                exclude: &[],
            },
            "plugins",
            false,
        );
        assert!(empty.values().all(|decision| decision.state
            == SelectionState::NotIncluded {
                path: "plugins.only".to_string(),
            }));
        let only_data = narrow(
            &parent,
            &ids(&[PluginId::TOOLS_DATA]),
            Selection {
                only: Some(&["tools.data"]),
                exclude: &[],
            },
            "plugins",
            false,
        );
        assert_eq!(
            only_data[&PluginId::TOOLS_DATA].state,
            SelectionState::Selected
        );
        assert_eq!(
            only_data[&PluginId::JOB_DREAM].state,
            SelectionState::NotIncluded {
                path: "plugins.only".to_string(),
            }
        );
    }

    #[test]
    fn exclude_reports_exact_index_and_precedes_current_only_omission() {
        let decisions = narrow(
            &initial(&all()),
            &PluginSet::new(),
            Selection {
                only: Some(&[]),
                exclude: &["job.dream", "tools.data"],
            },
            "agents.defaults.plugins",
            false,
        );
        assert_eq!(
            decisions[&PluginId::TOOLS_DATA].state,
            SelectionState::Excluded {
                path: "agents.defaults.plugins.exclude[1]".to_string(),
            }
        );
        assert_eq!(
            decisions[&PluginId::JOB_DREAM].state,
            SelectionState::Excluded {
                path: "agents.defaults.plugins.exclude[0]".to_string(),
            }
        );
    }

    #[test]
    fn parent_exclusion_survives_default_and_explicit_child_selection() {
        let selected = ids(&[PluginId::JOB_DREAM]);
        let host = narrow(
            &initial(&all()),
            &selected,
            Selection {
                only: None,
                exclude: &["tools.data"],
            },
            "plugins",
            false,
        );
        for selection in [
            Selection::default(),
            Selection {
                only: Some(&[]),
                exclude: &[],
            },
            Selection {
                only: None,
                exclude: &["tools.data"],
            },
            Selection {
                only: Some(&["tools.data"]),
                exclude: &[],
            },
        ] {
            let child = narrow(
                &host,
                &PluginSet::new(),
                selection,
                "agents.list[support].plugins",
                true,
            );
            assert_eq!(
                child[&PluginId::TOOLS_DATA].state,
                SelectionState::Excluded {
                    path: "plugins.exclude[0]".to_string(),
                }
            );
        }
    }

    #[test]
    fn parent_only_omission_retains_original_layer_path() {
        let host = narrow(
            &initial(&all()),
            &ids(&[PluginId::JOB_DREAM]),
            Selection {
                only: Some(&["job.dream"]),
                exclude: &[],
            },
            "plugins",
            false,
        );
        let child = narrow(
            &host,
            &PluginSet::new(),
            Selection {
                only: Some(&[]),
                exclude: &[],
            },
            "agents.defaults.plugins",
            true,
        );
        assert_eq!(
            child[&PluginId::TOOLS_DATA].state,
            SelectionState::NotIncluded {
                path: "plugins.only".to_string(),
            }
        );
    }

    #[test]
    fn not_compiled_precedes_scope_parent_and_current_layer_reasons() {
        let decisions = narrow(
            &initial(&PluginSet::new()),
            &PluginSet::new(),
            Selection {
                only: Some(&[]),
                exclude: &["tools.data", "job.dream"],
            },
            "agents.defaults.plugins",
            true,
        );
        assert!(decisions
            .values()
            .all(|decision| decision.state == SelectionState::NotCompiled));
        let missing_parent = narrow(
            &DecisionMap::new(),
            &PluginSet::new(),
            Selection::default(),
            "agents.defaults.plugins",
            true,
        );
        assert!(missing_parent
            .values()
            .all(|decision| decision.state == SelectionState::NotCompiled));
    }

    #[test]
    fn agent_process_filter_precedes_compiled_parent_exclusion() {
        let selected = ids(&[PluginId::TOOLS_DATA]);
        let host = narrow(
            &initial(&all()),
            &selected,
            Selection {
                only: None,
                exclude: &["job.dream"],
            },
            "plugins",
            false,
        );
        assert_eq!(
            host[&PluginId::JOB_DREAM].state,
            SelectionState::Excluded {
                path: "plugins.exclude[0]".to_string(),
            }
        );
        let agent = narrow(
            &host,
            &selected,
            Selection::default(),
            "agents.defaults.plugins",
            true,
        );
        assert_eq!(
            agent[&PluginId::JOB_DREAM].state,
            SelectionState::OutsideAgentScope
        );
        assert_eq!(agent[&PluginId::TOOLS_DATA].state, SelectionState::Selected);
        let selected_process = narrow(
            &initial(&all()),
            &selected,
            Selection::default(),
            "agents.list[support].plugins",
            true,
        );
        assert_eq!(
            selected_process[&PluginId::JOB_DREAM].state,
            SelectionState::OutsideAgentScope
        );
    }

    #[test]
    fn activation_disables_unselected_before_domain_or_backend_checks() {
        for state in [
            SelectionState::NotCompiled,
            SelectionState::OutsideAgentScope,
            SelectionState::Excluded {
                path: "plugins.exclude[0]".to_string(),
            },
            SelectionState::NotIncluded {
                path: "plugins.only".to_string(),
            },
        ] {
            let decision = PluginDecision {
                id: "tools.data",
                state,
            };
            for domain_enabled in [false, true] {
                for backend_available in [false, true] {
                    assert_eq!(
                        decision.activation(domain_enabled, backend_available),
                        ActivationState::SelectionDisabled
                    );
                }
            }
        }
    }

    #[test]
    fn selected_activation_has_domain_then_backend_precedence() {
        let decision = PluginDecision {
            id: "job.dream",
            state: SelectionState::Selected,
        };
        assert_eq!(
            decision.activation(false, false),
            ActivationState::DomainDisabled
        );
        assert_eq!(
            decision.activation(false, true),
            ActivationState::DomainDisabled
        );
        assert_eq!(
            decision.activation(true, false),
            ActivationState::BackendUnavailable
        );
        assert_eq!(decision.activation(true, true), ActivationState::Eligible);
    }

    #[test]
    fn activation_codes_are_fixed_and_do_not_claim_health() {
        for (state, expected) in [
            (ActivationState::SelectionDisabled, "selection_disabled"),
            (ActivationState::DomainDisabled, "domain_disabled"),
            (ActivationState::BackendUnavailable, "backend_unavailable"),
            (ActivationState::Eligible, "eligible"),
        ] {
            assert_eq!(state.code(), expected);
        }
    }
}
