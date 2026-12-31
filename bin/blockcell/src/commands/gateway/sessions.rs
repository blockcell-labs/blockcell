use super::*;
use blockcell_core::{
    resolve_session_key_from_id, session_file_stem, session_id_from_file_stem,
    session_title_from_id,
};
use blockcell_storage::SessionStore;

#[derive(Serialize, Clone)]
struct SessionInfo {
    id: String,
    channel: String,
    chat_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    account_id: Option<String>,
    agent_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    legacy_id: Option<String>,
    name: String,
    updated_at: String,
    message_count: usize,
}

fn session_file_stems(sessions_dir: &std::path::Path) -> Vec<String> {
    std::fs::read_dir(sessions_dir)
        .ok()
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("jsonl") {
                return None;
            }
            path.file_stem()
                .and_then(|s| s.to_str())
                .map(str::to_string)
        })
        .collect()
}

// Account lengths are byte lengths, matching InboundMessage::session_key.
fn session_identity(key: &str) -> Option<(&str, Option<&str>, &str)> {
    let (channel, rest) = key.split_once(':')?;
    if let Some(account) = rest.strip_prefix("account:") {
        if let Some((length, value)) = account.split_once(':') {
            if let Ok(length) = length.parse::<usize>() {
                if let (Some(account_id), Some(chat_id)) =
                    (value.get(..length), value.get(length..))
                {
                    return Some((channel, Some(account_id), chat_id));
                }
            }
        }
    }
    Some((channel, None, rest))
}

fn compatible_legacy_id(stem: &str, key: &str, stems: &[String]) -> Option<String> {
    let previous_id = if stem.starts_with("s~") {
        key.split_once(':')?.1
    } else {
        stem.split_once('_')?.1
    };
    let resolved =
        resolve_session_key_from_id(previous_id, stems.iter().map(String::as_str)).ok()?;
    (resolved == key).then(|| previous_id.to_string())
}

fn session_resolution_error(error: blockcell_core::Error) -> axum::response::Response {
    let status = if matches!(error, blockcell_core::Error::NotFound(_)) {
        StatusCode::NOT_FOUND
    } else {
        StatusCode::BAD_REQUEST
    };
    (status, Json(serde_json::json!({"status": "error", "error": error.to_string(), "message": error.to_string()}))).into_response()
}

#[derive(Deserialize)]
pub(super) struct SessionsListQuery {
    limit: Option<usize>,
    cursor: Option<usize>,
    agent: Option<String>,
}

/// GET /v1/sessions — full opaque handles scoped by the requested Agent.
pub(super) async fn handle_sessions_list(
    State(state): State<GatewayState>,
    Query(params): Query<SessionsListQuery>,
) -> impl IntoResponse {
    let agent_id = match resolve_requested_agent_id(&state.config, params.agent.as_deref()) {
        Ok(id) => id,
        Err(err) => return Json(serde_json::json!({"error": err})),
    };
    let sessions_dir = state.paths.for_agent(&agent_id).sessions_dir();
    let result = blockcell_core::blocking::spawn_blocking(move || {
        let meta = std::fs::read_to_string(sessions_dir.join("_meta.json")).ok()
            .and_then(|text| serde_json::from_str::<serde_json::Map<String, serde_json::Value>>(&text).ok()).unwrap_or_default();
        let stems = session_file_stems(&sessions_dir);
        let mut sessions = Vec::new();
        for stem in &stems {
            let id = session_id_from_file_stem(stem);
            let Ok(key) = resolve_session_key_from_id(&id, [stem.as_str()]) else { continue };
            let Some((channel, account_id, chat_id)) = session_identity(&key) else { continue };
            if channel == "ghost" { continue }
            let path = sessions_dir.join(format!("{stem}.jsonl"));
            let updated_at = std::fs::metadata(&path).and_then(|m| m.modified())
                .map(|time| chrono::DateTime::<chrono::Utc>::from(time).to_rfc3339()).unwrap_or_default();
            let legacy_id = compatible_legacy_id(stem, &key, &stems);
            let name = meta.get(stem).or_else(|| legacy_id.as_ref().and_then(|id| meta.get(id)))
                .and_then(|value| value.get("name")).and_then(|value| value.as_str())
                .map(str::to_string).unwrap_or_else(|| session_title_from_id(chat_id));
            sessions.push(SessionInfo {
                id, channel: channel.to_string(), chat_id: chat_id.to_string(),
                account_id: account_id.map(str::to_string), agent_id: agent_id.clone(), legacy_id,
                name, updated_at, message_count: 0,
            });
        }
        sessions.sort_by(|a, b| b.updated_at.cmp(&a.updated_at).then_with(|| a.id.cmp(&b.id)));
        let total = sessions.len();
        let start = params.cursor.unwrap_or(0).min(total);
        let end = start.saturating_add(params.limit.unwrap_or(total)).min(total);
        for session in &mut sessions[start..end] {
            let Ok(key)=resolve_session_key_from_id(&session.id,stems.iter().map(String::as_str)) else {continue};
            let path=sessions_dir.join(format!("{}.jsonl",session_file_stem(&key)));
            session.message_count = SessionStore::message_count(&path).unwrap_or_default();
        }
        serde_json::json!({"sessions": sessions[start..end], "next_cursor": if end < total {Some(end)} else {None}, "total": total})
    }).await;
    match result {
        Ok(value) => Json(value),
        Err(error) => {
            Json(serde_json::json!({"error": format!("Failed to list sessions: {error}")}))
        }
    }
}

#[derive(Deserialize, Default)]
pub(super) struct SessionStatsQuery {
    agent: Option<String>,
    session_id: Option<String>,
    chat_id: Option<String>,
}

pub(super) fn session_report_key(session_id: Option<&str>, chat_id: Option<&str>) -> Result<String, axum::response::Response> {
    match (session_id, chat_id) {
        (Some(id), None) => {
            let Some(stem) = id.strip_prefix("sid~") else {
                return Err(StatusCode::BAD_REQUEST.into_response());
            };
            resolve_session_key_from_id(id, [stem]).map_err(session_resolution_error)
        }
        (None, Some(chat)) if !chat.is_empty() && !chat.starts_with("account:") => {
            Ok(blockcell_core::build_session_key("ws", chat))
        }
        _ => Err(StatusCode::BAD_REQUEST.into_response()),
    }
}

pub(super) async fn handle_session_stats(
    State(state): State<GatewayState>,
    Query(query): Query<SessionStatsQuery>,
) -> axum::response::Response {
    use blockcell_runtime_api::session_event::RequestContextTokens;
    use blockcell_storage::{
        JsonlSessionEventLog, SessionEventKind, SessionEventReader, SessionMetrics,
    };

    let Ok(agent) = resolve_requested_agent_id(&state.config, query.agent.as_deref()) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    let key = match session_report_key(query.session_id.as_deref(), query.chat_id.as_deref()) {
        Ok(key) => key,
        Err(response) => return response,
    };
    let result = tokio::task::spawn_blocking(move || -> blockcell_core::Result<_> {
        let session = session_id_from_file_stem(&session_file_stem(&key));
        let usage = blockcell_storage::token_usage::session_usage(&state.paths, &agent, &session)?;
        let events = JsonlSessionEventLog::new(state.paths.for_agent(&agent)).read(&key)?;
        let activity = (!events.is_empty()).then(|| {
            let metrics = SessionMetrics::from_events(&events);
            serde_json::json!({
                "turns": metrics.turns,
                "tool_calls": metrics.completed_tool_calls,
                "tool_errors": metrics.unsuccessful_tool_calls(),
                "compactions": metrics.compactions,
                "model_errors": metrics.model_request_errors,
            })
        });
        let request = events
            .iter()
            .rev()
            .find(|event| event.kind == SessionEventKind::ModelRequest)
            .map(|event| {
                let payload = &event.payload;
                let tokens =
                    serde_json::from_value::<RequestContextTokens>(payload["context"].clone()).ok();
                serde_json::json!({
                    "messages": payload["message_count"].as_u64(),
                    "tools": payload["tool_count"].as_u64(),
                    "system_bytes": payload["system_bytes"].as_u64(),
                    "tool_bytes": payload["tool_schema_bytes"].as_u64(),
                    "user_bytes": payload["user_bytes"].as_u64(),
                    "history_bytes": payload["history_bytes"].as_u64(),
                    "tokens": tokens,
                })
            });
        Ok(serde_json::json!({"usage": usage, "activity": activity, "request": request}))
    })
    .await;
    match result {
        Ok(Ok(stats)) => Json(stats).into_response(),
        _ => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

#[derive(Deserialize, Default)]
pub(super) struct HistoryQuery {
    agent: Option<String>,
    limit: Option<usize>,
    before: Option<usize>,
    outline: Option<bool>,
    generation: Option<u64>,
    preview: Option<bool>,
}

pub(super) async fn handle_session_get(
    State(state): State<GatewayState>,
    AxumPath(session_id): AxumPath<String>,
    Query(agent): Query<HistoryQuery>,
) -> axum::response::Response {
    get_history(state, session_id, agent, false).await
}

pub(super) async fn handle_session_outline(
    State(state): State<GatewayState>,
    AxumPath(session_id): AxumPath<String>,
    Query(agent): Query<HistoryQuery>,
) -> axum::response::Response {
    get_history(state, session_id, agent, true).await
}

async fn get_history(
    state: GatewayState,
    session_id: String,
    agent: HistoryQuery,
    outline_only: bool,
) -> axum::response::Response {
    let agent_id = match resolve_requested_agent_id(&state.config, agent.agent.as_deref()) {
        Ok(id) => id,
        Err(error) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(serde_json::json!({"error": error})),
            )
                .into_response()
        }
    };
    let paths = state.paths.for_agent(&agent_id);
    blockcell_core::blocking::spawn_blocking(move || {
        let stems = session_file_stems(&paths.sessions_dir());
        let key = match resolve_session_key_from_id(&session_id, stems.iter().map(String::as_str)) {
            Ok(key) => key,
            Err(error) => return session_resolution_error(error),
        };
        session_history(
            SessionStore::new(paths),
            &key,
            &agent_id,
            agent,
            outline_only,
        )
    })
    .await
    .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

fn session_history(
    store: SessionStore,
    key: &str,
    agent_id: &str,
    agent: HistoryQuery,
    outline_only: bool,
) -> axum::response::Response {
    let preview = if !outline_only
        && agent.limit.is_some()
        && agent.preview == Some(true)
        && agent.before.is_none()
    {
        store
            .history_preview(key, agent.limit.unwrap_or(30))
            .ok()
            .flatten()
    } else {
        None
    };
    let provisional = preview.is_some();
    let result = if let Some(page) = preview {
        Ok(page)
    } else if outline_only {
        store.history_outline(key, agent.before, agent.limit.unwrap_or(200))
    } else if let Some(limit) = agent.limit {
        store.history_page(
            key,
            agent.before,
            limit,
            agent.before.is_none() && agent.outline.unwrap_or(true),
        )
    } else {
        store
            .load_snapshot(key)
            .map(|(mut messages, mut metadata)| {
                blockcell_runtime_api::session::materialize_pending_reply(
                    &mut messages,
                    &mut metadata,
                );
                let turns = messages
                    .iter()
                    .enumerate()
                    .filter_map(|(pos, row)| (pos == 0 || row.role == "user").then_some(pos as u64))
                    .collect::<Vec<_>>();
                blockcell_storage::session::SessionPage {
                    total: turns.len() as u64,
                    turns,
                    messages,
                    metadata,
                    start: 0,
                    offset: 0,
                    index: Vec::new(),
                    generation: 0,
                }
            })
    };
    match result {
        Ok(page)
            if agent
                .generation
                .is_some_and(|generation| generation != page.generation) =>
        {
            (
                StatusCode::CONFLICT,
                Json(serde_json::json!({"error":"会话历史已更新，请重新打开会话"})),
            )
                .into_response()
        }
        Ok(page) if page.total > 0 => {
            let annotations = page.metadata.get("message_annotations");
            let messages: Vec<_> = page.messages
                .iter()
                .map(|message| {
                    let annotation = message.id.as_deref().and_then(|id| annotations?.get(id));
                    serde_json::json!({
                        "id": message.id,
                        "role": message.role, "content": message.content, "tool_calls": message.tool_calls,
                        "tool_call_id": message.tool_call_id, "reasoning_content": message.reasoning_content,
                        "media": annotation.and_then(|entry| entry.get("media")),
                        "execution_mode": annotation.and_then(|entry| entry.get("execution_mode")),
                        "outcome": annotation.and_then(|entry| entry.get("outcome")),
                        "collaboration_task": annotation.and_then(|entry| entry.get("collaboration_task")),
                    })
                })
                .collect();
            let (channel, account_id, chat_id) =
                session_identity(key).expect("resolver returns a complete session key");
            Json(serde_json::json!({
                "session_id": session_id_from_file_stem(&session_file_stem(key)),
                "channel": channel, "account_id": account_id, "chat_id": chat_id, "agent_id": agent_id,
                "messages": messages,
                "start": page.start, "offset":page.offset, "turns":page.turns, "index":page.index,
                "total":page.total,"generation":page.generation.to_string(),"provisional":provisional,
            })).into_response()
        }
        Ok(_) => (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({"error": "Session not found or empty"})),
        )
            .into_response(),
        Err(error) => (
            match &error {
                blockcell_core::Error::Io(err) if err.kind() == std::io::ErrorKind::NotFound => {
                    StatusCode::NOT_FOUND
                }
                blockcell_core::Error::Io(err)
                    if err.kind() == std::io::ErrorKind::FileTooLarge =>
                {
                    StatusCode::PAYLOAD_TOO_LARGE
                }
                _ => StatusCode::INTERNAL_SERVER_ERROR,
            },
            Json(serde_json::json!({"error":format!("Cannot read session: {error}")})),
        )
            .into_response(),
    }
}

/// DELETE /v1/sessions/:id — clear only the resolved current stem.
pub(super) async fn handle_session_delete(
    State(state): State<GatewayState>,
    AxumPath(session_id): AxumPath<String>,
    Query(agent): Query<AgentScopedQuery>,
) -> axum::response::Response {
    let agent_id = match resolve_requested_agent_id(&state.config, agent.agent.as_deref()) {
        Ok(id) => id,
        Err(error) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(serde_json::json!({"status": "error", "message": error})),
            )
                .into_response()
        }
    };
    let paths = state.paths.for_agent(&agent_id);
    let stems = session_file_stems(&paths.sessions_dir());
    let key = match resolve_session_key_from_id(&session_id, stems.iter().map(String::as_str)) {
        Ok(key) => key,
        Err(error) => return session_resolution_error(error),
    };
    let session_id = session_id_from_file_stem(&session_file_stem(&key));
    let changed = web_runs::change(&agent_id, key.strip_prefix("ws:").unwrap_or(""), "deleted");
    let result = blockcell_core::blocking::spawn_blocking(move || {
        match SessionStore::new(paths).clear(&key) {
            Ok(deleted) => serde_json::json!({"status": if deleted {"deleted"} else {"not_found"}, "session_id": session_id}),
            Err(error) => serde_json::json!({"status": "error", "message": error.to_string(), "session_id": session_id}),
        }
    }).await;
    if result
        .as_ref()
        .is_ok_and(|value| value["status"] == "deleted")
    {
        let _ = state.ws_broadcast.send(changed);
    }
    match result {
        Ok(value) => Json(value).into_response(),
        Err(error) => Json(serde_json::json!({"status": "error", "message": error.to_string()}))
            .into_response(),
    }
}

#[derive(Deserialize)]
pub(super) struct RenameRequest {
    name: String,
}

/// PUT /v1/sessions/:id/rename — metadata uses the full canonical stem only.
pub(super) async fn handle_session_rename(
    State(state): State<GatewayState>,
    AxumPath(session_id): AxumPath<String>,
    Query(agent): Query<AgentScopedQuery>,
    Json(req): Json<RenameRequest>,
) -> axum::response::Response {
    let agent_id = match resolve_requested_agent_id(&state.config, agent.agent.as_deref()) {
        Ok(id) => id,
        Err(error) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(serde_json::json!({"status": "error", "message": error})),
            )
                .into_response()
        }
    };
    let paths = state.paths.for_agent(&agent_id);
    let stems = session_file_stems(&paths.sessions_dir());
    let key = match resolve_session_key_from_id(&session_id, stems.iter().map(String::as_str)) {
        Ok(key) => key,
        Err(error) => return session_resolution_error(error),
    };
    let stem = session_file_stem(&key);
    let session_id = session_id_from_file_stem(&stem);
    let meta_path = paths.sessions_dir().join("_meta.json");
    let changed = web_runs::change(&agent_id, key.strip_prefix("ws:").unwrap_or(""), "renamed");
    let result = blockcell_core::blocking::spawn_blocking(move || {
        let mut meta = std::fs::read_to_string(&meta_path)
            .ok()
            .and_then(|text| {
                serde_json::from_str::<serde_json::Map<String, serde_json::Value>>(&text).ok()
            })
            .unwrap_or_default();
        meta.insert(stem, serde_json::json!({"name": req.name}));
        match std::fs::write(
            meta_path,
            serde_json::to_vec_pretty(&meta).unwrap_or_default(),
        ) {
            Ok(()) => {
                serde_json::json!({"status": "ok", "session_id": session_id, "name": req.name})
            }
            Err(error) => serde_json::json!({"status": "error", "message": error.to_string()}),
        }
    })
    .await;
    if result.as_ref().is_ok_and(|value| value["status"] == "ok") {
        let _ = state.ws_broadcast.send(changed);
    }
    match result {
        Ok(value) => Json(value).into_response(),
        Err(error) => Json(serde_json::json!({"status": "error", "message": error.to_string()}))
            .into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::to_bytes;
    use blockcell_core::types::ChatMessage;

    struct SessionFixture {
        state: GatewayState,
        directory: std::path::PathBuf,
    }

    impl SessionFixture {
        fn new() -> Self {
            let directory = std::env::temp_dir()
                .join(format!("blockcell-session-api-{}", uuid::Uuid::new_v4()));
            let paths = Paths::with_base(directory.clone());
            let config = Config::default();
            let (inbound_tx, _) = mpsc::channel(4);
            let (ws_broadcast, _) = broadcast::channel(4);
            let channel_manager = Arc::new(blockcell_channels::ChannelManager::assemble(
                config.clone(),
                paths.clone(),
                inbound_tx.clone(),
                &[],
            ));
            let evolution_service = Arc::new(Mutex::new(EvolutionService::new(
                paths.skills_dir(),
                EvolutionServiceConfig::default(),
            )));
            let state = GatewayState {
                web_projects: Default::default(),
                chat_pools: Default::default(),
                needs_model_setup: false,
                inbound_tx,
                task_manager: TaskManager::new(),
                config,
                config_write_lock: Arc::new(Mutex::new(())),
                paths,
                api_token: None,
                ws_broadcast,
                pending_confirms: Default::default(),
                pending_channel_confirms: Arc::new(Mutex::new(HashMap::new())),
                memory_store: None,
                memory_stores: Arc::new(HashMap::new()),
                cron_services: Arc::new(HashMap::new()),
                tool_registry: Arc::new(ToolRegistry::with_defaults()),
                evaluation: test_evaluation(),
                command_tools: Default::default(),
                web_password: "test".into(),
                login_rate_limiter: Arc::new(Mutex::new(LoginRateLimiter::default())),
                web_access: Default::default(),
                channel_manager,
                evolution_service,
                response_caches: Arc::new(RwLock::new(HashMap::new())),
            };
            Self { state, directory }
        }
    }

    impl Drop for SessionFixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.directory);
        }
    }

    async fn json(response: impl IntoResponse) -> (StatusCode, serde_json::Value) {
        let response = response.into_response();
        let status = response.status();
        let body = to_bytes(response.into_body(), 1024 * 1024).await.unwrap();
        (status, serde_json::from_slice(&body).unwrap())
    }

    async fn list(state: &GatewayState) -> serde_json::Value {
        json(
            handle_sessions_list(
                State(state.clone()),
                Query(SessionsListQuery {
                    limit: None,
                    cursor: None,
                    agent: None,
                }),
            )
            .await,
        )
        .await
        .1
    }

    #[tokio::test]
    async fn session_stats_match_live_and_archived_handles_without_exposing_content() {
        use blockcell_storage::{
            JsonlSessionEventLog, NewSessionEvent, SessionEventKind, SessionEventWriter,
        };
        let fixture = SessionFixture::new();
        let state = &fixture.state;
        let key = "ws:a_b";
        let id = session_id_from_file_stem(&session_file_stem(key));
        let mut record = blockcell_core::token_usage::Record::begin("default", "test", "demo");
        record.session = blockcell_core::token_usage::web_session(key);
        record.tokens.total = Some(42);
        blockcell_storage::token_usage::append(&state.paths, &record).unwrap();
        let log = JsonlSessionEventLog::new(state.paths.clone());
        for kind in [
            SessionEventKind::TurnStart,
            SessionEventKind::ModelRequest,
            SessionEventKind::ToolResult,
        ] {
            log.append(key, NewSessionEvent {
                turn_id: None, step: None, kind,
                payload: serde_json::json!({"system_bytes":88,"content":"private-text","outcome":"succeeded"}),
            }).unwrap();
        }
        let fetch = |session_id, chat_id| {
            handle_session_stats(
                State(state.clone()),
                Query(SessionStatsQuery {
                    agent: None,
                    session_id,
                    chat_id,
                }),
            )
        };
        let (status, live) = json(fetch(None, Some("a_b".into())).await).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(live, json(fetch(Some(id), None).await).await.1);
        assert_eq!(live["usage"]["total"], 42);
        assert_eq!(live["activity"]["turns"], 1);
        assert_eq!(live["activity"]["tool_calls"], 1);
        assert_eq!(live["request"]["system_bytes"], 88);
        assert!(live["request"]["tokens"].is_null());
        assert!(!live.to_string().contains("private-text"));
        let other = json(fetch(None, Some("a:b".into())).await).await.1;
        assert!(other["activity"].is_null());
        assert_eq!(other["usage"]["calls"], 0);
        assert_eq!(fetch(None, None).await.status(), StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn trajectory_limits_payloads_and_checks_child_ownership() {
        use blockcell_storage::{JsonlSessionEventLog, NewSessionEvent, SessionEventKind, SessionEventWriter};
        let fixture = SessionFixture::new();
        let log = JsonlSessionEventLog::new(fixture.state.paths.clone());
        let child = format!("team-{}", uuid::Uuid::new_v4());
        let append = |key: &str, kind, payload| log.append(key, NewSessionEvent {
            turn_id: Some("turn-one".into()), step: Some(1), kind, payload,
        }).unwrap();
        append("ws:one", SessionEventKind::ToolCall, serde_json::json!({"tool":"shell", "arguments":{"password":"secret-one","command":"echo hello --token secret-two"}}));
        append("ws:one", SessionEventKind::SubagentSpawn, serde_json::json!({"task_id":child}));
        append(&format!("coding_member:{child}"), SessionEventKind::ModelResponse, serde_json::json!({"content":"private-answer","reasoning_content":"never-show","usage":{"input_tokens":72}}));
        let get = |chat: &str, detail, child| handle_trajectory(State(fixture.state.clone()), Query(TrajectoryQuery {
            chat_id: Some(chat.into()), detail, child, ..Default::default()
        }));
        let (status, page) = json(get("one", None, None).await).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(page["events"].as_array().unwrap().len(), 2);
        assert!(!page.to_string().contains("echo hello"));
        let detail = json(get("one", Some(1), None).await).await.1;
        assert!(detail.to_string().contains("echo hello"));
        assert!(!detail.to_string().contains("secret-"));
        assert_eq!(get("two", None, Some(2)).await.status(), StatusCode::NOT_FOUND);
        assert_eq!(get("one", None, Some(1)).await.status(), StatusCode::NOT_FOUND);
        assert_eq!(get(&child, None, None).await.status(), StatusCode::NOT_FOUND);
        assert_eq!(get("team-notes", None, None).await.status(), StatusCode::OK);
        let page = json(get("one", None, Some(2)).await).await.1;
        assert_eq!(page["events"][0]["payload"]["usage"]["input_tokens"],72);
        assert!(!page.to_string().contains("private-answer"));
        let detail = json(get("one", Some(1), Some(2)).await).await.1;
        assert!(detail.to_string().contains("private-answer"));
        assert!(!detail.to_string().contains("never-show"));
    }

    #[tokio::test]
    async fn ghost_activity_counts_only_messages_between_checkpoints() {
        let fixture = SessionFixture::new();
        let state = &fixture.state;
        let directory = state.paths.sessions_dir();
        std::fs::create_dir_all(&directory).unwrap();
        let path = directory.join("ghost_20261218_120000.jsonl");
        std::fs::write(
            path,
            concat!(
                "{\"_type\":\"metadata\"}\n",
                "{\"role\":\"user\",\"content\":\"check\"}\n",
                "{\"_type\":\"metadata\"}\n",
                "{\"role\":\"assistant\",\"content\":\"ok\"}\n",
            ),
        )
        .unwrap();
        let (_, body) =
            json(handle_ghost_activity(State(state.clone()), Query(Default::default())).await)
                .await;
        let activity = &body["activities"][0];
        assert_eq!(activity["message_count"], 2);
        assert_eq!(activity["routine_prompt"], "check");
        assert_eq!(activity["summary"], "ok");
    }

    #[tokio::test]
    async fn history_pages_preserve_turns_and_omit_old_bodies() {
        let fixture = SessionFixture::new();
        let state = &fixture.state;
        let store = SessionStore::new(state.paths.clone());
        let rows = [
            ChatMessage::user("旧".repeat(135).as_str()),
            ChatMessage::assistant("old reply"),
            ChatMessage::user("new"),
            ChatMessage::assistant("latest"),
        ];
        store.save("ws:paged", &rows).unwrap();
        let sessions = list(state).await;
        let id = sessions["sessions"][0]["id"].as_str().unwrap();
        for before in [None, Some(1)] {
            let (status, page) = json(
                handle_session_get(
                    State(state.clone()),
                    AxumPath(id.into()),
                    Query(HistoryQuery {
                        agent: None,
                        limit: Some(1),
                        before,
                        ..Default::default()
                    }),
                )
                .await,
            )
            .await;
            assert_eq!(status, StatusCode::OK);
            assert_eq!(page["messages"].as_array().unwrap().len(), 2);
            if before.is_none() {
                assert_eq!(page["offset"], 2);
                assert_eq!(page["index"][0]["question"], "旧".repeat(120));
                assert!(!page.to_string().contains("old reply"));
            } else {
                assert_eq!(page["messages"][0]["id"], rows[0].id.as_deref().unwrap());
                assert_eq!(page["messages"][1]["content"], "old reply");
            }
        }
    }

    #[tokio::test]
    async fn outline_paging_rejects_replaced_history() {
        let fixture = SessionFixture::new();
        let state = &fixture.state;
        let store = SessionStore::new(state.paths.clone());
        let key = "ws:outline";
        store
            .save(
                key,
                &[ChatMessage::user("first"), ChatMessage::user("last")],
            )
            .unwrap();
        let id = session_id_from_file_stem(&session_file_stem(key));
        let fetch = |before, generation| {
            handle_session_outline(
                State(state.clone()),
                AxumPath(id.clone()),
                Query(HistoryQuery {
                    limit: Some(1),
                    before,
                    generation,
                    ..Default::default()
                }),
            )
        };
        let (status, page) = json(fetch(None, None).await).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(page["index"][0]["question"], "last");
        assert_eq!(page["messages"], serde_json::json!([]));
        let generation = Some(page["generation"].as_str().unwrap().parse().unwrap());
        let (_, prior) = json(fetch(Some(1), generation).await).await;
        assert_eq!(prior["index"][0]["question"], "first");
        store
            .save(key, &[ChatMessage::user("replacement")])
            .unwrap();
        assert_eq!(
            fetch(Some(1), generation).await.status(),
            StatusCode::CONFLICT
        );
    }

    #[tokio::test]
    async fn pending_reply_is_projected_without_rewriting_history() {
        let fixture = SessionFixture::new();
        let state = &fixture.state;
        let store = SessionStore::new(state.paths.clone());
        let user = ChatMessage::user("first question");
        let metadata = serde_json::json!({"pending_reply": {
            "turn_id": "first", "after_id": user.id, "text": "partial"
        }});
        store
            .save_with_metadata("ws:pending", &[user], &metadata)
            .unwrap();
        let sessions = list(state).await;
        let id = sessions["sessions"][0]["id"].as_str().unwrap();
        let (status, detail) = json(
            handle_session_get(
                State(state.clone()),
                AxumPath(id.into()),
                Query(HistoryQuery::default()),
            )
            .await,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(detail["messages"][0]["content"], "first question");
        assert_eq!(detail["messages"][1]["content"], "partial");
        assert_eq!(detail["messages"][1]["outcome"], "incomplete");
        assert_eq!(store.load("ws:pending").unwrap().len(), 1);
        assert_eq!(store.load_metadata("ws:pending").unwrap(), metadata);
    }

    #[tokio::test]
    async fn session_list_handles_retain_channel_and_account_identity() {
        let fixture = SessionFixture::new();
        let state = &fixture.state;
        let store = SessionStore::new(state.paths.clone());
        let mut origins = Vec::new();
        for (channel, account) in [
            ("ws", None),
            ("telegram", None),
            ("telegram", Some("work")),
            ("telegram", Some("企业")),
        ] {
            let mut message = InboundMessage::cli("seed");
            message.channel = channel.to_string();
            message.account_id = account.map(str::to_string);
            message.chat_id = "a_b".to_string();
            let key = message.session_key();
            store.save(&key, &[ChatMessage::user(&key)]).unwrap();
            origins.push((channel, account, key));
        }
        let listed = list(state).await;
        let sessions = listed["sessions"].as_array().unwrap();
        let ids: std::collections::HashSet<_> =
            sessions.iter().map(|s| s["id"].as_str().unwrap()).collect();
        assert_eq!(ids.len(), origins.len());
        for (channel, account, key) in origins {
            let session = sessions
                .iter()
                .find(|s| s["channel"] == channel && s["account_id"].as_str() == account)
                .unwrap();
            assert_eq!(session["chat_id"], "a_b");
            assert_eq!(session["agent_id"], "default");
            let (status, history) = json(
                handle_session_get(
                    State(state.clone()),
                    AxumPath(session["id"].as_str().unwrap().to_string()),
                    Query(HistoryQuery::default()),
                )
                .await,
            )
            .await;
            assert_eq!(status, StatusCode::OK);
            assert_eq!(history["messages"][0]["content"], key);
        }
        assert!(handle_session_get(
            State(state.clone()),
            AxumPath("a_b".to_string()),
            Query(HistoryQuery::default())
        )
        .await
        .status()
        .is_client_error());
    }

    #[tokio::test]
    async fn session_handles_isolate_history_rename_and_delete_in_both_creation_orders() {
        for reverse in [false, true] {
            let fixture = SessionFixture::new();
            let state = &fixture.state;
            let store = SessionStore::new(state.paths.clone());
            let mut keys = ["ws:a:b", "ws:a_b"];
            if reverse {
                keys.reverse();
            }
            for key in keys {
                store.save(key, &[ChatMessage::user(key)]).unwrap();
            }
            let a_path = state.paths.session_file("ws:a:b");
            let a_history = std::fs::read(&a_path).unwrap();
            let a_events = state.paths.session_events_file("ws:a:b");
            std::fs::create_dir_all(a_events.parent().unwrap()).unwrap();
            std::fs::write(&a_events, "events sentinel").unwrap();
            let a_marker = a_path.with_extension("dream_counted");
            std::fs::write(&a_marker, "marker sentinel").unwrap();

            let sessions = list(state).await["sessions"].as_array().unwrap().clone();
            assert_eq!(sessions.len(), 2);
            assert_ne!(
                sessions[0]["id"], sessions[1]["id"],
                "list IDs must preserve literal separators"
            );
            let a_id = sessions.iter().find(|s| s["chat_id"] == "a:b").unwrap()["id"]
                .as_str()
                .unwrap()
                .to_string();
            let b_id = sessions.iter().find(|s| s["chat_id"] == "a_b").unwrap()["id"]
                .as_str()
                .unwrap()
                .to_string();
            for (id, key) in [(&a_id, "ws:a:b"), (&b_id, "ws:a_b")] {
                let (status, body) = json(
                    handle_session_get(
                        State(state.clone()),
                        AxumPath(id.clone()),
                        Query(HistoryQuery::default()),
                    )
                    .await,
                )
                .await;
                assert_eq!(status, StatusCode::OK);
                assert_eq!(body["messages"][0]["content"], key);
            }

            for operation in ["get", "rename", "delete"] {
                let response = match operation {
                    "get" => handle_session_get(
                        State(state.clone()),
                        AxumPath("a_b".into()),
                        Query(HistoryQuery::default()),
                    )
                    .await
                    .into_response(),
                    "rename" => handle_session_rename(
                        State(state.clone()),
                        AxumPath("a_b".into()),
                        Query(AgentScopedQuery { agent: None }),
                        Json(RenameRequest {
                            name: "wrong".into(),
                        }),
                    )
                    .await
                    .into_response(),
                    _ => handle_session_delete(
                        State(state.clone()),
                        AxumPath("a_b".into()),
                        Query(AgentScopedQuery { agent: None }),
                    )
                    .await
                    .into_response(),
                };
                assert!(
                    response.status().is_client_error(),
                    "ambiguous legacy {operation} must fail"
                );
            }

            let (_, rename) = json(
                handle_session_rename(
                    State(state.clone()),
                    AxumPath(b_id.clone()),
                    Query(AgentScopedQuery { agent: None }),
                    Json(RenameRequest {
                        name: "B renamed".into(),
                    }),
                )
                .await,
            )
            .await;
            assert_eq!(rename["status"], "ok");
            let renamed = list(state).await;
            let renamed = renamed["sessions"].as_array().unwrap();
            assert_eq!(
                renamed.iter().find(|s| s["id"] == b_id).unwrap()["name"],
                "B renamed"
            );
            assert_ne!(
                renamed.iter().find(|s| s["id"] == a_id).unwrap()["name"],
                "B renamed"
            );

            let (_, deleted) = json(
                handle_session_delete(
                    State(state.clone()),
                    AxumPath(b_id),
                    Query(AgentScopedQuery { agent: None }),
                )
                .await,
            )
            .await;
            assert_eq!(deleted["status"], "deleted");
            assert_eq!(std::fs::read(&a_path).unwrap(), a_history);
            assert_eq!(
                std::fs::read_to_string(&a_events).unwrap(),
                "events sentinel"
            );
            assert_eq!(
                std::fs::read_to_string(&a_marker).unwrap(),
                "marker sentinel"
            );
            assert!(store.load("ws:a_b").unwrap().is_empty());
            assert_eq!(store.load("ws:a:b").unwrap()[0].content, "ws:a:b");
        }
    }
}
