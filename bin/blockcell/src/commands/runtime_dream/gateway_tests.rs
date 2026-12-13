use super::*;
use crate::commands::plugin_plan::Selection;
use crate::commands::runtime_jobs::JobStart;
use blockcell_providers::ProviderPool;
use std::cell::Cell;
use std::time::Duration;

#[tokio::test]
async fn excluded_dream_never_constructs_default_pool_or_tracks_a_worker() -> anyhow::Result<()> {
    let directory = tempfile::tempdir()?;
    let plan = HostPluginPlan::compile(
        Selection {
            exclude: &["job.dream"],
            ..Selection::default()
        },
        Selection::default(),
    )?;
    let calls = Cell::new(0);
    let starts = Cell::new(0);
    let (shutdown, _) = broadcast::channel(1);
    let task = start_gateway_dream_with(
        &plan,
        &Config::default(),
        Paths::with_base(directory.path().to_owned()),
        &shutdown,
        |_| {
            calls.set(calls.get() + 1);
            Ok(ProviderPool::from_entries(Vec::new()))
        },
        |plan, config, paths, pool, shutdown| {
            starts.set(starts.get() + 1);
            start_dream(plan, config, paths, pool, shutdown)
        },
    );
    assert!(matches!(task, JobStart::Excluded));
    assert_eq!(calls.get(), 0, "default pool factory must be lazy");
    assert_eq!(starts.get(), 0);
    assert_eq!(shutdown.receiver_count(), 0);
    Ok(())
}

#[test]
fn disabled_dream_skips_default_pool_and_worker() -> anyhow::Result<()> {
    let directory = tempfile::tempdir()?;
    let mut config = Config::default();
    config.memory.memory_system.layer6.enabled = false;
    let (shutdown, _) = broadcast::channel(1);
    let result = start_gateway_dream_with(
        &HostPluginPlan::all_compiled()?,
        &config,
        Paths::with_base(directory.path().to_owned()),
        &shutdown,
        |_| panic!("disabled Dream must not create a provider pool"),
        |_, _, _, _, _| panic!("disabled Dream must not start a worker"),
    );
    assert!(matches!(result, JobStart::Disabled));
    assert_eq!(shutdown.receiver_count(), 0);
    Ok(())
}

#[tokio::test]
async fn selected_dream_constructs_one_default_pool_and_tracks_one_root_worker(
) -> anyhow::Result<()> {
    let directory = tempfile::tempdir()?;
    let paths = Paths::with_base(directory.path().to_owned());
    let mut config: Config = serde_json::from_value(serde_json::json!({
        "agents": {
            "defaults": { "model": "inherited-model" },
            "list": [
                { "id": "default", "model": "default-model", "provider": "default-provider" },
                { "id": "support", "model": "support-model", "provider": "support-provider" }
            ]
        }
    }))?;
    config.memory.memory_system.layer6.enabled = true;
    let calls = Cell::new(0);
    let starts = Cell::new(0);
    let pool = ProviderPool::from_entries(Vec::new());
    let (shutdown, _) = broadcast::channel(1);
    let task = start_gateway_dream_with(
        &HostPluginPlan::all_compiled()?,
        &config,
        paths.clone(),
        &shutdown,
        |resolved| {
            calls.set(calls.get() + 1);
            assert_eq!(resolved.agents.defaults.model, "default-model");
            assert_eq!(
                resolved.agents.defaults.provider.as_deref(),
                Some("default-provider")
            );
            Ok(pool.clone())
        },
        |plan, actual_config, actual_paths, actual_pool, actual_shutdown| {
            starts.set(starts.get() + 1);
            assert!(std::ptr::eq(actual_config, &config));
            assert!(std::ptr::eq(actual_shutdown, &shutdown));
            assert_eq!(actual_paths.base, paths.base);
            assert_eq!(actual_paths.workspace(), paths.workspace());
            assert!(Arc::ptr_eq(actual_pool.as_ref().unwrap(), &pool));
            start_dream(
                plan,
                actual_config,
                actual_paths,
                actual_pool,
                actual_shutdown,
            )
        },
    );
    assert_eq!(calls.get(), 1);
    assert_eq!(starts.get(), 1);
    assert_eq!(shutdown.receiver_count(), 1);
    let JobStart::Started(task) = task else {
        panic!("expected one tracked Dream worker");
    };
    shutdown.send(())?;
    tokio::time::timeout(Duration::from_secs(5), task).await??;
    assert_eq!(shutdown.receiver_count(), 0);
    Ok(())
}

#[tokio::test]
async fn pool_failure_preserves_gateway_degradation_without_a_dream_handle() -> anyhow::Result<()> {
    let directory = tempfile::tempdir()?;
    let calls = Cell::new(0);
    let (shutdown, _) = broadcast::channel(1);
    let task = start_gateway_dream_with(
        &HostPluginPlan::all_compiled()?,
        &Config::default(),
        Paths::with_base(directory.path().to_owned()),
        &shutdown,
        |_| {
            calls.set(calls.get() + 1);
            anyhow::bail!("fixture pool failure")
        },
        |_, _, _, _, _| panic!("pool failure must not start Dream"),
    );
    assert_eq!(calls.get(), 1);
    assert!(matches!(task, JobStart::Unavailable));
    assert_eq!(shutdown.receiver_count(), 0);
    Ok(())
}
