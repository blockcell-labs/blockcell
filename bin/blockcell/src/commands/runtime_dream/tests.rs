use super::*;
use crate::commands::plugin_plan::Selection;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

#[derive(Default)]
struct Counts {
    constructed: AtomicUsize,
    started: AtomicUsize,
    exited: AtomicUsize,
}

async fn lifecycle(selected: bool, enabled: bool, with_pool: bool) -> anyhow::Result<()> {
    let directory = tempfile::tempdir()?;
    let root = Paths::with_base(directory.path().to_owned());
    let paths = root.for_agent("support");
    let plan = HostPluginPlan::compile(
        Selection {
            exclude: if selected { &[] } else { &["job.dream"] },
            ..Selection::default()
        },
        Selection::default(),
    )?;
    let mut config = Config::default();
    let layer = &mut config.memory.memory_system.layer6;
    layer.enabled = enabled;
    layer.check_interval_secs = 97;
    layer.time_gate_threshold_hours = 49;
    layer.session_gate_threshold = 13;
    layer.timeout_secs = 41;
    let pool = with_pool.then(|| ProviderPool::from_entries(Vec::new()));
    let expected_pool = pool.clone();
    let expected_activation = if !selected {
        "selection_disabled"
    } else if !enabled {
        "domain_disabled"
    } else if !with_pool {
        "backend_unavailable"
    } else {
        "eligible"
    };
    assert_eq!(
        plan.decision(PluginId::JOB_DREAM)
            .activation(enabled, pool.is_some())
            .code(),
        expected_activation
    );
    let counts = Arc::new(Counts::default());
    let observed = counts.clone();
    let expected_paths = paths.clone();
    let (shutdown, _) = broadcast::channel(1);
    let (started, ready) = tokio::sync::oneshot::channel();
    let task = start_dream_with(&plan, &config, paths, pool, &shutdown, move |cfg, paths| {
        observed.constructed.fetch_add(1, Ordering::SeqCst);
        assert_eq!(cfg.enabled, enabled);
        assert_eq!(cfg.check_interval_secs, 97);
        assert_eq!(cfg.time_gate_threshold_hours, 49.0);
        assert_eq!(cfg.session_gate_threshold, 13);
        assert_eq!(cfg.timeout_secs, 41);
        match (&cfg.provider_pool, &expected_pool) {
            (Some(actual), Some(expected)) => assert!(Arc::ptr_eq(actual, expected)),
            (None, None) => {}
            _ => panic!("provider pool changed"),
        }
        assert_eq!(paths.base, expected_paths.base);
        assert_eq!(paths.workspace(), expected_paths.workspace());
        assert_ne!(paths.base, root.base);
        let service =
            DreamService::with_runner(cfg, paths, blockcell_host_services::dream_runner());
        move |receiver| async move {
            observed.started.fetch_add(1, Ordering::SeqCst);
            let _ = started.send(());
            service.run_loop(receiver).await;
            observed.exited.fetch_add(1, Ordering::SeqCst);
        }
    });
    let expected = usize::from(selected && enabled);
    let subscriptions = shutdown.receiver_count();
    match task {
        JobStart::Excluded => assert!(!selected),
        JobStart::Disabled => assert!(selected && !enabled),
        JobStart::Started(task) => {
            assert!(selected && enabled);
            tokio::time::timeout(Duration::from_secs(5), ready).await??;
            shutdown.send(())?;
            tokio::time::timeout(Duration::from_secs(5), task).await??;
        }
        JobStart::Unavailable => panic!("interactive Dream accepts an optional pool"),
    }
    assert_eq!(subscriptions, expected, "shutdown subscriptions");
    assert_eq!(counts.constructed.load(Ordering::SeqCst), expected);
    assert_eq!(counts.started.load(Ordering::SeqCst), expected);
    assert_eq!(counts.exited.load(Ordering::SeqCst), expected);
    assert_eq!(shutdown.receiver_count(), 0);
    Ok(())
}

#[tokio::test]
async fn excluded_dream_has_zero_constructions_subscriptions_starts_and_exits() -> anyhow::Result<()>
{
    for enabled in [false, true] {
        for with_pool in [false, true] {
            lifecycle(false, enabled, with_pool).await?;
        }
    }
    Ok(())
}

#[tokio::test]
async fn selected_dream_uses_supplied_pool_paths_and_layer6_settings() -> anyhow::Result<()> {
    lifecycle(true, true, true).await
}

#[tokio::test]
async fn selected_dream_without_pool_runs_and_shuts_down() -> anyhow::Result<()> {
    lifecycle(true, true, false).await
}

#[tokio::test]
async fn layer6_disabled_has_no_construction_subscription_or_worker() -> anyhow::Result<()> {
    for with_pool in [false, true] {
        lifecycle(true, false, with_pool).await?;
    }
    Ok(())
}

#[tokio::test]
async fn shared_api_returns_no_handle_or_subscription_when_excluded() -> anyhow::Result<()> {
    let directory = tempfile::tempdir()?;
    let plan = HostPluginPlan::compile(
        Selection {
            exclude: &["job.dream"],
            ..Selection::default()
        },
        Selection::default(),
    )?;
    let (shutdown, _) = broadcast::channel(1);
    let task = start_dream(
        &plan,
        &Config::default(),
        Paths::with_base(directory.path().to_owned()),
        None,
        &shutdown,
    );
    assert!(matches!(task, JobStart::Excluded));
    assert_eq!(shutdown.receiver_count(), 0);
    Ok(())
}
