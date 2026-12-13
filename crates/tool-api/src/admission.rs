use blockcell_core::{path_policy::PathOp, Result};
use serde_json::Value;
use std::{future::Future, sync::Arc};
/// Resource admission supplied by the host for each nested tool call.
/// A callback must reject operations requiring a new interactive confirmation.
pub type NestedToolAdmission = Arc<dyn Fn(&str, &Value) -> Result<()> + Send + Sync>;

tokio::task_local! {
    static NESTED_TOOL_ADMISSION: NestedToolAdmission;
}

/// Scope admission to one invocation rather than a process-wide default.
pub async fn with_nested_tool_admission<F: Future>(
    admission: NestedToolAdmission,
    future: F,
) -> F::Output {
    NESTED_TOOL_ADMISSION.scope(admission, future).await
}

/// Capture before crossing spawn_blocking: Tokio task locals do not propagate there.
pub fn current_nested_tool_admission() -> Option<NestedToolAdmission> {
    NESTED_TOOL_ADMISSION.try_with(Arc::clone).ok()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolPathAccess {
    pub path: String,
    pub op: PathOp,
}
