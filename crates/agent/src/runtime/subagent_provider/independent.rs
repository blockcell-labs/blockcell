use super::*;

#[derive(Clone)]
pub(super) struct IndependentRuntime {
    factory: services::ChildRuntimeFactory,
    config: Config,
    cache: ResponseCache,
    emitter: EventEmitterHandle,
}

impl IndependentRuntime {
    pub(super) fn bind(
        runtime: &AgentRuntime,
        installed: &HashSet<String>,
        disabled: &HashSet<String>,
    ) -> Self {
        let mut config = runtime.config.clone();
        if !runtime.background_tasks_enabled {
            config.agents.ghost.learning.capture_enabled = Some(false);
        }
        Self {
            factory: runtime.services.child_runtime_factory(
                runtime.tool_registry.builtin_catalog(),
                installed.difference(disabled).cloned().collect(),
                runtime.memory_file_store.clone(),
            ),
            config,
            cache: runtime.response_cache.clone(),
            emitter: runtime.system_event_emitter.clone(),
        }
    }
}

impl InProcessSubagentProvider {
    pub(super) async fn spawn_independent(
        &self,
        request: SubagentRequest,
    ) -> Result<Box<dyn SubagentHandle>> {
        let invocation = self.invocation.as_ref().ok_or_else(|| {
            blockcell_core::Error::Validation(
                "Independent execution requires a message origin".into(),
            )
        })?;
        if request.permissions.tools != ToolGrant::Independent
            || !request.permissions.workspace_scope.is_empty()
        {
            return Err(blockcell_core::Error::Validation(
                "Invalid independent execution grant".into(),
            ));
        }
        let permit = self.acquire_slot()?;
        let target = &invocation.target;
        let bound = &invocation.independent;
        let task_id = uuid::Uuid::new_v4().to_string();
        let lineage = Self::lineage(&task_id, Some(target));
        let label = request.description.unwrap_or_else(|| "subagent".into());
        let prompt = normalize_spawn_task(&request.prompt);
        let history = self.session_store.load(&invocation.source_key)?;
        let seed = expand_history_stubs_with_cache(&bound.cache, &invocation.source_key, &history);
        let token = self.fork_abort_token();
        let reporter = SubagentCompletionReporter::new(
            self.event_bus.clone(),
            self.agent_id.clone(),
            target.session_key.clone(),
            &target.channel,
            &target.chat_id,
        );
        let child = run_subagent_task(
            bound.factory.clone(),
            bound.config.clone(),
            self.paths.clone(),
            self.provider_pool.clone(),
            self.task_manager.clone(),
            self.outbound_tx.clone(),
            prompt.clone(),
            task_id.clone(),
            label.clone(),
            target.channel.clone(),
            target.chat_id.clone(),
            target.account_id.clone(),
            self.agent_id.clone(),
            self.event_tx.clone(),
            seed,
            invocation.source_key.clone(),
            bound.emitter.clone(),
            Some(token.clone()),
            Some(reporter),
            Some(invocation.budget.clone()),
        );
        let manager = self.task_manager.clone();
        let origin = target.clone();
        let source_key = invocation.source_key.clone();
        let owner = self.agent_id.clone();
        let id = task_id.clone();
        let (ready, started) = tokio::sync::oneshot::channel();
        let handle = spawn_with_mcp_scope(async move {
            let _permit = permit;
            manager
                .create_and_start_task_with_token(
                    &id,
                    &label,
                    &prompt,
                    &origin.channel,
                    &origin.chat_id,
                    origin.account_id.as_deref(),
                    Some(&source_key),
                    owner.as_deref(),
                    true,
                    None,
                    false,
                    token.clone(),
                )
                .await;
            if ready.send(()).is_err() {
                token.cancel();
            }
            child.await;
        });
        self.children
            .supervise(self.task_manager.clone(), task_id, handle);
        started.await.map_err(|_| {
            blockcell_core::Error::Tool("Independent task failed during startup".into())
        })?;
        Ok(Box::new(TypedHandle {
            lineage,
            task_manager: self.task_manager.clone(),
        }))
    }
}
