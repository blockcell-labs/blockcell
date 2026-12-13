use super::plugin_plan::HostPluginPlan;
use anyhow::Context;
use blockcell_core::plugin::{Catalog, Contribution, Descriptor, Scope};
use blockcell_core::{Config, Paths};
use blockcell_providers::ProviderPool;
use std::collections::BTreeSet;
use std::sync::Arc;
use tokio::sync::broadcast;
use tokio::task::JoinHandle;

mod blocking;
pub(super) mod evolution_worker;
mod ghost;
pub(super) mod heartbeat;
pub(super) mod skill_evolution_worker;

use blockcell_core::config::plugins::{
    JOB_CORE_EVOLUTION, JOB_CRON, JOB_GHOST_MAINTENANCE, JOB_HEARTBEAT, JOB_SKILL_EVOLUTION,
};

macro_rules! job_descriptor {
    ($id:ident, $scope:ident) => {
        Descriptor {
            id: $id,
            scope: Scope::$scope,
            requires: &[],
            contributions: &[Contribution::Port($id)],
            replacement: None,
        }
    };
}

pub(super) const AGENT_JOBS: &[Descriptor] = &[
    job_descriptor!(JOB_CRON, Agent),
    job_descriptor!(JOB_CORE_EVOLUTION, Agent),
    job_descriptor!(JOB_SKILL_EVOLUTION, Agent),
];

pub(super) const DREAM_DESCRIPTOR: Descriptor = Descriptor {
    id: blockcell_core::config::plugins::JOB_DREAM,
    scope: Scope::Process,
    requires: &[],
    contributions: &[Contribution::Port(
        blockcell_core::config::plugins::JOB_DREAM,
    )],
    replacement: None,
};

#[derive(Clone, Copy)]
pub(super) enum JobEntry {
    Interactive,
    Gateway,
}

#[derive(Clone, Copy)]
pub(super) enum JobCriticality {
    Critical,
    Optional,
}

#[must_use]
pub(super) enum JobStart {
    Started(JoinHandle<()>),
    Excluded,
    Disabled,
    Unavailable,
}

#[derive(Clone, Copy)]
pub(super) struct ProcessJobContext<'a> {
    pub(super) inbound: Option<&'a tokio::sync::mpsc::Sender<blockcell_core::InboundMessage>>,
    pub(super) host: &'a HostPluginPlan,
    pub(super) config: &'a Config,
    pub(super) paths: &'a Paths,
    pub(super) pool: Option<&'a Arc<ProviderPool>>,
    pub(super) shutdown: &'a broadcast::Sender<()>,
    pub(super) entry: JobEntry,
}

pub(super) struct ProcessJobRegistration {
    pub(super) descriptor: Descriptor,
    pub(super) worker_name: &'static str,
    pub(super) criticality: JobCriticality,
    pub(super) excluded_message: &'static str,
    pub(super) start: fn(ProcessJobContext<'_>) -> anyhow::Result<JobStart>,
}

pub(super) const PROCESS_JOBS: &[ProcessJobRegistration] = &[
    ProcessJobRegistration {
        descriptor: DREAM_DESCRIPTOR,
        worker_name: "dream",
        criticality: JobCriticality::Critical,
        excluded_message: "[dream] Dream service not started: job.dream excluded by host plan",
        start: start_dream,
    },
    ProcessJobRegistration {
        descriptor: job_descriptor!(JOB_HEARTBEAT, Process),
        worker_name: "heartbeat",
        criticality: JobCriticality::Optional,
        excluded_message: "job.heartbeat excluded by host plan",
        start: |context| {
            let Some(inbound) = context.inbound else {
                return Ok(JobStart::Unavailable);
            };
            let service = Arc::new(heartbeat::HeartbeatService::new(
                context.paths.clone(),
                inbound.clone(),
            ));
            Ok(JobStart::Started(tokio::spawn(
                service.run_loop(context.shutdown.subscribe()),
            )))
        },
    },
    ProcessJobRegistration {
        descriptor: job_descriptor!(JOB_GHOST_MAINTENANCE, Process),
        worker_name: "ghost",
        criticality: JobCriticality::Optional,
        excluded_message: "job.ghost_maintenance excluded by host plan",
        start: |context| {
            let Some(inbound) = context.inbound else {
                return Ok(JobStart::Unavailable);
            };
            let config = ghost::GhostMaintenanceServiceConfig::from_config(context.config);
            let service =
                ghost::GhostMaintenanceService::new(config, context.paths.clone(), inbound.clone());
            Ok(JobStart::Started(tokio::spawn(
                service.run_loop(context.shutdown.subscribe()),
            )))
        },
    },
];

fn start_dream(context: ProcessJobContext<'_>) -> anyhow::Result<JobStart> {
    Ok(match context.entry {
        JobEntry::Interactive => super::runtime_dream::start_dream(
            context.host,
            context.config,
            context.paths.clone(),
            context.pool.cloned(),
            context.shutdown,
        ),
        JobEntry::Gateway => super::runtime_dream::start_gateway_dream_with(
            context.host,
            context.config,
            context.paths.clone(),
            context.shutdown,
            blockcell_providers::create_provider_pool,
            super::runtime_dream::start_dream,
        ),
    })
}

fn selected_job_ids(host: &HostPluginPlan) -> BTreeSet<&'static str> {
    PROCESS_JOBS
        .iter()
        .map(|job| job.descriptor.id)
        .filter(|&id| host.contains(super::plugin_plan::PluginId::Process(id)))
        .collect()
}

pub(super) fn start_process_jobs(
    context: ProcessJobContext<'_>,
    attach: impl FnMut(&ProcessJobRegistration, JoinHandle<()>),
) -> anyhow::Result<()> {
    let selected = selected_job_ids(context.host);
    start_registered_jobs(PROCESS_JOBS, &selected, context, attach)
}

pub(super) fn job_descriptors(
    registrations: &[ProcessJobRegistration],
) -> anyhow::Result<Vec<Descriptor>> {
    let descriptors: Vec<_> = registrations.iter().map(|job| job.descriptor).collect();
    let mut worker_names = BTreeSet::new();
    for registration in registrations {
        anyhow::ensure!(
            !registration.worker_name.trim().is_empty()
                && worker_names.insert(registration.worker_name),
            "jobs.catalog: empty or duplicate worker name '{}'",
            registration.worker_name
        );
    }
    for descriptor in &descriptors {
        anyhow::ensure!(
            descriptor.scope == Scope::Process,
            "jobs.catalog: '{}' is not a process job",
            descriptor.id
        );
    }
    Ok(descriptors)
}

fn start_registered_jobs(
    registrations: &[ProcessJobRegistration],
    selected: &BTreeSet<&'static str>,
    context: ProcessJobContext<'_>,
    mut attach: impl FnMut(&ProcessJobRegistration, JoinHandle<()>),
) -> anyhow::Result<()> {
    let descriptors = job_descriptors(registrations)?;
    let validated = Catalog::new(&descriptors)?.validate(selected, Scope::Process, "jobs")?;
    anyhow::ensure!(
        validated
            .resolutions
            .iter()
            .all(|resolution| resolution.providers.len() == 1),
        "jobs.catalog: implementation replacement requires an explicit job adapter"
    );
    for registration in registrations {
        if !selected.contains(registration.descriptor.id) {
            tracing::info!(
                plugin = registration.descriptor.id,
                "{}",
                registration.excluded_message
            );
        }
    }
    let mut started = BTreeSet::new();
    for id in validated.ordered {
        let registration = registrations
            .iter()
            .find(|job| job.descriptor.id == id)
            .expect("validated job has a registration");
        let worker = registration.worker_name;
        if let Some(dependency) = registration
            .descriptor
            .requires
            .iter()
            .copied()
            .find(|dependency| !started.contains(*dependency))
        {
            tracing::info!(
                plugin = id,
                worker,
                dependency,
                "Process job skipped: required job did not start"
            );
            continue;
        }
        let outcome = (registration.start)(context)
            .with_context(|| format!("failed to start process job '{worker}' ({id})"))?;
        match outcome {
            JobStart::Started(handle) => {
                attach(registration, handle);
                started.insert(id);
            }
            JobStart::Excluded => {
                tracing::info!(plugin = id, worker, "{}", registration.excluded_message)
            }
            JobStart::Disabled => tracing::info!(plugin = id, worker, "Process job disabled"),
            JobStart::Unavailable => tracing::warn!(plugin = id, worker, "Process job unavailable"),
        }
    }
    Ok(())
}

#[cfg(test)]
mod delivery_tests;
#[cfg(test)]
mod tests;
