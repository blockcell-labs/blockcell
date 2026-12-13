use super::{HostPluginPlan, PluginId, Selection};
use crate::commands::agent_catalog::build_agent_tool_registry;
use blockcell_core::Config;
use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc,
};

const DATA: &str = "tools.data";
const DREAM: &str = "job.dream";

#[derive(Default)]
struct Starts {
    factories: AtomicUsize,
    workers: AtomicUsize,
}

async fn assemble(
    host: Selection<'_>,
    defaults: Selection<'_>,
    local: Selection<'_>,
    available: &[PluginId],
    starts: &Arc<Starts>,
) -> anyhow::Result<()> {
    let plan = HostPluginPlan::compile_available(host, defaults, available)?;
    let agent = plan.agent("support", local)?;
    starts.factories.fetch_add(1, Ordering::SeqCst);
    let registry = build_agent_tool_registry(&agent, &Config::default(), None).await?;
    assert!(registry.get("read_file").is_some());
    starts.workers.fetch_add(1, Ordering::SeqCst);
    tokio::spawn(async move {
        drop(registry);
    })
    .await?;
    Ok(())
}

#[tokio::test]
async fn invalid_selections_never_reach_the_real_registry_factory_or_worker() {
    let all = Selection::default();
    let only = |ids| Selection {
        only: Some(ids),
        ..all
    };
    let exclude = |ids| Selection {
        exclude: ids,
        ..all
    };
    let conflict = Selection {
        only: Some(&[DATA]),
        exclude: &[DATA],
    };
    let mut cases = Vec::new();
    for (invalid, suffix, id, reason) in [
        (only(&["missing"]), "only[0]", "missing", "unknown"),
        (only(&[DATA, DATA]), "only[1]", DATA, "duplicate"),
        (exclude(&[DATA, DATA]), "exclude[1]", DATA, "duplicate"),
        (conflict, "exclude[0]", DATA, "both only and exclude"),
    ] {
        cases.extend([
            (invalid, all, all, format!("plugins.{suffix}"), id, reason),
            (
                all,
                invalid,
                all,
                format!("agents.defaults.plugins.{suffix}"),
                id,
                reason,
            ),
            (
                all,
                all,
                invalid,
                format!("agents.list[support].plugins.{suffix}"),
                id,
                reason,
            ),
        ]);
    }
    cases.extend([
        (
            all,
            only(&[DREAM]),
            all,
            "agents.defaults.plugins.only[0]".into(),
            DREAM,
            "process",
        ),
        (
            all,
            all,
            exclude(&[DREAM]),
            "agents.list[support].plugins.exclude[0]".into(),
            DREAM,
            "process",
        ),
        (
            exclude(&[DATA]),
            only(&[DATA]),
            all,
            "agents.defaults.plugins.only[0]".into(),
            DATA,
            "parent",
        ),
        (
            all,
            exclude(&[DATA]),
            only(&[DATA]),
            "agents.list[support].plugins.only[0]".into(),
            DATA,
            "parent",
        ),
    ]);
    for (host, defaults, local, path, id, reason) in cases {
        let starts = Arc::new(Starts::default());
        let error = assemble(
            host,
            defaults,
            local,
            &super::public_ids().collect::<Vec<_>>(),
            &starts,
        )
        .await
        .unwrap_err()
        .to_string();
        for expected in [path.as_str(), id, reason] {
            assert!(error.contains(expected), "{error:?} lacks {expected:?}");
        }
        assert_eq!(starts.factories.load(Ordering::SeqCst), 0, "{error}");
        assert_eq!(starts.workers.load(Ordering::SeqCst), 0, "{error}");
    }
    for (host, defaults, local, path) in [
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
        let starts = Arc::new(Starts::default());
        let error = assemble(host, defaults, local, &[PluginId::JOB_DREAM], &starts)
            .await
            .unwrap_err()
            .to_string();
        for expected in [path, DATA, "unavailable"] {
            assert!(error.contains(expected), "{error:?} lacks {expected:?}");
        }
        assert_eq!(starts.factories.load(Ordering::SeqCst), 0, "{error}");
        assert_eq!(starts.workers.load(Ordering::SeqCst), 0, "{error}");
    }
}

#[tokio::test]
async fn valid_plan_control_reaches_the_registry_factory_and_worker_once() {
    let starts = Arc::new(Starts::default());
    assemble(
        Selection::default(),
        Selection::default(),
        Selection::default(),
        &super::public_ids().collect::<Vec<_>>(),
        &starts,
    )
    .await
    .unwrap();
    assert_eq!(starts.factories.load(Ordering::SeqCst), 1);
    assert_eq!(starts.workers.load(Ordering::SeqCst), 1);
}
