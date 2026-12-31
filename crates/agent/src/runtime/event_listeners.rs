use std::sync::{Arc, RwLock};

use async_trait::async_trait;
use blockcell_runtime_api::session_event::{NewSessionEvent, SessionEventKind, SessionEventWriter};
use tokio::sync::broadcast;

use crate::runtime_kernel::{AgentEvent, AgentEventContext, AgentEventObserver, EventClass};

pub(crate) type EventTxSlot = Arc<RwLock<Option<broadcast::Sender<String>>>>;

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    #[tokio::test]
    async fn stream_starts_only_admitted_calls_and_masks_both_payloads() {
        let (tx, mut rx) = broadcast::channel(4);
        let listener = WsToolEventListener::new(Arc::new(RwLock::new(Some(tx))));
        let ctx = AgentEventContext {
            agent_id: "ops".into(),
            session_id: "cli:1".into(),
            turn_id: Some("turn".into()),
            step: Some(3),
            ..Default::default()
        };
        let mut call = AgentEvent::ToolCall {
            tool_name: "test".into(),
            call_id: "c1".into(),
            arguments: json!({"password":"secret"}),
            environment: Default::default(),
            admitted: false,
        };
        listener.observe(&ctx, &call).await.unwrap();
        assert!(rx.try_recv().is_err());
        assert_eq!(session_events_for(&call)[0].1["admitted"], false);
        if let AgentEvent::ToolCall { admitted, .. } = &mut call {
            *admitted = true;
        }
        let mut result = AgentEvent::ToolResult {
            tool_name: "test".into(),
            call_id: "c1".into(),
            result: json!({"nested":[{"password":"secret"}]}),
            duration_ms: 2,
            outcome: blockcell_core::ToolOutcome::Succeeded,
            idempotency: blockcell_core::Idempotency::Required,
        };
        for event in [&mut call, &mut result] {
            listener.observe(&ctx, event).await.unwrap();
            let raw = rx.try_recv().unwrap();
            let payload: Value = serde_json::from_str(&raw).unwrap();
            assert_eq!(payload["turn_id"], "turn");
            assert_eq!(payload["step"], 3);
            assert_eq!(payload["session_id"], "cli:1");
            assert!(!raw.contains("secret"));
            assert!(!session_events_for(event)[0]
                .1
                .to_string()
                .contains("secret"));
        }
        assert!(
            matches!(call, AgentEvent::ToolCall { arguments, .. } if arguments["password"] == "secret")
        );
    }
}

/// 将工具生命周期事件转发给 WebSocket 客户端（`tool_call_start` / `tool_call_result`）。
///
/// 以最低优先级运行，确保推送的参数是所有拦截器处理后的最终值。
pub(crate) struct WsToolEventListener {
    event_tx: EventTxSlot,
}

impl WsToolEventListener {
    pub(crate) fn new(event_tx: EventTxSlot) -> Self {
        Self { event_tx }
    }
}

#[async_trait]
impl AgentEventObserver for WsToolEventListener {
    async fn observe(
        &self,
        ctx: &AgentEventContext,
        event: &AgentEvent,
    ) -> blockcell_core::Result<()> {
        let Some(tx) = self
            .event_tx
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
        else {
            return Ok(());
        };
        if tx.receiver_count() == 0 || ctx.channel == "coding_member" {
            return Ok(());
        }
        let mut payload = match event {
            AgentEvent::ToolCall {
                admitted: true,
                environment,
                tool_name,
                call_id,
                arguments,
            } => {
                let paths;
                let params = if tool_name == "spawn_agent" || tool_name == "send_message" {
                    paths =
                        serde_json::json!({"name":arguments["name"],"agent":arguments["agent"]});
                    &paths
                } else if tool_name == "write_file" {
                    paths = if let Some(files) = arguments["files"].as_array() {
                        serde_json::json!({"files":files.iter().map(|file| serde_json::json!({"path":file["path"]})).collect::<Vec<_>>()})
                    } else {
                        serde_json::json!({"path":arguments["path"]})
                    };
                    &paths
                } else {
                    arguments
                };
                serde_json::json!({
                    "type": "tool_call_start",
                    "channel": ctx.channel,
                    "agent_id": ctx.agent_id,
                    "chat_id": ctx.chat_id,
                    "task_id": "",
                    "tool": tool_name,
                    "call_id": call_id,
                    "params": params,
                    "environment": environment.as_str(),
                })
            }
            AgentEvent::ToolResult {
                tool_name,
                call_id,
                result,
                duration_ms,
                outcome,
                ..
            } => serde_json::json!({
                "type": "tool_call_result",
                "channel": ctx.channel,
                "agent_id": ctx.agent_id,
                "chat_id": ctx.chat_id,
                "task_id": "",
                "tool": tool_name,
                "call_id": call_id,
                "result": result,
                "is_error": outcome.is_error(),
                "outcome": outcome,
                "duration_ms": duration_ms,
            }),
            _ => return Ok(()),
        };
        blockcell_core::config::mask_secret_values(&mut payload);
        payload["session_id"] = serde_json::json!(ctx.session_id);
        payload["turn_id"] = serde_json::json!(ctx.turn_id);
        payload["step"] = serde_json::json!(ctx.step);
        let _ = tx.send(payload.to_string());
        Ok(())
    }
}

/// 将 Durable 事件追加到会话事件日志（Session Event Log）。
///
/// 只记录事实，不参与控制流；写入失败按 fail-open 记录 warning。
/// 文件 I/O（加锁、读尾部 seq、追加）在 blocking 线程池执行，不占用 async worker。
pub(crate) struct SessionEventRecorder {
    writer: Arc<dyn SessionEventWriter>,
    events: EventTxSlot,
}

impl SessionEventRecorder {
    pub(crate) fn new(writer: Arc<dyn SessionEventWriter>, events: EventTxSlot) -> Self {
        Self { writer, events }
    }
}

fn notify(events: &EventTxSlot, agent: &str, key: &str, seq: u64, turn: Option<&str>) {
    let Some(chat) = key.strip_prefix("ws:") else {
        return;
    };
    if let Some(tx) = events
        .read()
        .unwrap_or_else(|err| err.into_inner())
        .as_ref()
    {
        let _ = tx.send(
            serde_json::json!({"type":"trajectory_changed", "channel":"ws",
            "agent_id":agent,"chat_id":chat,"seq":seq,"turn_id":turn})
            .to_string(),
        );
    }
}

impl super::AgentRuntime {
    pub(super) async fn record_activity(&self, key: &str, payload: serde_json::Value) {
        if self.turn.id.is_none() || !(key.starts_with("ws:") || key.starts_with("coding_member:"))
        {
            return;
        }
        let event = NewSessionEvent {
            turn_id: self.turn.id.clone(),
            step: self.turn.current_step,
            kind: SessionEventKind::RunActivity,
            payload,
        };
        let writer = Arc::clone(&self.session_event_log);
        let session = key.to_owned();
        match blockcell_core::blocking::spawn_blocking(move || writer.append(&session, event)).await
        {
            Ok(Ok(row)) => notify(
                &self.event_tx_slot,
                self.agent_id.as_deref().unwrap_or("default"),
                key,
                row.seq,
                row.turn_id.as_deref(),
            ),
            _ => tracing::warn!("Could not record session activity"),
        }
    }
}

fn session_events_for(event: &AgentEvent) -> Vec<(SessionEventKind, serde_json::Value)> {
    use serde_json::json;
    let mut events = match event {
        AgentEvent::TurnStart {
            user_input,
            is_new_session,
        } => {
            let mut events = Vec::new();
            if *is_new_session {
                events.push((SessionEventKind::SessionStart, json!({})));
            }
            events.push((SessionEventKind::TurnStart, json!({})));
            events.push((
                SessionEventKind::UserMessage,
                json!({ "content": user_input }),
            ));
            events
        }
        AgentEvent::TurnEnd {
            final_response,
            error: None,
        } => vec![
            (
                SessionEventKind::AssistantMessage,
                json!({ "content": final_response }),
            ),
            (SessionEventKind::TurnEnd, json!({})),
        ],
        AgentEvent::TurnEnd {
            error: Some(error), ..
        } => vec![(SessionEventKind::TurnEnd, json!({ "error": error }))],
        AgentEvent::StepStart { iteration } => vec![(
            SessionEventKind::StepStart,
            json!({ "iteration": iteration }),
        )],
        AgentEvent::StepEnd {
            iteration,
            tool_calls,
        } => vec![(
            SessionEventKind::StepEnd,
            json!({ "iteration": iteration, "tool_calls": tool_calls }),
        )],
        AgentEvent::AgentRequest {
            context,
            fingerprints,
            message_count,
            tool_count,
            tool_schema_bytes,
            system_bytes,
            user_bytes,
            history_bytes,
        } => vec![(
            SessionEventKind::ModelRequest,
            json!({
                "context": context,
                "fingerprints": fingerprints,
                "message_count": message_count,
                "tool_count": tool_count,
                "tool_schema_bytes": tool_schema_bytes,
                "system_bytes": system_bytes,
                "user_bytes": user_bytes,
                "history_bytes": history_bytes,
            }),
        )],
        AgentEvent::AgentRequestError {
            error,
            kind,
            recovery,
        } => vec![(
            SessionEventKind::ModelRequestError,
            json!({ "error": error, "kind": kind, "recovery": recovery }),
        )],
        AgentEvent::ModelResponse {
            content,
            tool_calls,
            finish_reason,
            model,
            provider,
            usage,
            separate_cache,
        } => {
            let tokens = blockcell_core::token_usage::Tokens::parse(usage, *separate_cache);
            vec![(
                SessionEventKind::ModelResponse,
                json!({
                    "content": content,
                    "tool_calls": tool_calls,
                    "finish_reason": finish_reason,
                    "model": model,
                    "provider": provider,
                    "usage": {
                        "input_tokens": tokens.input,
                        "output_tokens": tokens.output,
                        "cache_read_tokens": tokens.cache_read,
                        "cache_creation_tokens": tokens.cache_write,
                        "total_tokens": tokens.total,
                    },
                }),
            )]
        }
        AgentEvent::AssistantAttempt {
            content,
            tool_calls,
            error,
        } => vec![(
            SessionEventKind::AssistantAttempt,
            json!({ "content": content, "tool_calls": tool_calls, "error": error }),
        )],
        AgentEvent::ToolCall {
            admitted,
            tool_name,
            call_id,
            arguments,
            environment,
        } => vec![(
            SessionEventKind::ToolCall,
            json!({
                "admitted": admitted,
                "tool": tool_name,
                "call_id": call_id,
                "arguments": arguments,
                "environment": environment.as_str(),
            }),
        )],
        AgentEvent::ToolResult {
            tool_name,
            call_id,
            result,
            duration_ms,
            outcome,
            idempotency,
        } => vec![(
            SessionEventKind::ToolResult,
            json!({
                "tool": tool_name,
                "call_id": call_id,
                "result": result,
                "is_error": outcome.is_error(),
                "duration_ms": duration_ms,
                "outcome": outcome,
                "idempotency": idempotency,
                "retry_safe": outcome.retry_allowed(*idempotency),
            }),
        )],
        AgentEvent::SkillActivated { name, version } => vec![(
            SessionEventKind::SkillLoad,
            json!({ "name": name, "version": version }),
        )],
        AgentEvent::MemoryWrite { tool_name, call_id } => vec![(
            SessionEventKind::MemoryWrite,
            json!({ "tool": tool_name, "call_id": call_id }),
        )],
        AgentEvent::SubagentSpawn {
            task_id,
            tool_name,
            call_id,
        } => vec![(
            SessionEventKind::SubagentSpawn,
            json!({ "task_id": task_id, "tool": tool_name, "call_id": call_id }),
        )],
        AgentEvent::SubagentCompleted {
            task_id,
            success,
            summary,
        } => vec![(
            SessionEventKind::SubagentCompleted,
            json!({ "task_id": task_id, "success": success, "summary": summary }),
        )],
        AgentEvent::CompactionStart {
            phase,
            compactor,
            tokens_before,
            messages_before,
        } => vec![(
            SessionEventKind::CompactionStart,
            json!({
                "phase": phase,
                "compactor": compactor,
                "tokens_before": tokens_before,
                "messages_before": messages_before,
            }),
        )],
        AgentEvent::CompactionEnd {
            phase,
            compactor,
            model,
            tokens_before,
            tokens_after,
            messages_before,
            retained_messages,
            summarized_messages,
            error,
        } => vec![(
            SessionEventKind::CompactionEnd,
            json!({
                "phase": phase,
                "compactor": compactor,
                "model": model,
                "tokens_before": tokens_before,
                "tokens_after": tokens_after,
                "messages_before": messages_before,
                "retained_messages": retained_messages,
                "summarized_messages": summarized_messages,
                "error": error,
            }),
        )],
        _ => Vec::new(),
    };
    for (kind, payload) in &mut events {
        match kind {
            SessionEventKind::ToolCall | SessionEventKind::ToolResult => {
                blockcell_core::config::mask_secret_values(payload)
            }
            SessionEventKind::ModelResponse => {
                blockcell_core::config::mask_secret_values(&mut payload["tool_calls"])
            }
            _ => {}
        }
    }
    events
}

#[async_trait]
impl AgentEventObserver for SessionEventRecorder {
    async fn observe(
        &self,
        ctx: &AgentEventContext,
        event: &AgentEvent,
    ) -> blockcell_core::Result<()> {
        if event.class() != EventClass::Durable || ctx.session_id.is_empty() {
            return Ok(());
        }
        let events: Vec<NewSessionEvent> = session_events_for(event)
            .into_iter()
            .map(|(kind, payload)| NewSessionEvent {
                turn_id: ctx.turn_id.clone(),
                step: ctx.step,
                kind,
                payload,
            })
            .collect();
        if events.is_empty() {
            return Ok(());
        }
        let writer = Arc::clone(&self.writer);
        let session_id = ctx.session_id.clone();
        let seq = blockcell_core::blocking::spawn_blocking(move || {
            events.into_iter().try_fold(0, |_, event| {
                writer.append(&session_id, event).map(|row| row.seq)
            })
        })
        .await
        .map_err(|error| blockcell_core::Error::Storage(error.to_string()))??;
        if ctx.channel == "ws" {
            notify(
                &self.events,
                &ctx.agent_id,
                &ctx.session_id,
                seq,
                ctx.turn_id.as_deref(),
            );
        }
        Ok(())
    }
}
