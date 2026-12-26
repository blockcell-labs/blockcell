//! Actual message-fork ownership, rather than direct process_message ownership.
use super::ReadModel;
use blockcell_core::{Config, InboundMessage, Paths, Result};
use blockcell_memory::ghost_memory_provider::GhostMemoryProviderManager;
use blockcell_runtime_api::ghost_memory::GhostMemoryProvider;
use serde_json::{json, Value};
use std::sync::{
    atomic::{AtomicBool, AtomicUsize, Ordering},
    Arc, Mutex,
};
use std::time::Duration;
use tokio::sync::{broadcast, mpsc, oneshot, Notify};

#[derive(Default)]
struct Lifecycle {
    initialized: AtomicUsize,
    shutdowns: AtomicUsize,
    tool_dropped: AtomicBool,
    shutdown_before_tool_drop: AtomicBool,
    destructor_timed_out: AtomicBool,
    shutdown_signal: Notify,
}

struct Memory(Arc<Lifecycle>);
impl GhostMemoryProvider for Memory {
    fn name(&self) -> &'static str {
        "lifecycle-owner-probe"
    }
    fn initialize(&self, _: &str, _: &str) -> Result<()> {
        self.0.initialized.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
    fn shutdown(&self) -> Result<()> {
        if !self.0.tool_dropped.load(Ordering::SeqCst) {
            self.0
                .shutdown_before_tool_drop
                .store(true, Ordering::SeqCst);
        }
        self.0.shutdowns.fetch_add(1, Ordering::SeqCst);
        self.0.shutdown_signal.notify_one();
        Ok(())
    }
}

struct DropSignals {
    entered: oneshot::Sender<()>,
    finished: oneshot::Sender<()>,
    release: std::sync::mpsc::Receiver<()>,
}
struct ToolCallLifetime {
    signals: Option<DropSignals>,
    lifecycle: Arc<Lifecycle>,
}
impl Drop for ToolCallLifetime {
    fn drop(&mut self) {
        let Some(signals) = self.signals.take() else {
            return;
        };
        let _ = signals.entered.send(());
        // A finite synchronous destructor models real resource teardown. It
        // runs on one worker of a four-thread runtime, never the control task.
        if signals
            .release
            .recv_timeout(Duration::from_secs(5))
            .is_err()
        {
            self.lifecycle
                .destructor_timed_out
                .store(true, Ordering::SeqCst);
        }
        self.lifecycle.tool_dropped.store(true, Ordering::SeqCst);
        let _ = signals.finished.send(());
    }
}

struct GatedRead {
    started: Arc<Notify>,
    lifecycle: Arc<Lifecycle>,
    signals: Mutex<Option<DropSignals>>,
}
#[async_trait::async_trait]
impl blockcell_tools::Tool for GatedRead {
    fn schema(&self) -> blockcell_runtime_api::ToolSchema {
        blockcell_runtime_api::ToolSchema {
            name: "read_file".into(),
            description: "Read the lifecycle fixture".into(),
            parameters: json!({"type":"object","properties":{"path":{"type":"string"}},"required":["path"]}),
        }
    }
    fn validate(&self, args: &Value) -> Result<()> {
        assert!(args["path"].is_string());
        Ok(())
    }
    fn idempotency(&self, _: &Value) -> blockcell_core::Idempotency {
        blockcell_core::Idempotency::Safe
    }
    async fn execute(&self, _: blockcell_runtime_api::ToolContext, args: Value) -> Result<Value> {
        let _lifetime = ToolCallLifetime {
            signals: self.signals.lock().unwrap().take(),
            lifecycle: self.lifecycle.clone(),
        };
        let content = tokio::fs::read_to_string(args["path"].as_str().unwrap()).await?;
        assert_eq!(content, "lifecycle-content");
        self.started.notify_one();
        std::future::pending::<Result<Value>>().await
    }
}

// Every exit path (including panic) releases the destructor. Neither a failing
// assertion nor cancellation may leave a Tokio worker blocked indefinitely.
struct ReleaseOnDrop(Option<std::sync::mpsc::Sender<()>>);
impl Drop for ReleaseOnDrop {
    fn drop(&mut self) {
        if let Some(sender) = self.0.take() {
            let _ = sender.send(());
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn run_loop_joins_message_tool_before_shared_ghost_shutdown() {
    let root = tempfile::TempDir::new_in("/tmp").unwrap();
    let paths = Paths::with_base(root.path().canonicalize().unwrap());
    paths.ensure_dirs().unwrap();
    std::fs::create_dir_all(paths.workspace()).unwrap();
    let file = paths.workspace().join("owned-loop.txt");
    std::fs::write(&file, "lifecycle-content").unwrap();
    let lifecycle = Arc::new(Lifecycle::default());
    let started = Arc::new(Notify::new());
    let (release, gate) = std::sync::mpsc::channel();
    let release = ReleaseOnDrop(Some(release));
    let (entered_tx, entered) = oneshot::channel();
    let (finished_tx, finished) = oneshot::channel();
    let mut registry = blockcell_tools::ToolRegistry::new();
    registry.register(Arc::new(GatedRead {
        started: started.clone(),
        lifecycle: lifecycle.clone(),
        signals: Mutex::new(Some(DropSignals {
            entered: entered_tx,
            finished: finished_tx,
            release: gate,
        })),
    }));
    let injected = lifecycle.clone();
    let services = crate::AgentServices::local_filesystem().with_ghost_memory_provider_factory(
        Arc::new(move |_, _, _| {
            Ok(Some(Arc::new(
                GhostMemoryProviderManager::new().with_provider(Arc::new(Memory(injected.clone()))),
            )))
        }),
    );
    let mut config = Config::default();
    config.agents.defaults.model = "test/mock".into();
    config.agents.defaults.provider = Some("test".into());
    config.agents.ghost.learning.enabled = false;
    config.intent_router = None;
    config.security.path_access.policy_file = paths.path_access_file().display().to_string();
    let pool = blockcell_model_api::ProviderPool::from_single_provider(
        "test/mock",
        "test",
        Arc::new(ReadModel {
            path: file,
            calls: AtomicUsize::new(0),
        }),
    );
    let mut runtime =
        crate::AgentRuntime::with_services(config, paths, pool, registry, services).unwrap();
    runtime.set_agent_id(Some("default".into()));
    runtime.set_background_tasks_enabled(false);
    assert_eq!(lifecycle.initialized.load(Ordering::SeqCst), 1);
    let (inbound, receiver) = mpsc::channel(1);
    let (shutdown, stopping) = broadcast::channel(1);
    let mut worker = tokio::spawn(async move {
        runtime.run_loop(receiver, Some(stopping)).await;
    });
    let probe = async {
        inbound
            .send(InboundMessage::cli("Read the lifecycle file"))
            .await
            .map_err(|error| error.to_string())?;
        tokio::time::timeout(Duration::from_secs(3), started.notified())
            .await
            .map_err(|_| "tool never passed runtime policy and read the real file".to_string())?;
        shutdown.send(()).map_err(|error| error.to_string())?;
        tokio::time::timeout(Duration::from_secs(3), entered)
            .await
            .map_err(|_| "shutdown never reached tool teardown".to_string())?
            .map_err(|error| error.to_string())?;
        let early_shutdown = tokio::time::timeout(
            Duration::from_millis(100),
            lifecycle.shutdown_signal.notified(),
        )
        .await
        .is_ok();
        Ok::<_, String>((early_shutdown, worker.is_finished()))
    }
    .await;
    // Cleanup precedes every assertion about the probe, including fixture
    // failures. Actual destructor completion is awaited even on the old path
    // where the runtime worker can return first.
    drop(release);
    let _ = shutdown.send(());
    if probe.is_err() {
        worker.abort();
    }
    let joined = tokio::time::timeout(Duration::from_secs(3), &mut worker).await;
    if joined.is_err() {
        worker.abort();
        let _ = tokio::time::timeout(Duration::from_secs(3), &mut worker).await;
    }
    let finished = tokio::time::timeout(Duration::from_secs(3), finished).await;
    let (early_shutdown, returned_early) = probe.expect("real run_loop ownership fixture");
    assert!(
        matches!(joined, Ok(Ok(()))),
        "runtime did not join after teardown release"
    );
    assert!(
        matches!(finished, Ok(Ok(()))),
        "tool destructor was not actually completed"
    );
    assert!(!lifecycle.destructor_timed_out.load(Ordering::SeqCst));
    assert!(
        !early_shutdown
            && !returned_early
            && !lifecycle.shutdown_before_tool_drop.load(Ordering::SeqCst),
        "run_loop released shared Ghost memory before its message task finished tool teardown"
    );
    assert!(lifecycle.tool_dropped.load(Ordering::SeqCst));
    assert_eq!(lifecycle.shutdowns.load(Ordering::SeqCst), 1);
}
