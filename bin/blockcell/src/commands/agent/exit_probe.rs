use std::{path::Path, time::Duration};

use serde_json::json;

async fn wait_for(path: &Path) -> anyhow::Result<()> {
    tokio::time::timeout(Duration::from_secs(60), async {
        while !path.exists() {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "subprocess driver for tests/plugin_cli_exit.py"]
async fn run_exit_entry() -> anyhow::Result<()> {
    let directory = std::env::var("BLOCKCELL_TEST_CLI_EXIT_DIR")?;
    let directory = Path::new(&directory);
    let metrics = tokio::runtime::Handle::current().metrics();
    let baseline = metrics.num_alive_tasks();
    for (marker, report, gate) in [
        ("CLI failing exit probe", "returned.json", "retry"),
        ("CLI recovered exit probe", "retried.json", "finish"),
    ] {
        let result = super::run(
            Some(marker.into()),
            Some("support".into()),
            None,
            None,
            None,
            false,
            None,
        )
        .await;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while metrics.num_alive_tasks() > baseline && tokio::time::Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        let alive = metrics.num_alive_tasks();
        let value = json!({"pid": std::process::id(), "ok": result.is_ok(),
            "llm_failure": result.as_ref().err().is_some_and(|error| error.is::<super::oneshot::LlmFailure>()),
            "error": result.err().map(|error| format!("{error:#}")),
            "baseline": baseline, "alive": alive, "delta": alive.saturating_sub(baseline)});
        let temporary = directory.join("report.tmp");
        std::fs::write(&temporary, serde_json::to_vec(&value)?)?;
        std::fs::rename(temporary, directory.join(report))?;
        wait_for(&directory.join(gate)).await?;
    }
    Ok(())
}
