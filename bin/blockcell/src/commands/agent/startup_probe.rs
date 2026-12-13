use std::{path::Path, time::Duration};

use blockcell_core::{logging, Paths};
use serde_json::json;

const DIRECTORY: &str = "BLOCKCELL_TEST_CLI_STARTUP_DIR";

async fn wait_for(path: &Path) -> anyhow::Result<()> {
    tokio::time::timeout(Duration::from_secs(60), async {
        while !path.exists() {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .map_err(|_| anyhow::anyhow!("CLI startup probe timed out waiting for {}", path.display()))
}

fn write_json(path: &Path, value: serde_json::Value) -> anyhow::Result<()> {
    let temporary = path.with_extension("tmp");
    std::fs::write(&temporary, serde_json::to_vec(&value)?)?;
    std::fs::rename(temporary, path)?;
    Ok(())
}

pub(super) async fn checkpoint() -> anyhow::Result<()> {
    let Ok(directory) = std::env::var(DIRECTORY) else {
        return Ok(());
    };
    let directory = Path::new(&directory);
    write_json(
        &directory.join("ready.json"),
        json!({"pid": std::process::id(), "phase": "before_cron"}),
    )?;
    wait_for(&directory.join("release")).await
}

async fn settle(metrics: &tokio::runtime::RuntimeMetrics, baseline: usize) -> usize {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while metrics.num_alive_tasks() > baseline && tokio::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    metrics.num_alive_tasks()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "subprocess driver for tests/plugin_cli_rollback.py"]
async fn run_startup_entry() -> anyhow::Result<()> {
    let directory = std::env::var(DIRECTORY)?;
    let directory = Path::new(&directory);
    logging::init_logging(&Paths::new().logs_dir(), "info", true, false)
        .map_err(anyhow::Error::msg)?;
    let metrics = tokio::runtime::Handle::current().metrics();
    let baseline = metrics.num_alive_tasks();
    let error = super::run(None, Some("support".into()), None, None, None, false, None)
        .await
        .expect_err("the malformed named-agent CronStore must fail startup");
    let alive = settle(&metrics, baseline).await;
    write_json(
        &directory.join("returned.json"),
        json!({"error": format!("{error:#}"), "baseline": baseline, "alive": alive,
            "delta": alive.saturating_sub(baseline), "pid": std::process::id()}),
    )?;
    wait_for(&directory.join("retry")).await?;
    std::env::remove_var(DIRECTORY);
    let result = super::run(None, Some("support".into()), None, None, None, false, None).await;
    let alive = settle(&metrics, baseline).await;
    write_json(
        &directory.join("retried.json"),
        json!({"pid": std::process::id(), "ok": result.is_ok(),
            "error": result.as_ref().err().map(|error| format!("{error:#}")),
            "baseline": baseline, "alive": alive, "delta": alive.saturating_sub(baseline)}),
    )?;
    wait_for(&directory.join("finish")).await?;
    result
}
