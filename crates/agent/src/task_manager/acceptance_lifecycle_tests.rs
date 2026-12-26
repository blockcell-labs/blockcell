use super::{TaskInfo, TaskManager, TaskStatus};
use blockcell_core::AbortToken;
use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc,
};
use std::time::Duration;

mod run_loop_lifecycle_tests;

#[tokio::test]
async fn restart_marks_unknown_results_failed_and_second_restart_never_requeues() {
    let workspace = tempfile::TempDir::new().unwrap();
    let original = TaskManager::with_workspace(workspace.path());
    for (id, running) in [("queued-unknown", false), ("running-unknown", true)] {
        original
            .create_task(
                id,
                id,
                "non-idempotent outcome is unknown",
                "cli",
                "chat",
                None,
                false,
                Some("general"),
                true,
            )
            .await;
        if running {
            original.set_running(id).await;
        }
    }
    drop(original);
    let restarted = TaskManager::with_workspace(workspace.path());
    let mut completions = restarted.subscribe_completed_events();
    assert_eq!(restarted.restore_from_disk(workspace.path()).await, 2);
    for id in ["queued-unknown", "running-unknown"] {
        let task = restarted.get_task(id).await.unwrap();
        assert_eq!(task.status, TaskStatus::Failed);
        assert!(task.restored_after_restart);
        assert!(task
            .error
            .as_deref()
            .unwrap()
            .contains("not re-executed automatically"));
        assert!(task.result.is_none());
        let file = workspace
            .path()
            .join(".blockcell/tasks")
            .join(format!("{id}.json"));
        let persisted: TaskInfo =
            serde_json::from_slice(&tokio::fs::read(file).await.unwrap()).unwrap();
        assert_eq!(persisted.status, TaskStatus::Failed);
    }
    assert!(matches!(
        completions.try_recv(),
        Err(tokio::sync::broadcast::error::TryRecvError::Empty)
    ));
    drop(restarted);
    let again = TaskManager::with_workspace(workspace.path());
    assert_eq!(again.restore_from_disk(workspace.path()).await, 0);
    assert!(again.get_task("running-unknown").await.is_none());
    assert!(again.get_task("queued-unknown").await.is_none());
}

#[tokio::test]
async fn cooperative_cancel_is_joined_before_workspace_owner_is_destroyed() {
    let workspace = tempfile::TempDir::new().unwrap();
    let manager = TaskManager::with_workspace(workspace.path());
    manager
        .create_and_start_task(
            "long",
            "long",
            "cancel probe",
            "cli",
            "chat",
            None,
            false,
            None,
            true,
        )
        .await;
    let token = AbortToken::new();
    manager.register_abort_token("long", token.clone());
    let active = Arc::new(AtomicUsize::new(0));
    struct Active(Arc<AtomicUsize>);
    impl Drop for Active {
        fn drop(&mut self) {
            self.0.fetch_sub(1, Ordering::SeqCst);
        }
    }
    let (started_tx, started_rx) = tokio::sync::oneshot::channel();
    let worker = tokio::spawn({
        let active = active.clone();
        let file = workspace.path().join("must-not-be-written");
        async move {
            active.fetch_add(1, Ordering::SeqCst);
            let _active = Active(active);
            started_tx.send(()).unwrap();
            token.cancelled().await;
            assert!(!file.exists());
        }
    });
    started_rx.await.unwrap();
    manager.cancel_task("long").await.unwrap();
    tokio::time::timeout(Duration::from_secs(2), worker)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(active.load(Ordering::SeqCst), 0);
    assert_eq!(
        manager.get_task("long").await.unwrap().status,
        TaskStatus::Cancelled
    );
}

struct LongRead {
    started: Arc<tokio::sync::Notify>,
    release: Arc<tokio::sync::Notify>,
    active: Arc<AtomicUsize>,
    effects: Arc<AtomicUsize>,
}

#[async_trait::async_trait]
impl blockcell_tools::Tool for LongRead {
    fn schema(&self) -> blockcell_runtime_api::ToolSchema {
        blockcell_runtime_api::ToolSchema {
            name: "read_file".into(),
            description: "Read the lifecycle fixture".into(),
            parameters: serde_json::json!({"type":"object","properties":{"path":{"type":"string"}},"required":["path"]}),
        }
    }
    fn validate(&self, arguments: &serde_json::Value) -> blockcell_core::Result<()> {
        assert!(arguments["path"].is_string());
        Ok(())
    }
    fn idempotency(&self, _: &serde_json::Value) -> blockcell_core::Idempotency {
        blockcell_core::Idempotency::Safe
    }
    async fn execute(
        &self,
        _: blockcell_runtime_api::ToolContext,
        arguments: serde_json::Value,
    ) -> blockcell_core::Result<serde_json::Value> {
        struct Active {
            count: Arc<AtomicUsize>,
            dependency: std::path::PathBuf,
        }
        impl Drop for Active {
            fn drop(&mut self) {
                assert!(
                    self.dependency.exists(),
                    "tool dependency was destroyed before the tool future"
                );
                self.count.fetch_sub(1, Ordering::SeqCst);
            }
        }
        let path = std::path::PathBuf::from(arguments["path"].as_str().unwrap());
        self.active.fetch_add(1, Ordering::SeqCst);
        let _owned = Active {
            count: self.active.clone(),
            dependency: path.clone(),
        };
        self.started.notify_one();
        self.release.notified().await;
        let content = tokio::fs::read_to_string(path).await.unwrap();
        self.effects.fetch_add(1, Ordering::SeqCst);
        Ok(serde_json::json!({"content":content}))
    }
}

struct ReadModel {
    path: std::path::PathBuf,
    calls: AtomicUsize,
}
#[async_trait::async_trait]
impl blockcell_model_api::Provider for ReadModel {
    async fn chat(
        &self,
        messages: &[blockcell_core::types::ChatMessage],
        _: &[serde_json::Value],
    ) -> blockcell_core::Result<blockcell_core::types::LLMResponse> {
        use blockcell_core::types::{LLMResponse, ToolCallRequest};
        assert!(self.calls.fetch_add(1, Ordering::SeqCst) < 3);
        let result = messages.iter().find(|message| message.role == "tool");
        if let Some(result) = result {
            assert!(result.content.to_string().contains("lifecycle-content"));
        }
        Ok(LLMResponse {
            content: result.map(|_| "read-ok".into()),
            reasoning_content: None,
            tool_calls: if result.is_none() {
                vec![ToolCallRequest {
                    id: "lifecycle-read".into(),
                    name: "read_file".into(),
                    arguments: serde_json::json!({"path":self.path}),
                    thought_signature: None,
                }]
            } else {
                vec![]
            },
            finish_reason: if result.is_some() {
                "stop"
            } else {
                "tool_calls"
            }
            .into(),
            usage: serde_json::Value::Null,
        })
    }
}

async fn real_runtime_long_tool(completes: bool) {
    use blockcell_core::{Config, InboundMessage, Paths};
    let root = tempfile::TempDir::new_in("/tmp").unwrap();
    let paths = Paths::with_base(root.path().canonicalize().unwrap());
    paths.ensure_dirs().unwrap();
    std::fs::create_dir_all(paths.workspace()).unwrap();
    let file = paths.workspace().join("lifecycle.txt");
    std::fs::write(&file, "lifecycle-content").unwrap();
    let started = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let active = Arc::new(AtomicUsize::new(0));
    let effects = Arc::new(AtomicUsize::new(0));
    let provider = Arc::new(ReadModel {
        path: file,
        calls: AtomicUsize::new(0),
    });
    let pool = blockcell_model_api::ProviderPool::from_single_provider(
        "test/mock",
        "test",
        provider.clone(),
    );
    let mut config = Config::default();
    config.agents.defaults.model = "test/mock".into();
    config.agents.defaults.provider = Some("test".into());
    config.agents.ghost.learning.enabled = false;
    config.intent_router = None;
    config.security.path_access.policy_file = paths.path_access_file().display().to_string();
    let mut registry = blockcell_tools::ToolRegistry::new();
    registry.register(Arc::new(LongRead {
        started: started.clone(),
        release: release.clone(),
        active: active.clone(),
        effects: effects.clone(),
    }));
    let mut runtime = crate::AgentRuntime::new(config, paths, pool, registry).unwrap();
    runtime.set_agent_id(Some("default".into()));
    runtime.set_background_tasks_enabled(false);
    let worker = tokio::spawn(async move {
        runtime
            .process_message(InboundMessage {
                channel: "cli".into(),
                account_id: None,
                sender_id: "fixture".into(),
                chat_id: "long-tool".into(),
                content: "Read the lifecycle file".into(),
                media: vec![],
                metadata: serde_json::Value::Null,
                timestamp_ms: 0,
            })
            .await
    });
    tokio::time::timeout(Duration::from_secs(5), started.notified())
        .await
        .expect("tool did not pass the real runtime policy pipeline");
    assert_eq!(active.load(Ordering::SeqCst), 1);
    assert_eq!(effects.load(Ordering::SeqCst), 0);
    assert!(!worker.is_finished());
    if completes {
        release.notify_one();
        let result = tokio::time::timeout(Duration::from_secs(5), worker)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert_eq!(result, "read-ok");
        assert_eq!(effects.load(Ordering::SeqCst), 1);
        assert_eq!(provider.calls.load(Ordering::SeqCst), 2);
    } else {
        // Equivalent ownership action to an expired host drain, followed by an
        // actual join. This is a runtime pipeline test, not a Gateway E2E.
        worker.abort();
        assert!(tokio::time::timeout(Duration::from_secs(5), worker)
            .await
            .unwrap()
            .unwrap_err()
            .is_cancelled());
        release.notify_one();
        tokio::task::yield_now().await;
        assert_eq!(effects.load(Ordering::SeqCst), 0);
        assert_eq!(provider.calls.load(Ordering::SeqCst), 1);
    }
    assert_eq!(active.load(Ordering::SeqCst), 0);
    drop(root);
}

#[tokio::test]
async fn real_runtime_long_tool_completes_before_dependencies_are_released() {
    real_runtime_long_tool(true).await;
}

#[tokio::test]
async fn real_runtime_long_tool_abort_is_joined_without_late_effects() {
    real_runtime_long_tool(false).await;
}
