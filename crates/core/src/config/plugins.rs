//! Persisted selection for the publicly supported static plugin slice.
use crate::{plugin::Scope, Error, Result};
use anyhow::{bail, Context};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

macro_rules! public_plugins {
    ($($id:ident => ($name:literal, $scope:expr)),+ $(,)?) => {
        $(pub const $id: &str = $name;)+
        pub const PUBLIC_PLUGINS: &[(&str, Scope)] = &[$(($id, $scope)),+];
        const CONFIG_CATALOG: &[(&str, &str, Scope)] = &[$(($id, $id, $scope)),+];
    };
}

public_plugins! {
    TOOLS_DATA => ("tools.data", Scope::Agent),
    JOB_DREAM => ("job.dream", Scope::Process),
    TOOLS_FILESYSTEM => ("tools.filesystem", Scope::Agent),
    TOOLS_PLANNING => ("tools.planning", Scope::Agent),
    TOOLS_EXECUTION => ("tools.execution", Scope::Agent),
    TOOLS_DISCOVERY => ("tools.discovery", Scope::Agent),
    TOOLS_WEB => ("tools.web", Scope::Agent),
    TOOLS_MESSAGING => ("tools.messaging", Scope::Agent),
    TOOLS_AGENTS => ("tools.agents", Scope::Agent),
    TOOLS_BROWSER => ("tools.browser", Scope::Agent),
    TOOLS_SCHEDULER => ("tools.scheduler", Scope::Agent),
    TOOLS_MEMORY => ("tools.memory", Scope::Agent),
    TOOLS_SKILLS => ("tools.skills", Scope::Agent),
    TOOLS_SYSTEM => ("tools.system", Scope::Agent),
    TOOLS_CAMERA => ("tools.camera", Scope::Agent),
    TOOLS_APPS => ("tools.apps", Scope::Agent),
    TOOLS_FILESYSTEM_OPERATIONS => ("tools.filesystem.operations", Scope::Agent),
    TOOLS_HTTP => ("tools.http", Scope::Agent),
    TOOLS_EMAIL => ("tools.email", Scope::Agent),
    TOOLS_AUDIO_TRANSCRIPTION => ("tools.audio.transcription", Scope::Agent),
    TOOLS_CHARTS => ("tools.charts", Scope::Agent),
    TOOLS_OFFICE => ("tools.office", Scope::Agent),
    TOOLS_AUDIO_SPEECH => ("tools.audio.speech", Scope::Agent),
    TOOLS_OCR => ("tools.ocr", Scope::Agent),
    TOOLS_IMAGES => ("tools.images", Scope::Agent),
    TOOLS_VIDEO => ("tools.video", Scope::Agent),
    TOOLS_CRYPTO => ("tools.crypto", Scope::Agent),
    TOOLS_NETWORK => ("tools.network", Scope::Agent),
    TOOLS_KNOWLEDGE => ("tools.knowledge", Scope::Agent),
    TOOLS_STREAMS => ("tools.streams", Scope::Agent),
    TOOLS_ALERTS => ("tools.alerts", Scope::Agent),
    TOOLS_COMMUNITY => ("tools.community", Scope::Agent),
    TOOLS_MEMORY_MAINTENANCE => ("tools.memory.maintenance", Scope::Agent),
    TOOLS_TOGGLES => ("tools.toggles", Scope::Agent),
    TOOLS_TERMUX => ("tools.termux", Scope::Agent),
    TOOLS_SESSIONS_RECALL => ("tools.sessions.recall", Scope::Agent),
    TOOLS_NAPCAT_GROUPS => ("tools.napcat.groups", Scope::Agent),
    TOOLS_NAPCAT_USERS => ("tools.napcat.users", Scope::Agent),
    TOOLS_NAPCAT_MESSAGES => ("tools.napcat.messages", Scope::Agent),
    TOOLS_NAPCAT_EXTENSIONS => ("tools.napcat.extensions", Scope::Agent),
    TOOLS_MCP => ("tools.mcp", Scope::Agent),
    CHANNEL_TELEGRAM => ("channel.telegram", Scope::Process),
    CHANNEL_WHATSAPP => ("channel.whatsapp", Scope::Process),
    CHANNEL_FEISHU => ("channel.feishu", Scope::Process),
    CHANNEL_SLACK => ("channel.slack", Scope::Process),
    CHANNEL_DISCORD => ("channel.discord", Scope::Process),
    CHANNEL_DINGTALK => ("channel.dingtalk", Scope::Process),
    CHANNEL_WECOM => ("channel.wecom", Scope::Process),
    CHANNEL_LARK => ("channel.lark", Scope::Process),
    CHANNEL_QQ => ("channel.qq", Scope::Process),
    CHANNEL_NAPCAT => ("channel.napcat", Scope::Process),
    CHANNEL_WEIXIN => ("channel.weixin", Scope::Process),
    JOB_CRON => ("job.cron", Scope::Agent),
    JOB_CORE_EVOLUTION => ("job.core_evolution", Scope::Agent),
    JOB_SKILL_EVOLUTION => ("job.skill_evolution", Scope::Agent),
    JOB_HEARTBEAT => ("job.heartbeat", Scope::Process),
    JOB_GHOST_MAINTENANCE => ("job.ghost_maintenance", Scope::Process),
}

pub fn resolve_selection<Id: Copy + Ord, Name: AsRef<str>>(
    only: Option<&[Name]>,
    exclude: &[Name],
    path: &str,
    scope: Scope,
    catalog: &[(Id, &'static str, Scope)],
    available: &BTreeSet<Id>,
    parent: &BTreeSet<Id>,
) -> anyhow::Result<BTreeSet<Id>> {
    let parse = |field: &str, index: usize, name: &str| -> anyhow::Result<Id> {
        let &(id, _, plugin_scope) = catalog
            .iter()
            .find(|(_, candidate, _)| *candidate == name)
            .with_context(|| format!("{path}.{field}[{index}]: unknown plugin '{name}'"))?;
        if !available.contains(&id) {
            bail!("{path}.{field}[{index}]: plugin '{name}' is unavailable in this build");
        }
        if scope == Scope::Agent && plugin_scope == Scope::Process {
            bail!("{path}.{field}[{index}]: '{name}' is a process plugin, not an agent plugin");
        }
        Ok(id)
    };

    let mut selected = BTreeSet::new();
    if let Some(only) = only {
        for (index, name) in only.iter().enumerate() {
            let name = name.as_ref();
            let id = parse("only", index, name)?;
            if !parent.contains(&id) {
                bail!("{path}.only[{index}]: '{name}' is disabled by the parent plan");
            }
            if !selected.insert(id) {
                bail!("{path}.only[{index}]: duplicate plugin '{name}'");
            }
        }
    } else {
        for &(id, _, plugin_scope) in catalog {
            if parent.contains(&id) && (scope == Scope::Process || plugin_scope == Scope::Agent) {
                selected.insert(id);
            }
        }
    }

    let mut excluded = BTreeSet::new();
    for (index, name) in exclude.iter().enumerate() {
        let name = name.as_ref();
        let id = parse("exclude", index, name)?;
        if only.is_some() && selected.contains(&id) {
            bail!("{path}.exclude[{index}]: '{name}' appears in both only and exclude");
        }
        if !excluded.insert(id) {
            bail!("{path}.exclude[{index}]: duplicate plugin '{name}'");
        }
        selected.remove(&id);
    }
    Ok(selected)
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PluginSelection {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub only: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exclude: Vec<String>,
}

impl PluginSelection {
    pub fn is_default(&self) -> bool {
        self.only.is_none() && self.exclude.is_empty()
    }

    pub fn resolve(
        &self,
        parent: &BTreeSet<String>,
        agent: bool,
        path: &str,
    ) -> Result<BTreeSet<String>> {
        let available = PUBLIC_PLUGINS.iter().map(|&(id, _)| id).collect();
        let parent = parent.iter().map(String::as_str).collect();
        resolve_selection(
            self.only.as_deref(),
            &self.exclude,
            path,
            if agent { Scope::Agent } else { Scope::Process },
            CONFIG_CATALOG,
            &available,
            &parent,
        )
        .map(|selected| selected.into_iter().map(str::to_owned).collect())
        .map_err(|error| Error::Config(error.to_string()))
    }

    pub fn intersect(&self, local: &Self) -> Self {
        let mut exclude: BTreeSet<_> = self.exclude.iter().chain(&local.exclude).cloned().collect();
        let only = match (&self.only, &local.only) {
            (None, None) => None,
            (Some(ids), None) | (None, Some(ids)) => Some(ids.clone()),
            (Some(parent), Some(child)) => Some(
                child
                    .iter()
                    .filter(|id| parent.contains(id))
                    .cloned()
                    .collect(),
            ),
        }
        .map(|ids: Vec<String>| ids.into_iter().filter(|id| !exclude.contains(id)).collect());
        Self {
            only,
            exclude: std::mem::take(&mut exclude).into_iter().collect(),
        }
    }
}

pub(super) fn validate(config: &super::Config) -> Result<()> {
    let available = PUBLIC_PLUGINS.iter().map(|&(id, _)| id.into()).collect();
    let host = config.plugins.resolve(&available, false, "plugins")?;
    let defaults =
        config
            .agents
            .defaults
            .plugins
            .resolve(&host, true, "agents.defaults.plugins")?;
    for agent in &config.agents.list {
        agent.plugins.resolve(
            &defaults,
            true,
            &format!("agents.list[{}].plugins", agent.id),
        )?;
    }
    Ok(())
}
