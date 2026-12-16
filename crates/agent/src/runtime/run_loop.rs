use super::*;
use crate::steering::{receipt_id, ConversationMailbox, SteeringIdentity};

/// Own the supervisor that joins the raw message task, as well as the child
/// cancellation handles. Explicit removal joins; Drop can only request abort.
struct ActiveMessageTask {
    id: String,
    mailbox: ConversationMailbox,
    identity: SteeringIdentity,
    child: tokio::task::AbortHandle,
    token: AbortToken,
    supervisor: Option<tokio::task::JoinHandle<()>>,
}

impl ActiveMessageTask {
    async fn join(mut self) {
        if let Some(supervisor) = self.supervisor.take() {
            if let Err(error) = supervisor.await {
                warn!(error = %error, "Message supervisor failed while joining");
            }
        }
    }

    #[cfg(test)]
    async fn cancel_and_join(self) {
        self.token.cancel();
        self.child.abort();
        self.join().await;
    }
}

impl Drop for ActiveMessageTask {
    fn drop(&mut self) {
        if !self.child.is_finished() {
            self.token.cancel();
            self.child.abort();
        }
        // Never abort the supervisor: it retains the only raw child join.
        // Dropping its handle detaches that reaper; it does not mean joined.
    }
}

#[derive(Default)]
struct ActiveMessageTasks {
    by_conversation: HashMap<ActiveConversationKey, ActiveMessageTask>,
    background: Arc<background_tasks::LoopTasks>,
}

impl ActiveMessageTasks {
    async fn start(
        &mut self,
        runtime: &AgentRuntime,
        conversation_key: ActiveConversationKey,
        mut msg: InboundMessage,
        mailbox: ConversationMailbox,
        task_done_tx: mpsc::UnboundedSender<(String, ActiveConversationKey)>,
    ) {
        let task_id = format!("msg_{}", uuid::Uuid::new_v4());
        let identity = SteeringIdentity::of(&msg);
        let task_id_clone = task_id.clone();
        let done_task_id = task_id.clone();
        let done_conversation_key = conversation_key.clone();
        let completion_receipt_id = msg
            .metadata
            .get(blockcell_core::message_receipt::MESSAGE_RECEIPT_ID)
            .and_then(|value| value.as_str())
            .map(str::to_string);

        if !msg.metadata.is_object() {
            msg.metadata = serde_json::json!({});
        }
        if let Some(metadata) = msg.metadata.as_object_mut() {
            metadata.insert(
                "runtime_task_id".to_string(),
                serde_json::Value::String(task_id.clone()),
            );
        }

        let (steering, steering_sender) = mailbox.channel();
        let token = runtime.abort_token.child();
        let mut message = background_tasks::MessageRuntime {
            runtime: runtime.fork_for_message_task(
                steering,
                steering_sender.clone(),
                token.clone(),
            ),
            owner: self.background.clone(),
        };
        if msg.channel == "ws" && msg.metadata.get("model_selection").is_some() {
            if let Some(pool) = &runtime.chat_pool {
                message.runtime.provider_pool = pool
                    .borrow()
                    .clone()
                    .unwrap_or_else(|| ProviderPool::from_entries(Vec::new()));
            }
        }
        let route = if let Some(registry) = &runtime.active_steering_registry {
            registry
                .lock()
                .await
                .insert(conversation_key.clone(), steering_sender.clone());
            Some((registry.clone(), steering_sender.clone()))
        } else {
            None
        };
        let handle = tokio::spawn(async move {
            run_message_task(&mut message.runtime, msg, task_id_clone).await;
        });
        let child = handle.abort_handle();
        let supervisor = tokio::spawn(supervise_message_task(
            handle,
            runtime.task_manager.clone(),
            done_task_id,
            completion_receipt_id,
            task_done_tx,
            done_conversation_key,
            route,
        ));
        self.by_conversation.insert(
            conversation_key,
            ActiveMessageTask {
                id: task_id,
                mailbox,
                identity,
                child,
                token,
                supervisor: Some(supervisor),
            },
        );
    }

    fn take_if_current(
        &mut self,
        key: &ActiveConversationKey,
        id: &str,
    ) -> Option<ActiveMessageTask> {
        if self.by_conversation.get(key)?.id != id {
            return None;
        }
        self.by_conversation.remove(key)
    }

    fn cancel(
        &self,
        key: &ActiveConversationKey,
        msg: &InboundMessage,
        id: Option<&str>,
    ) -> Option<String> {
        let task = self.by_conversation.get(key)?;
        if task.identity != SteeringIdentity::of(msg)
            || id.is_some_and(|id| id != task.id)
            || task.child.is_finished()
            || task.token.is_cancelled()
        {
            return None;
        }
        task.token.cancel();
        Some(task.id.clone())
    }

    async fn shutdown(&mut self, manager: &TaskManager) {
        let stopping: Vec<_> = self
            .by_conversation
            .drain()
            .map(|(_, task)| {
                let running = !task.child.is_finished();
                if running {
                    task.token.cancel();
                    task.child.abort();
                }
                (task, running)
            })
            .collect();
        for (task, running) in stopping {
            let id = task.id.clone();
            task.join().await;
            if running {
                manager.remove_task(&id).await;
            }
        }
    }
}

impl AgentRuntime {
    pub async fn run_loop(
        &mut self,
        mut inbound_rx: mpsc::Receiver<InboundMessage>,
        mut shutdown_rx: Option<broadcast::Receiver<()>>,
    ) {
        info!("AgentRuntime started");

        if self.skill_evolution_worker.is_some() {
            info!("Skill evolution durable workflow scheduler enabled");
        }

        let tick_secs = self.config.tools.tick_interval_secs.clamp(10, 300) as u64;
        info!(tick_secs = tick_secs, "Tick interval configured");
        let mut tick_interval = tokio::time::interval(std::time::Duration::from_secs(tick_secs));
        tick_interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut active = ActiveMessageTasks::default();
        let runtime_token = self.abort_token.clone();
        let mut ready = VecDeque::<ConversationMailbox>::new();
        let (task_done_tx, mut task_done_rx) =
            mpsc::unbounded_channel::<(String, ActiveConversationKey)>();
        let runtime_agent_id = self
            .agent_id
            .clone()
            .unwrap_or_else(|| "default".to_string());

        let shutdown_requested = loop {
            tokio::select! {
                _ = runtime_token.cancelled() => break true,
                _ = async {
                    if let Some(ref mut rx) = shutdown_rx {
                        let _ = rx.recv().await;
                    } else {
                        std::future::pending::<()>().await;
                    }
                } => break true,
                done = task_done_rx.recv() => {
                    if let Some((id, key)) = done {
                        active.background.reap();
                        if let Some(task) = active.take_if_current(&key, &id) {
                            let mailbox = task.mailbox.clone();
                            task.join().await;
                            ready.push_back(mailbox);
                        }
                    }
                }
                msg = async {
                    while let Some(mailbox) = ready.front() {
                        if let Some(msg) = mailbox.next() {
                            return Some(msg);
                        }
                        ready.pop_front();
                    }
                    inbound_rx.recv().await
                } => {
                    match msg {
                        Some(mut msg) => {
                            let key = ActiveConversationKey::from_message(&runtime_agent_id, &msg);
                            if msg.metadata.get("cancel").and_then(|v| v.as_bool()).unwrap_or(false) {
                                let chat_id = msg.chat_id.clone();
                                if let Some(task_id) = active.cancel(&key, &msg, None) {
                                    info!(chat_id = %chat_id, task_id = %task_id, "Cancelled running chat task");
                                    if let Some(ref event_tx) = self.event_tx {
                                        let _ = event_tx.send(
                                            serde_json::json!({
                                                "type": "message_done",
                                                "channel": msg.channel,
                                                "agent_id": self.agent_id.clone().unwrap_or_else(|| "default".to_string()),
                                                "chat_id": chat_id,
                                                "task_id": task_id,
                                                "ws_connection_id": msg.metadata.get("ws_connection_id"),
                                                "content": "⏹️ 当前对话已终止",
                                                "tool_calls": 0,
                                                "duration_ms": 0
                                            }).to_string()
                                        );
                                    }
                                }
                                continue;
                            }

                            // ── 处理 /cancel-task 取消指令 ──
                            // ForwardToRuntime 传递 [cancel:task_id=xxx]，runtime 触发 AbortToken + JoinHandle 取消
                            // 安全检查：仅接受来自斜杠命令系统的消息，防止用户伪造指令
                            if msg.content.starts_with("[cancel:task_id=") {
                                if msg.metadata.get("source").and_then(|v| v.as_str()) != Some("slash_command") {
                                    warn!("Ignoring cancel directive from non-slash-command source");
                                    continue;
                                }
                                let task_id = msg.content
                                    .strip_prefix("[cancel:task_id=")
                                    .and_then(|s| s.strip_suffix("]"))
                                    .unwrap_or("");
                                if !task_id.is_empty() {
                                    let origin = TaskOrigin::new(msg.session_key(), self.agent_id.as_deref());
                                    if !self.task_manager.get_task(task_id).await
                                        .is_some_and(|task| task.belongs_to_origin(&origin))
                                    {
                                        warn!(task_id = %task_id, "Ignoring cancel directive outside its source origin");
                                        continue;
                                    }
                                    if active.cancel(&key, &msg, Some(task_id)).is_some() {
                                        info!(task_id = %task_id, "Task cancellation requested");
                                    }
                                }
                                continue;
                            }

                            if let Some(task) = active.by_conversation.get(&key) {
                                let replace_cron = msg.channel == "cron"
                                    && task.identity == SteeringIdentity::of(&msg)
                                    && receipt_id(&msg).is_some_and(|id| {
                                        blockcell_core::message_receipt::observe_message_receipt(id)
                                            .is_some_and(|receipt| !receipt.was_claimed())
                                    });
                                match task.mailbox.enqueue(msg) {
                                    Ok(()) if replace_cron => task.token.cancel(),
                                    Ok(()) => {}
                                    Err(rejected) => {
                                        let reason = "当前任务正在处理中，输入队列已满，请稍后重发这条消息";
                                        if let Some(id) = receipt_id(&rejected) {
                                            blockcell_core::message_receipt::complete_message_receipt(id, Err(reason.into()));
                                        }
                                        super::message_task::deliver_message_task_failure(
                                            &rejected,
                                            "steering_rejected",
                                            self.agent_id.as_deref(),
                                            reason,
                                            self.event_tx.as_ref(),
                                            self.outbound_tx.as_ref(),
                                        ).await;
                                    }
                                }
                                continue;
                            }

                            // ── 处理 /resume_task 恢复指令 ──
                            // ForwardToRuntime 传递 [resume_task:task_id=xxx]，runtime 从 checkpoint 加载对话历史
                            // 安全检查：仅接受来自斜杠命令系统的消息，防止用户伪造指令
                            if msg.content.starts_with("[resume_task:task_id=") {
                                if msg.metadata.get("source").and_then(|v| v.as_str()) != Some("slash_command") {
                                    warn!("Ignoring resume_task directive from non-slash-command source");
                                    continue;
                                }
                                let task_id = msg.content
                                    .strip_prefix("[resume_task:task_id=")
                                    .and_then(|s| s.strip_suffix("]"))
                                    .unwrap_or("")
                                    .to_string(); // 转为 owned String，解除对 msg.content 的借用
                                if !task_id.is_empty() {
                                    // 从 checkpoint 加载对话历史并注入当前会话
                                    match self.checkpoint_store.load_for_origin(
                                        &task_id,
                                        &TaskOrigin::new(msg.session_key(), self.agent_id.as_deref()),
                                    ) {
                                        Ok(Some(cp)) => {
                                            // 将 checkpoint 的对话历史注入到 session store
                                            let session_key = persist_session_key_for(&msg);
                                            // 使用 save 替换整个会话历史为 checkpoint 内容
                                            if let Err(e) = self.session_store.save(&session_key, &cp.messages) {
                                                warn!(error = %e, "Failed to save resumed checkpoint to session store");
                                                continue;
                                            }
                                            info!(
                                                task_id = %task_id,
                                                messages = cp.messages.len(),
                                                turn = cp.turn,
                                                "Resumed task from checkpoint"
                                            );
                                            // 注意：不立即标记 checkpoint 为已完成
                                            // 如果恢复后执行再次失败，用户可以再次 /resume
                                            // checkpoint 会在任务最终完成时由 run_message_task 标记

                                            // 发送恢复确认事件
                                            if let Some(ref event_tx) = self.event_tx {
                                                let _ = event_tx.send(
                                                    serde_json::json!({
                                                        "type": "message_done",
                                                        "channel": msg.channel,
                                                        "agent_id": self.agent_id.clone().unwrap_or_else(|| "default".to_string()),
                                                        "chat_id": msg.chat_id,
                                                        "task_id": task_id,
                                                        "content": format!("🔄 已从断点恢复任务，轮次: {}，消息数: {}，正在继续执行...", cp.turn, cp.messages.len()),
                                                        "tool_calls": 0,
                                                        "duration_ms": 0
                                                    }).to_string()
                                                );
                                            }

                                            // 从 checkpoint 中提取最后一条用户消息作为继续执行的输入
                                            // 这样 LLM 会基于恢复的对话历史继续生成回复
                                            let last_user_content: String = cp.messages.iter().rev()
                                                .find(|m| m.role == "user")
                                                .and_then(|m| m.content.as_str())
                                                .unwrap_or("请继续执行未完成的任务")
                                                .to_string();

                                            // 将消息内容替换为继续指令，走正常的消息处理流程
                                            // 标记 metadata 表明这是 resume 自动继续，不是用户新输入。
                                            // 合并而非整体替换：ws_connection_id / completion_receipt_id
                                            // 等既有字段决定回执能否完成，不能在恢复时丢掉。
                                            msg.content = format!("[resume_task:continue] {}", last_user_content);
                                            if let Some(metadata) = msg.metadata.as_object_mut() {
                                                metadata.insert(
                                                    "source".to_string(),
                                                    serde_json::json!("resume_auto_continue"),
                                                );
                                                metadata.insert(
                                                    "resumed_task_id".to_string(),
                                                    serde_json::json!(task_id),
                                                );
                                            } else {
                                                msg.metadata = serde_json::json!({
                                                    "source": "resume_auto_continue",
                                                    "resumed_task_id": task_id
                                                });
                                            }
                                            // 不 continue，让消息走下面的正常 spawn 流程
                                        }
                                        Ok(None) => {
                                            warn!(task_id = %task_id, "Checkpoint not found for resume");
                                            continue;
                                        }
                                        Err(e) => {
                                            warn!(task_id = %task_id, error = %e, "Failed to load checkpoint for resume");
                                            continue;
                                        }
                                    }
                                } else {
                                    continue;
                                }
                            }

                            self.update_main_session_target(&msg).await;
                            let mailbox = ready.pop_front().unwrap_or_default();
                            active.start(self, key, msg, mailbox, task_done_tx.clone()).await;
                        }
                        None => {
                            break false;
                        }, // channel closed
                    }
                }
                _ = tick_interval.tick() => {
                    // Auto-cleanup completed/failed tasks older than 5 minutes
                    self.task_manager.cleanup_old_tasks(
                        std::time::Duration::from_secs(300)
                    ).await;

                    // Memory maintenance (TTL cleanup, recycle bin purge)
                    if let Some(ref store) = self.memory_store {
                        if let Err(e) = store.maintenance(30) {
                            warn!(error = %e, "Memory maintenance error");
                        }
                    }

                    // .tool_results 磁盘清理：删除过期条目并限制每会话数量
                    // 防止持久化大工具输出无限累积占用磁盘空间。
                    // 使用 Layer1 配置中的 cache_max_per_session 而非硬编码值，
                    // 保证清理策略与运行时配置一致
                    let max_per_session = self
                        .config
                        .memory
                        .memory_system
                        .layer1
                        .cache_max_per_session;
                    let (removed_entries, _removed_dirs) = cleanup_tool_results(
                        self.tool_results.as_ref(),
                        7, // 7 天 TTL（磁盘持久化结果的标准保留期）
                        max_per_session,
                    ).await;
                    // 同步更新 Layer1 指标，避免 /session-metrics 显示只增不减的存储数
                    if removed_entries > 0 {
                        blockcell_memory::metrics::get_memory_metrics()
                            .layer1
                            .decrement_stored_count(removed_entries as u64);
                    }

                    // session_events 清理：会话超过保留期未产生新事件时删除其事件日志
                    let event_log = self.session_event_log.clone();
                    match blockcell_core::blocking::spawn_blocking(move || {
                        event_log.cleanup_older_than(std::time::Duration::from_secs(
                            blockcell_runtime_api::session_event::SESSION_EVENT_RETENTION_DAYS * 86_400,
                        ))
                    })
                    .await
                    {
                        Ok(Ok(removed)) if removed > 0 => {
                            debug!(removed, "Cleaned up expired session event logs");
                        }
                        Ok(Err(e)) => warn!(error = %e, "Session event log cleanup failed"),
                        _ => {}
                    }

                    let previous = self.background_task_handles.len();
                    let _ = self
                        .process_system_event_tick(chrono::Utc::now().timestamp_millis())
                        .await;
                    active.background.adopt(self.background_task_handles.drain(previous..));
                    active.background.reap();

                    self.evolution_tick().await;
                }
            }
        };
        inbound_rx.close();
        while let Ok(msg) = inbound_rx.try_recv() {
            if let Some(id) = receipt_id(&msg) {
                blockcell_core::message_receipt::cancel_message_receipt(id);
            }
        }
        ready.clear();
        runtime_token.cancel();
        active.shutdown(&self.task_manager).await;
        self.children.finish().await;
        if let Err(error) = self.capture_main_session_end_learning_boundary().await {
            warn!(%error, "Ghost learning session-end capture failed during shutdown");
        }
        if shutdown_requested {
            self.task_manager.shutdown_shell_processes();
        }
        active.background.finish().await;
        if let Some(manager) = self.ghost_memory_lifecycle.as_ref() {
            manager.shutdown_all();
        }
        info!("AgentRuntime stopped");
    }
}

#[cfg(test)]
mod mailbox_tests;

#[cfg(test)]
mod ownership_tests {
    use super::*;

    #[tokio::test]
    async fn dropping_active_message_owner_cancels_descendants_before_aborting() {
        let runtime_token = AbortToken::new();
        let message_token = runtime_token.child();
        let descendant = message_token.child();
        let sibling = runtime_token.child();
        let handle = tokio::spawn(std::future::pending::<()>());
        let child = handle.abort_handle();
        let (joined_tx, joined_rx) = tokio::sync::oneshot::channel();
        let supervisor = tokio::spawn(async move {
            let _ = joined_tx.send(handle.await);
        });
        let mut tasks = ActiveMessageTasks::default();
        let key = ActiveConversationKey::from_channel_chat("default", "ws", "fixture");
        tasks.by_conversation.insert(
            key.clone(),
            ActiveMessageTask {
                id: "owned-message".into(),
                mailbox: ConversationMailbox::default(),
                identity: SteeringIdentity::of(&InboundMessage::cli("fixture")),
                child,
                token: message_token,
                supervisor: Some(supervisor),
            },
        );
        drop(tasks);
        assert!(descendant.is_cancelled());
        assert!(!runtime_token.is_cancelled());
        assert!(!sibling.is_cancelled());
        assert!(joined_rx.await.unwrap().unwrap_err().is_cancelled());
    }

    #[tokio::test]
    async fn removing_message_owner_does_not_cancel_its_token() {
        let token = AbortToken::new();
        let descendant = token.child();
        let handle = tokio::spawn(std::future::pending::<()>());
        let child = handle.abort_handle();
        let (joined_tx, joined_rx) = tokio::sync::oneshot::channel();
        let supervisor = tokio::spawn(async move {
            let _ = joined_tx.send(handle.await);
        });
        let mut tasks = ActiveMessageTasks::default();
        let key = ActiveConversationKey::from_channel_chat("default", "ws", "fixture");
        tasks.by_conversation.insert(
            key.clone(),
            ActiveMessageTask {
                id: "removed-message".into(),
                mailbox: ConversationMailbox::default(),
                identity: SteeringIdentity::of(&InboundMessage::cli("fixture")),
                child,
                token: token.clone(),
                supervisor: Some(supervisor),
            },
        );
        assert!(tasks.take_if_current(&key, "stale-message").is_none());
        let removed = tasks.take_if_current(&key, "removed-message").unwrap();
        drop(tasks);
        assert!(!token.is_cancelled());
        assert!(!descendant.is_cancelled());
        removed.cancel_and_join().await;
        assert!(joined_rx.await.unwrap().unwrap_err().is_cancelled());
    }
}
