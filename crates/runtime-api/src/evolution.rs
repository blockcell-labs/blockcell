//! Runtime queue port, separate from the tools management view.
use blockcell_core::Result;
use std::sync::Arc;

pub type EvolutionWorkflowRuntimeHandle = Arc<dyn EvolutionWorkflowRuntimeOps>;

pub trait EvolutionWorkflowRuntimeOps: crate::EvolutionWorkflowStoreOps {
    fn is_active_or_blocked(&self, capability_id: &str) -> Result<bool>;
    fn enqueue(
        &self,
        capability_id: &str,
        description: &str,
        provider_kind: &str,
    ) -> Result<String>;
}
