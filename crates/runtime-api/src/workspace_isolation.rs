//! Host-selected workspace isolation facts; Agent owns the execution lifecycle.
use blockcell_core::Result;
use std::{path::Path, sync::Arc};

#[async_trait::async_trait]
pub trait WorkspaceIsolationOps: Send + Sync {
    async fn is_isolated(&self, workspace: &Path) -> bool;
    async fn create(
        &self,
        workspace: &Path,
        task_id: &str,
    ) -> Result<WorkspaceIsolationLeaseHandle>;
}

/// A selected resource identity, shared by normal completion and panic cleanup.
/// Dropping a handle does not release it; Agent chooses the release ordering.
#[async_trait::async_trait]
pub trait WorkspaceIsolationLeaseOps: Send + Sync {
    fn working_dir(&self) -> &Path;
    async fn release(&self);
}

pub type WorkspaceIsolationHandle = Arc<dyn WorkspaceIsolationOps>;
pub type WorkspaceIsolationLeaseHandle = Arc<dyn WorkspaceIsolationLeaseOps>;
