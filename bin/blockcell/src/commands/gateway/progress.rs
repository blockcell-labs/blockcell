use super::{
    format_progress_bar, retain_active_progress_throttle_entries, update_stage_progress_throttle,
    WsEvent,
};
use blockcell_agent::{AgentProgress, TaskManager};
use blockcell_core::OutboundMessage;
use tokio::sync::{broadcast, mpsc};

pub(super) async fn forward_progress(
    mut progress_rx: mpsc::Receiver<AgentProgress>,
    task_manager_for_progress: TaskManager,
    ws_broadcast_for_progress: broadcast::Sender<String>,
    outbound_tx_for_progress: mpsc::Sender<OutboundMessage>,
    mut shutdown: broadcast::Receiver<()>,
) {
    let dispatch = async move {
        use std::collections::HashMap;
        const CHANNEL_PROGRESS_THRESHOLD: u8 = 20;
        const THROTTLE_CLEANUP_INTERVAL: u64 = 64;
        let mut last_forwarded_percent: HashMap<String, u8> = HashMap::new();
        let mut progress_events_seen: u64 = 0;

        while let Some(progress) = progress_rx.recv().await {
            progress_events_seen = progress_events_seen.saturating_add(1);
            if progress_events_seen.is_multiple_of(THROTTLE_CLEANUP_INTERVAL)
                && !last_forwarded_percent.is_empty()
            {
                let task_ids = last_forwarded_percent.keys().cloned().collect::<Vec<_>>();
                let mut statuses = HashMap::new();
                for task_id in task_ids {
                    if let Some(task) = task_manager_for_progress.get_task(&task_id).await {
                        statuses.insert(task_id, task.status);
                    }
                }
                retain_active_progress_throttle_entries(&mut last_forwarded_percent, |task_id| {
                    statuses.get(task_id).cloned()
                });
            }

            let event = match &progress {
                blockcell_agent::AgentProgress::Delta {
                    task_id,
                    tokens_added,
                    tools_added,
                    total_tokens,
                    total_tools,
                } => {
                    let task = if task_id.is_empty() {
                        None
                    } else {
                        task_manager_for_progress.get_task(task_id).await
                    };
                    WsEvent::AgentProgress {
                        channel: task.as_ref().map(|task| task.origin_channel.clone()),
                        agent_id: task
                            .as_ref()
                            .and_then(|task| task.agent_id.clone())
                            .or_else(|| Some("default".to_string())),
                        chat_id: task.as_ref().map(|task| task.origin_chat_id.clone()),
                        task_id: task_id.clone(),
                        progress_type: "delta".to_string(),
                        tokens_added: *tokens_added,
                        tools_added: *tools_added,
                        total_tokens: *total_tokens,
                        total_tools: *total_tools,
                    }
                }
                blockcell_agent::AgentProgress::Stage {
                    task_id,
                    stage,
                    percent,
                } => {
                    let task = if task_id.is_empty() {
                        None
                    } else {
                        task_manager_for_progress.get_task(task_id).await
                    };
                    let should_forward = update_stage_progress_throttle(
                        &mut last_forwarded_percent,
                        task_id,
                        *percent,
                        CHANNEL_PROGRESS_THRESHOLD,
                        task.as_ref().map(|task| &task.status),
                    );

                    if should_forward {
                        if let Some(task) = task.as_ref() {
                            if !task.origin_channel.is_empty()
                                && task.origin_channel != "ws"
                                && task.origin_channel != "cli"
                            {
                                let progress_bar = format_progress_bar(*percent);
                                let mut text = format!(
                                    "📊 任务进度: {} [{}%] {}",
                                    task.label, percent, progress_bar
                                );
                                if !stage.is_empty() {
                                    let stage_display: String = stage.chars().take(50).collect();
                                    text.push_str(&format!(" - {}", stage_display));
                                }
                                let outbound = OutboundMessage::to_account(
                                    &task.origin_channel,
                                    task.origin_account_id.as_deref(),
                                    &task.origin_chat_id,
                                    &text,
                                );
                                let _ = outbound_tx_for_progress.send(outbound).await;
                            }
                        }
                    }

                    WsEvent::AgentStage {
                        channel: task.as_ref().map(|task| task.origin_channel.clone()),
                        agent_id: task
                            .as_ref()
                            .and_then(|task| task.agent_id.clone())
                            .or_else(|| Some("default".to_string())),
                        chat_id: task.as_ref().map(|task| task.origin_chat_id.clone()),
                        task_id: task_id.clone(),
                        stage: stage.clone(),
                        percent: *percent,
                    }
                }
                blockcell_agent::AgentProgress::Notification(_) => {
                    continue;
                }
                blockcell_agent::AgentProgress::ToolCallStart {
                    task_id,
                    tool,
                    call_id: _,
                    agent_type,
                    summary,
                } => {
                    if !task_id.is_empty() {
                        if let Some(task) = task_manager_for_progress.get_task(task_id).await {
                            if !task.origin_channel.is_empty()
                                && task.origin_channel != "ws"
                                && task.origin_channel != "cli"
                            {
                                let text = if summary.is_empty() {
                                    format!("🔧 [{}] {}", agent_type, tool)
                                } else {
                                    format!("🔧 [{}] {}({})", agent_type, tool, summary)
                                };
                                let outbound = OutboundMessage::to_account(
                                    &task.origin_channel,
                                    task.origin_account_id.as_deref(),
                                    &task.origin_chat_id,
                                    &text,
                                );
                                let _ = outbound_tx_for_progress.send(outbound).await;
                            }
                        }
                    }
                    continue;
                }
                blockcell_agent::AgentProgress::ToolCallEnd {
                    task_id,
                    tool,
                    call_id: _,
                    agent_type,
                    success,
                } => {
                    if !task_id.is_empty() {
                        if let Some(task) = task_manager_for_progress.get_task(task_id).await {
                            if !task.origin_channel.is_empty()
                                && task.origin_channel != "ws"
                                && task.origin_channel != "cli"
                            {
                                let status = if *success { "✓" } else { "✗" };
                                let text = format!("{} [{}] {} done", status, agent_type, tool);
                                let outbound = OutboundMessage::to_account(
                                    &task.origin_channel,
                                    task.origin_account_id.as_deref(),
                                    &task.origin_chat_id,
                                    &text,
                                );
                                let _ = outbound_tx_for_progress.send(outbound).await;
                            }
                        }
                    }
                    continue;
                }
            };
            let _ = ws_broadcast_for_progress.send(event.to_json());
        }
    };
    tokio::select! {
        _ = shutdown.recv() => {}
        _ = dispatch => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[tokio::test]
    async fn shutdown_releases_receiver_while_task_manager_keeps_sender() {
        let directory = tempfile::tempdir().unwrap();
        let (progress_tx, progress_rx) = mpsc::channel(1);
        let manager = TaskManager::with_record_store_and_progress(
            std::sync::Arc::new(blockcell_storage::task_record::LocalTaskRecordStore::new(
                directory.path(),
            )),
            progress_tx.clone(),
        );
        let (events, _) = broadcast::channel(1);
        let (outbound, _receiver) = mpsc::channel(1);
        let (shutdown, shutdown_rx) = broadcast::channel(1);
        let worker = tokio::spawn(forward_progress(
            progress_rx,
            manager.clone(),
            events,
            outbound,
            shutdown_rx,
        ));
        shutdown.send(()).unwrap();
        tokio::time::timeout(Duration::from_secs(1), worker)
            .await
            .unwrap()
            .unwrap();
        assert!(progress_tx.is_closed());
        drop(manager);
    }

    #[tokio::test]
    async fn shutdown_cancels_progress_forwarding_into_a_full_outbound_queue() {
        tokio::time::timeout(Duration::from_secs(2), async {
            let directory = tempfile::tempdir().unwrap();
            let (progress_tx, progress_rx) = mpsc::channel(1);
            let manager = TaskManager::with_record_store_and_progress(
                std::sync::Arc::new(blockcell_storage::task_record::LocalTaskRecordStore::new(
                    directory.path(),
                )),
                progress_tx.clone(),
            );
            manager
                .create_task(
                    "task", "task", "test", "whatsapp", "chat", None, false, None, false,
                )
                .await;
            let (events, _) = broadcast::channel(1);
            let (outbound, mut receiver) = mpsc::channel(1);
            outbound
                .send(OutboundMessage::new("whatsapp", "chat", "full"))
                .await
                .unwrap();
            let (shutdown, shutdown_rx) = broadcast::channel(1);
            let worker = tokio::spawn(forward_progress(
                progress_rx,
                manager,
                events,
                outbound,
                shutdown_rx,
            ));
            progress_tx
                .send(AgentProgress::ToolCallStart {
                    task_id: "task".into(),
                    tool: "test".into(),
                    call_id: "call".into(),
                    agent_type: "agent".into(),
                    summary: String::new(),
                })
                .await
                .unwrap();
            progress_tx
                .send(AgentProgress::Stage {
                    task_id: String::new(),
                    stage: String::new(),
                    percent: 0,
                })
                .await
                .unwrap();
            shutdown.send(()).unwrap();
            worker.await.unwrap();
            assert!(progress_tx.is_closed());
            assert_eq!(receiver.recv().await.unwrap().content, "full");
            assert!(receiver.recv().await.is_none());
        })
        .await
        .expect("full outbound queue must not block shutdown");
    }
}
