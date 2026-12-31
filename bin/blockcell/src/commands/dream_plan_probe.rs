use super::{
    agent, gateway,
    plugin_plan::{HostPluginPlan, Selection},
};
use blockcell_core::{logging, Paths};

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "subprocess driver for tests/plugin_dream_plans.py"]
async fn run_dream_entry() -> anyhow::Result<()> {
    let (case, entry, arg): (String, String, String) =
        serde_json::from_str(&std::env::var("BLOCKCELL_TEST_DREAM_CASE")?)?;
    logging::init_logging(&Paths::new().logs_dir(), "info", true, false)
        .map_err(anyhow::Error::msg)?;
    let root = match case.as_str() {
        "enabled" | "legacy_disabled" | "legacy_disabled_cli" => Selection::default(),
        "excluded" | "excluded_disabled" => Selection {
            exclude: &["job.dream"],
            ..Selection::default()
        },
        _ => anyhow::bail!("unknown Dream fixture case"),
    };
    let host = HostPluginPlan::compile(root, Selection::default())?;
    match entry.as_str() {
        "gateway" => {
            gateway::run_with_plan(
                Some("127.0.0.1".into()),
                Some(arg.parse()?),
                host,
                Selection::default(),
                false,
                crate::Distribution::Standalone,
            )
            .await
        }
        "interactive" => {
            agent::run_with_plan(None, Some(arg), None, None, None, false, None, host).await
        }
        "oneshot" | "background" => {
            agent::run_with_plan(
                Some("Dream one-shot fixture".into()),
                Some(arg),
                None,
                None,
                None,
                entry == "background",
                None,
                host,
            )
            .await
        }
        _ => anyhow::bail!("unknown Dream fixture entry"),
    }
}
