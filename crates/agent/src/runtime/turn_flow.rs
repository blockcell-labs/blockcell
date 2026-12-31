use super::*;

pub(super) fn allows_memory_extraction(message: &InboundMessage) -> bool {
    !matches!(
        message.channel.as_str(),
        "ghost" | "cron" | "heartbeat" | "system"
    ) && message
        .metadata
        .get("ghost")
        .and_then(serde_json::Value::as_bool)
        != Some(true)
}

#[test]
fn session_summary_requires_an_interactive_turn() {
    let mut message = InboundMessage::cli("hello");
    assert!(allows_memory_extraction(&message));
    for channel in ["ghost", "cron", "heartbeat", "system"] {
        message.channel = channel.into();
        assert!(!allows_memory_extraction(&message));
    }
    message.channel = "ws".into();
    assert!(allows_memory_extraction(&message));
    message.metadata = serde_json::json!({"ghost": true});
    assert!(!allows_memory_extraction(&message));
}

impl AgentRuntime {
    pub(crate) async fn audit_provider_attempt(
        &self,
        session_key: &str,
        served: &ServedBy,
        usage: Option<&serde_json::Value>,
        duration_ms: u64,
        failure: Option<blockcell_core::FailureKind>,
        timing: Option<serde_json::Value>,
    ) {
        let (input_tokens, output_tokens) = usage.map(extract_llm_usage_tokens).unwrap_or_default();
        self.record_activity(session_key, serde_json::json!({
            "phase":"attempt_end", "model":served.model, "provider":served.provider,
            "failure":failure.map(|kind| kind.as_str()), "duration_ms":duration_ms, "timing":timing,
        })).await;
        let price = self
            .config
            .agents
            .defaults
            .model_pool
            .iter()
            .find(|entry| entry.model == served.model && entry.provider == served.provider);
        let cost_known = price.is_some_and(|entry| {
            entry.input_price.is_some_and(|p| p.is_finite() && p >= 0.0)
                && entry
                    .output_price
                    .is_some_and(|p| p.is_finite() && p >= 0.0)
        });
        let cost_cents = price.filter(|_| cost_known).map_or(0, |entry| {
            ((input_tokens as f64 * entry.input_price.unwrap_or_default()
                + output_tokens as f64 * entry.output_price.unwrap_or_default())
                / 10_000.0)
                .ceil() as u64
        });
        let event = blockcell_runtime_api::audit::AuditEvent::ProviderCall {
            provider: served.provider.clone(),
            model: served.model.clone(),
            input_tokens,
            output_tokens,
            cost_cents,
            duration_ms,
            timestamp_ms: chrono::Utc::now().timestamp_millis(),
            session_key: session_key.to_string(),
            outcome: Some(
                if failure.is_some() {
                    "failed"
                } else {
                    "succeeded"
                }
                .to_string(),
            ),
            failure_kind: failure.map(|kind| kind.as_str().to_string()),
            cost_known: Some(cost_known && usage.is_some()),
            timing,
        };
        let logger = Arc::clone(&self.audit_logger);
        let key = session_key.to_string();
        match blockcell_core::blocking::spawn_blocking(move || {
            logger
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .log_observed_event(&key, event)
        })
        .await
        {
            Ok(Ok(())) => {}
            result => warn!(?result, "Provider-call audit write failed"),
        }
    }

    pub(crate) fn audit_budget_snapshot(
        &self,
        session_key: &str,
        kind: &str,
        snapshot: &blockcell_core::BudgetSnapshot,
    ) {
        // This path must commit the refusal before control flow returns. Like the
        // budget check itself it never starts another model request.
        if let Err(error) = self
            .audit_logger
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .log_budget_event(
                session_key,
                kind,
                snapshot.usage_ratio,
                snapshot.total_tokens_used,
                snapshot.cost_used_micro_usd / 10_000,
            )
        {
            warn!(%error, "Budget audit write failed");
        }
    }
    pub(crate) async fn chat_with_provider(
        &self,
        messages: &[ChatMessage],
        tools: &[serde_json::Value],
    ) -> Result<(LLMResponse, ServedBy)> {
        if let Some((pidx, provider)) = self.provider_pool.acquire() {
            let result = provider.chat(messages, tools).await;
            match &result {
                Ok(_) => self.provider_pool.report(pidx, CallResult::Success),
                Err(e) => self
                    .provider_pool
                    .report(pidx, ProviderPool::classify_failure(e)),
            }
            result.map(|response| (response, self.served_by(pidx)))
        } else {
            Err(blockcell_core::Error::Config(
                "ProviderPool: no healthy providers".to_string(),
            ))
        }
    }

    pub(crate) fn served_by(&self, pool_idx: usize) -> ServedBy {
        self.provider_pool.served_by(pool_idx).unwrap_or_default()
    }

    /// Retrieve this accounting period's authoritative tracker. Keeping its Arc
    /// in the shared registry preserves both cumulative spend and the identity
    /// held by in-flight calls or child budgets; it is not an evictable cache.
    pub(crate) fn budget_tracker_for_session(&self, session_key: &str) -> BudgetTrackerHandle {
        self.session_state.budget_trackers.tracker(
            session_key,
            &self.config.budget,
            &self.parent_budget,
        )
    }

    pub(crate) fn record_context_window_estimate(
        &self,
        session_key: &str,
        tokens_used: usize,
        token_limit: usize,
        compact_threshold_ratio: f64,
    ) {
        let compact_threshold_tokens =
            (token_limit as f64 * compact_threshold_ratio.clamp(0.0, 1.0)) as u64;
        self.budget_tracker_for_session(session_key)
            .record_context_window(
                tokens_used as u64,
                token_limit as u64,
                compact_threshold_tokens,
            );
    }

    pub(crate) fn record_served_llm_budget(
        &self,
        session_key: &str,
        response: &LLMResponse,
        served: Option<&ServedBy>,
    ) -> std::result::Result<(), BudgetExhaustedError> {
        self.record_served_llm_usage(session_key, &response.usage, served)
    }

    pub(crate) fn record_served_llm_usage(
        &self,
        session_key: &str,
        usage: &serde_json::Value,
        served: Option<&ServedBy>,
    ) -> std::result::Result<(), BudgetExhaustedError> {
        let (input_tokens, output_tokens) = extract_llm_usage_tokens(usage);
        let (cache_read_tokens, cache_creation_tokens) = extract_llm_cache_tokens(usage);
        blockcell_learning::ghost_metrics::get_ghost_metrics(&self.paths)
            .record_prompt_cache_usage(input_tokens, cache_read_tokens, cache_creation_tokens);
        if input_tokens == 0 && output_tokens == 0 {
            return Ok(());
        }

        let cost_micro_usd = match served {
            Some(served) => self
                .config
                .agents
                .defaults
                .model_pool
                .iter()
                .find(|entry| entry.model == served.model && entry.provider == served.provider)
                .map_or(0, |entry| {
                    let cost = input_tokens as f64 * entry.input_price.unwrap_or(0.0)
                        + output_tokens as f64 * entry.output_price.unwrap_or(0.0);
                    if cost.is_finite() && cost > 0.0 {
                        cost.ceil() as u64
                    } else {
                        0
                    }
                }),
            None => self.estimate_llm_cost_micro_usd(input_tokens, output_tokens),
        };
        let tracker = self.budget_tracker_for_session(session_key);
        let snapshot = tracker.record_usage(input_tokens, output_tokens, cost_micro_usd);

        if tracker.should_warn() {
            warn!(
                session_key,
                usage_ratio = snapshot.usage_ratio,
                tokens_used = snapshot.total_tokens_used,
                cost_used_micro_usd = snapshot.cost_used_micro_usd,
                "Budget warning: usage at {:.0}%",
                snapshot.usage_ratio * 100.0
            );
        }

        if tracker.should_warn() {
            self.audit_budget_snapshot(session_key, "warning", &snapshot);
        }
        match tracker.check_budget() {
            Ok(_) => Ok(()),
            Err(error) => {
                self.audit_budget_snapshot(session_key, "exhausted", &error.snapshot);
                Err(error)
            }
        }
    }

    pub(crate) fn estimate_llm_cost_micro_usd(&self, input_tokens: u64, output_tokens: u64) -> u64 {
        let defaults = &self.config.agents.defaults;
        let priced_entry = defaults.model_pool.iter().find(|entry| {
            entry.model == defaults.model
                && defaults
                    .provider
                    .as_ref()
                    .map(|provider| provider == &entry.provider)
                    .unwrap_or(true)
                && (entry.input_price.is_some() || entry.output_price.is_some())
        });

        let Some(entry) = priced_entry else {
            return 0;
        };

        let cost_micro_usd = input_tokens as f64 * entry.input_price.unwrap_or(0.0)
            + output_tokens as f64 * entry.output_price.unwrap_or(0.0);
        if cost_micro_usd <= 0.0 || !cost_micro_usd.is_finite() {
            0
        } else {
            cost_micro_usd.ceil() as u64
        }
    }

    pub(super) fn model_request_event(
        &self,
        msg: &InboundMessage,
        messages: &[ChatMessage],
        tools: &[serde_json::Value],
    ) -> AgentEvent {
        let schemas = serde_json::to_string(tools).unwrap_or_default();
        let (system_bytes, user_bytes, history_bytes) = super::request_part_bytes(messages);
        let context = matches!(msg.channel.as_str(), "ws" | "coding_member").then(|| {
            let mut counts = blockcell_memory::token::estimate_request_context(messages, &schemas);
            counts.window = self.config.agents.defaults.max_context_tokens;
            counts.compact_at = self.memory_system.as_ref().and_then(|memory| {
                let config = memory.config();
                config.compact_enabled.then(|| {
                    (config.token_budget as f64 * config.layer4.compact_threshold_ratio) as usize
                })
            });
            counts
        });
        AgentEvent::AgentRequest {
            fingerprints: context.map(|_| {
                use sha2::{Digest, Sha256};
                let mut system = Sha256::new();
                for message in messages.iter().filter(|message| message.role == "system") {
                    system.update(serde_json::to_vec(&message.content).unwrap_or_default());
                }
                serde_json::json!({"system":format!("{:x}",system.finalize()),
                    "tools":format!("{:x}",Sha256::digest(schemas.as_bytes()))})
            }),
            context,
            message_count: messages.len(),
            tool_count: tools.len(),
            tool_schema_bytes: schemas.len(),
            system_bytes,
            user_bytes,
            history_bytes,
        }
    }

    /// 带 agent/request、agent/request-error、model/response 事件的模型调用。
    pub(super) async fn chat_with_provider_observed(
        &self,
        msg: &InboundMessage,
        session_id: &str,
        messages: &[ChatMessage],
        tools: &[serde_json::Value],
    ) -> Result<LLMResponse> {
        let mut event = self.model_request_event(msg, messages, tools);
        self.dispatch_event(msg, session_id, &mut event).await;
        let _reservation = self
            .budget_tracker_for_session(session_id)
            .try_reserve_request()
            .map_err(|error| {
                self.audit_budget_snapshot(session_id, "admission_denied", &error.snapshot);
                blockcell_core::Error::Other(error.message)
            })?;
        let result = if let Some((index, provider)) = self.provider_pool.acquire() {
            let served = self.served_by(index);
            let started = std::time::Instant::now();
            let response = provider.chat(messages, tools).await;
            let failure = response
                .as_ref()
                .err()
                .map(|error| error.provider_failure_kind());
            self.audit_provider_attempt(
                session_id,
                &served,
                response.as_ref().ok().map(|response| &response.usage),
                started.elapsed().as_millis() as u64,
                failure,
                None,
            )
            .await;
            self.provider_pool.report(
                index,
                match &response {
                    Ok(_) => CallResult::Success,
                    Err(error) => ProviderPool::classify_failure(error),
                },
            );
            response.map(|response| (response, served))
        } else {
            Err(blockcell_core::Error::Config(
                "ProviderPool: no healthy providers".into(),
            ))
        };
        let mut event = match &result {
            Ok((response, served_by)) => model_response_event(&self.config, response, served_by),
            Err(error) => request_error_event(error),
        };
        self.dispatch_event(msg, session_id, &mut event).await;
        let (mut response, served) = result?;
        if let Err(error) = self.record_served_llm_budget(session_id, &response, Some(&served)) {
            // A completed answer is still deliverable. The shared tracker blocks
            // all subsequent requests once the response crosses the limit.
            if response.tool_calls.is_empty()
                && response
                    .content
                    .as_ref()
                    .is_some_and(|s| !s.trim().is_empty())
            {
                if let Some(content) = response.content.as_mut() {
                    content.push_str(&format!("\n\n⚠️ {}", error.message));
                }
            } else {
                return Err(blockcell_core::Error::Other(error.message));
            }
        }
        Ok(response)
    }

    /// 不带工具的收尾模型调用（强制最终回答、子代理结果汇总）作为独立 step 记录，
    /// 保证 model/request、model/response 落在某个 step 内，事件日志可完整重放。
    pub(crate) async fn run_final_model_step(
        &mut self,
        msg: &InboundMessage,
        session_id: &str,
        messages: &[ChatMessage],
    ) -> Result<LLMResponse> {
        let step = self.begin_step();
        self.dispatch_event(
            msg,
            session_id,
            &mut AgentEvent::StepStart { iteration: step },
        )
        .await;
        let request = if self.turn.coding.enabled {
            coding_workflow::visible_file_reads(messages)
        } else {
            std::borrow::Cow::Borrowed(messages)
        };
        let result = self
            .chat_with_provider_observed(msg, session_id, &request, &[])
            .await;
        self.end_step(msg, session_id, step, 0).await;
        result
    }

    pub(crate) async fn run_prompt_skill_loop(
        &mut self,
        msg: &InboundMessage,
        messages: Vec<ChatMessage>,
        tools: Vec<serde_json::Value>,
        tool_names: &[String],
        active_skill_dir: Option<PathBuf>,
    ) -> Result<PromptSkillLoopOutput> {
        // 技能循环与主循环共用 turn 内单调递增的 step 编号；结束后恢复外层 step 为当前 step。
        let outer_step = self.turn.current_step;
        let result = Box::pin(self.run_prompt_skill_steps(
            msg,
            messages,
            tools,
            tool_names,
            active_skill_dir,
        ))
        .await;
        self.turn.current_step = outer_step;
        result
    }

    async fn run_prompt_skill_steps(
        &mut self,
        msg: &InboundMessage,
        messages: Vec<ChatMessage>,
        tools: Vec<serde_json::Value>,
        tool_names: &[String],
        active_skill_dir: Option<PathBuf>,
    ) -> Result<PromptSkillLoopOutput> {
        let mut task_progress = super::task_progress::TaskProgress::default();
        if let Some(value) = msg.metadata.get("task_contract") {
            task_progress
                .register_contract_value(value, &crate::desktop_project::workspace(&self.paths))?;
        }
        let session_id = persist_session_key_for(msg);
        let allowed_tool_names = tool_names.iter().cloned().collect::<HashSet<_>>();
        let mut loop_guard = ToolLoopGuard::new(self.config.agents.defaults.max_tool_iterations);
        let mut over_iteration: bool = false;
        let mut current_messages = messages;
        let mut trace_messages = Vec::new();
        let mut tool_outcomes = Vec::new();
        let mut verification_nudged = false;
        let mut deliverable_nudged = false;
        let mut answer_before_continuation: Option<(String, usize)> = None;

        let final_response = loop {
            let step = self.begin_step();
            let pre_step = self
                .run_pre_step(msg, &session_id, step, &mut current_messages, None, None)
                .await;
            if let PreStepDecision::Stop { reason } = pre_step.decision {
                break reason;
            }
            let response = match self
                .chat_with_provider_observed(msg, &session_id, &current_messages, &tools)
                .await
            {
                Ok(response) => response,
                Err(error) => {
                    self.end_step(msg, &session_id, step, 0).await;
                    return Err(error);
                }
            };
            let tool_call_count = response.tool_calls.len();

            if response.tool_calls.is_empty() {
                let continuation = if !verification_nudged
                    && task_progress.needs_verification()
                    && self.config.agents.defaults.verification.should_gate(
                        self.one_shot_cli_auto_coding,
                        task_progress.contract.verification
                            == blockcell_core::task_contract::VerificationPolicy::Required,
                    ) {
                    verification_nudged = true;
                    Some(format!(
                        "{} {}",
                        super::process_message_inner::CODING_VERIFICATION_HINT,
                        task_progress.verification_hint()
                    ))
                } else if !deliverable_nudged {
                    task_progress.first_incomplete_output(&crate::desktop_project::workspace(&self.paths)).map(|missing| {
                        deliverable_nudged = true;
                        format!("声明要求的产物 `{missing}` 尚未满足。请完成并写入；如果无法完成，请明确说明原因与卡点。")
                    })
                } else {
                    None
                };
                if let Some(hint) = continuation {
                    // Keep the last non-empty conclusion with its workspace
                    // revision. A later empty continuation must not erase it,
                    // nor resurrect it after another edit or a failed check.
                    let content = response.content.as_deref().unwrap_or_default();
                    if !content.trim().is_empty() {
                        answer_before_continuation =
                            Some((content.to_string(), task_progress.revision()));
                    } else if answer_before_continuation.is_none() {
                        answer_before_continuation =
                            Some((String::new(), task_progress.revision()));
                    }
                    let answer = ChatMessage::assistant_with_reasoning(
                        response.content.as_deref().unwrap_or_default(),
                        response.reasoning_content.clone(),
                    );
                    current_messages.push(answer.clone());
                    trace_messages.push(answer);
                    current_messages.push(ChatMessage::user(&hint));
                    self.end_step(msg, &session_id, step, 0).await;
                    continue;
                }
                self.dispatch_event(
                    msg,
                    &session_id,
                    &mut AgentEvent::StepEnd {
                        iteration: step,
                        tool_calls: 0,
                    },
                )
                .await;
                break response.content.unwrap_or_default();
            }

            let assistant_tool_call = ChatMessage {
                id: None,
                role: "assistant".to_string(),
                content: serde_json::Value::String(response.content.unwrap_or_default()),
                reasoning_content: response.reasoning_content.clone(),
                tool_calls: Some(response.tool_calls.clone()),
                tool_call_id: None,
                name: None,
            };
            current_messages.push(assistant_tool_call.clone());
            trace_messages.push(assistant_tool_call);

            let mut verification_feedback = Vec::new();
            for tool_call in response.tool_calls {
                if self
                    .tool_registry
                    .get(&tool_call.name)
                    .is_some_and(|tool| tool.accepts_execution_annotations())
                {
                    if let Ok(annotations) =
                        blockcell_tool_api::evidence::ExecutionAnnotations::parse(
                            &tool_call.arguments,
                        )
                    {
                        if let Some(contract) = annotations.task_contract {
                            task_progress.register_contract(
                                &contract,
                                &crate::desktop_project::workspace(&self.paths),
                            );
                        }
                    }
                }
                let tool_output =
                    if crate::prompt_skill_executor::PromptSkillExecutor::is_tool_allowed(
                        &tool_call.name,
                        &allowed_tool_names,
                    ) {
                        match loop_guard.admit(&tool_call.name) {
                            Ok(()) => {
                                self.execute_tool_call_with_verification_policy(
                                    &tool_call,
                                    msg,
                                    active_skill_dir.clone(),
                                    None,
                                    task_progress.contract.verification,
                                )
                                .await
                            }
                            Err(denied) => {
                                over_iteration = true;
                                self.record_unexecuted_tool_call(
                                    &tool_call,
                                    msg,
                                    ToolOutcome::Rejected,
                                    &denied,
                                )
                                .await;
                                ToolCallOutput::rejected(denied)
                            }
                        }
                    } else {
                        let denied = serde_json::json!({
                            "error": format!(
                                "Tool '{}' is not available inside prompt skill scope.",
                                tool_call.name
                            ),
                            "tool": tool_call.name,
                            "hint": "Use only the tools declared by the active skill."
                        })
                        .to_string();
                        self.record_unexecuted_tool_call(
                            &tool_call,
                            msg,
                            ToolOutcome::Rejected,
                            &denied,
                        )
                        .await;
                        ToolCallOutput::rejected(denied)
                    };
                if let Some(contract) = &tool_output.evidence.annotations.task_contract {
                    task_progress.register_contract(
                        contract,
                        &crate::desktop_project::workspace(&self.paths),
                    );
                }
                task_progress.observe(
                    &tool_output.evidence,
                    matches!(tool_output.outcome, ToolOutcome::Succeeded),
                );
                self.turn.verification_command = task_progress
                    .last_verification
                    .as_ref()
                    .filter(|_| !task_progress.needs_verification())
                    .map(|(_, command)| command.clone());
                self.turn.verification_reason =
                    Some(task_progress.verification_reason().to_string());
                tool_outcomes.push((tool_call.name.clone(), format!("{:?}", tool_output.outcome)));
                if loop_guard.record(&tool_call, tool_call_failed(&tool_output)) {
                    over_iteration = true;
                    warn!(
                        tool = %tool_call.name,
                        "Stopping prompt skill loop after three identical tool-call failures"
                    );
                }
                let mut tool_message = ChatMessage::tool_result(&tool_call.id, &tool_output.text);
                tool_message.name = Some(tool_call.name.clone());
                current_messages.push(tool_message.clone());
                trace_messages.push(tool_message);
                if let Some(feedback) = task_progress.take_failure_feedback() {
                    verification_feedback.push(ChatMessage::user(&feedback));
                }
            }
            current_messages.extend(verification_feedback);
            self.dispatch_event(
                msg,
                &session_id,
                &mut AgentEvent::StepEnd {
                    iteration: step,
                    tool_calls: tool_call_count,
                },
            )
            .await;

            if over_iteration {
                let mut final_messages = current_messages.clone();
                final_messages.push(ChatMessage::user(
                    "请基于以上技能上下文和工具结果，直接给出最终答案。不要再调用任何工具。",
                ));
                let final_response = self
                    .run_final_model_step(msg, &session_id, &final_messages)
                    .await?
                    .content
                    .unwrap_or_default();
                break final_response;
            }
        };

        let final_response = match answer_before_continuation {
            Some((original, revision)) => {
                let mut reason = task_progress.verification_reason().to_string();
                if let Some(missing) = task_progress
                    .first_incomplete_output(&crate::desktop_project::workspace(&self.paths))
                {
                    reason.push_str(&format!(
                        "; required output `{missing}` is missing or unchanged"
                    ));
                }
                super::process_message_inner::merge_verification_answer(
                    &original,
                    &final_response,
                    task_progress.can_reuse_answer(revision),
                    &reason,
                )
            }
            None => final_response,
        };
        let final_response = strip_fake_tool_calls(final_response.trim());
        Ok(PromptSkillLoopOutput {
            task_contract: task_progress
                .contract_for_continuation(&crate::desktop_project::workspace(&self.paths)),
            tool_outcomes,
            final_response: final_response.trim().to_string(),
            trace_messages,
        })
    }

    pub(crate) fn last_local_exec_tool_name(trace_messages: &[ChatMessage]) -> Option<String> {
        for message in trace_messages.iter().rev() {
            if let Some(name) = message.name.as_deref() {
                if matches!(name, "exec_skill_script" | "exec_local") {
                    return Some(name.to_string());
                }
            }

            if let Some(tool_calls) = message.tool_calls.as_ref() {
                for call in tool_calls.iter().rev() {
                    if matches!(call.name.as_str(), "exec_skill_script" | "exec_local") {
                        return Some(call.name.clone());
                    }
                }
            }
        }

        None
    }

    pub(crate) async fn decide_interaction(
        &mut self,
        msg: &InboundMessage,
        disabled_skills: &HashSet<String>,
        classifier: &crate::intent::IntentClassifier,
        recent_skill_name: Option<&str>,
    ) -> Result<InteractionDecision> {
        let forced_skill_name = msg
            .metadata
            .get("forced_skill_name")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let static_scope = super::uses_static_tool_scope(&self.config);
        let hints_enabled = self
            .config
            .intent_router
            .as_ref()
            .is_some_and(|r| r.lexical_hints);
        let chat_intents = if !static_scope || hints_enabled {
            classifier.classify(&msg.content)
        } else {
            vec![IntentCategory::Unknown]
        };
        if !forced_skill_name.is_empty() {
            let active_skill = self.context_builder.resolve_active_skill_by_name(
                forced_skill_name,
                disabled_skills,
                SkillInvocationSource::Scheduled,
            )?;

            info!(
                mode = ?InteractionMode::Skill,
                active_skill = %active_skill.name,
                "Interaction mode resolved from forced skill"
            );

            return Ok(InteractionDecision {
                active_skill: Some(active_skill),
                chat_intents,
                mode: InteractionMode::Skill,
            });
        }

        let explicit_coding = static_scope && self.runtime_handle.is_some()
            && self.forced_interaction_mode.is_none() && matches!(msg.channel.as_str(), "cli" | "ws")
            && coding::explicit_request(&msg.content);
        let code_workspace_fallback = self.one_shot_cli_auto_coding
            && self.forced_interaction_mode.is_none()
            && (static_scope
                || (!chat_intents.contains(&IntentCategory::Coding)
                    && !(chat_intents.len() == 1
                        && matches!(chat_intents[0], IntentCategory::Chat))))
            && super::workspace_looks_like_code(&crate::desktop_project::workspace(&self.paths));
        let mode = super::resolve_interaction_mode(
            false,
            if static_scope { &[] } else { &chat_intents },
            self.forced_interaction_mode,
            explicit_coding || code_workspace_fallback,
        );
        info!(
            mode = ?mode,
            intents = ?chat_intents,
            recent_skill = recent_skill_name,
            "Interaction mode resolved from unified entry"
        );
        Ok(InteractionDecision {
            active_skill: None,
            chat_intents,
            mode,
        })
    }

    pub(crate) async fn execute_decided_skill_route(
        &mut self,
        decision: &InteractionDecision,
        msg: &InboundMessage,
        persist_session_key: &str,
        recent_skill_name: Option<&str>,
    ) -> Option<Result<String>> {
        if !matches!(decision.mode, InteractionMode::Skill) {
            return None;
        }

        let skill_ctx = decision.active_skill.as_ref()?;
        info!(
            skill = %skill_ctx.name,
            "Skill matched — entering unified skill executor"
        );
        Some(
            self.execute_skill_for_user(skill_ctx, msg, persist_session_key, recent_skill_name)
                .await
                .map(|result| result.final_response),
        )
    }

    pub(super) async fn record_skill_activation(
        &mut self,
        skill: &ActiveSkillContext,
        msg: &InboundMessage,
        session_key: &str,
        track_for_recovery: bool,
    ) {
        if let Some(memory_system) = self.memory_system.as_mut().filter(|_| track_for_recovery) {
            memory_system.record_skill_load(&skill.name, &skill.prompt_md);
            debug!(skill_name = %skill.name, "[layer4] Tracked skill activation for recovery");
        }
        let mut event = AgentEvent::SkillActivated {
            name: skill.name.clone(),
            version: self
                .context_builder
                .skill_manager()
                .and_then(|manager| manager.get(&skill.name))
                .and_then(|skill| skill.current_version.clone()),
        };
        self.dispatch_event(msg, session_key, &mut event).await;
    }

    pub(crate) async fn execute_skill_for_user(
        &mut self,
        active_skill: &ActiveSkillContext,
        msg: &InboundMessage,
        persist_session_key: &str,
        recent_skill_name: Option<&str>,
    ) -> Result<SkillExecutionResult> {
        self.ensure_session_memory_system(persist_session_key).await;
        self.record_skill_activation(active_skill, msg, persist_session_key, true)
            .await;

        let mut history = self.session_store.load(persist_session_key)?;
        let staged = self.turn.id.as_ref().and_then(|id| {
            let index = history
                .iter()
                .position(|row| row.role == "user" && row.id.as_ref() == Some(id))?;
            Some(history.remove(index))
        });
        let (result, mut session_metadata, allowed_tools) = self
            .run_skill_for_turn(
                active_skill,
                msg,
                &history,
                persist_session_key,
                recent_skill_name,
            )
            .await?;
        record_active_skill_name(&mut session_metadata, &active_skill.name);
        let mut updated_history = history;
        let user_index = updated_history.len();
        persist_prompt_skill_history(
            &mut updated_history,
            &msg.content,
            &active_skill.name,
            &allowed_tools,
            &result.trace_messages,
            &result.final_response,
        );
        if let Some(user) = staged {
            updated_history[user_index] = user;
            if let Some(metadata) = session_metadata.as_object_mut() {
                metadata.remove("pending_reply");
            }
        }
        self.session_store.save_with_metadata(
            persist_session_key,
            &updated_history,
            &session_metadata,
        )?;
        self.end_turn(
            msg,
            persist_session_key,
            result.final_response.clone(),
            None,
        )
        .await;
        // Skill-routed turns return before the general message pipeline. Keep
        // the same turn-end learning boundary and review scheduling semantics
        // as ordinary turns instead of silently dropping this episode.
        if let Err(error) = self.capture_turn_end_learning_boundary(
            msg,
            &updated_history,
            &result.final_response,
            &std::collections::HashMap::new(),
            true,
        ) {
            tracing::warn!(error = %error, "Skill turn learning boundary capture failed");
        }
        self.spawn_pending_ghost_background_reviews();
        self.deliver_skill_response(msg, &result.final_response, Some("skill"))
            .await;

        Ok(result)
    }

    pub(crate) fn resolved_skill_tool_names(
        &self,
        active_skill: &ActiveSkillContext,
    ) -> Vec<String> {
        // 技能显式声明的工具即使是 discoverable 也会展示；可见性不影响能否执行。
        let available_tools = self
            .tool_registry
            .tool_names()
            .into_iter()
            .collect::<HashSet<_>>();
        let mut declared_tools = active_skill.tools.clone();
        if self
            .context_builder
            .skill_manager()
            .and_then(|manager| manager.get(&active_skill.name))
            .map(|skill| skill.card)
            .is_some_and(|card| card.supports_local_exec)
        {
            declared_tools.push("exec_skill_script".to_string());
            declared_tools.push("exec_local".to_string());
        }
        let mut tools =
            crate::prompt_skill_executor::PromptSkillExecutor::resolve_allowed_tool_names(
                &declared_tools,
                &available_tools,
            );
        self.filter_capability_tools(&mut tools);
        tools
    }

    pub(crate) async fn run_skill_for_turn(
        &mut self,
        active_skill: &ActiveSkillContext,
        msg: &InboundMessage,
        history: &[ChatMessage],
        session_key: &str,
        recent_skill_name: Option<&str>,
    ) -> Result<(SkillExecutionResult, serde_json::Value, Vec<String>)> {
        let manual_mode = determine_manual_load_mode(&active_skill.name, history);
        info!(
            skill = %active_skill.name,
            manual_mode = ?manual_mode,
            "Unified skill executor starting"
        );

        let mut prompt_skill = active_skill.clone();
        prompt_skill.inject_prompt_md = manual_mode.should_inject(active_skill, recent_skill_name);

        let allowed_tools = self.resolved_skill_tool_names(&prompt_skill);
        let (final_response, trace_messages, session_metadata) = self
            .run_prompt_skill_for_session(&prompt_skill, msg, history, session_key, &allowed_tools)
            .await?;

        Ok((
            SkillExecutionResult {
                final_response,
                trace_messages,
            },
            session_metadata,
            allowed_tools,
        ))
    }

    pub(crate) async fn persist_and_deliver_final_response(
        &mut self,
        ctx: FinalResponseContext<'_>,
    ) -> Result<String> {
        let FinalResponseContext {
            msg,
            persist_session_key,
            history,
            session_metadata,
            final_response,
            collected_media,
            cron_deliver_target,
        } = ctx;
        let final_response = strip_fake_tool_calls(final_response.trim());
        info!(target: "chat::output", content = %final_response, "Final response");

        // Extract reasoning_content from the last assistant message in history
        // (populated by DeepSeek thinking mode etc.) so channels can display it.
        let reasoning_content = history
            .iter()
            .rev()
            .find(|m| m.role == "assistant")
            .and_then(|m| m.reasoning_content.clone())
            .filter(|r| !r.is_empty());

        // The delivered answer is persisted verbatim. Context saving happens when
        // the history is turned into a model request (see
        // `response_cache::stub_long_answers_for_model`): rewriting the stored
        // message here made the saved transcript show a cache reference instead
        // of the answer the user actually received.

        self.session_store
            .save_turn(persist_session_key, history, session_metadata)?;
        self.end_turn(msg, persist_session_key, final_response.clone(), None)
            .await;

        if allows_memory_extraction(msg) && history.len() >= 6 {
            if let Some(ref store) = self.memory_store {
                let summary = Self::build_extractive_summary(history);
                if !summary.is_empty() {
                    if let Err(e) = store.upsert_session_summary(persist_session_key, &summary) {
                        debug!(error = %e, "Failed to upsert session summary");
                    }
                }
            }
        }

        if msg.channel == "cron"
            && msg
                .metadata
                .get("cron_agent")
                .and_then(|v| v.as_bool())
                .unwrap_or(false)
        {
            if let Some(tx) = &self.outbound_tx {
                let mut outbound =
                    OutboundMessage::new(&msg.channel, &msg.chat_id, &final_response);
                outbound.account_id = msg.account_id.clone();
                outbound.reasoning_content = reasoning_content.clone();
                outbound.media = collected_media.clone();
                outbound.metadata = extract_reply_metadata(msg);
                let _ = tx.send(outbound).await;
            }

            if let Some((channel, to)) = cron_deliver_target {
                self.deliver_cron_response(
                    msg,
                    &channel,
                    &to,
                    &final_response,
                    Some("agent"),
                    reasoning_content.as_deref(),
                    &collected_media,
                )
                .await;
            }

            return Ok(final_response.to_string());
        }

        if msg.channel == "ws" || msg.channel == "cli" {
            if let Some(ref event_tx) = self.event_tx {
                let mut event = serde_json::json!({
                    "type": "message_done",
                    "channel": msg.channel,
                    "agent_id": self.agent_id.clone().unwrap_or_else(|| "default".to_string()),
                    "chat_id": msg.chat_id,
                    "task_id": "",
                    "content": final_response,
                    "tool_calls": 0,
                    "duration_ms": 0,
                    "media": collected_media,
                });
                if let Some(ref rc) = reasoning_content {
                    event["reasoning_content"] = serde_json::Value::String(rc.clone());
                }
                let _ = event_tx.send(event.to_string());
            }
        }

        if msg.channel != "ghost" {
            if let Some(tx) = &self.outbound_tx {
                let mut outbound =
                    OutboundMessage::new(&msg.channel, &msg.chat_id, &final_response);
                outbound.account_id = msg.account_id.clone();
                outbound.reasoning_content = reasoning_content.clone();
                outbound.media = collected_media.clone();
                outbound.metadata = extract_reply_metadata(msg);
                // The runtime already sent message_done via event_tx for ws channel;
                // tell the bridge not to echo it back as a second message_done.
                outbound.skip_ws_echo = true;
                let _ = tx.send(outbound).await;
            }
        }

        if let Some((channel, to)) = cron_deliver_target {
            self.deliver_cron_response(
                msg,
                &channel,
                &to,
                &final_response,
                None,
                reasoning_content.as_deref(),
                &collected_media,
            )
            .await;
        }

        Ok(final_response.to_string())
    }
}
