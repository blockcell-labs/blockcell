use async_trait::async_trait;
use blockcell_core::scope::ScopeTarget;
use blockcell_core::types::PermissionSet;
use blockcell_core::{Error, Result};
use blockcell_runtime_api::tool_execution::{
    current_tool_executor, dispatch_prepared_tool, with_tool_executor, InlineToolExecutor,
    PreparedToolCall, ToolExecutor, ToolOperation,
};
use blockcell_tool_api::ToolCatalog;
use blockcell_tools::{
    BuiltinToolCatalog, Tool, ToolContext, ToolRegistry, ToolSchema, ToolScopeView,
};
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};

fn context() -> ToolContext {
    ToolContext {
        workspace: Default::default(),
        sandbox_writable_roots: None,
        base: Default::default(),
        builtin_skills_dir: None,
        active_skill_dir: None,
        session_key: "execution-port".into(),
        channel: "test".into(),
        account_id: None,
        sender_id: None,
        sender_role: None,
        chat_id: "chat".into(),
        config: Default::default(),
        permissions: PermissionSet::new(),
        task_manager: None,
        memory_store: None,
        memory_file_store: None,
        ghost_memory_lifecycle: None,
        skill_file_store: None,
        session_search: None,
        outbound_tx: None,
        capability_registry: None,
        core_evolution: None,
        event_emitter: None,
        channel_contacts_file: None,
        channel_contacts: None,
        response_cache: None,
        tool_results: None,
        runtime_handle: None,
        agent_identity: None,
        skill_mutex: None,
        agent_type_registry: None,
        evolution_workflow_store: None,
    }
}

struct EchoOperation;

#[async_trait]
impl ToolOperation for EchoOperation {
    async fn execute(&self, ctx: ToolContext, arguments: Value) -> Result<Value> {
        Ok(json!({"session": ctx.session_key, "arguments": arguments}))
    }
}

#[derive(Default)]
struct RecordingExecutor {
    calls: Mutex<Vec<(String, String, Value)>>,
}

impl RecordingExecutor {
    fn names(&self) -> Vec<String> {
        self.calls
            .lock()
            .unwrap()
            .iter()
            .map(|call| call.0.clone())
            .collect()
    }
}

#[async_trait]
impl ToolExecutor for RecordingExecutor {
    async fn execute(&self, call: PreparedToolCall) -> Result<Value> {
        self.calls.lock().unwrap().push((
            call.name().into(),
            call.context().session_key.clone(),
            call.arguments().clone(),
        ));
        call.execute().await
    }
}

struct ProbeTool {
    name: &'static str,
    marker: &'static str,
    nested: Option<Arc<ToolRegistry>>,
}

fn probe(marker: &'static str) -> Arc<dyn Tool> {
    Arc::new(ProbeTool {
        name: "probe",
        marker,
        nested: None,
    })
}

#[async_trait]
impl Tool for ProbeTool {
    fn schema(&self) -> ToolSchema {
        ToolSchema {
            name: self.name.into(),
            description: "Execution port probe".into(),
            parameters: json!({"type": "object"}),
        }
    }

    fn validate(&self, params: &Value) -> Result<()> {
        if params["invalid"] == true {
            Err(Error::Tool("probe invalid arguments".into()))
        } else {
            Ok(())
        }
    }

    fn required_permissions(&self, params: &Value) -> PermissionSet {
        if params["restricted"] == true {
            PermissionSet::new().with_permission("probe:execute")
        } else {
            PermissionSet::new()
        }
    }

    async fn execute(&self, ctx: ToolContext, params: Value) -> Result<Value> {
        if let Some(registry) = &self.nested {
            registry.execute("probe", ctx, params).await
        } else {
            Ok(json!(self.marker))
        }
    }

    async fn execute_in_catalog(
        &self,
        ctx: ToolContext,
        params: Value,
        catalog: ToolCatalog,
    ) -> Result<Value> {
        if params["catalog"] == true {
            let catalog = catalog
                .downcast_ref::<BuiltinToolCatalog>()
                .ok_or_else(|| {
                    Error::Tool("execution probe received a foreign catalog binding".into())
                })?;
            let mut registry = catalog.empty();
            registry.register(Arc::new(ProbeTool {
                name: "data_process",
                marker: "data",
                nested: None,
            }));
            return Ok(json!(
                registry.is_excluded_builtin("data_process")
                    && registry.get("data_process").is_none()
            ));
        }
        self.execute(ctx, params).await
    }
}

fn registry() -> ToolRegistry {
    let mut registry = ToolRegistry::new();
    registry.register(probe("global"));
    registry
}

#[tokio::test]
async fn prepared_call_owns_inputs_and_executes_operation_directly() -> Result<()> {
    let executor = Arc::new(RecordingExecutor::default());
    let call = PreparedToolCall::new(
        "echo".into(),
        context(),
        json!({"value": 31}),
        Arc::new(EchoOperation),
    );
    assert_eq!(call.name(), "echo");
    assert_eq!(call.context().session_key, "execution-port");
    assert_eq!(call.arguments(), &json!({"value": 31}));
    let output = with_tool_executor(executor.clone(), call.execute()).await?;
    assert_eq!(
        output,
        json!({"session": "execution-port", "arguments": {"value": 31}})
    );
    assert!(executor.names().is_empty());
    Ok(())
}

#[tokio::test]
async fn inline_default_and_custom_executor_preserve_results() -> Result<()> {
    let registry = registry();
    assert_eq!(
        registry.execute("probe", context(), json!({})).await?,
        json!("global")
    );
    let call = registry.prepare_execution("probe", context(), json!({}))?;
    assert_eq!(InlineToolExecutor.execute(call).await?, json!("global"));
    let executor = Arc::new(RecordingExecutor::default());
    let result = with_tool_executor(
        executor.clone(),
        registry.execute("probe", context(), json!({"value": 31})),
    )
    .await?;
    assert_eq!(result, json!("global"));
    assert_eq!(
        *executor.calls.lock().unwrap(),
        vec![(
            "probe".into(),
            "execution-port".into(),
            json!({"value": 31}),
        )]
    );
    Ok(())
}

#[tokio::test]
async fn invalid_unknown_and_denied_calls_never_reach_executor() {
    let registry = registry();
    let executor = Arc::new(RecordingExecutor::default());
    with_tool_executor(executor.clone(), async {
        let invalid = registry
            .execute("probe", context(), json!({"invalid": true}))
            .await;
        assert!(invalid
            .unwrap_err()
            .to_string()
            .contains("probe invalid arguments"));
        let denied = registry
            .execute("probe", context(), json!({"restricted": true}))
            .await;
        assert!(denied
            .unwrap_err()
            .to_string()
            .contains("Permission denied: tool 'probe' requires permissions that are not granted"));
        let unknown = registry.execute("missing", context(), json!({})).await;
        assert!(unknown
            .unwrap_err()
            .to_string()
            .contains("Unknown tool: missing"));
    })
    .await;
    assert!(executor.names().is_empty());
}

#[tokio::test]
async fn preparation_observes_latest_registration_view_and_guard_lifetime() -> Result<()> {
    let mut registry = registry();
    registry.set_scope_view(ToolScopeView {
        agent_id: "a".into(),
        session_id: "s".into(),
        candidate_id: None,
    });
    let executor = Arc::new(RecordingExecutor::default());
    with_tool_executor(executor.clone(), async {
        let guard = registry.register_scoped(ScopeTarget::Session("s".into()), probe("first"));
        let first = registry.prepare_execution("probe", context(), json!({}))?;
        let replacement =
            registry.register_scoped(ScopeTarget::Session("s".into()), probe("latest"));
        let latest = registry.prepare_execution("probe", context(), json!({}))?;
        drop(replacement);
        assert_eq!(dispatch_prepared_tool(latest).await?, json!("latest"));
        assert_eq!(
            registry.execute("probe", context(), json!({})).await?,
            json!("first")
        );
        registry.set_scope_view(ToolScopeView::default());
        assert_eq!(
            registry.execute("probe", context(), json!({})).await?,
            json!("global")
        );
        registry.set_scope_view(ToolScopeView {
            agent_id: "a".into(),
            session_id: "s".into(),
            candidate_id: None,
        });
        drop(guard);
        assert_eq!(
            registry.execute("probe", context(), json!({})).await?,
            json!("global")
        );
        assert_eq!(dispatch_prepared_tool(first).await?, json!("first"));
        Ok::<(), Error>(())
    })
    .await?;
    assert_eq!(executor.names().len(), 5);
    Ok(())
}

#[tokio::test]
async fn prepared_operation_preserves_excluded_catalog() -> Result<()> {
    let mut registry = BuiltinToolCatalog::default()
        .without_packages(&["tools.data"])
        .empty();
    registry.register(probe("catalog"));
    let call = registry.prepare_execution("probe", context(), json!({"catalog": true}))?;
    drop(registry);
    let executor = Arc::new(RecordingExecutor::default());
    assert_eq!(
        with_tool_executor(executor.clone(), dispatch_prepared_tool(call)).await?,
        json!(true)
    );
    assert_eq!(executor.names(), vec!["probe"]);
    Ok(())
}

#[tokio::test]
async fn same_task_nested_registry_inherits_executor_and_scope_restores() -> Result<()> {
    let mut outer_registry = ToolRegistry::new();
    outer_registry.register(Arc::new(ProbeTool {
        name: "outer",
        marker: "unused",
        nested: Some(Arc::new(registry())),
    }));
    let first = Arc::new(RecordingExecutor::default());
    let second = Arc::new(RecordingExecutor::default());
    with_tool_executor(first.clone(), async {
        assert_eq!(
            outer_registry
                .execute("outer", context(), json!({}))
                .await?,
            json!("global")
        );
        with_tool_executor(second.clone(), async {
            outer_registry.execute("outer", context(), json!({})).await
        })
        .await?;
        outer_registry
            .execute("outer", context(), json!({}))
            .await?;
        Ok::<(), Error>(())
    })
    .await?;
    outer_registry
        .execute("outer", context(), json!({}))
        .await?;
    assert_eq!(first.names(), vec!["outer", "probe", "outer", "probe"]);
    assert_eq!(second.names(), vec!["outer", "probe"]);
    Ok(())
}

#[tokio::test]
async fn executor_scope_restores_after_error_and_cancellation() -> Result<()> {
    let registry = registry();
    let outer = Arc::new(RecordingExecutor::default());
    let inner = Arc::new(RecordingExecutor::default());
    with_tool_executor(outer.clone(), async {
        let failure = with_tool_executor(inner.clone(), async {
            Err::<(), _>(Error::Tool("scope failure".into()))
        })
        .await;
        assert!(failure.is_err());
        let mut pending = Box::pin(with_tool_executor(inner.clone(), async {
            registry.execute("probe", context(), json!({})).await?;
            std::future::pending::<Result<()>>().await
        }));
        tokio::select! {
            biased;
            result = &mut pending => panic!("scope unexpectedly completed: {result:?}"),
            _ = tokio::task::yield_now() => {}
        }
        drop(pending);
        registry.execute("probe", context(), json!({})).await?;
        Ok::<(), Error>(())
    })
    .await?;
    registry.execute("probe", context(), json!({})).await?;
    assert_eq!(outer.names(), vec!["probe"]);
    assert_eq!(inner.names(), vec!["probe"]);
    Ok(())
}

#[tokio::test]
async fn concurrent_tasks_are_isolated_and_spawn_does_not_inherit() -> Result<()> {
    let registry = Arc::new(registry());
    let first = Arc::new(RecordingExecutor::default());
    let second = Arc::new(RecordingExecutor::default());
    let barrier = Arc::new(tokio::sync::Barrier::new(2));
    let mut tasks = Vec::new();
    for (executor, session) in [(first.clone(), "one"), (second.clone(), "two")] {
        let registry = registry.clone();
        let barrier = barrier.clone();
        tasks.push(tokio::spawn(async move {
            with_tool_executor(executor, async {
                barrier.wait().await;
                let mut ctx = context();
                ctx.session_key = session.into();
                registry.execute("probe", ctx, json!({})).await?;
                tokio::spawn(async move { registry.execute("probe", context(), json!({})).await })
                    .await
                    .unwrap()?;
                Ok::<(), Error>(())
            })
            .await
        }));
    }
    for task in tasks {
        task.await.unwrap()?;
    }
    for (executor, session) in [(first, "one"), (second, "two")] {
        assert_eq!(
            *executor.calls.lock().unwrap(),
            vec![("probe".into(), session.into(), json!({}),)]
        );
    }
    Ok(())
}

#[tokio::test]
async fn captured_executor_can_be_explicitly_rebound_in_another_task() -> Result<()> {
    let executor = Arc::new(RecordingExecutor::default());
    let captured = with_tool_executor(executor.clone(), async { current_tool_executor() }).await;
    tokio::spawn(async move {
        let registry = registry();
        with_tool_executor(captured, registry.execute("probe", context(), json!({}))).await
    })
    .await
    .unwrap()?;
    // Outside the original scope, capturing yields the inline fallback.
    current_tool_executor()
        .execute(PreparedToolCall::new(
            "echo".into(),
            context(),
            json!({}),
            Arc::new(EchoOperation),
        ))
        .await?;
    assert_eq!(executor.names(), vec!["probe"]);
    Ok(())
}
