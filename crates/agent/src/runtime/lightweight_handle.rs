use super::*;

/// Lightweight handle for tools that avoids circular Arc<Self> references.
///
/// Captures only the data needed by the subagent provider and context-window lookups,
/// so `ToolContext` can hold this without owning the full `AgentRuntime`.
pub struct LightweightRuntimeHandle {
    subagents: Arc<InProcessSubagentProvider>,
    budget: blockcell_core::budget::BudgetConfig,
    /// The runtime's authoritative ledger, shared without eviction so context
    /// inspection cannot create a different budget from an active parent/child.
    budgets: Arc<session_state::SessionBudgets>,
    /// 父会话预算，用于新建的 session tracker 归并（与 AgentRuntime 保持一致）。
    parent_budget: Option<BudgetTrackerHandle>,
}

impl LightweightRuntimeHandle {
    pub(crate) fn for_invocation(runtime: &AgentRuntime, msg: &InboundMessage) -> Self {
        let provider =
            InProcessSubagentProvider::from_runtime(runtime).for_invocation(runtime, msg);
        Self::with_provider(runtime, provider)
    }

    pub fn from_runtime(runtime: &AgentRuntime) -> Self {
        Self::with_provider(runtime, InProcessSubagentProvider::from_runtime(runtime))
    }

    fn with_provider(runtime: &AgentRuntime, provider: InProcessSubagentProvider) -> Self {
        Self {
            subagents: Arc::new(provider),
            budget: runtime.config.budget.clone(),
            budgets: runtime.session_state.budget_trackers.clone(),
            parent_budget: runtime.parent_budget.clone(),
        }
    }
}

impl blockcell_runtime_api::RuntimeHandle for LightweightRuntimeHandle {
    fn subagents(&self) -> Arc<dyn blockcell_runtime_api::subagent::SubagentProvider> {
        self.subagents.clone()
    }

    fn context_window_snapshot(&self, session_key: &str) -> blockcell_core::ContextWindowSnapshot {
        self.budgets
            .tracker(session_key, &self.budget, &self.parent_budget)
            .context_window_snapshot()
    }
}
