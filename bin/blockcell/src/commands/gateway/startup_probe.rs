use std::{net::SocketAddr, path::Path, time::Duration};

use blockcell_core::{logging, Paths};
use serde_json::json;

const DIRECTORY: &str = "BLOCKCELL_TEST_STARTUP_DIR";
const PHASE: &str = "BLOCKCELL_TEST_STARTUP_PHASE";

async fn run_local_gateway(port: u16) -> anyhow::Result<()> {
    super::run(
        Some("127.0.0.1".into()),
        Some(port),
        false,
        crate::Distribution::Standalone,
    )
    .await
}

async fn wait_for(path: &Path, seconds: u64) -> anyhow::Result<()> {
    tokio::time::timeout(Duration::from_secs(seconds), async {
        while !path.exists() {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .map_err(|_| anyhow::anyhow!("startup probe timed out waiting for {}", path.display()))
}

fn write_json(path: &Path, value: serde_json::Value) -> anyhow::Result<()> {
    let temporary = path.with_extension("tmp");
    std::fs::write(&temporary, serde_json::to_vec(&value)?)?;
    std::fs::rename(temporary, path)?;
    Ok(())
}

pub(super) async fn checkpoint(phase: &str, address: Option<SocketAddr>) -> anyhow::Result<()> {
    let Ok(directory) = std::env::var(DIRECTORY) else {
        return Ok(());
    };
    if std::env::var(PHASE).ok().as_deref() != Some(phase) {
        return Ok(());
    }
    let directory = Path::new(&directory);
    write_json(
        &directory.join("ready.json"),
        json!({"phase": phase, "address": address, "pid": std::process::id()}),
    )?;
    wait_for(&directory.join("release"), 15).await
}

async fn wait_for_port(port: u16) -> anyhow::Result<()> {
    tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            if tokio::net::TcpStream::connect(("127.0.0.1", port))
                .await
                .is_ok()
            {
                return;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .map_err(|_| anyhow::anyhow!("startup probe timed out waiting for port {port}"))
}

/// Drive a gateway in-process until it serves, then cancel the entry future while
/// a named agent's model reply is still withheld. Reports the live-task count right
/// after the cancellation and again once the withheld reply is released.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "subprocess driver for tests/plugin_gateway_cancel.py"]
async fn run_cancelled_entry() -> anyhow::Result<()> {
    let directory = std::env::var(DIRECTORY)?;
    let directory = Path::new(&directory);
    let port = std::env::var("BLOCKCELL_TEST_STARTUP_PORT")?.parse()?;
    logging::init_logging(&Paths::new().logs_dir(), "info", true, false)
        .map_err(anyhow::Error::msg)?;
    let metrics = tokio::runtime::Handle::current().metrics();
    let baseline = metrics.num_alive_tasks();
    let entry = tokio::spawn(run_local_gateway(port));
    wait_for_port(port).await?;
    write_json(
        &directory.join("ready.json"),
        json!({"port": port, "pid": std::process::id(), "baseline": baseline}),
    )?;
    wait_for(&directory.join("abort"), 30).await?;
    entry.abort();
    let cancelled = entry.await.is_err();
    tokio::time::sleep(Duration::from_millis(500)).await;
    let alive = metrics.num_alive_tasks();
    write_json(
        &directory.join("aborted.json"),
        json!({"cancelled": cancelled, "baseline": baseline, "alive": alive,
            "delta": alive.saturating_sub(baseline), "pid": std::process::id()}),
    )?;
    wait_for(&directory.join("released"), 30).await?;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while metrics.num_alive_tasks() > baseline && tokio::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let settled = metrics.num_alive_tasks();
    write_json(
        &directory.join("settled.json"),
        json!({"baseline": baseline, "alive": settled,
            "delta": settled.saturating_sub(baseline), "pid": std::process::id()}),
    )?;
    wait_for(&directory.join("finish"), 30).await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "subprocess driver for tests/plugin_startup_rollback.py"]
async fn run_startup_entry() -> anyhow::Result<()> {
    let directory = std::env::var(DIRECTORY)?;
    let directory = Path::new(&directory);
    let port = std::env::var("BLOCKCELL_TEST_STARTUP_PORT")?.parse()?;
    logging::init_logging(&Paths::new().logs_dir(), "info", true, false)
        .map_err(anyhow::Error::msg)?;
    let metrics = tokio::runtime::Handle::current().metrics();
    let baseline = metrics.num_alive_tasks();
    let error = run_local_gateway(port)
        .await
        .expect_err("the occupied listener must fail startup");
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while metrics.num_alive_tasks() > baseline && tokio::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let alive = metrics.num_alive_tasks();
    write_json(
        &directory.join("returned.json"),
        json!({"error": error.to_string(), "baseline": baseline, "alive": alive,
            "delta": alive.saturating_sub(baseline), "pid": std::process::id()}),
    )?;
    wait_for(&directory.join("retry"), 30).await?;
    std::env::remove_var(DIRECTORY);
    std::env::remove_var(PHASE);
    run_local_gateway(port).await?;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while metrics.num_alive_tasks() > baseline && tokio::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let alive = metrics.num_alive_tasks();
    write_json(
        &directory.join("retried.json"),
        json!({"pid": std::process::id(), "ok": true, "baseline": baseline,
            "alive": alive, "delta": alive.saturating_sub(baseline)}),
    )?;
    wait_for(&directory.join("finish"), 15).await
}
