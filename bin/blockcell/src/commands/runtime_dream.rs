use super::plugin_plan::{HostPluginPlan, PluginId};
use super::runtime_jobs::JobStart;
use blockcell_core::{Config, Paths};
use blockcell_dream::{DreamService, DreamServiceConfig};
use blockcell_providers::ProviderPool;
use std::future::Future;
use std::sync::Arc;
use tokio::sync::broadcast;
use tracing::{info, warn};

#[cfg(test)]
mod gateway_tests;

pub(super) fn start_gateway_dream_with<Factory, Start>(
    plan: &HostPluginPlan,
    config: &Config,
    paths: Paths,
    shutdown: &broadcast::Sender<()>,
    create_pool: Factory,
    start: Start,
) -> super::runtime_jobs::JobStart
where
    Factory: FnOnce(&Config) -> anyhow::Result<Arc<blockcell_providers::ProviderPool>>,
    Start: FnOnce(
        &HostPluginPlan,
        &Config,
        Paths,
        Option<Arc<blockcell_providers::ProviderPool>>,
        &broadcast::Sender<()>,
    ) -> super::runtime_jobs::JobStart,
{
    if !plan.contains(PluginId::JOB_DREAM) || !config.memory.memory_system.layer6.enabled {
        return start_dream(plan, config, paths, None, shutdown);
    }
    let pool = config
        .config_for_agent("default")
        .and_then(|default_config| match create_pool(&default_config) {
            Ok(pool) => Some(pool),
            Err(error) => {
                warn!(
                    "Failed to create provider pool for Dream service: {}",
                    error
                );
                None
            }
        });
    if let Some(pool) = pool {
        start(plan, config, paths, Some(pool), shutdown)
    } else {
        let decision = plan.decision(PluginId::JOB_DREAM);
        let activation = decision.activation(config.memory.memory_system.layer6.enabled, false);
        warn!(
            plugin = decision.id,
            activation = activation.code(),
            "[dream] Dream service not started: no provider pool available"
        );
        super::runtime_jobs::JobStart::Unavailable
    }
}

pub(super) fn start_dream(
    plan: &HostPluginPlan,
    config: &Config,
    paths: Paths,
    pool: Option<Arc<ProviderPool>>,
    shutdown: &broadcast::Sender<()>,
) -> JobStart {
    start_dream_with(plan, config, paths, pool, shutdown, |config, paths| {
        let service =
            DreamService::with_runner(config, paths, blockcell_host_services::dream_runner());
        move |receiver| service.run_loop(receiver)
    })
}

fn start_dream_with<Build, Run, Task>(
    plan: &HostPluginPlan,
    config: &Config,
    paths: Paths,
    pool: Option<Arc<ProviderPool>>,
    shutdown: &broadcast::Sender<()>,
    build: Build,
) -> JobStart
where
    Build: FnOnce(DreamServiceConfig, Paths) -> Run,
    Run: FnOnce(broadcast::Receiver<()>) -> Task,
    Task: Future<Output = ()> + Send + 'static,
{
    let layer = &config.memory.memory_system.layer6;
    let decision = plan.decision(PluginId::JOB_DREAM);
    let activation = decision.activation(layer.enabled, pool.is_some());
    info!(
        plugin = decision.id,
        selection = ?decision.state,
        activation = activation.code(),
        "Resolved Dream construction prerequisites"
    );
    if !plan.contains(PluginId::JOB_DREAM) {
        info!("[dream] Dream service not started: job.dream excluded by host plan");
        return JobStart::Excluded;
    }
    if !layer.enabled {
        info!("[dream] Dream service not started: layer6 disabled");
        return JobStart::Disabled;
    }
    let service = build(
        DreamServiceConfig {
            enabled: layer.enabled,
            check_interval_secs: layer.check_interval_secs,
            time_gate_threshold_hours: layer.time_gate_threshold_hours as f64,
            session_gate_threshold: layer.session_gate_threshold,
            timeout_secs: layer.timeout_secs,
            provider_pool: pool,
        },
        paths,
    );
    let task = tokio::spawn(service(shutdown.subscribe()));
    info!("[dream] Dream service started for cross-session knowledge consolidation");
    JobStart::Started(task)
}

#[cfg(test)]
mod business_tests;

#[cfg(test)]
mod tests;
