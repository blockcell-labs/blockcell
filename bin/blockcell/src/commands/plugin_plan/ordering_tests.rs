use super::catalog::{
    Catalog, Contribution, Descriptor, Replacement, ReplacementResolution, Resolution, Scope,
    ValidatedPlan,
};
use std::collections::BTreeSet;

const PROCESS_BASE: &str = "a.process.base";
const PROCESS_OVERRIDE: &str = "b.process.override";
const AGENT_BASE: &str = "c.agent.base";
const AGENT_MIDDLE: &str = "d.agent.override";
const AGENT_TOP: &str = "e.agent.override";
const CONSUMER: &str = "f.agent.consumer";
const SHARED: &[Contribution] = &[
    Contribution::Port("ordering.shared"),
    Contribution::Tool("ordering.query"),
];
const DESCRIPTORS: [Descriptor; 6] = [
    Descriptor {
        id: PROCESS_BASE,
        scope: Scope::Process,
        requires: &[],
        contributions: SHARED,
        replacement: None,
    },
    Descriptor {
        id: PROCESS_OVERRIDE,
        scope: Scope::Process,
        requires: &[PROCESS_BASE],
        contributions: SHARED,
        replacement: Some(Replacement {
            target: PROCESS_BASE,
            reason: "process implementation upgrade",
        }),
    },
    Descriptor {
        id: AGENT_BASE,
        scope: Scope::Agent,
        requires: &[PROCESS_BASE],
        contributions: SHARED,
        replacement: None,
    },
    Descriptor {
        id: AGENT_MIDDLE,
        scope: Scope::Agent,
        requires: &[AGENT_BASE],
        contributions: SHARED,
        replacement: Some(Replacement {
            target: AGENT_BASE,
            reason: "agent implementation upgrade",
        }),
    },
    Descriptor {
        id: AGENT_TOP,
        scope: Scope::Agent,
        requires: &[AGENT_MIDDLE],
        contributions: SHARED,
        replacement: Some(Replacement {
            target: AGENT_MIDDLE,
            reason: "agent audited implementation",
        }),
    },
    Descriptor {
        id: CONSUMER,
        scope: Scope::Agent,
        requires: &[AGENT_MIDDLE, PROCESS_BASE],
        contributions: &[Contribution::Tool("ordering.inspect")],
        replacement: None,
    },
];

fn permutations(
    descriptors: &mut [Descriptor],
    next: usize,
    visit: &mut impl FnMut(&[Descriptor]),
) {
    if next == descriptors.len() {
        visit(descriptors);
        return;
    }
    for index in next..descriptors.len() {
        descriptors.swap(next, index);
        permutations(descriptors, next + 1, visit);
        descriptors.swap(next, index);
    }
}

fn expected_resolutions(scope: Scope, upgraded: bool) -> Vec<Resolution> {
    let (winner, providers, replacements) = match scope {
        Scope::Process if upgraded => (
            PROCESS_OVERRIDE,
            vec![PROCESS_BASE, PROCESS_OVERRIDE],
            vec![ReplacementResolution {
                source: PROCESS_OVERRIDE,
                target: PROCESS_BASE,
                reason: "process implementation upgrade",
            }],
        ),
        Scope::Process => (PROCESS_BASE, vec![PROCESS_BASE], vec![]),
        Scope::Agent => {
            let mut providers = vec![AGENT_BASE, AGENT_MIDDLE];
            let mut replacements = vec![ReplacementResolution {
                source: AGENT_MIDDLE,
                target: AGENT_BASE,
                reason: "agent implementation upgrade",
            }];
            if upgraded {
                providers.push(AGENT_TOP);
                replacements.push(ReplacementResolution {
                    source: AGENT_TOP,
                    target: AGENT_MIDDLE,
                    reason: "agent audited implementation",
                });
            }
            (
                if upgraded { AGENT_TOP } else { AGENT_MIDDLE },
                providers,
                replacements,
            )
        }
    };
    let mut resolutions = vec![Resolution {
        contribution: Contribution::Port("ordering.shared"),
        winner,
        providers: providers.clone(),
        replacements: replacements.clone(),
    }];
    if scope == Scope::Agent {
        resolutions.push(Resolution {
            contribution: Contribution::Tool("ordering.inspect"),
            winner: CONSUMER,
            providers: vec![CONSUMER],
            replacements: vec![],
        });
    }
    resolutions.push(Resolution {
        contribution: Contribution::Tool("ordering.query"),
        winner,
        providers,
        replacements,
    });
    resolutions
}

#[test]
fn every_descriptor_permutation_preserves_dependency_order_and_complete_scope_resolutions() {
    let mut visited = 0;
    permutations(&mut DESCRIPTORS.clone(), 0, &mut |descriptors| {
        visited += 1;
        for reverse_dependencies in [false, true] {
            let mut descriptors = descriptors.to_vec();
            if reverse_dependencies {
                descriptors
                    .iter_mut()
                    .find(|descriptor| descriptor.id == CONSUMER)
                    .unwrap()
                    .requires = &[PROCESS_BASE, AGENT_MIDDLE];
            }
            let catalog = Catalog::new(&descriptors).unwrap();
            for process_upgrade in [false, true] {
                for agent_upgrade in [false, true] {
                    let mut selected =
                        BTreeSet::from([PROCESS_BASE, AGENT_BASE, AGENT_MIDDLE, CONSUMER]);
                    if process_upgrade {
                        selected.insert(PROCESS_OVERRIDE);
                    }
                    if agent_upgrade {
                        selected.insert(AGENT_TOP);
                    }
                    let ordered: Vec<_> = DESCRIPTORS
                        .iter()
                        .map(|descriptor| descriptor.id)
                        .filter(|id| selected.contains(id))
                        .collect();
                    let expected_agent = ValidatedPlan {
                        scope: Scope::Agent,
                        ordered: ordered.clone(),
                        resolutions: expected_resolutions(Scope::Agent, agent_upgrade),
                    };
                    let agent = catalog.validate(&selected, Scope::Agent, "agent").unwrap();
                    assert_eq!(agent, expected_agent, "permutation={visited}");

                    let process_ids: BTreeSet<_> = selected
                        .iter()
                        .copied()
                        .filter(|id| *id == PROCESS_BASE || *id == PROCESS_OVERRIDE)
                        .collect();
                    let expected_process = ValidatedPlan {
                        scope: Scope::Process,
                        ordered: if process_upgrade {
                            vec![PROCESS_BASE, PROCESS_OVERRIDE]
                        } else {
                            vec![PROCESS_BASE]
                        },
                        resolutions: expected_resolutions(Scope::Process, process_upgrade),
                    };
                    let process = catalog
                        .validate(&process_ids, Scope::Process, "process")
                        .unwrap();
                    assert_eq!(process, expected_process, "permutation={visited}");
                    let combined_process = catalog
                        .validate(&selected, Scope::Process, "combined.process")
                        .unwrap();
                    assert_eq!(
                        combined_process,
                        ValidatedPlan {
                            scope: Scope::Process,
                            ordered,
                            resolutions: process.resolutions,
                        },
                        "agent providers must not change process winners: permutation={visited}"
                    );
                }
            }
        }
    });
    assert_eq!(visited, 720);
}
