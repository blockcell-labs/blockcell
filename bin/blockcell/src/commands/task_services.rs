use super::runtime_jobs::JobEntry;
use blockcell_agent::{AgentProgress, TaskManager};
use blockcell_core::Paths;
use std::sync::Arc;
use tokio::sync::{broadcast, mpsc};
use tokio::task::JoinHandle;
use tracing::info;

pub(super) async fn start_task_services(
    entry: JobEntry,
    paths: &Paths,
    progress: mpsc::Sender<AgentProgress>,
    shutdown: &broadcast::Sender<()>,
) -> (TaskManager, JoinHandle<()>) {
    let task_manager = TaskManager::with_record_store_and_progress(
        blockcell_host_services::task_record_store(paths),
        progress,
    );
    if matches!(entry, JobEntry::Gateway) {
        info!("Gateway task manager initialized");
    }

    let restored = task_manager.restore_from_disk(&paths.workspace()).await;
    if restored > 0 {
        info!("Restored {} unfinished tasks from disk", restored);
    }
    if matches!(entry, JobEntry::Gateway) {
        info!(restored, "Gateway task restore complete");
    }

    let cleanup =
        Arc::new(task_manager.clone()).spawn_cleanup_loop(&paths.workspace(), shutdown.subscribe());
    if matches!(entry, JobEntry::Gateway) {
        info!("Gateway cleanup loop started");
    }

    (task_manager, cleanup)
}
