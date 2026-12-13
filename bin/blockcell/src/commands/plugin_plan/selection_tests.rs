use super::{HostPluginPlan, PluginId, Selection};

const DATA: &str = "tools.data";
const DREAM: &str = "job.dream";

#[derive(Clone, Copy)]
struct Case {
    name: &'static str,
    selection: Selection<'static>,
}

const CASES: [Case; 5] = [
    Case {
        name: "missing",
        selection: Selection {
            only: None,
            exclude: &[],
        },
    },
    Case {
        name: "empty only",
        selection: Selection {
            only: Some(&[]),
            exclude: &[],
        },
    },
    Case {
        name: "empty exclude",
        selection: Selection {
            only: None,
            exclude: &[],
        },
    },
    Case {
        name: "only data",
        selection: Selection {
            only: Some(&[DATA]),
            exclude: &[],
        },
    },
    Case {
        name: "exclude data",
        selection: Selection {
            only: None,
            exclude: &[DATA],
        },
    },
];

const HOST_MEMBERSHIP: [(bool, bool); 5] = [
    (true, true),
    (false, false),
    (true, true),
    (true, false),
    (false, true),
];

const CHILD_MEMBERSHIP: [[Option<bool>; 5]; 2] = [
    [Some(false), Some(false), Some(false), None, Some(false)],
    [Some(true), Some(false), Some(true), Some(true), Some(false)],
];

fn assert_error<T: std::fmt::Debug>(
    result: anyhow::Result<T>,
    path: &str,
    reason: &str,
    case: &str,
) {
    let error = result.expect_err(case).to_string();
    for expected in [path, DATA, reason] {
        assert!(
            error.contains(expected),
            "{case}: error {error:?} lacks {expected:?}"
        );
    }
}

fn assert_host(host: &HostPluginPlan, data: bool, dream: bool, case: &str) {
    let expected: Vec<_> = [(DATA, data), (DREAM, dream)]
        .into_iter()
        .filter_map(|(id, present)| present.then_some(id))
        .collect();
    let base: Vec<_> = host
        .selected_ids()
        .filter(|id| matches!(*id, DATA | DREAM))
        .collect();
    assert_eq!(base, expected, "{case}");
    assert_eq!(host.contains(PluginId::TOOLS_DATA), data, "{case}");
    assert_eq!(host.contains(PluginId::JOB_DREAM), dream, "{case}");
}

#[test]
fn three_layer_selection_truth_table_covers_all_125_combinations() {
    let mut selected = 0;
    let mut rejected_defaults = 0;
    let mut rejected_agent = 0;
    let mut data_enabled = 0;
    for (root_index, root) in CASES.iter().enumerate() {
        let (host_data, host_dream) = HOST_MEMBERSHIP[root_index];
        for (defaults_index, defaults) in CASES.iter().enumerate() {
            for (local_index, local) in CASES.iter().enumerate() {
                let case = format!(
                    "host={}, defaults={}, agent={}",
                    root.name, defaults.name, local.name
                );
                let host = HostPluginPlan::compile(root.selection, defaults.selection);
                let Some(defaults_data) = CHILD_MEMBERSHIP[usize::from(host_data)][defaults_index]
                else {
                    assert_error(host, "agents.defaults.plugins.only[0]", "parent", &case);
                    rejected_defaults += 1;
                    continue;
                };
                let host = host.unwrap_or_else(|error| panic!("{case}: {error:#}"));
                assert_host(&host, host_data, host_dream, &case);
                let agent = host.agent("support", local.selection);
                match CHILD_MEMBERSHIP[usize::from(defaults_data)][local_index] {
                    None => {
                        assert_error(
                            agent,
                            "agents.list[support].plugins.only[0]",
                            "parent",
                            &case,
                        );
                        rejected_agent += 1;
                    }
                    Some(expected_data) => {
                        let agent = agent.unwrap_or_else(|error| panic!("{case}: {error:#}"));
                        assert_eq!(
                            agent.contains(PluginId::TOOLS_DATA),
                            expected_data,
                            "{case}"
                        );
                        assert!(!agent.contains(PluginId::JOB_DREAM), "{case}");
                        selected += 1;
                        data_enabled += usize::from(expected_data);
                    }
                }
                assert_host(&host, host_data, host_dream, &case);
            }
        }
    }
    assert_eq!((selected, rejected_defaults, rejected_agent), (101, 10, 14));
    assert_eq!(data_enabled, 27);
}

#[test]
fn repeated_exclusion_across_layers_is_legal() {
    for (root, defaults, local) in [(4, 4, 0), (4, 0, 4), (0, 4, 4), (4, 4, 4)] {
        let case = format!("repeated exclusion at {root}/{defaults}/{local}");
        let host = HostPluginPlan::compile(CASES[root].selection, CASES[defaults].selection)
            .unwrap_or_else(|error| panic!("{case}: {error:#}"));
        let agent = host
            .agent("support", CASES[local].selection)
            .unwrap_or_else(|error| panic!("{case}: {error:#}"));
        assert!(!agent.contains(PluginId::TOOLS_DATA), "{case}");
        assert!(!agent.contains(PluginId::JOB_DREAM), "{case}");
        assert_host(&host, root == 0, true, &case);
    }
}

#[test]
fn duplicate_exclusion_within_each_layer_identifies_the_second_entry() {
    let duplicate = Selection {
        only: None,
        exclude: &[DATA, DATA],
    };
    let all = Selection::default();
    for (root, defaults, local, path) in [
        (duplicate, all, all, "plugins.exclude[1]"),
        (all, duplicate, all, "agents.defaults.plugins.exclude[1]"),
        (
            all,
            all,
            duplicate,
            "agents.list[support].plugins.exclude[1]",
        ),
    ] {
        let result =
            HostPluginPlan::compile(root, defaults).and_then(|host| host.agent("support", local));
        assert_error(result, path, "duplicate", path);
    }
}

#[test]
fn agent_selection_follows_identity_in_both_construction_orders() {
    for enabled in ["A", "B"] {
        for order in [["A", "B"], ["B", "A"]] {
            let case = format!("enabled={enabled}, construction={order:?}");
            let host = HostPluginPlan::compile(Selection::default(), Selection::default()).unwrap();
            let selection = |id: &str| {
                if id == enabled {
                    CASES[0].selection
                } else {
                    CASES[4].selection
                }
            };
            let first = host.agent(order[0], selection(order[0])).unwrap();
            assert_eq!(
                first.contains(PluginId::TOOLS_DATA),
                order[0] == enabled,
                "{case}"
            );
            let second = host.agent(order[1], selection(order[1])).unwrap();
            assert_eq!(
                first.contains(PluginId::TOOLS_DATA),
                order[0] == enabled,
                "{case}"
            );
            assert_eq!(
                second.contains(PluginId::TOOLS_DATA),
                order[1] == enabled,
                "{case}"
            );
            assert!(!first.contains(PluginId::JOB_DREAM), "{case}");
            assert!(!second.contains(PluginId::JOB_DREAM), "{case}");
            for id in ["A", "B"] {
                let rebuilt = host.agent(id, selection(id)).unwrap();
                assert_eq!(
                    rebuilt.contains(PluginId::TOOLS_DATA),
                    id == enabled,
                    "{case}"
                );
                assert!(!rebuilt.contains(PluginId::JOB_DREAM), "{case}");
            }
            assert_host(&host, true, true, &case);
        }
    }
}
