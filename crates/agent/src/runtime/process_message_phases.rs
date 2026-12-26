//! 回合开始阶段与早返回处理：准备共享状态，然后处理 Cron 提醒和手动压缩。

use super::*;

impl AgentRuntime {
    pub(super) fn save_task_progress(
        &self,
        metadata: &mut serde_json::Value,
        root: &std::path::Path,
        context: &crate::task_context::TaskContext,
        progress: &task_progress::TaskProgress,
    ) -> Result<()> {
        context.write_metadata(metadata);
        self.turn
            .coding
            .save(metadata, root, progress.verification_reason());
        metadata["runtime_task_contract"] =
            serde_json::to_value(progress.contract_for_continuation(root))?;
        Ok(())
    }

    pub(super) fn checkpoint_partial_batch(
        &self,
        key: &str,
        history: &mut TurnHistory,
        results: &[ChatMessage],
        metadata: &serde_json::Value,
        annotations: &serde_json::Map<String, serde_json::Value>,
    ) -> Result<()> {
        let (assistant, previous) = history.split_last().ok_or_else(|| {
            blockcell_core::Error::Validation("Missing tool checkpoint history".into())
        })?;
        let calls = assistant.tool_calls.as_deref().ok_or_else(|| {
            blockcell_core::Error::Validation("Missing checkpoint tool calls".into())
        })?;
        if results.is_empty() && previous.last().and_then(|row| row.id.as_ref()).is_none() {
            return Err(blockcell_core::Error::Validation(
                "Missing tool checkpoint anchor".into(),
            ));
        }
        if results.len() > calls.len()
            || results
                .iter()
                .zip(calls)
                .any(|(result, call)| result.tool_call_id.as_deref() != Some(call.id.as_str()))
        {
            return Err(blockcell_core::Error::Validation(
                "Unpaired tool checkpoint".into(),
            ));
        }
        let previous_len = previous.len();
        let assistant = history.pop().expect("validated tool checkpoint");
        if !results.is_empty() {
            let mut partial = assistant.clone();
            if let Some(calls) = &mut partial.tool_calls {
                calls.truncate(results.len());
            }
            history.push(partial);
        }
        for result in results {
            let mut row = result.clone();
            if let Some(text) = row.content.as_str().filter(|text| text.len() > 8192) {
                row.content = format!(
                    "{}… [partial result; inspect current workspace before continuing]",
                    &text[..text.floor_char_boundary(8192)]
                )
                .into();
            }
            history.push(row);
        }
        let saved = self.checkpoint_conversation(key, history, &mut metadata.clone(), annotations);
        history.truncate(previous_len);
        history.push(assistant);
        saved
    }

    pub(super) fn checkpoint_conversation(
        &self,
        key: &str,
        history: &TurnHistory,
        metadata: &mut serde_json::Value,
        annotations: &serde_json::Map<String, serde_json::Value>,
    ) -> Result<()> {
        let Some(anchor) = history.last().and_then(|row| row.id.as_deref()) else {
            return Ok(());
        };
        let recovery = metadata
            .pointer_mut("/pending_reply/recovery")
            .map(serde_json::Value::take);
        metadata["pending_reply"] = serde_json::json!({
            "turn_id": self.turn.id, "after_id": anchor, "text": ""
        });
        if let Some(recovery) = recovery {
            metadata["pending_reply"]["recovery"] = recovery;
        }
        for (id, value) in annotations {
            metadata["message_annotations"][id] = value.clone();
        }
        self.session_store
            .save_turn(key, history, metadata)
    }

    /// Apply turn-start side effects before handling any early-return message.
    pub(super) async fn prepare_turn_start(
        &mut self,
        msg: &InboundMessage,
        persist_session_key: &str,
    ) {
        self.update_main_session_target(msg).await;
        if self.background_tasks_enabled {
            if let Some(manager) = self.ghost_memory_lifecycle.as_ref() {
                // cron 投递场景下使用 persist_session_key（目标会话），
                // 确保学习/召回归属到目标会话而非源会话
                let turn_number = self
                    .session_store
                    .load(persist_session_key)
                    .map(|history| {
                        history
                            .iter()
                            .filter(|message| message.role == "user")
                            .count() as u32
                            + 1
                    })
                    .unwrap_or(1);
                manager.on_turn_start(turn_number, &msg.content, persist_session_key);
            }
        }

        // Learning Coordinator: record user turn (replaces skill_nudge_engine.record_user_turn)
        // Only real user messages increment counters (not cron/system/heartbeat)
        if msg.channel != "system" && msg.channel != "cron" {
            self.learning_coordinator.on_turn_start(true);
        }

        // ── Refresh memory injector cache if Layer 5 extraction completed ──
        if let Err(e) = self.reload_memory_injector_if_needed().await {
            warn!(error = %e, "[Layer 5] Failed to reload memory injector cache");
        }

        // ── Record sender as a known channel contact (for cross-channel lookup) ──
        if msg.channel != "ws" && msg.channel != "cli" && msg.channel != "system" {
            let sender_name = msg
                .metadata
                .get("sender_nick")
                .and_then(|v| v.as_str())
                .or_else(|| msg.metadata.get("username").and_then(|v| v.as_str()))
                .unwrap_or("")
                .to_string();
            let chat_type = match msg
                .metadata
                .get("conversation_type")
                .and_then(|v| v.as_str())
            {
                Some("1") => "private",
                Some("2") => "group",
                _ => {
                    if msg
                        .metadata
                        .get("is_group")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false)
                    {
                        "group"
                    } else if msg.sender_id == msg.chat_id {
                        "private"
                    } else {
                        "group"
                    }
                }
            };
            if let Err(error) =
                self.channel_contacts
                    .upsert(blockcell_runtime_api::contacts::ChannelContact {
                        channel: msg.channel.clone(),
                        chat_id: msg.chat_id.clone(),
                        sender_id: msg.sender_id.clone(),
                        name: sender_name,
                        chat_type: chat_type.to_string(),
                        last_active: chrono::Utc::now().to_rfc3339(),
                    })
            {
                tracing::warn!(error = %error, "Failed to persist channel contact");
            }
        }
    }

    /// Record session lifecycle and feedback before preparing its history.
    pub(super) async fn prepare_loaded_session(
        &mut self,
        msg: &InboundMessage,
        persist_session_key: &str,
        session_metadata: &mut serde_json::Value,
    ) {
        // Dream session count：使用独立 marker 文件 + create_new 实现原子计数
        // 解决 metadata save 的 TOCTOU 竞态：两个 runtime 可能同时读到 dream_counted=false，
        // 都执行 save_with_metadata（File::create 覆盖写），导致重复递增。
        // mark_dream_counted 使用 create_new(true) 创建独立 marker 文件，只有一个调用者能成功。
        if self.session_store.mark_dream_counted(persist_session_key) {
            if let Err(e) = self
                .services
                .dream_state(&self.paths)
                .increment_session_count()
                .await
            {
                warn!(
                    error = %e,
                    session_key = %persist_session_key,
                    "[dream] 会话计数递增失败，清除 marker 以便重试"
                );
                self.session_store
                    .clear_dream_counted_marker(persist_session_key);
            }
        }
        if let Err(err) = self.apply_learned_skill_negative_feedback(session_metadata, msg) {
            warn!(
                error = %err,
                session_key = %persist_session_key,
                "Learned skill negative feedback handling failed"
            );
        }
    }

    /// Prepare loaded history before selecting tools and building the model context.
    pub(super) fn prepare_session_history(
        &self,
        msg: &InboundMessage,
        persist_session_key: &str,
        history: &mut TurnHistory,
    ) {
        // Layer 2: 时间触发的轻量压缩
        // 检查会话最后更新时间，如果超过阈值则清理旧工具结果
        // 注意：updated_at 存储在 session 文件外层 metadata 行中，不在 metadata 子对象内，
        // 必须使用 load_timestamps() 而非从 session_metadata 读取
        let time_config = TimeBasedMCConfig::from(self.config.memory.memory_system.layer2.clone());
        if let Ok((_, Some(updated_at_str))) =
            self.session_store.load_timestamps(persist_session_key)
        {
            if let Ok(updated_at) = chrono::DateTime::parse_from_rfc3339(&updated_at_str) {
                let last_assistant_timestamp = Some(updated_at.with_timezone(&chrono::Utc));
                let projector = HistoryProjector::new(history);

                // 应用时间触发的轻量压缩
                if let Some(compacted) = projector.time_based_microcompact(
                    last_assistant_timestamp,
                    None, // 主线程来源
                    &time_config,
                ) {
                    tracing::info!(
                        original_count = history.len(),
                        compacted_count = compacted.len(),
                        gap_threshold_minutes = time_config.gap_threshold_minutes,
                        "[layer2] time-based microcompact applied"
                    );
                    *history = compacted.into();
                }
            }
        }

        // Auto-set session display name from first user message
        if history.is_empty() {
            if let Some(new_name) = self
                .session_store
                .set_session_name_if_new(persist_session_key, &msg.content)
            {
                if msg.channel == "ws" {
                    if let Some(ref event_tx) = self.event_tx {
                        let event = serde_json::json!({
                            "type": "session_renamed",
                            "channel": msg.channel,
                            "agent_id": self.agent_id.clone().unwrap_or_else(|| "default".to_string()),
                            "chat_id": msg.chat_id,
                            "name": new_name,
                        });
                        let _ = event_tx.send(event.to_string());
                    }
                }
            }
        }
    }

    /// Cron 提醒快路径：当消息带 `reminder` 元数据时直接投递提醒，不经过 LLM。
    ///
    /// 命中并处理后返回 `Some(final_response)`，未命中返回 `None`，由主流程继续。
    pub(super) async fn try_cron_reminder_fast_path(&self, msg: &InboundMessage) -> Option<String> {
        if !msg
            .metadata
            .get("reminder")
            .and_then(|v| v.as_bool())
            .unwrap_or(false)
        {
            return None;
        }
        let reminder_msg = msg
            .metadata
            .get("reminder_message")
            .and_then(|v| v.as_str())
            .unwrap_or(&msg.content);
        let job_name = msg
            .metadata
            .get("job_name")
            .and_then(|v| v.as_str())
            .unwrap_or("提醒");
        let final_response = format!("⏰ [{}] {}", job_name, reminder_msg);
        let target = resolve_cron_deliver_target(msg);
        let local = msg.metadata["deliver_channel"].is_null()
            && msg.metadata["deliver"].as_bool() != Some(true);
        let desktop_chat = target.as_ref().is_some_and(|(channel, _)| channel == "ws");
        if msg.channel == "cron" && (local || desktop_chat) {
            let paths = self.paths.clone();
            let job_id = msg.chat_id.clone();
            let name = job_name.to_owned();
            let message = reminder_msg.to_owned();
            let result = blockcell_core::blocking::spawn_blocking(move || {
                blockcell_core::cron::inbox::deliver(&paths, job_id, name, message)
            })
            .await;
            if !matches!(result, Ok(Ok(()))) {
                tracing::error!(?result, "Failed to persist cron reminder");
                let _ = self
                    .turn
                    .delivery_error
                    .set("定时提醒收件箱写入失败".into());
            }
        }

        // Don't store reminder message in history to prevent LLM from learning the format
        // Users can view their scheduled tasks via `cron list` tool

        // Send to outbound (CLI printer + gateway's outbound_to_ws_bridge)
        if let Some(tx) = &self.outbound_tx {
            let mut outbound = OutboundMessage::new(&msg.channel, &msg.chat_id, &final_response);
            outbound.account_id = msg.account_id.clone();
            let _ = tx.send(outbound).await;
        }

        if let Some((channel, to)) = target {
            self.deliver_cron_response(
                msg,
                &channel,
                &to,
                &final_response,
                Some("reminder"),
                None,
                &[],
            )
            .await;
        }

        Some(final_response)
    }

    /// 处理来自 `/compact` 命令的手动压缩请求（`msg.content == "__COMPACT_REQUEST__"`）。
    pub(super) async fn handle_manual_compact_request(
        &mut self,
        msg: &InboundMessage,
        session_key: &str,
        persist_session_key: &str,
        metrics: &mut ProcessingMetrics,
    ) -> Result<()> {
        info!(
            session_key = %persist_session_key,
            channel = %msg.channel,
            "[compact] Manual compact request received"
        );

        // 使用 persist_session_key 加载和保存历史：cron 转发场景下
        // persist_session_key 是目标会话，session_key 是来源会话
        let history = self.session_store.load(persist_session_key)?;
        if let Err(e) = self
            .capture_pre_compress_learning_boundary(persist_session_key, &history)
            .await
        {
            warn!(error = %e, session_key = %persist_session_key, "Ghost learning pre-compress capture failed");
        }

        // Execute compact directly (is_auto=false for manual trigger)
        let result = self
            .execute_layer4_compact(&history, msg, persist_session_key, "manual", false)
            .await;

        if result.success {
            // Store compacted history
            let mut compacted_messages = vec![
                ChatMessage::system(&result.to_compact_message()),
                ChatMessage::user("请继续当前任务。"),
            ];
            compacted_messages.extend(result.recent_messages);
            self.session_store
                .save(persist_session_key, &compacted_messages)?;

            // Clear trackers
            if let Some(ms) = self.memory_system.as_mut() {
                ms.file_tracker_mut().clear();
                ms.skill_tracker_mut().clear();
                // 重置 Session/Auto 增量基线，避免压缩后永远不触发记忆提取
                ms.reset_baselines_after_compact(&compacted_messages);
            }

            // Record compression metrics
            metrics.record_compression();

            // Send WebSocket notification for ws channel
            if msg.channel == "ws" {
                if let Some(ref event_tx) = self.event_tx {
                    let notification_content = if result.pre_compact_tokens > 0 {
                        let compression_ratio =
                            result.pre_compact_tokens.saturating_sub(result.post_compact_tokens) as f64
                                / result.pre_compact_tokens as f64
                                * 100.0;
                        format!(
                            "✅ 已压缩对话历史，保留关键信息。\n📊 Token: {} → {} (压缩 {:.0}%)",
                            result.pre_compact_tokens,
                            result.post_compact_tokens,
                            compression_ratio
                        )
                    } else {
                        "✅ 压缩完成（无历史内容需要压缩）".to_string()
                    };
                    let event = serde_json::json!({
                        "type": "message_done",
                        "channel": msg.channel,
                        "agent_id": self.agent_id.clone().unwrap_or_else(|| "default".to_string()),
                        "chat_id": msg.chat_id,
                        "task_id": "",
                        "content": notification_content,
                        "tool_calls": 0,
                        "duration_ms": 0,
                        "media": [],
                        "is_markdown": true,
                    });
                    let _ = event_tx.send(event.to_string());
                }
            }
        } else {
            // Log failure for debugging
            warn!(
                session_key = %session_key,
                reason = result.error.as_deref().unwrap_or("unknown"),
                "[compact] Manual compact request failed"
            );

            // Send failure notification
            if msg.channel == "ws" {
                if let Some(ref event_tx) = self.event_tx {
                    let error_msg = result.error.as_deref().unwrap_or("压缩失败，请稍后重试。");
                    let notification_content = format!("⚠️ 压缩失败: {}", error_msg);
                    let event = serde_json::json!({
                        "type": "message_done",
                        "channel": msg.channel,
                        "agent_id": self.agent_id.clone().unwrap_or_else(|| "default".to_string()),
                        "chat_id": msg.chat_id,
                        "task_id": "",
                        "content": notification_content,
                        "tool_calls": 0,
                        "duration_ms": 0,
                        "media": [],
                        "is_markdown": true,
                    });
                    let _ = event_tx.send(event.to_string());
                }
            } else if let Some(ref tx) = &self.outbound_tx {
                let error_msg = result.error.as_deref().unwrap_or("压缩失败，请稍后重试。");
                let notification_content = format!("⚠️ 压缩失败: {}", error_msg);
                let mut notification =
                    OutboundMessage::new(&msg.channel, &msg.chat_id, &notification_content);
                if let Some(aid) = msg.account_id.as_deref() {
                    notification.account_id = Some(aid.to_string());
                }
                let _ = tx.send(notification).await;
            }
        }

        Ok(())
    }
}
