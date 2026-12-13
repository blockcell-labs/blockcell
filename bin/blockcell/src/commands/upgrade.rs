use blockcell_core::{Config, Paths};
use blockcell_updater::UpdateManager;
use std::time::Duration;
use tokio::sync::broadcast;

const AUTO_UPGRADE_START_DELAY: Duration = Duration::from_secs(30);

pub fn spawn_auto_upgrade_if_enabled(
    config: Config,
    paths: Paths,
    shutdown: broadcast::Receiver<()>,
) -> Option<tokio::task::JoinHandle<()>> {
    if !config.auto_upgrade.enabled {
        return None;
    }

    tracing::info!("Automatic update scheduled");
    Some(tokio::spawn(run_auto_upgrade_after(
        AUTO_UPGRADE_START_DELAY,
        shutdown,
        move || async move {
            let manager = UpdateManager::new(config, paths);
            if let Err(error) = manager.update_flow().await {
                tracing::warn!(error = %error, "Automatic update failed");
            }
        },
    )))
}

async fn run_auto_upgrade_after<F, Fut>(
    delay: Duration,
    mut shutdown: broadcast::Receiver<()>,
    update: F,
) where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    tokio::select! {
        biased;
        _ = shutdown.recv() => {
            tracing::info!("Automatic update cancelled before start");
            return;
        }
        _ = tokio::time::sleep(delay) => {}
    }
    tracing::info!("Automatic update started");
    update().await;
}

pub async fn check() -> anyhow::Result<()> {
    let paths = Paths::new();
    let config = Config::load_or_default(&paths)?;
    let manager = UpdateManager::new(config, paths);

    println!("Checking for updates...");

    match manager.check().await {
        Ok(Some(manifest)) => {
            println!("Update available!");
            println!("  Version: {}", manifest.version);
            println!("  Channel: {}", manifest.channel);
            println!("  Published: {}", manifest.published_at);
            if !manifest.notes.is_empty() {
                println!("  Notes: {}", manifest.notes);
            }
            println!();
            println!("Run `blockcell upgrade download` to download.");
        }
        Ok(None) => {
            println!("No updates available.");
        }
        Err(e) => {
            println!("Failed to check for updates: {}", e);
        }
    }

    Ok(())
}

pub async fn download() -> anyhow::Result<()> {
    let paths = Paths::new();
    let config = Config::load_or_default(&paths)?;
    let manager = UpdateManager::new(config, paths);

    println!("Checking for updates...");

    match manager.check().await {
        Ok(Some(manifest)) => {
            println!("Downloading version {}...", manifest.version);
            match manager.download(&manifest).await {
                Ok(path) => {
                    println!("Downloaded to: {}", path.display());
                    println!();
                    println!("Run `blockcell upgrade apply` to install.");
                }
                Err(e) => {
                    println!("Download failed: {}", e);
                }
            }
        }
        Ok(None) => {
            println!("No updates available.");
        }
        Err(e) => {
            println!("Failed to check for updates: {}", e);
        }
    }

    Ok(())
}

pub async fn apply(force: bool) -> anyhow::Result<()> {
    let paths = Paths::new();
    let config = Config::load_or_default(&paths)?;
    let manager = UpdateManager::new(config, paths);
    let staged = manager
        .staged_update()?
        .ok_or_else(|| anyhow::anyhow!("No downloaded update is ready to apply"))?;

    println!("Applying version {}...", staged.version);
    manager
        .apply_with_options(&staged.path, &staged.version, force)
        .await?;
    println!("Update applied successfully. Restart blockcell to use the new version.");
    Ok(())
}

pub async fn rollback(to: Option<String>) -> anyhow::Result<()> {
    let paths = Paths::new();
    let config = Config::load_or_default(&paths)?;
    let manager = UpdateManager::new(config, paths);

    match to.as_deref() {
        Some(version) => println!("Rolling back to version {}...", version),
        None => println!("Rolling back to the previous version..."),
    }
    manager.rollback(to.as_deref()).await?;
    println!("Rollback completed. Restart blockcell to use the restored version.");
    Ok(())
}

pub async fn status() -> anyhow::Result<()> {
    let paths = Paths::new();
    let config = Config::load_or_default(&paths)?;
    let manager = UpdateManager::new(config, paths);

    let status = manager.status().await?;

    println!("Upgrade Status");
    println!("==============");
    println!();
    println!("Current version: {}", status.current_version);

    if let Some(latest) = status.latest_version {
        println!("Latest version:  {}", latest);
    }

    if status.update_available {
        println!("Update available: yes");
    }

    if let Some(staging) = status.staging_path {
        println!("Staging path:    {}", staging.display());
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn auto_upgrade_task_respects_enabled_setting() {
        let paths = Paths::with_base(std::env::temp_dir().join(format!(
            "blockcell-auto-upgrade-test-{}",
            std::process::id()
        )));
        let mut config = Config::default();
        let (shutdown, _) = broadcast::channel(1);

        config.auto_upgrade.enabled = false;
        assert!(
            spawn_auto_upgrade_if_enabled(config.clone(), paths.clone(), shutdown.subscribe())
                .is_none()
        );

        config.auto_upgrade.enabled = true;
        let handle = spawn_auto_upgrade_if_enabled(config, paths, shutdown.subscribe())
            .expect("enabled auto-upgrade should start a task");
        shutdown.send(()).unwrap();
        tokio::time::timeout(Duration::from_secs(1), handle)
            .await
            .unwrap()
            .unwrap();
    }

    #[tokio::test]
    async fn shutdown_during_delay_does_not_construct_the_update() {
        let (shutdown, receiver) = broadcast::channel(1);
        shutdown.send(()).unwrap();
        tokio::time::timeout(
            Duration::from_secs(1),
            run_auto_upgrade_after(AUTO_UPGRADE_START_DELAY, receiver, || async {
                panic!("update factory must remain lazy during shutdown");
            }),
        )
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn shutdown_does_not_drop_an_update_that_has_already_started() {
        let (shutdown, receiver) = broadcast::channel(1);
        let (started_tx, started_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = tokio::sync::oneshot::channel();
        let completed = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let completion = completed.clone();
        let mut worker = Box::pin(run_auto_upgrade_after(
            Duration::ZERO,
            receiver,
            || async move {
                started_tx.send(()).unwrap();
                release_rx.await.unwrap();
                completion.store(true, std::sync::atomic::Ordering::SeqCst);
            },
        ));
        tokio::time::timeout(Duration::from_secs(1), async {
            tokio::select! {
                _ = started_rx => {}
                _ = &mut worker => panic!("update must wait for completion"),
            }
            shutdown.send(()).unwrap();
            assert!(futures::poll!(&mut worker).is_pending());
            assert!(!completed.load(std::sync::atomic::Ordering::SeqCst));
            release_tx.send(()).unwrap();
            worker.await;
        })
        .await
        .unwrap();
        assert!(completed.load(std::sync::atomic::Ordering::SeqCst));
    }
}
