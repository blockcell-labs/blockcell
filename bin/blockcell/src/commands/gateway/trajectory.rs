use super::*;
use blockcell_core::config::{is_secret_key, redact_display_text};
use blockcell_storage::{JsonlSessionEventLog, SessionEvent, SessionEventKind};
use serde_json::{json, Value};

#[derive(Deserialize, Default)]
pub(super) struct TrajectoryQuery {
    pub(super) agent: Option<String>,
    pub(super) session_id: Option<String>,
    pub(super) chat_id: Option<String>,
    pub(super) after: Option<u64>,
    pub(super) before: Option<u64>,
    pub(super) detail: Option<u64>,
    pub(super) child: Option<u64>,
}

fn redact(value: &mut Value) {
    match value {
        Value::Array(values) => values.iter_mut().for_each(redact),
        Value::Object(map) => {
            for (name, field) in map {
                if is_secret_key(name)
                    || matches!(
                        name.to_ascii_lowercase().as_str(),
                        "authorization"
                            | "cookie"
                            | "set-cookie"
                            | "env"
                            | "reasoning"
                            | "reasoning_content"
                            | "thinking"
                    )
                {
                    *field = Value::String("[已隐藏]".into());
                } else {
                    redact(field);
                }
            }
        }
        Value::String(text) => *text = redact_display_text(text),
        _ => {}
    }
}

fn project(event: SessionEvent, detail: bool) -> Value {
    let mut payload = json!({});
    let data = &event.payload;
    for field in [
        "phase",
        "tool",
        "call_id",
        "environment",
        "admitted",
        "is_error",
        "outcome",
        "duration_ms",
        "elapsed_ms",
        "failure",
        "attempt",
        "delay_ms",
        "timing",
        "scope",
        "approval_id",
        "decision",
        "model",
        "provider",
        "finish_reason",
        "usage",
        "context",
        "fingerprints",
        "tool_count",
        "tool_schema_bytes",
        "message_count",
        "user_bytes",
        "history_bytes",
        "system_bytes",
        "name",
        "version",
        "task_id",
        "success",
        "compactor",
        "tokens_before",
        "tokens_after",
        "messages_before",
        "retained_messages",
        "summarized_messages",
        "kind",
        "recovery",
    ] {
        if !data[field].is_null() {
            payload[field] = data[field].clone();
        }
    }
    if !data["error"].is_null() {
        payload["has_error"] = json!(true);
    }
    if event.kind == SessionEventKind::ToolResult {
        let result = &data["result"];
        let failed_exit = matches!(
            data["tool"].as_str(),
            Some("exec" | "shell" | "shell_run" | "verify")
        ) && result["running"] != true
            && result["exit_code"].as_i64().is_some_and(|code| code != 0);
        let partial = data["tool"] == "write_file"
            && result["files"]
                .as_array()
                .is_some_and(|files| files.iter().any(|file| file["ok"] == false));
        if failed_exit || partial {
            payload["is_error"] = json!(true);
        }
    }
    if let Some(code) = data["result"]["code"].as_str().filter(|code| {
        code.len() <= 80
            && code
                .bytes()
                .all(|byte| byte.is_ascii_uppercase() || byte == b'_' || byte.is_ascii_digit())
    }) {
        payload["code"] = json!(code);
    }
    let args = &data["arguments"];
    let label = match event.kind {
        SessionEventKind::UserMessage => data["content"].as_str(),
        SessionEventKind::ToolCall => ["path", "file_path", "name", "agent", "action"]
            .iter()
            .find_map(|key| args[*key].as_str())
            .or_else(|| args["files"][0]["path"].as_str()),
        _ => None,
    };
    if let Some(label) = label {
        payload["label"] = json!(redact_display_text(label)
            .chars()
            .take(100)
            .collect::<String>());
    }
    if detail {
        for field in ["content", "arguments", "result", "summary", "error"] {
            if !data[field].is_null() && event.kind != SessionEventKind::AssistantAttempt {
                let mut value = data[field].clone();
                redact(&mut value);
                payload[field] = value;
            }
        }
    }
    json!({"seq":event.seq,"time":event.timestamp.timestamp_millis(),"turn":event.turn_id,
        "step":event.step,"kind":event.kind,"payload":payload})
}

fn one(
    log: &JsonlSessionEventLog,
    key: &str,
    seq: u64,
) -> blockcell_core::Result<Option<SessionEvent>> {
    Ok(log
        .window(key, Some(seq.saturating_sub(1)), None, 1)?
        .pop()
        .filter(|event| event.seq == seq))
}

fn is_team_task(id: &str) -> bool {
    id.strip_prefix("team-")
        .is_some_and(|id| uuid::Uuid::parse_str(id).is_ok())
}

fn page(
    log: JsonlSessionEventLog,
    mut key: String,
    query: TrajectoryQuery,
) -> blockcell_core::Result<Option<Value>> {
    if let Some(source) = query.child {
        let Some(spawn) =
            one(&log, &key, source)?.filter(|row| row.kind == SessionEventKind::SubagentSpawn)
        else {
            return Ok(None);
        };
        let Some(task) = spawn.payload["task_id"].as_str().filter(|id| is_team_task(id)) else {
            return Ok(None);
        };
        key = blockcell_core::build_session_key("coding_member", task);
        if log.window(&key, None, None, 1)?.is_empty() {
            key = blockcell_core::build_session_key("ws", task);
        }
    }
    if let Some(seq) = query.detail {
        return Ok(one(&log, &key, seq)?.map(|event| project(event, true)));
    }
    const LIMIT: usize = 160;
    let mut events = log.window(&key, query.after, query.before, LIMIT + 1)?;
    let more = events.len() > LIMIT;
    if more {
        if query.after.is_some() {
            events.pop();
        } else {
            events.remove(0);
        }
    }
    let events: Vec<_> = events.into_iter().map(|row| project(row, false)).collect();
    Ok(Some(json!({"events":events,"more":more})))
}

pub(super) async fn handle_trajectory(
    State(state): State<GatewayState>,
    Query(query): Query<TrajectoryQuery>,
) -> axum::response::Response {
    let Ok(agent) = resolve_requested_agent_id(&state.config, query.agent.as_deref()) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    if [query.after, query.before, query.detail]
        .into_iter()
        .flatten()
        .count()
        > 1
    {
        return StatusCode::BAD_REQUEST.into_response();
    }
    let key = match session_report_key(query.session_id.as_deref(), query.chat_id.as_deref()) {
        Ok(key) => key,
        Err(response) => return response,
    };
    if key.starts_with("coding_member:") || key.strip_prefix("ws:").is_some_and(is_team_task) {
        return StatusCode::NOT_FOUND.into_response();
    }
    let log = JsonlSessionEventLog::new(state.paths.for_agent(&agent));
    match tokio::task::spawn_blocking(move || page(log, key, query)).await {
        Ok(Ok(Some(page))) => ([("cache-control", "no-store")], Json(page)).into_response(),
        Ok(Ok(None)) => StatusCode::NOT_FOUND.into_response(),
        _ => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}
