//! Owned tool execution contracts and task-local executor propagation.

use crate::ToolContext;
use async_trait::async_trait;
use blockcell_core::Result;
use serde_json::Value;
use std::future::Future;
use std::sync::Arc;

/// A host-supplied operation, independent of registry lookup and runtime policy checks.
#[async_trait]
pub trait ToolOperation: Send + Sync {
    async fn execute(&self, ctx: ToolContext, arguments: Value) -> Result<Value>;
}

/// Owned call data and a host-supplied operation; this type is not an authorization credential.
///
/// Hosts can construct calls directly with [`Self::new`]. Registry preparation resolves
/// the current scope, validates arguments, and checks context permissions only. Full
/// runtime path checks, policy enforcement, and approval remain in the Agent pipeline.
pub struct PreparedToolCall {
    name: String,
    context: ToolContext,
    arguments: Value,
    operation: Arc<dyn ToolOperation>,
}

impl PreparedToolCall {
    /// Bundle host-supplied inputs and an operation without performing authorization checks.
    pub fn new(
        name: String,
        context: ToolContext,
        arguments: Value,
        operation: Arc<dyn ToolOperation>,
    ) -> Self {
        Self {
            name,
            context,
            arguments,
            operation,
        }
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn context(&self) -> &ToolContext {
        &self.context
    }

    pub fn arguments(&self) -> &Value {
        &self.arguments
    }

    /// Execute the selected operation directly, without redispatching to an executor.
    pub async fn execute(self) -> Result<Value> {
        self.operation.execute(self.context, self.arguments).await
    }
}

#[async_trait]
pub trait ToolExecutor: Send + Sync {
    async fn execute(&self, call: PreparedToolCall) -> Result<Value>;
}

pub type ToolExecutorHandle = Arc<dyn ToolExecutor>;

#[derive(Debug, Default, Clone, Copy)]
pub struct InlineToolExecutor;

#[async_trait]
impl ToolExecutor for InlineToolExecutor {
    async fn execute(&self, call: PreparedToolCall) -> Result<Value> {
        call.execute().await
    }
}

tokio::task_local! {
    static TOOL_EXECUTOR: ToolExecutorHandle;
}

/// Bind an executor while polling this future, restoring the previous binding on exit.
/// Nested calls in the same task inherit it; spawned tasks require explicit propagation.
pub async fn with_tool_executor<F: Future>(executor: ToolExecutorHandle, future: F) -> F::Output {
    TOOL_EXECUTOR.scope(executor, future).await
}

/// Capture the current executor for explicit propagation across task or blocking boundaries.
pub fn current_tool_executor() -> ToolExecutorHandle {
    TOOL_EXECUTOR
        .try_with(Arc::clone)
        .unwrap_or_else(|_| Arc::new(InlineToolExecutor))
}

/// Dispatch call data using the task's executor, or inline when none is bound.
/// This function performs no registry or runtime authorization checks.
pub async fn dispatch_prepared_tool(call: PreparedToolCall) -> Result<Value> {
    current_tool_executor().execute(call).await
}
