//! Post-turn memory extraction and compaction.

use super::*;

impl AgentRuntime {
    pub(super) async fn run_post_sampling(
        &mut self,
        msg: &InboundMessage,
        persist_session_key: &str,
        history: &mut TurnHistory,
        metrics: &mut ProcessingMetrics,
    ) {
        // Post-Sampling Hooks: Layer 3 & Layer 5
        // 在主循环结束后执行 Session Memory 和 Auto Memory 提取
        // 使用 tokio::spawn 非阻塞执行，不延迟用户响应
        // 预先获取共享引用（避免借用冲突）
        let extract_memory =
            self.background_tasks_enabled && turn_flow::allows_memory_extraction(msg);
        let reload_flag = self.memory_injector_reload_flag();
        let cursor_reload_flag = self
            .memory_system
            .as_ref()
            .map(|ms| ms.cursor_reload_flag());

        if let Some(memory_system) = self.memory_system.as_mut() {
            let current_tokens = estimate_messages_tokens(history);
            let mut actions = self
                .services
                .memory_engine()
                .after_turn(memory_system, history, current_tokens)
                .await;

            // Post-Sampling 动作处理：Session Memory → Auto Memory → Compact
            // 使用 PostSamplingActions struct 支持同一轮返回多个动作，
            // 避免 Session/Auto/Compact 同时到期时互相跳过。
            // 执行顺序：先 spawn 提取任务（clone 历史），再同步执行 Compact。

            // 1. Session Memory 提取
            if extract_memory && actions.session_memory {
                info!("[post-sampling] Spawning Session Memory extraction task");

                let memory_io = memory_system.memory_io();
                let session_id = memory_system.session_id().to_owned();
                let template = blockcell_memory::session_memory::DEFAULT_SESSION_MEMORY_TEMPLATE;
                if let Err(error) = blockcell_memory::session_memory::setup_session_memory_file(
                    &session_id,
                    template,
                    memory_io.clone(),
                )
                .await
                {
                    warn!(%error, session_id, "[layer3] Failed to initialize session memory");
                }
                // 标记提取开始（设置 extraction_started_at + has_pending_extraction）
                // 原子创建 pending marker：如果另一个 runtime 已在提取，跳过 spawn
                if !memory_system.mark_extraction_started() {
                    info!("[layer3] 另一个 runtime 已在提取 Session Memory，跳过");
                } else {
                    // 落盘 journal：记录任务元数据，用于 stale marker 检测
                    // 后台任务完成时清除 journal；不是可靠恢复队列
                    memory_system.write_session_memory_journal(history.len());

                    // 克隆必要的数据用于异步任务
                    let provider_pool = Arc::clone(&self.provider_pool);
                    let history_clone = history.clone();
                    let model = self.config.agents.defaults.model.clone();
                    let max_section_length = memory_system.config().layer3.max_section_length;
                    // 获取提取结果发送端（用于后台任务完成后通知主线程更新状态）
                    let result_sender = memory_system.session_memory_result_sender();

                    // 获取已提取历史的最后一条消息的 ID 和索引（用于更新状态游标）
                    // 使用最后一条消息（而非最后一条 user），避免 count_tool_calls_since
                    // 重复统计已被本次提取覆盖的 assistant tool calls
                    let last_msg_id = history_clone.last().and_then(|m| m.id.clone());
                    let last_msg_index = history_clone.len().saturating_sub(1);
                    let current_token_count =
                        blockcell_memory::token::estimate_messages_tokens(&history_clone);

                    let fork_executor = self.services.fork_tool_executor();

                    // 可靠性说明：journal 仅用于 stale marker 检测，不是可靠恢复队列。
                    // 进程退出时正在运行的任务会丢失，只能通过 stale 机制清理。
                    // 原子 pending marker 防止并发重复提取。
                    let marker_guard = blockcell_memory::memory_system::ExtractionMarkerGuard::new(
                        memory_io.clone(),
                        blockcell_runtime_api::memory_io::ExtractionKey::Session(
                            session_id.clone(),
                        ),
                    );
                    self.background_task_handles.push(tokio::spawn(async move {
                        let _marker_guard = marker_guard;
                        let system_prompt = Arc::new(
                            "你是一个会话记忆提取助手。请从对话中提取关键信息并更新 Session Memory 文件。"
                                .to_string(),
                        );

                        let read_io = memory_io.clone();
                        let read_id = session_id.clone();
                        let current_memory = blockcell_core::blocking::spawn_blocking(move || read_io.read_session_summary(&read_id))
                            .await.ok().and_then(|result|result.ok()).flatten().unwrap_or_else(|| template.to_string());

                        let result = crate::session_memory::extract_session_memory(
                            provider_pool,
                            &system_prompt,
                            &model,
                            history_clone,
                            &session_id,
                            memory_io.clone(),
                            fork_executor,
                            &current_memory,
                            template,
                            max_section_length,
                        )
                        .await;

                        // 通过 watch channel 发送提取结果给主线程
                        let extraction_result = match result {
                            Ok(_) => {
                                info!("[layer3] Session Memory extraction completed");
                                blockcell_memory::memory_system::SessionMemoryExtractionResult {
                                    last_message_id: last_msg_id.clone(),
                                    last_message_index: last_msg_index,
                                    token_count: current_token_count,
                                    success: true,
                                }
                            }
                            Err(e) => {
                                warn!(error = %e, "[layer3] Session Memory extraction failed");
                                blockcell_memory::memory_system::SessionMemoryExtractionResult {
                                    success: false,
                                    ..Default::default()
                                }
                            }
                        };
                        let _ = result_sender.send(extraction_result.clone());

                        // 直接持久化状态到文件，确保短生命周期 runtime 下状态不丢失
                        // 即使当前 runtime 已被 drop，下次 runtime 也能从文件恢复提取进度
                        if extraction_result.success {
                            let progress = blockcell_runtime_api::memory_io::SessionMemoryProgress {
                                tokens_at_last_extraction: current_token_count, initialized: true,
                                last_memory_message_id: last_msg_id, last_memory_message_index: Some(last_msg_index),
                            };
                            // Publish first, then persist, then let the guard clean up.
                            if let Err(error) = memory_io.save_session_progress(&session_id, &progress) {
                                tracing::warn!(%error, "[layer3] 直接持久化状态文件失败");
                            }
                        }
                    }));
                } // else: mark_extraction_started 成功
            }

            // 2. Auto Memory 提取
            if extract_memory && !actions.auto_memory_types.is_empty() {
                info!(
                    memory_types = ?actions.auto_memory_types,
                    "[post-sampling] Spawning Auto Memory extraction tasks"
                );

                // 克隆必要的数据
                let provider_pool = Arc::clone(&self.provider_pool);
                let config_dir = memory_system.config_dir().to_path_buf();
                let model = self.config.agents.defaults.model.clone();
                let layer5_config = memory_system.config().layer5.clone();
                // 使用预先获取的 cursor_reload_flag
                let cursor_reload_flag = cursor_reload_flag
                    .clone()
                    .unwrap_or_else(|| Arc::new(std::sync::atomic::AtomicBool::new(false)));

                // 为每种记忆类型创建独立的异步任务
                for memory_type in actions.auto_memory_types.drain(..) {
                    let provider_pool_for_type = Arc::clone(&provider_pool);
                    let history_for_type = history.clone();
                    let config_dir_for_type = config_dir.clone();
                    let model_for_type = model.clone();
                    let layer5_config_for_type = layer5_config.clone();
                    let reload_flag_for_type = Arc::clone(&reload_flag);
                    let cursor_reload_flag_for_type = Arc::clone(&cursor_reload_flag);

                    // 获取最后一条用户消息的 UUID（用于游标更新）
                    let last_user_uuid = history_for_type
                        .iter()
                        .rev()
                        .find(|m| m.role == "user")
                        .and_then(|m| m.id.clone())
                        .and_then(|s| uuid::Uuid::parse_str(&s).ok())
                        .unwrap_or_else(uuid::Uuid::new_v4);

                    let message_count = history_for_type.len();

                    let memory_io_for_type = memory_system.memory_io();
                    let extraction_key = blockcell_runtime_api::memory_io::ExtractionKey::Auto(
                        memory_type.name().to_owned(),
                    );
                    // Claim synchronously before spawn so consecutive messages cannot duplicate workers.
                    if !memory_io_for_type
                        .claim_extraction(&extraction_key, None)
                        .unwrap_or(false)
                    {
                        tracing::debug!(
                            memory_type = memory_type.name(),
                            "[layer5] 跳过已标记 pending 的 memory type 提取"
                        );
                        continue;
                    }
                    let journal = blockcell_runtime_api::memory_io::ExtractionJournal {
                        task_type: "auto_memory".to_owned(),
                        memory_type: Some(memory_type.name().to_owned()),
                        session_id: None,
                        message_count,
                        started_at: chrono::Utc::now().to_rfc3339(),
                        owner_pid: Some(std::process::id() as u64),
                    };
                    if let Err(error) =
                        memory_io_for_type.write_extraction_journal(&extraction_key, &journal)
                    {
                        tracing::debug!(%error, "[layer5] 写入 Auto Memory journal 失败");
                    }
                    let file_memory_access = match self.services.file_memory_access(&self.paths) {
                        Ok(access) => access,
                        Err(error) => {
                            warn!(%error, "[layer5] File memory backend unavailable");
                            let _marker_guard =
                                blockcell_memory::memory_system::ExtractionMarkerGuard::new(
                                    memory_io_for_type.clone(),
                                    extraction_key.clone(),
                                );
                            continue;
                        }
                    };
                    let fork_tool_executor = self.services.fork_tool_executor();

                    let mut marker_guard =
                        blockcell_memory::memory_system::ExtractionMarkerGuard::new(
                            memory_io_for_type.clone(),
                            extraction_key,
                        );
                    self.background_task_handles.push(tokio::spawn(async move {

                        // 创建提取器（会加载持久化的游标状态）
                        let extractor_config =
                            blockcell_memory::auto_memory::AutoMemoryConfig::from(layer5_config_for_type);
                        let mut extractor =
                            match crate::auto_memory::AutoMemoryExtractor::with_config_and_cursor_store(
                                &config_dir_for_type,
                                extractor_config,
                                memory_io_for_type.cursor_store(),
                            )
                            .await
                            {
                                Ok(e) => e.with_file_memory_access(file_memory_access).with_fork_tool_executor(fork_tool_executor),
                                Err(e) => {
                                    warn!(error = %e, "[layer5] Failed to create AutoMemoryExtractor");
                                    return;
                                }
                            };

                        let system_prompt = Arc::new(
                                "你是一个记忆提取助手。请从对话中提取用户偏好、项目信息、反馈和外部资源引用。"
                                    .to_string(),
                            );

                        // 使用 ExtractionParams 和 extract() 方法
                        // 这样游标状态会被正确更新和保存
                        let params = blockcell_memory::auto_memory::ExtractionParams {
                            provider_pool: provider_pool_for_type,
                            memory_type,
                            system_prompt,
                            model: model_for_type,
                            messages: history_for_type,
                            last_message_uuid: last_user_uuid,
                            message_count,
                        };

                        let result = extractor.extract(params).await;

                        // 游标保存失败时保留 marker/journal，避免游标未推进导致重复写入；
                        // 其余路径由守卫统一清理，包括 panic unwind。
                        if result.success && result.cursor_save_failed {
                            marker_guard.preserve();
                            warn!(
                                memory_type = result.memory_type.name(),
                                "[layer5] 游标保存失败，保留 pending marker 以便重试"
                            );
                        }

                        if result.success {
                            if result.cursor_save_failed {
                                // 游标保存失败：记忆文件已更新但游标未推进
                                // 不设置 reload flag，避免刷新不完整的游标状态
                                // pending marker 已保留，下次交互会重试提取
                                warn!(
                                        memory_type = memory_type.name(),
                                        "[layer5] Auto Memory 提取完成但游标保存失败，不刷新缓存，等待重试"
                                    );
                            } else {
                                info!(
                                    memory_type = memory_type.name(),
                                    input_tokens = result.input_tokens,
                                    output_tokens = result.output_tokens,
                                    "[layer5] Auto Memory extraction completed"
                                );
                                // 标记需要刷新缓存
                                reload_flag_for_type
                                    .store(true, std::sync::atomic::Ordering::Release);
                                // 标记需要重新加载游标状态（通知主线程）
                                cursor_reload_flag_for_type
                                    .store(true, std::sync::atomic::Ordering::Release);
                            }
                        } else {
                            warn!(
                                memory_type = memory_type.name(),
                                error = ?result.error,
                                "[layer5] Auto Memory extraction failed"
                            );
                        }
                    }));
                }
            }

            // 3. Compact（在 spawn 之后执行，确保提取任务已拿到完整历史快照）
            if actions.compact {
                // Post-Sampling 中的 Compact - 同步执行压缩
                // Compact 应在当前交互结束前同步执行
                // 这样下次交互时历史已经是压缩后的状态，用户无感知
                info!(
                    current_tokens,
                    token_budget = memory_system.config().token_budget,
                    "[post-sampling] Executing synchronous compact before response delivery"
                );

                if let Err(e) = self
                    .capture_pre_compress_learning_boundary(persist_session_key, history)
                    .await
                {
                    warn!(error = %e, session_key = %persist_session_key, "Ghost learning pre-compress capture failed");
                }
                let compact_result = self
                    .execute_layer4_compact(
                        history,
                        msg,
                        persist_session_key,
                        "post-sampling",
                        true, // is_auto for automatic compact
                    )
                    .await;
                if compact_result.success {
                    // 压缩成功，替换历史
                    Self::rebuild_messages_after_compact(history, &compact_result);

                    info!(
                        post_compact_tokens = estimate_messages_tokens(history),
                        "[post-sampling] Compact completed, history replaced"
                    );
                    metrics.record_compression();

                    self.finalize_trackers_after_compact(history);
                } else {
                    warn!(
                        error = ?compact_result.error,
                        "[post-sampling] Compact failed, continuing without compression"
                    );
                }
            }

            // 清理已完成的后台任务
            if let Some(ms) = self.memory_system.as_mut() {
                let cleaned = ms.cleanup_completed_tasks();
                if cleaned > 0 {
                    debug!(
                        cleaned_count = cleaned,
                        "Cleaned up completed background tasks"
                    );
                }
            }
        }
    }
}
