use std::collections::{BTreeMap, BTreeSet};

use anyhow::{bail, Result};
use blockcell_core::config::plugins::{resolve_selection, JOB_DREAM, PUBLIC_PLUGINS};

mod catalog;
mod diagnostics;

use catalog::{Catalog, Descriptor, Scope, ValidatedPlan};
use diagnostics::DecisionMap;
pub(super) use diagnostics::PluginDecision;

#[cfg(test)]
mod configured_tests;
#[cfg(test)]
mod diagnostic_tests;
#[cfg(test)]
mod ordering_tests;
#[cfg(test)]
mod preflight_tests;
#[cfg(test)]
mod selection_tests;
#[cfg(test)]
mod validation_tests;

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(super) enum PluginId {
    Agent(&'static str),
    Process(&'static str),
}

impl PluginId {
    pub(super) const JOB_DREAM: Self = Self::Process(JOB_DREAM);
    #[cfg(test)]
    pub(super) const TOOLS_DATA: Self = Self::Agent(blockcell_core::config::plugins::TOOLS_DATA);

    fn new(name: &'static str, scope: Scope) -> Self {
        match scope {
            Scope::Agent => Self::Agent(name),
            Scope::Process => Self::Process(name),
        }
    }

    fn descriptor(self) -> (&'static str, Scope) {
        match self {
            Self::Agent(name) => (name, Scope::Agent),
            Self::Process(name) => (name, Scope::Process),
        }
    }
}

fn public_ids() -> impl Iterator<Item = PluginId> {
    PUBLIC_PLUGINS
        .iter()
        .map(|&(name, scope)| PluginId::new(name, scope))
}

fn known_ids(available: &PluginSet) -> impl Iterator<Item = PluginId> + '_ {
    available
        .iter()
        .copied()
        .chain(public_ids().filter(|id| !available.contains(id)))
}

fn registered_descriptors() -> Result<Vec<Descriptor>> {
    let mut descriptors = blockcell_tools::BuiltinToolCatalog::plugin_descriptors()?;
    descriptors.push(Descriptor {
        id: blockcell_core::config::plugins::TOOLS_MCP,
        scope: Scope::Agent,
        requires: &[],
        contributions: &[],
        replacement: None,
    });
    descriptors.extend_from_slice(super::runtime_jobs::AGENT_JOBS);
    descriptors.extend(super::runtime_jobs::job_descriptors(
        super::runtime_jobs::PROCESS_JOBS,
    )?);
    descriptors.extend(
        blockcell_channels::channel_plugin_catalog().map(|info| Descriptor {
            id: info.id,
            scope: Scope::Process,
            requires: &[],
            contributions: &[],
            replacement: None,
        }),
    );
    Ok(descriptors)
}

type PluginSet = BTreeSet<PluginId>;

struct ConfiguredSelection<'a> {
    only: Option<Vec<&'a str>>,
    exclude: Vec<&'a str>,
}

impl<'a> From<&'a blockcell_core::config::PluginSelection> for ConfiguredSelection<'a> {
    fn from(value: &'a blockcell_core::config::PluginSelection) -> Self {
        Self {
            only: value
                .only
                .as_ref()
                .map(|ids| ids.iter().map(String::as_str).collect()),
            exclude: value.exclude.iter().map(String::as_str).collect(),
        }
    }
}

impl ConfiguredSelection<'_> {
    fn selection(&self) -> Selection<'_> {
        Selection {
            only: self.only.as_deref(),
            exclude: &self.exclude,
        }
    }
}

fn names(ids: &PluginSet) -> BTreeSet<&'static str> {
    ids.iter().map(|id| id.descriptor().0).collect()
}

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Selection<'a> {
    pub only: Option<&'a [&'a str]>,
    pub exclude: &'a [&'a str],
}

impl Selection<'_> {
    fn resolve(
        self,
        path: &str,
        scope: Scope,
        available: &PluginSet,
        parent: &PluginSet,
    ) -> Result<PluginSet> {
        let catalog: Vec<_> = known_ids(available)
            .map(|id| {
                let (name, scope) = id.descriptor();
                (id, name, scope)
            })
            .collect();
        resolve_selection(
            self.only,
            self.exclude,
            path,
            scope,
            &catalog,
            available,
            parent,
        )
    }
}

#[derive(Debug)]
pub(super) struct HostPluginPlan {
    catalog: Catalog,
    agents: BTreeMap<String, AgentPluginPlan>,
    available: PluginSet,
    selected: PluginSet,
    agent_defaults: PluginSet,
    decisions: DecisionMap,
    agent_default_decisions: DecisionMap,
    _process_validation: ValidatedPlan,
    _defaults_validation: ValidatedPlan,
}

#[derive(serde::Serialize)]
pub(super) struct PluginMetadata<'plan> {
    id: &'static str,
    scope: Scope,
    requires: &'static [&'static str],
    #[serde(flatten)]
    decision: &'plan diagnostics::SelectionState,
    agents: BTreeMap<&'plan str, &'plan diagnostics::SelectionState>,
}

impl HostPluginPlan {
    pub(super) fn plugin_metadata(&self) -> Vec<PluginMetadata<'_>> {
        public_ids()
            .map(|id| {
                let (name, scope) = id.descriptor();
                let requires = self
                    .catalog
                    .descriptor(name)
                    .map_or(&[][..], |descriptor| descriptor.requires);
                let agents: BTreeMap<_, _> = self
                    .agents
                    .iter()
                    .filter(|_| scope == Scope::Agent)
                    .map(|(agent_id, agent)| (agent_id.as_str(), &agent.decision(id).state))
                    .collect();
                PluginMetadata {
                    id: name,
                    scope,
                    requires,
                    decision: &self.decision(id).state,
                    agents,
                }
            })
            .collect()
    }

    pub(super) fn same_selection(&self, other: &Self) -> bool {
        self.selected == other.selected
            && self.agent_defaults == other.agent_defaults
            && self.agents.len() == other.agents.len()
            && self.agents.iter().all(|(id, agent)| {
                other
                    .agents
                    .get(id)
                    .is_some_and(|saved| saved.selected == agent.selected)
            })
    }

    pub(super) fn from_config(config: &blockcell_core::Config) -> Result<Self> {
        config.validate()?;
        blockcell_host_services::memory::validate_memory_backends(config)?;
        blockcell_knowledge::SourceRegistry::default()
            .select(&config.memory.knowledge_system.source_ids())?;
        let mut host = Self::compile_config_layers(config)?;
        host.validate_host_catalog()?;
        for id in config.known_agent_ids() {
            let agent = host.local_agent(config, &id)?;
            host.agents.insert(id, agent);
        }
        Ok(host)
    }

    fn compile_config_layers(config: &blockcell_core::Config) -> Result<Self> {
        let host = ConfiguredSelection::from(&config.plugins);
        let defaults = ConfiguredSelection::from(&config.agents.defaults.plugins);
        Self::compile(host.selection(), defaults.selection())
    }

    pub(super) fn restricted_by_config(&self, config: &blockcell_core::Config) -> Result<Self> {
        let configured = Self::from_config(config)?;
        if self.agents.is_empty()
            && configured.selected.is_subset(&self.selected)
            && configured.agent_defaults.is_subset(&self.agent_defaults)
            && self.available == configured.available
        {
            return Ok(configured);
        }
        let selected = self
            .selected
            .intersection(&configured.selected)
            .copied()
            .collect();
        let defaults = self
            .agent_defaults
            .intersection(&configured.agent_defaults)
            .copied()
            .collect();
        let host: Vec<_> = names(&selected).into_iter().collect();
        let defaults: Vec<_> = names(&defaults).into_iter().collect();
        let mut result = Self::compile_available(
            Selection {
                only: Some(&host),
                exclude: &[],
            },
            Selection {
                only: Some(&defaults),
                exclude: &[],
            },
            &self.available.iter().copied().collect::<Vec<_>>(),
        )?;
        for id in self.decisions.keys() {
            result.decisions.insert(
                *id,
                if !self.contains(*id) {
                    self.decisions[id].clone()
                } else {
                    configured.decisions[id].clone()
                },
            );
            result.agent_default_decisions.insert(
                *id,
                if !self.agent_defaults.contains(id) {
                    self.agent_default_decisions[id].clone()
                } else {
                    configured.agent_default_decisions[id].clone()
                },
            );
        }
        result.validate_host_catalog()?;
        for (id, configured_agent) in configured.agents {
            let defaults = result.compile_agent(&id, Selection::default())?;
            let mut agent = defaults.intersect(&configured_agent, &result)?;
            if let Some(previous) = self.agents.get(&id) {
                agent = agent.intersect(previous, &result)?;
            }
            result.agents.insert(id, agent);
        }
        Ok(result)
    }

    fn local_agent(&self, config: &blockcell_core::Config, id: &str) -> Result<AgentPluginPlan> {
        let local = config
            .agents
            .list
            .iter()
            .find(|agent| agent.enabled && agent.id.trim() == id);
        match local {
            Some(agent) => {
                self.compile_agent(id, ConfiguredSelection::from(&agent.plugins).selection())
            }
            None => self.compile_agent(id, Selection::default()),
        }
    }

    pub(super) fn configured_agent(
        &self,
        agent_id: &str,
        selection: Selection<'_>,
    ) -> Result<AgentPluginPlan> {
        let id = agent_id.trim();
        let agent = self
            .agents
            .get(id)
            .ok_or_else(|| anyhow::anyhow!("Unknown agent '{id}'"))?;
        if selection.only.is_none() && selection.exclude.is_empty() {
            return Ok(agent.clone());
        }
        let path = format!("agents.list[{id}].plugins");
        let requested = selection.resolve(&path, Scope::Agent, &self.available, &self.available)?;
        let selected = agent.selected.intersection(&requested).copied().collect();
        let decisions = diagnostics::narrow(&agent.decisions, &selected, selection, &path, true);
        self.validated_agent(selected, decisions, &path)
    }

    pub(super) fn all_compiled() -> Result<Self> {
        Self::compile(Selection::default(), Selection::default())
    }

    pub(super) fn compile(host: Selection<'_>, defaults: Selection<'_>) -> Result<Self> {
        let descriptors = registered_descriptors()?;
        let unavailable: BTreeSet<_> = blockcell_channels::channel_plugin_catalog()
            .filter(|info| !info.compiled)
            .map(|info| info.id)
            .collect();
        let available: Vec<_> = descriptors
            .iter()
            .filter(|entry| !unavailable.contains(entry.id))
            .map(|entry| PluginId::new(entry.id, entry.scope))
            .collect();
        Self::compile_catalog(host, defaults, &available, &descriptors)
    }

    fn compile_available(
        host: Selection<'_>,
        defaults: Selection<'_>,
        available: &[PluginId],
    ) -> Result<Self> {
        Self::compile_catalog(host, defaults, available, &registered_descriptors()?)
    }

    fn compile_catalog(
        host: Selection<'_>,
        defaults: Selection<'_>,
        available: &[PluginId],
        descriptors: &[Descriptor],
    ) -> Result<Self> {
        let mut available_ids = PluginSet::new();
        for (index, id) in available.iter().copied().enumerate() {
            if !available_ids.insert(id) {
                bail!(
                    "plugins.available[{index}]: duplicate plugin '{}'",
                    id.descriptor().0
                );
            }
        }
        let available = available_ids;
        let available_names = names(&available);
        let catalog = Catalog::with_available(descriptors, &available_names)
            .map_err(|error| anyhow::anyhow!("plugins.catalog: {error}"))?;
        for &(name, scope) in PUBLIC_PLUGINS {
            let Some(descriptor) = descriptors.iter().find(|entry| entry.id == name) else {
                if name.starts_with("tools.napcat.") && !blockcell_tools::NAPCAT_COMPILED {
                    continue;
                }
                bail!("plugins.catalog[{name}]: missing public plugin factory");
            };
            if descriptor.scope != scope {
                bail!(
                    "plugins.catalog[{name}].scope: scope differs from the static plugin identity"
                );
            }
        }
        let selected = host.resolve("plugins", Scope::Process, &available, &available)?;
        let decisions = diagnostics::narrow(
            &diagnostics::initial(&available),
            &selected,
            host,
            "plugins",
            false,
        );
        let process_ids: PluginSet = selected
            .iter()
            .copied()
            .filter(|id| id.descriptor().1 == Scope::Process)
            .collect();
        let process_names = names(&process_ids);
        let process_validation = catalog.validate(&process_names, Scope::Process, "plugins")?;
        let agent_defaults = defaults.resolve(
            "agents.defaults.plugins",
            Scope::Agent,
            &available,
            &selected,
        )?;
        let agent_default_decisions = diagnostics::narrow(
            &decisions,
            &agent_defaults,
            defaults,
            "agents.defaults.plugins",
            true,
        );
        let mut effective_defaults = names(&agent_defaults);
        effective_defaults.extend(process_names);
        let defaults_validation =
            catalog.validate(&effective_defaults, Scope::Agent, "agents.defaults.plugins")?;
        Ok(Self {
            catalog,
            agents: BTreeMap::new(),
            available,
            selected,
            agent_defaults,
            decisions,
            agent_default_decisions,
            _process_validation: process_validation,
            _defaults_validation: defaults_validation,
        })
    }

    pub(super) fn selected_ids(&self) -> impl Iterator<Item = &'static str> + '_ {
        self.selected.iter().map(|id| id.descriptor().0)
    }

    pub(super) fn selected_channels(&self) -> Vec<&'static str> {
        blockcell_channels::channel_plugin_catalog()
            .filter(|info| info.compiled && self.contains(PluginId::Process(info.id)))
            .map(|info| info.channel)
            .collect()
    }

    pub(super) fn selected_process_ids(&self) -> impl Iterator<Item = &'static str> + '_ {
        self.selected
            .iter()
            .copied()
            .filter(|id| id.descriptor().1 == Scope::Process)
            .map(|id| id.descriptor().0)
    }

    pub(super) fn contains(&self, id: PluginId) -> bool {
        self.selected.contains(&id)
    }

    pub(super) fn decision(&self, id: PluginId) -> &PluginDecision {
        &self.decisions[&id]
    }

    pub(super) fn validate_host_catalog(&self) -> Result<ValidatedPlan> {
        self.catalog
            .validate(&names(&self.selected), Scope::Agent, "plugins.host_catalog")
    }

    #[cfg(test)]
    pub(super) fn agent(&self, id: &str, selection: Selection<'_>) -> Result<AgentPluginPlan> {
        self.compile_agent(id, selection)
    }

    fn compile_agent(&self, agent_id: &str, selection: Selection<'_>) -> Result<AgentPluginPlan> {
        let path = format!("agents.list[{agent_id}].plugins");
        let selected =
            selection.resolve(&path, Scope::Agent, &self.available, &self.agent_defaults)?;
        let decisions = diagnostics::narrow(
            &self.agent_default_decisions,
            &selected,
            selection,
            &path,
            true,
        );
        self.validated_agent(selected, decisions, &path)
    }

    fn validated_agent(
        &self,
        selected: PluginSet,
        decisions: DecisionMap,
        path: &str,
    ) -> Result<AgentPluginPlan> {
        let mut effective = names(&selected);
        effective.extend(self.selected_process_ids());
        let validation = self.catalog.validate(&effective, Scope::Agent, path)?;
        Ok(AgentPluginPlan {
            selected,
            decisions,
            _validation: validation,
        })
    }
}

#[derive(Clone, Debug)]
pub(super) struct AgentPluginPlan {
    selected: PluginSet,
    decisions: DecisionMap,
    _validation: ValidatedPlan,
}

impl AgentPluginPlan {
    pub(super) fn restricted_by_config(
        &self,
        config: &blockcell_core::Config,
        agent_id: &str,
    ) -> Result<Self> {
        // Agent projections retain sibling profiles. Validate only the target's
        // layers here; the original root is fully validated before projection.
        let host = HostPluginPlan::compile_config_layers(config)?;
        if !config.agent_exists(agent_id) {
            bail!("Unknown agent '{agent_id}'");
        }
        let configured = host.local_agent(config, agent_id.trim())?;
        self.intersect(&configured, &host)
    }

    fn intersect(&self, configured: &Self, host: &HostPluginPlan) -> Result<Self> {
        let selected: PluginSet = self
            .selected
            .intersection(&configured.selected)
            .copied()
            .collect();
        let decisions = self
            .decisions
            .keys()
            .map(|id| {
                (
                    *id,
                    if !self.contains(*id) {
                        self.decisions[id].clone()
                    } else {
                        configured.decisions[id].clone()
                    },
                )
            })
            .collect();
        host.validated_agent(selected, decisions, "plugins.effective_agent")
    }
    pub(super) fn contains(&self, id: PluginId) -> bool {
        self.selected.contains(&id)
    }

    pub(super) fn decision(&self, id: PluginId) -> &PluginDecision {
        &self.decisions[&id]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DATA: &str = "tools.data";
    const DREAM: &str = "job.dream";

    fn only<'a>(ids: &'a [&'a str]) -> Selection<'a> {
        Selection {
            only: Some(ids),
            ..Selection::default()
        }
    }

    fn exclude<'a>(ids: &'a [&'a str]) -> Selection<'a> {
        Selection {
            exclude: ids,
            ..Selection::default()
        }
    }

    #[test]
    fn raw_layers_intersect_without_leaking_process_plugins() {
        let all = Selection::default();
        for (root, defaults, local, data, dream) in [
            (all, all, all, true, true),
            (only(&[]), all, all, false, false),
            (all, only(&[]), all, false, true),
            (all, all, only(&[]), false, true),
            (exclude(&[]), exclude(&[]), exclude(&[]), true, true),
            (only(&[DREAM]), all, all, false, true),
            (only(&[DATA]), only(&[DATA]), only(&[DATA]), true, false),
            (
                exclude(&[DREAM]),
                only(&[DATA]),
                exclude(&[DATA]),
                false,
                false,
            ),
            (
                exclude(&[DATA]),
                exclude(&[DATA]),
                exclude(&[DATA]),
                false,
                true,
            ),
        ] {
            let host = HostPluginPlan::compile(root, defaults).unwrap();
            let agent = host.agent("default", local).unwrap();
            assert_eq!(agent.contains(PluginId::TOOLS_DATA), data);
            assert!(!agent.contains(PluginId::JOB_DREAM));
            assert_eq!(host.selected_ids().any(|id| id == DREAM), dream);
        }
    }

    #[test]
    fn compatibility_plan_selects_the_whole_catalog_for_every_agent() {
        let host = HostPluginPlan::all_compiled().unwrap();
        assert_eq!(
            host.selected_ids().collect::<BTreeSet<_>>(),
            [DREAM, blockcell_core::config::plugins::TOOLS_MCP]
                .into_iter()
                .chain(
                    super::super::runtime_jobs::PROCESS_JOBS
                        .iter()
                        .map(|job| job.descriptor.id)
                )
                .chain(
                    super::super::runtime_jobs::AGENT_JOBS
                        .iter()
                        .map(|job| job.id)
                )
                .chain(blockcell_tools::BuiltinToolCatalog::default().selected_package_ids())
                .chain(blockcell_channels::compiled_channel_plugins().map(|info| info.id))
                .collect::<BTreeSet<_>>(),
            "a config without plugin fields must not narrow the catalog"
        );
        for agent in ["default", "support", "research"] {
            let plan = host.agent(agent, Selection::default()).unwrap();
            assert!(plan.contains(PluginId::TOOLS_DATA), "{agent}");
            assert!(!plan.contains(PluginId::JOB_DREAM), "{agent}");
        }
        // An explicit empty exclude is the same statement as a missing field.
        let explicit = HostPluginPlan::compile(exclude(&[]), exclude(&[])).unwrap();
        assert_eq!(
            explicit.selected_ids().collect::<Vec<_>>(),
            host.selected_ids().collect::<Vec<_>>()
        );
        let agent = explicit.agent("support", exclude(&[])).unwrap();
        assert!(agent.contains(PluginId::TOOLS_DATA));
        assert!(!agent.contains(PluginId::JOB_DREAM));
    }

    #[test]
    fn one_agent_cannot_change_another_agents_selection() {
        let host = HostPluginPlan::compile(Selection::default(), Selection::default()).unwrap();
        for (enabled, disabled) in [("research", "support"), ("support", "research")] {
            let denied = host.agent(disabled, exclude(&[DATA])).unwrap();
            let allowed = host.agent(enabled, Selection::default()).unwrap();
            assert!(allowed.contains(PluginId::TOOLS_DATA));
            assert!(!denied.contains(PluginId::TOOLS_DATA));
        }
    }

    #[test]
    fn agent_job_selection_does_not_change_other_agents_or_management_tools() {
        let host = HostPluginPlan::compile(Selection::default(), Selection::default()).unwrap();
        let jobs = ["job.cron", "job.core_evolution", "job.skill_evolution"];
        let disabled = host.agent("support", exclude(&jobs)).unwrap();
        let enabled = host.agent("research", Selection::default()).unwrap();
        for id in jobs {
            assert!(!disabled.contains(PluginId::Agent(id)));
            assert!(enabled.contains(PluginId::Agent(id)));
        }
        assert!(disabled.contains(PluginId::Agent("tools.scheduler")));
        assert!(host.selected_process_ids().any(|id| id == "job.heartbeat"));
    }

    #[test]
    fn errors_identify_the_layer_field_index_id_and_reason() {
        let all = Selection::default();
        let conflict = Selection {
            only: Some(&[DATA]),
            exclude: &[DATA],
        };
        for (root, defaults, local, path, id, reason) in [
            (
                only(&[DATA, "missing"]),
                all,
                all,
                "plugins.only[1]",
                "missing",
                "unknown",
            ),
            (
                all,
                exclude(&["missing"]),
                all,
                "agents.defaults.plugins.exclude[0]",
                "missing",
                "unknown",
            ),
            (
                only(&[DATA, DATA]),
                all,
                all,
                "plugins.only[1]",
                DATA,
                "duplicate",
            ),
            (
                all,
                all,
                exclude(&[DATA, DATA]),
                "agents.list[support].plugins.exclude[1]",
                DATA,
                "duplicate",
            ),
            (
                all,
                conflict,
                all,
                "agents.defaults.plugins.exclude[0]",
                DATA,
                "only",
            ),
            (
                all,
                only(&[DREAM]),
                all,
                "agents.defaults.plugins.only[0]",
                DREAM,
                "process",
            ),
            (
                all,
                all,
                exclude(&[DREAM]),
                "agents.list[support].plugins.exclude[0]",
                DREAM,
                "process",
            ),
            (
                exclude(&[DATA]),
                only(&[DATA]),
                all,
                "agents.defaults.plugins.only[0]",
                DATA,
                "parent",
            ),
            (
                only(&[]),
                all,
                only(&[DATA]),
                "agents.list[support].plugins.only[0]",
                DATA,
                "parent",
            ),
            (
                all,
                only(&[]),
                only(&[DATA]),
                "agents.list[support].plugins.only[0]",
                DATA,
                "parent",
            ),
        ] {
            let error = HostPluginPlan::compile(root, defaults)
                .and_then(|host| host.agent("support", local))
                .unwrap_err()
                .to_string();
            for expected in [path, id, reason] {
                assert!(error.contains(expected), "{error:?} lacks {expected:?}");
            }
        }
    }

    #[test]
    fn unavailable_catalog_entries_are_implicit_skips_but_explicit_errors() {
        let all = Selection::default();
        for (root, defaults, local, path) in [
            (only(&[DATA]), all, all, "plugins.only[0]"),
            (exclude(&[DATA]), all, all, "plugins.exclude[0]"),
            (all, only(&[DATA]), all, "agents.defaults.plugins.only[0]"),
            (
                all,
                all,
                exclude(&[DATA]),
                "agents.list[support].plugins.exclude[0]",
            ),
        ] {
            let error = HostPluginPlan::compile_available(root, defaults, &[PluginId::JOB_DREAM])
                .and_then(|host| host.agent("support", local))
                .unwrap_err()
                .to_string();
            for expected in [path, DATA, "unavailable"] {
                assert!(error.contains(expected), "{error:?} lacks {expected:?}");
            }
        }
        let host = HostPluginPlan::compile_available(all, all, &[PluginId::JOB_DREAM]).unwrap();
        assert!(host.selected_ids().any(|id| id == DREAM));
        assert!(!host
            .agent("support", all)
            .unwrap()
            .contains(PluginId::TOOLS_DATA));
    }
}
