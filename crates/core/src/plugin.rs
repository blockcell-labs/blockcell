use std::collections::{BTreeMap, BTreeSet};

use anyhow::{bail, Result};

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Scope {
    Process,
    Agent,
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum Contribution {
    Port(&'static str),
    Tool(&'static str),
}

impl Contribution {
    fn name(self) -> &'static str {
        match self {
            Self::Port(name) | Self::Tool(name) => name,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Replacement {
    pub target: &'static str,
    pub reason: &'static str,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Descriptor {
    pub id: &'static str,
    pub scope: Scope,
    pub requires: &'static [&'static str],
    pub contributions: &'static [Contribution],
    pub replacement: Option<Replacement>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ReplacementResolution {
    pub source: &'static str,
    pub target: &'static str,
    pub reason: &'static str,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Resolution {
    pub contribution: Contribution,
    pub winner: &'static str,
    pub providers: Vec<&'static str>,
    pub replacements: Vec<ReplacementResolution>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ValidatedPlan {
    pub scope: Scope,
    pub ordered: Vec<&'static str>,
    pub resolutions: Vec<Resolution>,
}

#[derive(Debug)]
pub struct Catalog {
    descriptors: BTreeMap<&'static str, Descriptor>,
    available: BTreeSet<&'static str>,
}

impl Catalog {
    pub fn descriptor(&self, id: &str) -> Option<&Descriptor> {
        self.descriptors.get(id)
    }

    pub fn new(descriptors: &[Descriptor]) -> Result<Self> {
        let available = descriptors.iter().map(|descriptor| descriptor.id).collect();
        Self::with_available(descriptors, &available)
    }

    pub fn with_available(
        descriptors: &[Descriptor],
        available: &BTreeSet<&'static str>,
    ) -> Result<Self> {
        let mut declared = BTreeMap::new();
        for descriptor in descriptors {
            if !valid_name(descriptor.id) {
                bail!("catalog: invalid plugin id {:?}", descriptor.id);
            }
            if declared.insert(descriptor.id, *descriptor).is_some() {
                bail!("catalog: duplicate plugin id '{}'", descriptor.id);
            }
            let mut requires = BTreeSet::new();
            for dependency in descriptor.requires {
                if !valid_name(dependency) {
                    bail!(
                        "catalog: plugin '{}' has invalid dependency {:?}",
                        descriptor.id,
                        dependency
                    );
                }
                if !requires.insert(*dependency) {
                    bail!(
                        "catalog: plugin '{}' has duplicate dependency '{}'",
                        descriptor.id,
                        dependency
                    );
                }
            }
            let mut contributions = BTreeSet::new();
            for contribution in descriptor.contributions {
                if !valid_name(contribution.name()) {
                    bail!(
                        "catalog: plugin '{}' has invalid contribution {:?}",
                        descriptor.id,
                        contribution
                    );
                }
                if !contributions.insert(*contribution) {
                    bail!(
                        "catalog: plugin '{}' has duplicate contribution {:?}",
                        descriptor.id,
                        contribution
                    );
                }
            }
            if let Some(replacement) = descriptor.replacement {
                if !valid_name(replacement.target) || replacement.target == descriptor.id {
                    bail!(
                        "catalog: plugin '{}' has invalid replacement target {:?}",
                        descriptor.id,
                        replacement.target
                    );
                }
                if replacement.reason.trim().is_empty() {
                    bail!(
                        "catalog: plugin '{}' replacement requires a nonempty reason",
                        descriptor.id
                    );
                }
            }
        }
        for descriptor in declared.values() {
            if let Some(replacement) = descriptor.replacement {
                let Some(target) = declared.get(replacement.target) else {
                    bail!(
                        "catalog: plugin '{}' replaces undeclared target '{}'",
                        descriptor.id,
                        replacement.target
                    );
                };
                if descriptor.scope != target.scope {
                    bail!(
                        "catalog: plugin '{}' replacement target '{}' must have the same scope",
                        descriptor.id,
                        target.id
                    );
                }
                if !descriptor
                    .contributions
                    .iter()
                    .any(|contribution| target.contributions.contains(contribution))
                {
                    bail!(
                        "catalog: plugin '{}' replacement target '{}' has no shared contribution",
                        descriptor.id,
                        target.id
                    );
                }
            }
        }
        for id in available {
            if !declared.contains_key(id) {
                bail!("catalog: available plugin '{}' is undeclared", id);
            }
        }
        Ok(Self {
            descriptors: declared,
            available: available.clone(),
        })
    }

    pub fn validate(
        &self,
        selected: &BTreeSet<&'static str>,
        scope: Scope,
        path: &str,
    ) -> Result<ValidatedPlan> {
        let declared = &self.descriptors;
        fn visit(
            catalog: &Catalog,
            selected: &BTreeSet<&'static str>,
            id: &'static str,
            path: &str,
            active: &mut Vec<&'static str>,
            completed: &mut BTreeSet<&'static str>,
            ordered: &mut Vec<&'static str>,
        ) -> Result<()> {
            if completed.contains(id) {
                return Ok(());
            }
            if let Some(start) = active.iter().position(|current| *current == id) {
                let mut cycle = active[start..].to_vec();
                cycle.push(id);
                bail!("{path}: dependency cycle: {}", cycle.join(" -> "));
            }
            active.push(id);
            let Some(descriptor) = catalog.descriptors.get(id) else {
                bail!(
                    "{path}: selected plugin '{id}' is undeclared; dependency chain: {}",
                    active.join(" -> ")
                );
            };
            if !catalog.available.contains(id) {
                bail!("{path}: selected plugin '{id}' is declared but not compiled; dependency chain: {}", active.join(" -> "));
            }
            let dependencies: BTreeSet<_> = descriptor.requires.iter().copied().collect();
            for dependency in dependencies {
                let chain = active
                    .iter()
                    .copied()
                    .chain(std::iter::once(dependency))
                    .collect::<Vec<_>>()
                    .join(" -> ");
                let Some(required) = catalog.descriptors.get(dependency) else {
                    bail!("{path}: plugin '{id}' has undeclared dependency '{dependency}'; dependency chain: {chain}");
                };
                if descriptor.scope == Scope::Process && required.scope == Scope::Agent {
                    bail!("{path}: process plugin '{id}' cannot depend on agent plugin '{dependency}'; dependency chain: {chain}");
                }
                if !catalog.available.contains(dependency) {
                    bail!("{path}: plugin '{id}' dependency '{dependency}' is declared but not compiled; dependency chain: {chain}");
                }
                if !selected.contains(dependency) {
                    bail!("{path}: plugin '{id}' dependency '{dependency}' is not selected; dependency chain: {chain}");
                }
                visit(
                    catalog, selected, dependency, path, active, completed, ordered,
                )?;
            }
            active.pop();
            completed.insert(id);
            ordered.push(id);
            Ok(())
        }
        let referenced: BTreeSet<_> = selected
            .iter()
            .filter_map(|id| declared.get(id))
            .flat_map(|descriptor| descriptor.requires.iter().copied())
            .filter(|id| selected.contains(id))
            .collect();
        let mut active = Vec::new();
        let mut completed = BTreeSet::new();
        let mut ordered = Vec::new();
        for id in selected.difference(&referenced).chain(selected.iter()) {
            visit(
                self,
                selected,
                id,
                path,
                &mut active,
                &mut completed,
                &mut ordered,
            )?;
        }
        let mut contributions: BTreeMap<Contribution, BTreeSet<&'static str>> = BTreeMap::new();
        for id in selected {
            let descriptor = declared[id];
            if descriptor.scope == scope {
                let mut visited = BTreeSet::new();
                let mut current = *id;
                loop {
                    if !visited.insert(current) {
                        bail!("{path}: replacement cycle among selected plugins {visited:?}");
                    }
                    match declared[current].replacement {
                        Some(replacement) if selected.contains(replacement.target) => {
                            current = replacement.target;
                        }
                        _ => break,
                    }
                }
                for contribution in descriptor.contributions {
                    contributions.entry(*contribution).or_default().insert(*id);
                }
            }
        }
        let mut resolutions = Vec::new();
        for (contribution, providers) in contributions {
            let mut winners = Vec::new();
            for start in &providers {
                let mut visited = BTreeSet::new();
                let mut current = *start;
                loop {
                    if !visited.insert(current) {
                        bail!("{path}: replacement cycle for {contribution:?} among {providers:?}");
                    }
                    match declared[current].replacement {
                        Some(replacement) if providers.contains(replacement.target) => {
                            current = replacement.target;
                        }
                        _ => break,
                    }
                }
                if visited.len() == providers.len() {
                    winners.push(*start);
                }
            }
            if winners.len() != 1 {
                bail!("{path}: contribution conflict for {contribution:?} among {providers:?}; explicit replacements do not establish one winner");
            }
            let replacements = providers
                .iter()
                .filter_map(|source| {
                    declared[source]
                        .replacement
                        .filter(|replacement| providers.contains(replacement.target))
                        .map(|replacement| ReplacementResolution {
                            source: *source,
                            target: replacement.target,
                            reason: replacement.reason,
                        })
                })
                .collect();
            resolutions.push(Resolution {
                contribution,
                winner: winners[0],
                providers: providers.into_iter().collect(),
                replacements,
            });
        }
        Ok(ValidatedPlan {
            scope,
            ordered,
            resolutions,
        })
    }
}

fn valid_name(name: &str) -> bool {
    !name.is_empty() && name.trim() == name && !name.chars().any(char::is_whitespace)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    const fn d(
        id: &'static str,
        scope: Scope,
        requires: &'static [&'static str],
        contributions: &'static [Contribution],
        replacement: Option<Replacement>,
    ) -> Descriptor {
        Descriptor {
            id,
            scope,
            requires,
            contributions,
            replacement,
        }
    }

    fn ids(values: &[&'static str]) -> BTreeSet<&'static str> {
        values.iter().copied().collect()
    }

    fn error(catalog: &Catalog, values: &[&'static str], scope: Scope) -> String {
        let error = catalog
            .validate(&ids(values), scope, "agents.test.plugins")
            .unwrap_err()
            .to_string();
        assert!(error.contains("agents.test.plugins"), "{error}");
        error
    }

    #[test]
    fn rejects_duplicate_ids_and_invalid_metadata() {
        const DUPLICATE: &[Descriptor] = &[
            d("a", Scope::Agent, &[], &[], None),
            d("a", Scope::Agent, &[], &[], None),
        ];
        assert!(Catalog::new(DUPLICATE)
            .unwrap_err()
            .to_string()
            .contains("duplicate"));
        const INVALID: &[&[Descriptor]] = &[
            &[d(" ", Scope::Agent, &[], &[], None)],
            &[d("a", Scope::Agent, &[""], &[], None)],
            &[d("a", Scope::Agent, &["b", "b"], &[], None)],
            &[d("a", Scope::Agent, &[], &[Contribution::Tool("")], None)],
            &[d(
                "a",
                Scope::Agent,
                &[],
                &[Contribution::Port("p"), Contribution::Port("p")],
                None,
            )],
        ];
        for descriptors in INVALID.iter().copied() {
            assert!(Catalog::new(descriptors).is_err());
        }
    }

    #[test]
    fn distinguishes_undeclared_uncompiled_and_unselected_dependencies() {
        const DECLARED: &[Descriptor] = &[
            d("a", Scope::Agent, &["b"], &[], None),
            d("b", Scope::Agent, &[], &[], None),
        ];
        let all = Catalog::new(DECLARED).unwrap();
        assert!(error(&all, &["unknown"], Scope::Agent).contains("undeclared"));
        assert!(error(&all, &["a"], Scope::Agent).contains("not selected"));
        let partial = Catalog::with_available(DECLARED, &ids(&["a"])).unwrap();
        assert!(error(&partial, &["a"], Scope::Agent).contains("not compiled"));
        assert!(error(&partial, &["b"], Scope::Agent).contains("not compiled"));
        const MISSING: &[Descriptor] = &[d("a", Scope::Agent, &["absent"], &[], None)];
        assert!(error(&Catalog::new(MISSING).unwrap(), &["a"], Scope::Agent)
            .contains("undeclared dependency 'absent'"));
        assert!(Catalog::with_available(DECLARED, &ids(&["unknown"])).is_err());
    }

    #[test]
    fn missing_dependencies_report_the_full_chain_from_the_selected_root() {
        for root in ["a", "z-root"] {
            let descriptors = [
                d(root, Scope::Agent, &["b"], &[], None),
                d("b", Scope::Agent, &["missing"], &[], None),
                d("missing", Scope::Agent, &[], &[], None),
            ];
            let selected = ids(&[root, "b"]);
            let chain = format!("{root} -> b -> missing");
            for (catalog, selected, reason) in [
                (
                    Catalog::new(&descriptors[..2]).unwrap(),
                    selected.clone(),
                    "undeclared dependency 'missing'",
                ),
                (
                    Catalog::with_available(&descriptors, &selected).unwrap(),
                    ids(&[root, "b", "missing"]),
                    "not compiled",
                ),
                (
                    Catalog::new(&descriptors).unwrap(),
                    selected,
                    "not selected",
                ),
            ] {
                let message = catalog
                    .validate(&selected, Scope::Agent, "agents.test.plugins")
                    .unwrap_err()
                    .to_string();
                for expected in ["agents.test.plugins", chain.as_str(), reason] {
                    assert!(message.contains(expected), "{message:?} lacks {expected:?}");
                }
            }
        }
    }

    #[test]
    fn dependency_cycles_report_only_the_actual_closed_cycle() {
        const DESCRIPTORS: &[Descriptor] = &[
            d("a-root", Scope::Agent, &["b"], &[], None),
            d("b", Scope::Agent, &["c"], &[], None),
            d("c", Scope::Agent, &["b"], &[], None),
            d("d-unrelated", Scope::Agent, &[], &[], None),
        ];
        let catalog = Catalog::new(DESCRIPTORS).unwrap();
        let message = error(&catalog, &["a-root", "b", "c", "d-unrelated"], Scope::Agent);
        assert_eq!(
            message,
            "agents.test.plugins: dependency cycle: b -> c -> b"
        );
        assert_eq!(
            error(&catalog, &["b", "c", "d-unrelated"], Scope::Agent),
            "agents.test.plugins: dependency cycle: b -> c -> b"
        );
        let self_cycle = Catalog::new(&[d("self", Scope::Agent, &["self"], &[], None)]).unwrap();
        assert_eq!(
            error(&self_cycle, &["self"], Scope::Agent),
            "agents.test.plugins: dependency cycle: self -> self"
        );
    }

    #[test]
    fn orders_dependency_chains_stably_independently_of_declarations() {
        const FORWARD: &[Descriptor] = &[
            d("c", Scope::Agent, &["b"], &[], None),
            d("a", Scope::Process, &[], &[], None),
            d("b", Scope::Agent, &["a"], &[], None),
            d("d", Scope::Agent, &[], &[], None),
        ];
        const REVERSE: &[Descriptor] = &[
            d("d", Scope::Agent, &[], &[], None),
            d("b", Scope::Agent, &["a"], &[], None),
            d("a", Scope::Process, &[], &[], None),
            d("c", Scope::Agent, &["b"], &[], None),
        ];
        let selected = ids(&["d", "c", "b", "a"]);
        let first = Catalog::new(FORWARD)
            .unwrap()
            .validate(&selected, Scope::Agent, "p")
            .unwrap();
        let second = Catalog::new(REVERSE)
            .unwrap()
            .validate(&selected, Scope::Agent, "p")
            .unwrap();
        assert_eq!(first, second);
        assert_eq!(first.ordered, ["a", "b", "c", "d"]);
    }

    #[test]
    fn rejects_dependency_cycles_including_self_edges() {
        const CYCLE: &[Descriptor] = &[
            d("a", Scope::Agent, &["b"], &[], None),
            d("b", Scope::Agent, &["c"], &[], None),
            d("c", Scope::Agent, &["a"], &[], None),
        ];
        assert!(error(
            &Catalog::new(CYCLE).unwrap(),
            &["a", "b", "c"],
            Scope::Agent
        )
        .contains("dependency cycle"));
        const SELF: &[Descriptor] = &[d("a", Scope::Agent, &["a"], &[], None)];
        assert!(
            error(&Catalog::new(SELF).unwrap(), &["a"], Scope::Agent).contains("dependency cycle")
        );
    }

    #[test]
    fn agent_can_depend_on_selected_process_but_process_cannot_depend_on_agent() {
        const LEGAL: &[Descriptor] = &[
            d("agent", Scope::Agent, &["process"], &[], None),
            d("process", Scope::Process, &[], &[], None),
        ];
        assert!(Catalog::new(LEGAL)
            .unwrap()
            .validate(&ids(&["agent", "process"]), Scope::Agent, "p")
            .is_ok());
        const ILLEGAL: &[Descriptor] = &[
            d("agent", Scope::Agent, &[], &[], None),
            d("process", Scope::Process, &["agent"], &[], None),
        ];
        assert!(error(
            &Catalog::new(ILLEGAL).unwrap(),
            &["agent", "process"],
            Scope::Process
        )
        .contains("process plugin 'process' cannot depend on agent plugin 'agent'"));
    }

    #[test]
    fn checks_tool_and_port_conflicts_only_in_requested_scope() {
        const DESCRIPTORS: &[Descriptor] = &[
            d(
                "a",
                Scope::Agent,
                &[],
                &[Contribution::Tool("same"), Contribution::Port("same")],
                None,
            ),
            d("b", Scope::Agent, &[], &[Contribution::Tool("same")], None),
            d("c", Scope::Agent, &[], &[Contribution::Port("same")], None),
            d(
                "p",
                Scope::Process,
                &[],
                &[Contribution::Tool("same"), Contribution::Port("same")],
                None,
            ),
        ];
        let catalog = Catalog::new(DESCRIPTORS).unwrap();
        assert!(error(&catalog, &["a", "b"], Scope::Agent).contains("Tool(\"same\")"));
        assert!(error(&catalog, &["a", "c"], Scope::Agent).contains("Port(\"same\")"));
        let agent = catalog
            .validate(&ids(&["a", "p"]), Scope::Agent, "p")
            .unwrap();
        assert!(agent
            .resolutions
            .iter()
            .all(|resolution| resolution.winner == "a"));
        let process = catalog
            .validate(&ids(&["a", "b", "c", "p"]), Scope::Process, "p")
            .unwrap();
        assert!(process
            .resolutions
            .iter()
            .all(|resolution| resolution.winner == "p"));
        assert!(catalog
            .validate(&ids(&["b", "p"]), Scope::Agent, "other_agent")
            .is_ok());
    }

    #[test]
    fn explicit_override_retains_contribution_sources_and_reason() {
        const DESCRIPTORS: &[Descriptor] = &[
            d(
                "old",
                Scope::Agent,
                &[],
                &[Contribution::Tool("echo")],
                None,
            ),
            d(
                "new",
                Scope::Agent,
                &[],
                &[Contribution::Tool("echo")],
                Some(Replacement {
                    target: "old",
                    reason: "use the audited implementation",
                }),
            ),
        ];
        let plan = Catalog::new(DESCRIPTORS)
            .unwrap()
            .validate(&ids(&["old", "new"]), Scope::Agent, "p")
            .unwrap();
        assert_eq!(
            plan.resolutions,
            vec![Resolution {
                contribution: Contribution::Tool("echo"),
                winner: "new",
                providers: vec!["new", "old"],
                replacements: vec![ReplacementResolution {
                    source: "new",
                    target: "old",
                    reason: "use the audited implementation",
                }],
            }]
        );
    }

    #[test]
    fn requires_nonempty_override_reason_and_valid_same_scope_target() {
        const EMPTY: &[Descriptor] = &[
            d(
                "old",
                Scope::Agent,
                &[],
                &[Contribution::Tool("echo")],
                None,
            ),
            d(
                "new",
                Scope::Agent,
                &[],
                &[Contribution::Tool("echo")],
                Some(Replacement {
                    target: "old",
                    reason: " \n",
                }),
            ),
        ];
        assert!(Catalog::new(EMPTY)
            .unwrap_err()
            .to_string()
            .contains("reason"));
        const CROSS_SCOPE: &[Descriptor] = &[
            d(
                "old",
                Scope::Process,
                &[],
                &[Contribution::Tool("echo")],
                None,
            ),
            d(
                "new",
                Scope::Agent,
                &[],
                &[Contribution::Tool("echo")],
                Some(Replacement {
                    target: "old",
                    reason: "migration",
                }),
            ),
        ];
        assert!(Catalog::new(CROSS_SCOPE)
            .unwrap_err()
            .to_string()
            .contains("scope"));
        const UNKNOWN: &[Descriptor] = &[d(
            "new",
            Scope::Agent,
            &[],
            &[Contribution::Tool("echo")],
            Some(Replacement {
                target: "missing",
                reason: "migration",
            }),
        )];
        assert!(Catalog::new(UNKNOWN)
            .unwrap_err()
            .to_string()
            .contains("undeclared"));
        const UNRELATED: &[Descriptor] = &[
            d(
                "old",
                Scope::Agent,
                &[],
                &[Contribution::Tool("different")],
                None,
            ),
            d(
                "new",
                Scope::Agent,
                &[],
                &[Contribution::Tool("echo")],
                Some(Replacement {
                    target: "old",
                    reason: "migration",
                }),
            ),
        ];
        assert!(Catalog::new(UNRELATED)
            .unwrap_err()
            .to_string()
            .contains("shared contribution"));
    }

    #[test]
    fn unselected_target_does_not_authorize_overriding_another_active_owner() {
        const DESCRIPTORS: &[Descriptor] = &[
            d(
                "old",
                Scope::Agent,
                &[],
                &[Contribution::Tool("echo")],
                None,
            ),
            d(
                "other",
                Scope::Agent,
                &[],
                &[Contribution::Tool("echo")],
                None,
            ),
            d(
                "new",
                Scope::Agent,
                &[],
                &[Contribution::Tool("echo")],
                Some(Replacement {
                    target: "old",
                    reason: "migration",
                }),
            ),
        ];
        let catalog = Catalog::new(DESCRIPTORS).unwrap();
        assert!(error(&catalog, &["new", "other"], Scope::Agent).contains("conflict"));
        let solo = catalog.validate(&ids(&["new"]), Scope::Agent, "p").unwrap();
        assert!(solo.resolutions[0].replacements.is_empty());
    }

    #[test]
    fn resolves_complete_override_chains_and_rejects_branches_and_cycles() {
        const CHAIN: &[Descriptor] = &[
            d("a", Scope::Agent, &[], &[Contribution::Tool("echo")], None),
            d(
                "b",
                Scope::Agent,
                &[],
                &[Contribution::Tool("echo")],
                Some(Replacement {
                    target: "a",
                    reason: "second implementation",
                }),
            ),
            d(
                "c",
                Scope::Agent,
                &[],
                &[Contribution::Tool("echo")],
                Some(Replacement {
                    target: "b",
                    reason: "third implementation",
                }),
            ),
            d(
                "branch",
                Scope::Agent,
                &[],
                &[Contribution::Tool("echo")],
                Some(Replacement {
                    target: "a",
                    reason: "alternative implementation",
                }),
            ),
        ];
        let catalog = Catalog::new(CHAIN).unwrap();
        let plan = catalog
            .validate(&ids(&["a", "b", "c"]), Scope::Agent, "p")
            .unwrap();
        assert_eq!(plan.resolutions[0].winner, "c");
        assert_eq!(plan.resolutions[0].replacements.len(), 2);
        assert!(error(&catalog, &["a", "b", "branch"], Scope::Agent).contains("conflict"));
        assert!(error(&catalog, &["a", "c"], Scope::Agent).contains("conflict"));
        const CYCLE: &[Descriptor] = &[
            d(
                "a",
                Scope::Agent,
                &[],
                &[Contribution::Tool("echo")],
                Some(Replacement {
                    target: "b",
                    reason: "first override",
                }),
            ),
            d(
                "b",
                Scope::Agent,
                &[],
                &[Contribution::Tool("echo")],
                Some(Replacement {
                    target: "a",
                    reason: "second override",
                }),
            ),
        ];
        assert!(
            error(&Catalog::new(CYCLE).unwrap(), &["a", "b"], Scope::Agent)
                .contains("replacement cycle")
        );
    }

    #[test]
    fn rejects_override_cycles_across_different_shared_contributions() {
        const DESCRIPTORS: &[Descriptor] = &[
            d(
                "a",
                Scope::Agent,
                &[],
                &[Contribution::Tool("ab"), Contribution::Tool("ca")],
                Some(Replacement {
                    target: "b",
                    reason: "override ab",
                }),
            ),
            d(
                "b",
                Scope::Agent,
                &[],
                &[Contribution::Tool("ab"), Contribution::Tool("bc")],
                Some(Replacement {
                    target: "c",
                    reason: "override bc",
                }),
            ),
            d(
                "c",
                Scope::Agent,
                &[],
                &[Contribution::Tool("bc"), Contribution::Tool("ca")],
                Some(Replacement {
                    target: "a",
                    reason: "override ca",
                }),
            ),
        ];
        assert!(error(
            &Catalog::new(DESCRIPTORS).unwrap(),
            &["a", "b", "c"],
            Scope::Agent
        )
        .contains("replacement cycle"));
    }

    #[test]
    fn failed_validation_gates_demonstration_factories_and_workers() {
        const DESCRIPTORS: &[Descriptor] = &[
            d("a", Scope::Agent, &["required"], &[], None),
            d("required", Scope::Agent, &[], &[], None),
        ];
        let catalog = Catalog::new(DESCRIPTORS).unwrap();
        let factories = Cell::new(0);
        let workers = Cell::new(0);
        let activate = |selected: &BTreeSet<&'static str>| -> Result<ValidatedPlan> {
            let plan = catalog.validate(selected, Scope::Agent, "demo.plugins")?;
            factories.set(factories.get() + 1);
            workers.set(workers.get() + 1);
            Ok(plan)
        };
        assert!(activate(&ids(&["a"])).is_err());
        assert_eq!((factories.get(), workers.get()), (0, 0));
        assert!(activate(&ids(&["a", "required"])).is_ok());
        assert_eq!((factories.get(), workers.get()), (1, 1));
    }
}
