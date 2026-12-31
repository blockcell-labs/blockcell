use super::{
    gateway,
    plugin_plan::{HostPluginPlan, Selection},
    skills,
};
use blockcell_core::{logging, Paths};

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "subprocess driver for tests/plugin_skill_plans.py"]
async fn run_skill_entry() -> anyhow::Result<()> {
    let (case, entry, arg): (String, String, String) =
        serde_json::from_str(&std::env::var("BLOCKCELL_TEST_SKILL_CASE")?)?;
    let all = Selection::default();
    let exclude = Selection {
        exclude: &["tools.data"],
        ..all
    };
    let (root, defaults, local) = match case.as_str() {
        "enabled" => (all, all, all),
        "root" => (exclude, all, all),
        "defaults" => (all, exclude, all),
        "default_agent" => (all, all, exclude),
        _ => anyhow::bail!("unknown fixture case"),
    };
    let host = HostPluginPlan::compile(root, defaults)?;
    let agent = host.agent("default", local)?;
    match entry.as_str() {
        "fixture" => skills::test_all_with_plan(&arg, None, true, &agent).await,
        "learn" => skills::learn_with_plan(&arg, &agent).await,
        "gateway" => {
            logging::init_logging(&Paths::new().logs_dir(), "info", true, false)
                .map_err(anyhow::Error::msg)?;
            gateway::run_with_plan(
                Some("127.0.0.1".into()),
                Some(arg.parse()?),
                host,
                local,
                false,
                crate::Distribution::Standalone,
            )
            .await
        }
        _ => anyhow::bail!("unknown fixture entry"),
    }
}
