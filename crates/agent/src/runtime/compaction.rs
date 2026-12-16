use super::*;

fn select_recent_messages(
    messages: &[ChatMessage],
    keep_recent_messages: usize,
) -> Vec<ChatMessage> {
    if keep_recent_messages == 0 || messages.is_empty() {
        return Vec::new();
    }

    let mut start = messages.len().saturating_sub(keep_recent_messages);

    // A retained suffix must not begin in the middle of a tool-result group.
    while start > 0 && messages[start].role == "tool" {
        start -= 1;
    }

    // If the boundary lands on a tool-calling assistant, retain it only when
    // every declared result is present consecutively. Otherwise skip the
    // incomplete group so the rebuilt provider request remains valid.
    if messages[start].role == "assistant" {
        if let Some(tool_calls) = &messages[start].tool_calls {
            if !tool_calls.is_empty() {
                let expected: std::collections::HashSet<&str> =
                    tool_calls.iter().map(|call| call.id.as_str()).collect();
                let mut found = std::collections::HashSet::new();
                let mut end = start + 1;
                while end < messages.len() && messages[end].role == "tool" {
                    if let Some(id) = messages[end].tool_call_id.as_deref() {
                        found.insert(id);
                    }
                    end += 1;
                }
                if !expected.iter().all(|id| found.contains(id)) {
                    start = end;
                }
            }
        }
    }

    while start < messages.len() && messages[start].role == "tool" {
        start += 1;
    }

    messages[start..].to_vec()
}

impl AgentRuntime {
    /// Build an extractive summary from session history (no LLM call).
    /// Extracts user questions and final assistant answers, truncated to fit.
    pub(crate) fn build_extractive_summary(history: &[ChatMessage]) -> String {
        blockcell_memory::compact::build_extractive_summary(history)
    }

    /// Replace `messages` in place with the compacted form: a system summary,
    /// a continuation user turn, then the retained recent messages.
    pub(crate) fn rebuild_messages_after_compact(
        messages: &mut Vec<ChatMessage>,
        compact: &blockcell_memory::compact::CompactResult,
    ) {
        messages.clear();
        messages.push(ChatMessage::system(&compact.to_compact_message()));
        messages.push(ChatMessage::user("请继续当前任务。"));
        messages.extend(compact.recent_messages.iter().cloned());
    }

    /// Clear file/skill trackers and reset incremental memory baselines after a
    /// successful compact, so the next compact does not re-restore the same
    /// context and memory extraction keeps triggering.
    pub(crate) fn finalize_trackers_after_compact(&mut self, history: &[ChatMessage]) {
        if let Some(ms) = self.memory_system.as_mut() {
            ms.file_tracker_mut().clear();
            ms.skill_tracker_mut().clear();
            ms.reset_baselines_after_compact(history);
        }
    }

    /// Run a Layer-4 compact and, on success, replace both the in-flight LLM
    /// message list and the persisted history with the compacted form, saving
    /// the new history to the session store. Returns whether the compact
    /// succeeded. `phase` identifies the trigger (e.g. "pre-loop") in logs and compaction events.
    pub(crate) async fn apply_layer4_compact_in_loop(
        &mut self,
        current_messages: &mut Vec<ChatMessage>,
        history: &mut Vec<ChatMessage>,
        msg: &InboundMessage,
        persist_session_key: &str,
        phase: &str,
    ) -> bool {
        if let Err(e) = self
            .capture_pre_compress_learning_boundary(persist_session_key, current_messages)
            .await
        {
            warn!(error = %e, session_key = %persist_session_key, "Ghost learning pre-compress capture failed");
        }
        let compact_result = self
            .execute_layer4_compact(current_messages, msg, persist_session_key, phase, true)
            .await;
        if !compact_result.success {
            warn!(error = ?compact_result.error, phase, "[layer4] Compact failed, continuing without compression");
            return false;
        }
        Self::rebuild_messages_after_compact(current_messages, &compact_result);
        info!(
            phase,
            post_compact_tokens = estimate_messages_tokens(current_messages),
            "[layer4] Compact completed, messages replaced with summary"
        );
        Self::rebuild_messages_after_compact(history, &compact_result);
        if let Err(e) = self.session_store.save(persist_session_key, history) {
            warn!(error = %e, phase, "[layer4] 无法保存 compacted history");
        }
        self.finalize_trackers_after_compact(history);
        self.context_builder
            .clear_injected_retrieval_for_session(persist_session_key);
        true
    }

    /// Execute Layer 4 Full Compact - LLM 语义压缩
    ///
    /// 当 token 超过预算阈值时，使用 LLM 生成 9-part structured summary，
    /// 并收集恢复信息（文件、技能、Session Memory）。
    ///
    /// ## 参数
    /// - `messages` - 要压缩的消息列表
    /// - `_session_key` - 会话标识符
    /// - `compact_ctx` - 可选的通知上下文，用于发送用户通知
    ///
    /// ## 返回
    /// - `CompactResult` - 压缩结果（通过 `success` 字段判断是否成功）
    ///   - 成功：`success: true`，包含摘要和恢复消息
    ///   - 失败：`success: false`，`error` 字段包含错误信息
    ///
    /// 压缩前后各记录一条 durable 事件（compaction/start、compaction/end），
    /// 包含前后 token、保留与被摘要的消息数、所用策略与模型、失败原因。
    pub(crate) async fn execute_layer4_compact(
        &self,
        messages: &[ChatMessage],
        msg: &InboundMessage,
        session_key: &str,
        phase: &str,
        is_auto: bool,
    ) -> blockcell_memory::compact::CompactResult {
        let compactor = self.context_compactor.name().to_string();
        let tokens_before = estimate_messages_tokens(messages);
        self.dispatch_event(
            msg,
            session_key,
            &mut AgentEvent::CompactionStart {
                phase: phase.to_string(),
                compactor: compactor.clone(),
                tokens_before,
                messages_before: messages.len(),
            },
        )
        .await;

        let compact_ctx = CompactContext {
            channel: &msg.channel,
            chat_id: &msg.chat_id,
            account_id: msg.account_id.as_deref(),
        };
        let result = self
            .run_layer4_compact(messages, session_key, Some(compact_ctx), is_auto)
            .await;

        let retained_messages = if result.success {
            result.recent_messages.len()
        } else {
            messages.len()
        };
        self.dispatch_event(
            msg,
            session_key,
            &mut AgentEvent::CompactionEnd {
                phase: phase.to_string(),
                compactor,
                model: self
                    .context_compactor
                    .uses_model()
                    .then(|| self.config.agents.defaults.model.clone()),
                tokens_before,
                tokens_after: if result.success {
                    result.post_compact_tokens
                } else {
                    tokens_before
                },
                messages_before: messages.len(),
                retained_messages,
                summarized_messages: messages.len() - retained_messages,
                error: result.error.clone(),
            },
        )
        .await;
        result
    }

    async fn run_layer4_compact(
        &self,
        messages: &[ChatMessage],
        _session_key: &str,
        compact_ctx: Option<CompactContext<'_>>,
        is_auto: bool,
    ) -> blockcell_memory::compact::CompactResult {
        use crate::compact::CompactionRequest;
        use blockcell_memory::circuit_breaker::get_compact_circuit_breaker;
        use blockcell_memory::compact::CompactResult;

        let pre_compact_tokens = estimate_messages_tokens(messages);
        let keep_recent_messages = self
            .memory_system
            .as_ref()
            .map(|m| m.config().layer4.keep_recent_messages)
            .unwrap_or(2);
        let recent_messages = select_recent_messages(messages, keep_recent_messages);

        // ========== 0. Pre-Compact Hooks ==========
        // 允许注册的 hooks 在压缩前执行自定义逻辑（取消、延迟等）
        if let Some(ms) = self.memory_system.as_ref() {
            if ms.compact_hooks().has_pre_hooks() {
                let token_budget = ms.config().token_budget;
                let pre_ctx = blockcell_memory::compact::PreCompactContext {
                    session_id: _session_key.to_string(),
                    current_tokens: pre_compact_tokens,
                    budget_tokens: token_budget,
                    has_pending_background_tasks: ms.has_pending_extraction(),
                };
                match ms.compact_hooks().execute_pre_hooks(pre_ctx).await {
                    blockcell_memory::compact::PreCompactResult::Cancel => {
                        info!("[layer4] Compact cancelled by pre-hook");
                        return CompactResult::failed("Cancelled by pre-hook");
                    }
                    blockcell_memory::compact::PreCompactResult::Delay(duration) => {
                        info!(
                            delay_ms = duration.as_millis() as u64,
                            "[layer4] Compact delayed by pre-hook"
                        );
                        tokio::time::sleep(duration).await;
                    }
                    blockcell_memory::compact::PreCompactResult::Continue => {}
                }
            }
        }

        // ========== 1. 熔断器检查 ==========
        let circuit_breaker = get_compact_circuit_breaker();
        if !circuit_breaker.allow() {
            warn!(
                target: "blockcell.session_metrics.layer4",
                "[layer4] Compact skipped - circuit breaker OPEN"
            );
            return CompactResult::failed("Circuit breaker open - too many recent failures");
        }

        // ========== 2. 发送压缩开始通知 ==========
        if let (Some(ref tx), Some(ref ctx)) = (&self.outbound_tx, &compact_ctx) {
            let mut notification = OutboundMessage::new(
                ctx.channel,
                ctx.chat_id,
                "🔄 对话历史较长，正在压缩以保持性能...",
            );
            if let Some(aid) = ctx.account_id {
                notification.account_id = Some(aid.to_string());
            }
            let _ = tx.send(notification).await;
        }

        // ========== 3. 记录压缩开始事件 ==========
        let threshold = self
            .memory_system
            .as_ref()
            .map(|m| m.config().layer4.compact_threshold_ratio)
            .unwrap_or(0.8);
        blockcell_memory::memory_event!(
            layer4,
            compact_started,
            pre_compact_tokens,
            threshold,
            is_auto
        );

        info!(pre_compact_tokens, "[layer4] Starting full compact");

        // ========== 4-6. 由压缩策略生成摘要 ==========
        let max_output_tokens = self
            .memory_system
            .as_ref()
            .map(|m| m.config().layer4.max_output_tokens as u32)
            .unwrap_or(12_000);
        let summary_result = self
            .context_compactor
            .summarize(CompactionRequest {
                messages,
                provider_pool: &self.provider_pool,
                model: &self.config.agents.defaults.model,
                max_output_tokens,
            })
            .await;

        let (summary_message, cache_read_tokens, cache_creation_tokens) = match summary_result {
            Ok(result) => (
                result.summary_markdown,
                result.cache_read_tokens,
                result.cache_creation_tokens,
            ),
            Err(e) => {
                let error_msg = format!("LLM compact summary generation failed: {}", e);
                warn!(error = %e, "[layer4] Failed to generate compact summary");

                // 记录失败事件和熔断器状态
                blockcell_memory::memory_event!(
                    layer4,
                    compact_failed,
                    &error_msg,
                    pre_compact_tokens,
                    1
                );
                circuit_breaker.record_failure();

                // 发送失败通知
                if let (Some(ref tx), Some(ref ctx)) = (&self.outbound_tx, &compact_ctx) {
                    let mut notification = OutboundMessage::new(
                        ctx.channel,
                        ctx.chat_id,
                        "⚠️ 压缩失败，继续使用当前历史。",
                    );
                    if let Some(aid) = ctx.account_id {
                        notification.account_id = Some(aid.to_string());
                    }
                    let _ = tx.send(notification).await;
                }

                return CompactResult::failed(&error_msg);
            }
        };

        // ========== 7. 收集恢复信息 ==========
        let mut recovery_message = if let Some(memory_system) = self.memory_system.as_ref() {
            let layer3 = &memory_system.config().layer3;
            let started_at = memory_system
                .session_memory_state()
                .extraction_started_at
                .or_else(|| {
                    let timestamp_ms = memory_system.read_extraction_marker_timestamp_ms()?;
                    let now_ms = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .ok()?
                        .as_millis() as u64;
                    let age_ms = now_ms.saturating_sub(timestamp_ms);
                    if age_ms >= layer3.extraction_stale_threshold_ms {
                        return None;
                    }
                    std::time::Instant::now().checked_sub(std::time::Duration::from_millis(age_ms))
                });
            let memory_io = memory_system.memory_io();
            if let Err(error) =
                blockcell_memory::session_memory::wait_for_session_memory_extraction_with_timeout(
                    &memory_io,
                    memory_system.session_id(),
                    started_at,
                    layer3.extraction_wait_timeout_ms,
                    layer3.extraction_stale_threshold_ms,
                )
                .await
            {
                warn!(%error, "[layer4] Session Memory 等待失败，使用当前内容继续压缩");
            }
            let session_id = memory_system.session_id().to_owned();
            let content = blockcell_core::blocking::spawn_blocking(move || {
                memory_io.read_session_summary(&session_id)
            })
            .await
            .ok()
            .and_then(|result| result.ok())
            .flatten();
            memory_system.generate_compact_recovery(content.as_deref())
        } else {
            String::new()
        };
        append_plan_recovery_with_runtime(
            self.services.tool_runtime().as_ref(),
            &mut recovery_message,
            _session_key,
        );
        if is_auto && self.turn.coding.session_key.as_deref() == Some(_session_key) {
            recovery_message.push_str(
                &self.turn.coding.compact_progress(
                    self.turn
                        .verification_reason
                        .as_deref()
                        .unwrap_or("unknown"),
                ),
            );
        }

        // ========== 8. 构建 CompactResult（初始 token 估算） ==========
        let mut post_compact_tokens = estimate_messages_tokens(&[
            ChatMessage::system(&summary_message),
            ChatMessage::user(&recovery_message),
        ]);

        // ========== 9. Post-Compact Hooks ==========
        // 允许注册的 hooks 在压缩完成后执行恢复/清理逻辑
        // 注意：post-hooks 可能追加 recovery 内容并更新 post_compact_tokens，
        // 因此指标记录必须在 post-hooks 之后，确保 token 指标准确
        if let Some(ms) = self.memory_system.as_ref() {
            if ms.compact_hooks().has_post_hooks() {
                let memory_io = ms.memory_io();
                let session_memory_path = if memory_io
                    .session_summary_exists(ms.session_id())
                    .unwrap_or(false)
                {
                    memory_io
                        .session_edit_location(ms.session_id())
                        .ok()
                        .map(|location| location.file)
                } else {
                    None
                };
                let post_ctx = blockcell_memory::compact::PostCompactContext {
                    session_id: _session_key.to_string(),
                    recovery_message: recovery_message.clone(),
                    session_memory_path,
                };
                match ms.compact_hooks().execute_post_hooks(post_ctx).await {
                    blockcell_memory::compact::PostCompactResult::NeedRecovery(hook_recovery) => {
                        warn!(
                            recovery_msg = %hook_recovery,
                            "[layer4] Post-compact hook requested recovery, 追加恢复消息"
                        );
                        // NeedRecovery 语义为"额外恢复"，应追加而非替换
                        // 保留 generate_compact_recovery() 收集的文件/技能/session recovery
                        if !hook_recovery.is_empty() {
                            if !recovery_message.is_empty() {
                                recovery_message.push_str("\n\n");
                            }
                            recovery_message.push_str(&hook_recovery);
                            // hook 注入后重新计算 token 数
                            post_compact_tokens = estimate_messages_tokens(&[
                                ChatMessage::system(&summary_message),
                                ChatMessage::user(&recovery_message),
                            ]);
                        }
                    }
                    blockcell_memory::compact::PostCompactResult::Success => {}
                }
            }
        }

        // ========== 10. 记录成功事件（post-hooks 之后，token 指标准确） ==========
        // 使用来自 LLM API 响应的真实 cache usage 数据
        blockcell_memory::memory_event!(
            layer4,
            compact_completed,
            pre_compact_tokens,
            post_compact_tokens,
            cache_read_tokens,
            cache_creation_tokens,
            is_auto
        );
        circuit_breaker.record_success();

        // 注意：如果 compact 路径中包含重试逻辑，应在重试时记录：
        //   blockcell_memory::memory_event!(layer4, ptl_retry, retry_count);
        // 如果 token 预算从缓存中失效（需要重建缓存），应记录：
        //   blockcell_memory::memory_event!(layer4, cache_break);

        info!(
            pre_compact_tokens,
            post_compact_tokens,
            compression_ratio = if pre_compact_tokens > 0 {
                (pre_compact_tokens - post_compact_tokens) as f64 / pre_compact_tokens as f64
            } else {
                0.0
            },
            "[layer4] Compact completed successfully"
        );

        // ========== 10. 发送压缩成功通知 ==========
        if let (Some(ref tx), Some(ref ctx)) = (&self.outbound_tx, &compact_ctx) {
            let notification_content = if pre_compact_tokens > 0 {
                let compression_ratio = (pre_compact_tokens - post_compact_tokens) as f64
                    / pre_compact_tokens as f64
                    * 100.0;
                format!(
                    "✅ 已压缩对话历史，保留关键信息。\n📊 Token: {} → {} (压缩 {:.0}%)",
                    pre_compact_tokens, post_compact_tokens, compression_ratio
                )
            } else {
                "✅ 压缩完成（无历史内容需要压缩）".to_string()
            };
            let mut notification =
                OutboundMessage::new(ctx.channel, ctx.chat_id, &notification_content);
            if let Some(aid) = ctx.account_id {
                notification.account_id = Some(aid.to_string());
            }
            let _ = tx.send(notification).await;
        }

        CompactResult {
            summary_message,
            recovery_message,
            pre_compact_tokens,
            post_compact_tokens,
            cache_read_tokens,
            cache_creation_tokens,
            success: true,
            error: None,
            recent_messages,
        }
    }
}

fn append_plan_recovery_with_runtime(
    tool_runtime: &dyn blockcell_tool_api::ToolRuntime,
    recovery_message: &mut String,
    session_key: &str,
) {
    let Some(plan) = tool_runtime.render_plan_for_recovery(session_key) else {
        return;
    };
    if !recovery_message.is_empty() {
        recovery_message.push_str("\n\n");
    }
    recovery_message.push_str(&plan);
}

#[cfg(test)]
mod tests {
    use super::*;
    use blockcell_core::types::ToolCallRequest;

    #[test]
    fn compact_recent_messages_preserve_complete_tool_group() {
        let tool_calls: Vec<ToolCallRequest> = (1..=3)
            .map(|index| ToolCallRequest {
                id: format!("call-{index}"),
                name: "read_file".to_string(),
                arguments: serde_json::json!({"path": format!("file-{index}")}),
                thought_signature: None,
            })
            .collect();
        let assistant = ChatMessage {
            id: None,
            role: "assistant".to_string(),
            content: serde_json::Value::String(String::new()),
            reasoning_content: None,
            tool_calls: Some(tool_calls),
            tool_call_id: None,
            name: None,
        };
        let messages = vec![
            ChatMessage::user("inspect files"),
            assistant,
            ChatMessage::tool_result("call-1", "one"),
            ChatMessage::tool_result("call-2", "two"),
            ChatMessage::tool_result("call-3", "three"),
        ];

        let recent = select_recent_messages(&messages, 2);

        assert_eq!(recent.len(), 4);
        assert_eq!(recent[0].role, "assistant");
        assert_eq!(recent[1].tool_call_id.as_deref(), Some("call-1"));
        assert_eq!(recent[3].tool_call_id.as_deref(), Some("call-3"));
    }

    #[test]
    fn compact_recovery_appends_complete_current_plan() {
        let session_key = format!("compact-plan-{}", uuid::Uuid::new_v4());
        blockcell_tools::plan::replace_plan_for_session(
            &session_key,
            &serde_json::json!({"plan": [
                {"step": "implement", "status": "in_progress"},
                {"step": "verify", "status": "pending"}
            ]}),
        )
        .expect("store plan");
        let mut recovery = "## Files Previously Read\n- src/lib.rs".to_string();

        append_plan_recovery(&mut recovery, &session_key);

        assert!(recovery.contains("Files Previously Read"));
        assert!(recovery.contains("Current Plan (Recovery)"));
        assert!(recovery.contains("[pending] verify"));
    }
}

#[cfg(test)]
fn append_plan_recovery(recovery_message: &mut String, session_key: &str) {
    append_plan_recovery_with_runtime(
        &blockcell_tools::runtime_adapter::LocalToolRuntime,
        recovery_message,
        session_key,
    )
}
