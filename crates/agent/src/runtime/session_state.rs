use super::*;

#[derive(Default)]
pub(super) struct SessionState {
    history: Mutex<HashMap<String, std::sync::Weak<tokio::sync::Mutex<()>>>>,
    pub(super) authorized_dirs:
        Arc<Mutex<HashSet<(String, PathBuf, blockcell_core::path_policy::PathOp)>>>,
    pub(super) file_observations: Arc<Mutex<FileObservationState>>,
    pub(super) consumed_text_confirmations: Arc<Mutex<HashSet<String>>>,
    pub(super) skill_script_approvals: Arc<Mutex<HashSet<(String, String, PathBuf, String)>>>,
    pub(super) budget_trackers: Arc<SessionBudgets>,
}

impl SessionState {
    pub(super) async fn claim_history(&self, key: &str) -> tokio::sync::OwnedMutexGuard<()> {
        let lock = {
            let mut entries = self
                .history
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            entries.retain(|_, entry| entry.strong_count() > 0);
            let lock = entries
                .get(key)
                .and_then(std::sync::Weak::upgrade)
                .unwrap_or_default();
            entries.insert(key.to_owned(), Arc::downgrade(&lock));
            lock
        };
        lock.lock_owned().await
    }
}

#[derive(Default)]
pub(super) struct SessionBudgets(Mutex<HashMap<String, BudgetTrackerHandle>>);

impl SessionBudgets {
    pub(super) fn tracker(
        &self,
        session_key: &str,
        config: &blockcell_core::budget::BudgetConfig,
        parent: &Option<BudgetTrackerHandle>,
    ) -> BudgetTrackerHandle {
        let mut trackers = self.0.lock().unwrap_or_else(|poisoned| {
            warn!("Budget tracker map mutex poisoned, recovering");
            poisoned.into_inner()
        });
        trackers
            .entry(session_key.to_string())
            .or_insert_with(|| Arc::new(BudgetTracker::with_parent(config, parent.clone())))
            .clone()
    }
}
