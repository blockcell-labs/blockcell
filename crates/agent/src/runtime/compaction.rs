use super::*;

mod window;
use window::CompactWindow;

#[derive(Default)]
struct CompactRoute {
    local: Option<&'static str>,
    model_requested: bool,
}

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
        let coding = self
            .turn
            .coding
            .context
            .clone()
            .filter(|context| context.owns(current_messages));
        let compactable = coding
            .as_ref()
            .map(|context| context.compactable(current_messages));
        let compact_result = self
            .execute_layer4_compact(
                compactable.as_deref().unwrap_or(current_messages),
                msg,
                persist_session_key,
                phase,
                true,
            )
            .await;
        if !compact_result.success {
            warn!(error = ?compact_result.error, phase, "[layer4] Compact failed, continuing without compression");
            return false;
        }
        Self::rebuild_messages_after_compact(current_messages, &compact_result);
        if let Some(context) = coding {
            context.restore(current_messages, self.turn.assignment.is_some());
        }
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

        let mut route = CompactRoute::default();
        let result = self
            .run_layer4_compact(messages, session_key, msg, is_auto, &mut route)
            .await;

        let retained_messages = if result.success {
            result.recent_messages.len().min(messages.len())
        } else {
            messages.len()
        };
        self.dispatch_event(
            msg,
            session_key,
            &mut AgentEvent::CompactionEnd {
                phase: phase.to_string(),
                compactor: route.local.map(str::to_owned).unwrap_or(compactor),
                model: route
                    .model_requested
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
        msg: &InboundMessage,
        is_auto: bool,
        route: &mut CompactRoute,
    ) -> blockcell_memory::compact::CompactResult {
        use crate::compact::CompactionRequest;
        use blockcell_memory::circuit_breaker::get_compact_circuit_breaker;
        use blockcell_memory::compact::CompactResult;

        let compact_ctx = CompactContext {
            channel: &msg.channel,
            chat_id: &msg.chat_id,
            account_id: msg.account_id.as_deref(),
        };
        let pre_compact_tokens = estimate_messages_tokens(messages);
        let keep_recent_messages = self
            .memory_system
            .as_ref()
            .map(|m| m.config().layer4.keep_recent_messages)
            .unwrap_or(2);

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

        let capacity = self
            .memory_system
            .as_ref()
            .map_or(100_000, |memory| memory.config().token_budget.min(100_000));
        let budget = capacity.min(pre_compact_tokens.saturating_mul(2));
        let uses_model = self.context_compactor.uses_model();
        let window = (is_auto && uses_model && pre_compact_tokens >= 8192.min(capacity / 2))
            .then(|| CompactWindow::prepare(messages, keep_recent_messages, budget));
        let (prefix, mut recent_messages) = match &window {
            Some(window) => (window.prefix.as_slice(), window.recent.clone()),
            None => (
                messages,
                select_recent_messages(messages, keep_recent_messages),
            ),
        };
        let circuit_breaker = get_compact_circuit_breaker();
        if window.as_ref().is_some_and(|window| window.local) {
            route.local = Some("local_read_pruning");
        } else if prefix.is_empty() && window.is_some() {
            route.local = Some("local_window");
        } else if uses_model && !circuit_breaker.allow() {
            if window.is_none() {
                return CompactResult::failed("Circuit breaker open - too many recent failures");
            }
            route.local = Some("local_circuit_open");
        }

        // ========== 2. 发送压缩开始通知 ==========
        if let Some(tx) = &self.outbound_tx {
            let mut notification = OutboundMessage::new(
                compact_ctx.channel,
                compact_ctx.chat_id,
                "🔄 对话历史较长，正在压缩以保持性能...",
            );
            if let Some(aid) = compact_ctx.account_id {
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

        info!(
            pre_compact_tokens,
            history_tokens = estimate_messages_tokens(prefix),
            tail_tokens = estimate_messages_tokens(&recent_messages),
            strategy = route.local.unwrap_or(self.context_compactor.name()),
            "[layer4] Starting full compact"
        );

        // ========== 4-6. 由压缩策略生成摘要 ==========
        let max_output_tokens = self
            .memory_system
            .as_ref()
            .map(|m| m.config().layer4.max_output_tokens as u32)
            .unwrap_or(12_000);
        let mut summary = None;
        if route.local.is_none() {
            route.model_requested = uses_model;
            let result = self
                .context_compactor
                .summarize(CompactionRequest {
                    messages: prefix,
                    provider_pool: &self.provider_pool,
                    model: &self.config.agents.defaults.model,
                    max_output_tokens: if window.is_some() {
                        max_output_tokens.min((budget / 16) as u32)
                    } else {
                        max_output_tokens
                    },
                })
                .await;
            match result {
                Ok(result)
                    if !result.summary_markdown.trim().is_empty()
                        && (window.is_none()
                            || blockcell_memory::token::estimate_tokens(
                                &result.summary_markdown,
                            ) <= budget / 8) =>
                {
                    if uses_model {
                        circuit_breaker.record_success();
                    }
                    summary = Some(result);
                }
                result => {
                    if uses_model {
                        circuit_breaker.record_failure();
                    }
                    let error = match result {
                        Err(error) => error.to_string(),
                        Ok(summary) if summary.summary_markdown.trim().is_empty() => {
                            "Empty summary".to_owned()
                        }
                        Ok(_) => "Summary exceeds the recovery budget".to_owned(),
                    };
                    if window.is_none() {
                        let reason = format!("Compact summary generation failed: {error}");
                        blockcell_memory::memory_event!(
                            layer4,
                            compact_failed,
                            &reason,
                            pre_compact_tokens,
                            1
                        );
                        if let Some(tx) = &self.outbound_tx {
                            let mut notification = OutboundMessage::new(
                                compact_ctx.channel,
                                compact_ctx.chat_id,
                                "⚠️ 压缩失败，继续使用当前历史。",
                            );
                            notification.account_id = msg.account_id.clone();
                            let _ = tx.send(notification).await;
                        }
                        return CompactResult::failed(&reason);
                    }
                    warn!(%error, "[layer4] Summary unavailable; keeping bounded local history");
                    route.local = Some("local_summary_fallback");
                }
            }
        }
        let (summary_message, cache_read_tokens, cache_creation_tokens) = if let Some(result) =
            summary
        {
            (
                result.summary_markdown,
                result.cache_read_tokens,
                result.cache_creation_tokens,
            )
        } else {
            if prefix.is_empty() && recent_messages.is_empty() {
                return CompactResult::failed("No complete message group fits the compact window");
            }
            recent_messages.splice(0..0, prefix.iter().cloned());
            info!(strategy = ?route.local, retained = recent_messages.len(), "[layer4] Local compaction");
            ("Older context was reduced locally. Re-read files for exact contents; keep working from the current objective and plan.".to_owned(), 0, 0)
        };

        if window.is_some() && self.turn.coding.context.is_some() {
            let objective = self.turn.assignment.as_ref().map_or_else(
                || ChatMessage::user(&msg.content),
                |assignment| assignment.objective(),
            );
            if !chat_message_text(&objective).trim().is_empty()
                && !recent_messages
                    .iter()
                    .any(|message| message.role == "user" && message.content == objective.content)
            {
                recent_messages.insert(0, objective);
            }
        }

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
            if window.is_some() {
                let mut limits =
                    blockcell_memory::compact::RecoveryBudget::from(&memory_system.config().layer4);
                limits.max_file_recovery_tokens = limits.max_file_recovery_tokens.min(budget / 16);
                limits.max_skill_recovery_tokens =
                    limits.max_skill_recovery_tokens.min(budget / 32);
                limits.max_session_memory_recovery_tokens =
                    limits.max_session_memory_recovery_tokens.min(budget / 32);
                blockcell_memory::compact::build_recovery_message(
                    memory_system.file_tracker(),
                    memory_system.skill_tracker(),
                    content.as_deref(),
                    &limits,
                )
            } else {
                memory_system.generate_compact_recovery(content.as_deref())
            }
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
                        }
                    }
                    blockcell_memory::compact::PostCompactResult::Success => {}
                }
            }
        }

        let mut result = CompactResult::success(
            summary_message,
            recovery_message,
            pre_compact_tokens,
            0,
            cache_read_tokens,
            cache_creation_tokens,
            recent_messages,
        );
        let post_compact_tokens = estimate_messages_tokens(&[
            ChatMessage::system(&result.to_compact_message()),
            ChatMessage::user("请继续当前任务。"),
        ]) + estimate_messages_tokens(&result.recent_messages);
        result.post_compact_tokens = post_compact_tokens;
        if window.is_some() && post_compact_tokens >= pre_compact_tokens {
            return CompactResult::failed("Compaction would not reduce context size");
        }
        blockcell_memory::memory_event!(
            layer4,
            compact_completed,
            pre_compact_tokens,
            post_compact_tokens,
            cache_read_tokens,
            cache_creation_tokens,
            is_auto
        );
        info!(
            pre_compact_tokens,
            post_compact_tokens,
            compression_ratio = if pre_compact_tokens > 0 {
                pre_compact_tokens.saturating_sub(post_compact_tokens) as f64
                    / pre_compact_tokens as f64
            } else {
                0.0
            },
            "[layer4] Compact completed successfully"
        );

        // ========== 10. 发送压缩成功通知 ==========
        if let Some(tx) = &self.outbound_tx {
            let notification_content = if pre_compact_tokens > 0 {
                let compression_ratio = pre_compact_tokens.saturating_sub(post_compact_tokens)
                    as f64
                    / pre_compact_tokens as f64
                    * 100.0;
                format!(
                    "✅ 已压缩对话历史，保留关键信息。\n📊 Token: {} → {} (压缩 {:.0}%)",
                    pre_compact_tokens, post_compact_tokens, compression_ratio
                )
            } else {
                "✅ 压缩完成（无历史内容需要压缩）".to_string()
            };
            let mut notification = OutboundMessage::new(
                compact_ctx.channel,
                compact_ctx.chat_id,
                &notification_content,
            );
            if let Some(aid) = compact_ctx.account_id {
                notification.account_id = Some(aid.to_string());
            }
            let _ = tx.send(notification).await;
        }

        result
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

    fn read_group(id: &str, body: &str) -> Vec<ChatMessage> {
        let mut assistant = ChatMessage::assistant("");
        assistant.tool_calls = Some(vec![ToolCallRequest {
            id: id.into(),
            name: "read_file".into(),
            arguments: serde_json::json!({"path":"src/main.rs"}),
            thought_signature: None,
        }]);
        let mut result = ChatMessage::tool_result(id, body);
        result.name = Some("read_file".into());
        vec![assistant, result]
    }

    #[test]
    fn compact_window_pairs_large_requests_with_their_acknowledgements() {
        let checklist = |batch: &str| {
            ChatMessage::user(&format!(
                "清单{batch}，与活动无关\n{}\n只回复收到{batch}",
                "样本🙂 12345\n".repeat(1500)
            ))
        };
        let messages = vec![
            ChatMessage::user("青岚读书会，联系人许宁"),
            ChatMessage::assistant("已记录"),
            checklist("A"),
            ChatMessage::assistant("收到A"),
            ChatMessage::user("改到三楼"),
            ChatMessage::assistant("已补充"),
            checklist("B"),
            ChatMessage::assistant("收到B"),
            ChatMessage::user("现在在哪一层？"),
        ];
        let window = CompactWindow::prepare(&messages, 2, 12000);
        assert_eq!(window.recent.len(), 1);
        assert_eq!(window.recent[0].content, messages[8].content);
        assert_eq!(window.prefix.len(), 8);
        assert!(estimate_messages_tokens(&window.prefix) <= 3000);
        for (index, batch) in [(2, "A"), (6, "B")] {
            let request = &window.prefix[index];
            let text = request.content.as_str().unwrap();
            assert_eq!(request.id, messages[index].id);
            assert!(text.starts_with(&format!("清单{batch}，与活动无关")));
            assert!(text.ends_with(&format!("只回复收到{batch}")));
            assert!(text.contains("omitted"));
            assert_eq!(window.prefix[index + 1].content, format!("收到{batch}"));
            assert_eq!(messages[index].content, checklist(batch).content);
        }
        assert_eq!(window.prefix[4].content, "改到三楼");
        assert_eq!(window.prefix[5].content, "已补充");
    }

    #[test]
    fn compact_window_keeps_the_request_when_the_answer_is_oversized() {
        let mut reply = ChatMessage::assistant(&format!("开始\n{}\n结束", "示例 ".repeat(5000)));
        reply.reasoning_content = Some("reasoning ".repeat(2000));
        let messages = vec![ChatMessage::user("请列出示例"), reply];
        let window = CompactWindow::prepare(&messages, 0, 8000);
        assert_eq!(window.prefix.len(), 2);
        assert_eq!(window.prefix[0].content, messages[0].content);
        let answer = window.prefix[1].content.as_str().unwrap();
        assert!(answer.starts_with("开始") && answer.ends_with("结束"));
        assert!(window.prefix[1].reasoning_content.is_none());
        assert!(messages[1].reasoning_content.is_some());
        assert!(estimate_messages_tokens(&window.prefix) <= 2000);
    }

    #[test]
    fn compact_window_does_not_keep_an_answer_without_room_for_the_question() {
        let messages = vec![
            ChatMessage::user(&"test ".repeat(1000)),
            ChatMessage::assistant("ok"),
        ];
        let window = CompactWindow::prepare(&messages, 0, 40);
        assert!(window.prefix.is_empty());
        assert!(window.recent.is_empty());
    }

    #[test]
    fn compact_window_keeps_an_oversized_pending_request_out_of_the_summary() {
        let messages = vec![
            ChatMessage::user(&"previous request ".repeat(4000)),
            ChatMessage::assistant("done"),
            ChatMessage::user(&format!("清单开始\n{}\n请核对总数", "样本 ".repeat(12000))),
        ];
        let window = CompactWindow::prepare(&messages, 2, 24000);
        assert_eq!(window.prefix.len(), 2);
        assert_eq!(window.recent.len(), 1);
        let request = &window.recent[0];
        assert_eq!(request.id, messages[2].id);
        assert_eq!(request.role, "user");
        let text = request.content.as_str().unwrap();
        assert!(text.starts_with("清单开始"));
        assert!(text.ends_with("请核对总数"));
        assert!(estimate_messages_tokens(&window.recent) <= 4904);
    }

    #[test]
    fn compact_window_shortens_old_reads_without_splitting_recent_tools() {
        let old = serde_json::json!({"files":[{"path":"src/main.rs","content":"old ".repeat(9000), "start_line":1,"end_line":100}]}).to_string();
        let mut messages = vec![ChatMessage::user("keep the original constraints")];
        messages.extend(read_group("old", &old));
        messages.extend(read_group("new", "fresh result"));
        let window = CompactWindow::prepare(&messages, 1, 12000);
        assert!(window.local);
        assert_eq!(window.prefix[0].content, messages[0].content);
        assert_eq!(window.prefix[2].tool_call_id.as_deref(), Some("old"));
        let shortened = chat_message_text(&window.prefix[2]);
        assert!(shortened.contains("src/main.rs") && !shortened.contains("old old"));
        assert_eq!(window.recent.len(), 2);
        assert_eq!(window.recent[0].role, "assistant");
        assert_eq!(window.recent[1].content, "fresh result");
        assert_eq!(messages[2].content, old);
    }

    #[test]
    fn compact_window_borrows_prefix_budget_for_latest_large_read() {
        let mut messages = vec![ChatMessage::user("original constraint")];
        let read =
            serde_json::json!({"path":"api.rs","content":"value ".repeat(15000)}).to_string();
        messages.extend(read_group("last", &read));
        let window = CompactWindow::prepare(&messages, 2, 100000);
        assert_eq!(window.recent.len(), 2);
        assert_eq!(window.recent[1].content, read);
        assert!(estimate_messages_tokens(&window.recent) > 12500);
        assert!(
            estimate_messages_tokens(&window.prefix) + estimate_messages_tokens(&window.recent)
                <= 36500
        );
    }

    #[test]
    fn compact_window_keeps_ids_and_rules_when_a_batch_exceeds_the_whole_window() {
        let large =
            serde_json::json!({"path":"api.rs","content":"value ".repeat(9000)}).to_string();
        let mut messages = vec![ChatMessage::user("original constraint")];
        let mut group = read_group("large", &large);
        let mut rules = read_group(
            "rules",
            &serde_json::json!({
                "path":"rules.rs", "content":"rule ".repeat(300), "project_rules":"keep these rules"
            })
            .to_string(),
        );
        group[0]
            .tool_calls
            .as_mut()
            .unwrap()
            .extend(rules[0].tool_calls.take().unwrap());
        group.push(rules.pop().unwrap());
        messages.extend(group);
        let window = CompactWindow::prepare(&messages, 2, 12000);
        assert!(window.local);
        assert_eq!(window.recent.len(), 4);
        assert_eq!(window.recent[0].content, messages[0].content);
        assert_eq!(window.recent[1].tool_calls.as_ref().unwrap().len(), 2);
        assert_eq!(window.recent[2].tool_call_id.as_deref(), Some("large"));
        assert_eq!(window.recent[3].content, messages[3].content);
        assert!(estimate_messages_tokens(&window.recent) <= 1500);
    }

    #[test]
    fn compact_window_limits_model_input_and_never_orphans_results() {
        let mut messages = vec![ChatMessage::user("original constraint")];
        for index in 0..60 {
            messages.extend(read_group(&index.to_string(), &"result ".repeat(160)));
        }
        let window = CompactWindow::prepare(&messages, 2, 8000);
        assert!(!window.local);
        assert!(estimate_messages_tokens(&window.prefix) <= 2000);
        assert!(estimate_messages_tokens(&window.recent) <= 1000);
        assert_eq!(window.prefix[0].content, messages[0].content);
        assert!(window.recent.len() > 2);
        for group in window.prefix[1..].chunks(2).chain(window.recent.chunks(2)) {
            let call = &group[0].tool_calls.as_ref().unwrap()[0];
            assert_eq!(group[1].tool_call_id.as_deref(), Some(call.id.as_str()));
        }
        assert_eq!(
            window.recent.last().unwrap().tool_call_id.as_deref(),
            Some("59")
        );
    }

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
