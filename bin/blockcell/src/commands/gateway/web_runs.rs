use super::{GatewayState, InboundMessage, PendingWsConfirmScope};
use axum::{
    extract::{Query, State},
    http::header,
    response::IntoResponse,
    Json,
};
use blockcell_core::message_receipt::{
    cancel_message_receipt_with_ack, register_message_receipt, MESSAGE_RECEIPT_ID,
};
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::path::Path;
use std::sync::OnceLock;
use std::{
    collections::HashMap,
    sync::{Arc, Weak},
};
use tokio::sync::{broadcast, Mutex, OwnedMutexGuard};

type Scope = (String, String);
type Gates = HashMap<Scope, Weak<Mutex<()>>>;

fn gate(agent: &str, chat: &str) -> Arc<Mutex<()>> {
    static GATES: std::sync::LazyLock<std::sync::Mutex<Gates>> =
        std::sync::LazyLock::new(Default::default);
    let mut gates = GATES.lock().unwrap_or_else(|error| error.into_inner());
    gates.retain(|_, entry| entry.strong_count() > 0);
    let slot = gates.entry((agent.into(), chat.into())).or_default();
    let lock = slot.upgrade().unwrap_or_default();
    *slot = Arc::downgrade(&lock);
    lock
}

#[derive(Default, serde::Serialize)]
struct Snapshot {
    owner: String,
    turn: String,
    question: String,
    seq: u64,
    stage: String,
    answer: String,
    steps: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    coding_team: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    plan: Option<Vec<Value>>,
    media: Vec<String>,
}

impl Snapshot {
    fn id(&self) -> Option<String> {
        if !self.turn.is_empty() {
            return Some(format!("desktop:{}", self.turn));
        }
        self.owner.strip_prefix("web2:").map(str::to_owned)
    }

    fn apply(&mut self, event: &mut Value) {
        let tool = event["tool"].as_str().unwrap_or("工具");
        match event["type"].as_str().unwrap_or_default() {
            "token" => {
                let delta = event["delta"].as_str().unwrap_or_default();
                if self.answer.len() + delta.len() <= 1024 * 1024 {
                    self.answer.push_str(delta);
                }
                self.stage = "正在回复".into();
            }
            "stream_reset" => self.answer.clear(),
            "thinking" => self.stage = "正在思考".into(),
            "agent_stage" => self.stage = event["stage"].as_str().unwrap_or_default().into(),
            "coding_team" => self.coding_team = Some(event["coding_team"].clone()),
            "tool_call_start" => {
                if self.steps.len() < 256 {
                    self.steps.push(tool.into());
                }
                self.stage = if tool == "camera_capture" {
                    "正在使用摄像头".into()
                } else {
                    format!("正在使用 {tool}")
                };
            }
            "tool_call_result" => {
                if tool == "update_plan" && event["outcome"] == "succeeded" && event["is_error"] != true {
                    if let Some(steps) = event["result"]["steps"].as_array().filter(|steps| steps.len() <= 64) {
                        self.plan = Some(steps.iter().map(|row| json!({
                            "step":row["step"].as_str().unwrap_or_default().chars().take(180).collect::<String>(),
                            "status":row["status"],
                        })).collect());
                    }
                }
                self.stage = if event["is_error"] == true {
                    "工具调用失败，正在整理回复"
                } else {
                    "正在整理结果"
                }
                .into()
            }
            "message_done" => {
                self.stage = "正在同步结果".into();
                if let Some(content) = event["content"]
                    .as_str()
                    .filter(|text| !text.is_empty() && text.len() <= 1024 * 1024)
                {
                    self.answer = content.to_owned();
                }
                self.media = serde_json::from_value(event["media"].clone()).unwrap_or_default();
            }
            _ => return,
        }
        self.seq += 1;
        event["seq"] = json!(self.seq);
    }
}

#[derive(Default)]
pub(super) struct Streams {
    live: Arc<std::sync::RwLock<HashMap<Scope, Snapshot>>>,
    pub(super) output: Option<broadcast::Sender<String>>,
}

impl Streams {
    pub(super) fn start(&mut self, mut input: broadcast::Receiver<String>) {
        let (output, _) = broadcast::channel(1000);
        self.output = Some(output.clone());
        let live = self.live.clone();
        tokio::spawn(async move {
            loop {
                let raw = match input.recv().await {
                    Ok(raw) => raw,
                    Err(broadcast::error::RecvError::Lagged(_)) => {
                        live.write().unwrap().clear();
                        continue;
                    }
                    Err(_) => break,
                };
                let Ok(mut event) = serde_json::from_str::<Value>(&raw) else {
                    continue;
                };
                if event["channel"] != "ws" {
                    let _ = output.send(raw);
                    continue;
                }
                let key = (
                    event["agent_id"].as_str().unwrap_or("default").to_owned(),
                    event["chat_id"].as_str().unwrap_or_default().to_owned(),
                );
                let mut turns = live.write().unwrap();
                if matches!(
                    event["type"].as_str(),
                    Some("turn_begin" | "turn_end" | "web_status" | "session_renamed")
                ) {
                    let reason = match event["type"].as_str() {
                        Some("turn_begin") => "started",
                        Some("session_renamed") => "renamed",
                        _ => "finished",
                    };
                    let _ = output.send(
                        json!({"type":"conversation_changed","agent_id":key.0,"chat_id":key.1,
                        "reason":reason,"ws_connection_id":event["ws_connection_id"]})
                        .to_string(),
                    );
                }
                if event["type"] == "turn_begin" {
                    turns.insert(
                        key,
                        Snapshot {
                            owner: event["ws_connection_id"]
                                .as_str()
                                .unwrap_or_default()
                                .into(),
                            turn: event["desktop_run"].as_str().unwrap_or_default().into(),
                            question: event["question"].as_str().unwrap_or_default().into(),
                            ..Default::default()
                        },
                    );
                    continue;
                }
                if event["type"] == "turn_end" || event["type"] == "web_status" {
                    if turns
                        .get(&key)
                        .is_some_and(|state| event["ws_connection_id"] == state.owner)
                    {
                        turns.remove(&key);
                    }
                    if event["type"] == "turn_end" {
                        continue;
                    }
                } else if let Some(state) = turns
                    .get_mut(&key)
                    .filter(|_| event["background_delivery"] != true)
                {
                    if event["ws_connection_id"].is_null() {
                        event["ws_connection_id"] = json!(state.owner);
                    }
                    if event["ws_connection_id"] == state.owner {
                        if !state.turn.is_empty() {
                            event["desktop_run"] = json!(state.turn);
                        }
                        if let Some(id) = state.owner.strip_prefix("web2:") {
                            event["web_run"] = json!(id);
                        }
                        if !state.turn.is_empty() || state.owner.starts_with("web2:") {
                            state.apply(&mut event);
                        }
                    }
                }
                drop(turns);
                let _ = output.send(event.to_string());
            }
        });
    }

    pub(super) fn snapshot(&self, reply: &mut Value) {
        let key = (
            reply["agent_id"].as_str().unwrap_or_default().into(),
            reply["chat_id"].as_str().unwrap_or_default().into(),
        );
        if let Some(state) = self.live.read().unwrap().get(&key) {
            if reply["ws_connection_id"] == state.owner {
                reply["snapshot"] = json!(state);
            }
        }
    }
}

pub(super) fn change(agent: &str, chat: &str, reason: &str) -> String {
    json!({"type":"conversation_changed","agent_id":agent,"chat_id":chat,"reason":reason})
        .to_string()
}

async fn shared(state: &GatewayState, key: &Scope, remote: bool) -> bool {
    if !remote {
        return true;
    }
    let path = state.paths.base.join("web_runs.sqlite");
    let catalog = state.web_projects.clone();
    let (agent, chat) = key.clone();
    blockcell_core::blocking::spawn_blocking(move || -> rusqlite::Result<bool> {
        let db = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        let project: Option<String> = db
            .query_row(
                "SELECT project FROM web_bindings WHERE agent=?1 AND chat=?2",
                [&agent, &chat],
                |row| row.get(0),
            )
            .optional()?;
        Ok(project.is_none_or(|id| {
            catalog
                .snapshot()
                .get(&agent)
                .is_some_and(|entries| entries.iter().any(|(_, item)| item.id() == id))
        }))
    })
    .await
    .is_ok_and(|result| matches!(result, Ok(true)))
}

pub(super) fn may_decide(prompt: &Value, remote: bool) -> bool {
    !remote
        || (matches!(
            prompt["tool_name"].as_str(),
            Some("data_process" | "read_file" | "list_dir" | "edit_file" | "write_file")
        ) && !matches!(
            prompt["description"]["sandbox_policy"].as_str(),
            Some("full_access" | "full-access")
        ) && prompt["description"]["path_confirmation"] != true)
}

pub(super) async fn observe(
    state: &GatewayState,
    key: &Scope,
    remote: bool,
    connection: &str,
) -> Value {
    let mut reply =
        json!({"type":"conversation_snapshot","agent_id":key.0,"chat_id":key.1,"run":null});
    let id = {
        let confirmations = state.pending_confirms.lock().await;
        let live = confirmations.streams.live.read().unwrap();
        live.get(key)
            .filter(|run| run.owner != connection)
            .and_then(Snapshot::id)
    };
    let Some(id) = id else { return reply };
    if !shared(state, key, remote).await {
        return reply;
    }
    let confirmations = state.pending_confirms.lock().await;
    let live = confirmations.streams.live.read().unwrap();
    let Some(run) = live.get(key).filter(|run| run.id().as_ref() == Some(&id)) else {
        return reply;
    };
    let mut approvals = Vec::new();
    let mut local_only = false;
    for (request, item) in &confirmations.pending {
        if item.response_tx.is_closed()
            || item.scope.agent_id != key.0
            || item.scope.chat_id != key.1
            || item.scope.ws_connection_id.as_ref() != Some(&run.owner)
        {
            continue;
        }
        let prompt = &item.prompt;
        if may_decide(prompt, remote) {
            approvals.push(json!({"request_id":request,"tool_name":prompt["tool_name"],"description":prompt["description"],"paths":prompt["paths"]}));
        } else {
            local_only = true;
        }
    }
    reply["run"] = json!({"id":id,"seq":run.seq,"question":run.question,"answer":run.answer,"steps":run.steps,
        "coding_team":run.coding_team,"stage":run.stage,"approvals":approvals,"local_only":local_only});
    reply
}

pub(super) async fn control(
    state: &GatewayState,
    key: &Scope,
    remote: bool,
    frame: &Value,
) -> bool {
    if !shared(state, key, remote).await {
        return false;
    }
    let mut confirmations = state.pending_confirms.lock().await;
    let (id, owner) = {
        let live = confirmations.streams.live.read().unwrap();
        let Some(run) = live.get(key) else {
            return false;
        };
        let Some(id) = run.id() else { return false };
        if frame["run_id"] != id {
            return false;
        }
        (id, run.owner.clone())
    };
    let Some((receipt, _)) = confirmations.web_receipts.get(&id) else {
        return false;
    };
    let approved = match frame["action"].as_str() {
        Some("stop") => {
            let stopped = cancel_message_receipt_with_ack(receipt).is_some();
            if stopped {
                confirmations.web_receipts.remove(&id);
            }
            return stopped;
        }
        Some("allow") => true,
        Some("deny") => false,
        _ => return false,
    };
    let Some(request) = frame["request_id"].as_str() else {
        return false;
    };
    let scope = PendingWsConfirmScope {
        agent_id: key.0.clone(),
        chat_id: key.1.clone(),
        ws_connection_id: Some(owner.clone()),
    };
    if !confirmations
        .pending
        .get(request)
        .is_some_and(|item| item.scope == scope && may_decide(&item.prompt, remote))
    {
        return false;
    }
    let sent = confirmations
        .pending
        .remove(request)
        .is_some_and(|item| item.response_tx.send(approved).is_ok());
    let _ = state.ws_broadcast.send(
        json!({"type":"confirm_expired","channel":"ws","agent_id":key.0,"chat_id":key.1,
        "ws_connection_id":owner,"request_id":request,"approved":approved})
        .to_string(),
    );
    sent
}

pub(super) async fn desktop(
    state: &GatewayState,
    mut message: InboundMessage,
    agent: &str,
    turn: Option<&str>,
) -> Result<(), &'static str> {
    let chat = &message.chat_id;
    let guard = tokio::time::timeout(
        std::time::Duration::from_millis(250),
        gate(agent, chat).lock_owned(),
    )
    .await
    .map_err(|_| "会话正在其他设备执行，请等待完成后再发送")?;
    let permit = state
        .inbound_tx
        .try_reserve()
        .map_err(|_| "任务队列已满，请稍后重试")?;
    let turn = turn.filter(|id| id.len() == 32 && id.bytes().all(|byte| byte.is_ascii_hexdigit()));
    let id = turn.map(|id| format!("desktop:{id}"));
    super::web_projects::check_desktop(
        state,
        agent,
        chat,
        message.metadata["project_ticket"].as_str(),
        id.clone(),
    )
    .await?;
    let path = state.paths.base.join("web_runs.sqlite");
    let events = state.ws_broadcast.clone();
    let mut marker = json!({"type":"turn_begin","desktop_run":turn,"agent_id":agent,"chat_id":chat,"channel":"ws","ws_connection_id":message.metadata["ws_connection_id"]});
    let (receipt, result) = register_message_receipt();
    marker["question"] = json!(message.content);
    let confirmations = state.pending_confirms.clone();
    if let Some(id) = &id {
        confirmations
            .lock()
            .await
            .web_receipts
            .insert(id.clone(), (receipt.clone(), None));
    }
    message.metadata[MESSAGE_RECEIPT_ID] = json!(receipt);
    let _ = events.send(marker.to_string());
    permit.send(message);
    tokio::spawn(async move {
        let status = terminal(result.await, &receipt).await;
        if let Some(id) = id {
            confirmations.lock().await.web_receipts.remove(&id);
            save_status(path, id, status).await;
        }
        if status == "cancelled" {
            let mut cancelled = marker.clone();
            cancelled["type"] = json!("turn_stopped");
            cancelled.as_object_mut().unwrap().remove("question");
            let _ = events.send(cancelled.to_string());
        }
        marker["type"] = json!("turn_end");
        let _ = events.send(marker.to_string());
        drop(guard);
    });
    Ok(())
}

async fn terminal(
    result: Result<Result<(), String>, tokio::sync::oneshot::error::RecvError>,
    receipt: &str,
) -> &'static str {
    match result {
        Ok(Ok(())) => "completed",
        Ok(Err(_)) => "failed",
        Err(_) => {
            if let Some(cancelled) = cancel_message_receipt_with_ack(receipt) {
                cancelled.wait().await;
            }
            "cancelled"
        }
    }
}

async fn save_status(path: std::path::PathBuf, id: String, status: &'static str) {
    let saved = blockcell_core::blocking::spawn_blocking(move || {
        database(&path)?.execute(
            "UPDATE web_runs SET status=?1 WHERE id=?2 AND instance=?3",
            params![status, id, instance()],
        )
    })
    .await;
    if !matches!(saved, Ok(Ok(1))) {
        tracing::warn!("Conversation terminal status was not persisted");
    }
}

pub(super) fn instance() -> &'static str {
    static INSTANCE: OnceLock<String> = OnceLock::new();
    INSTANCE.get_or_init(|| uuid::Uuid::new_v4().to_string())
}

pub(super) fn database(path: &Path) -> rusqlite::Result<Connection> {
    let db = Connection::open(path)?;
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS web_runs (
        id TEXT PRIMARY KEY, agent TEXT NOT NULL, chat TEXT NOT NULL, proof BLOB NOT NULL,
        payload BLOB NOT NULL, instance TEXT NOT NULL, status TEXT NOT NULL,
        created INTEGER NOT NULL DEFAULT (unixepoch())
    );
    CREATE INDEX IF NOT EXISTS web_runs_agent_created ON web_runs(agent, created DESC);
    CREATE TABLE IF NOT EXISTS web_bindings (
        agent TEXT NOT NULL, chat TEXT NOT NULL, project TEXT NOT NULL, PRIMARY KEY(agent,chat)
    );",
    )?;
    Ok(db)
}

fn recent(db: &Connection, agent: &str) -> rusqlite::Result<Vec<Value>> {
    let mut query = db.prepare(
        "SELECT id,chat,created,CASE WHEN status='accepted' AND instance<>?2 THEN 'interrupted' ELSE status END AS current_state
         FROM web_runs WHERE agent=?1 ORDER BY (current_state='accepted') DESC, created DESC, rowid DESC LIMIT 100",
    )?;
    let rows = query.query_map([agent, instance()], |row| {
        Ok(
            json!({"id":row.get::<_,String>(0)?, "chat":row.get::<_,String>(1)?,
            "created":row.get::<_,i64>(2)?, "status":row.get::<_,String>(3)?}),
        )
    })?;
    rows.collect()
}

pub(super) async fn list(
    State(state): State<GatewayState>,
    Query(scope): Query<super::AgentScopedQuery>,
) -> impl IntoResponse {
    let agent = match super::resolve_requested_agent_id(&state.config, scope.agent.as_deref()) {
        Ok(agent) => agent,
        Err(error) => return Json(json!({"error":error})).into_response(),
    };
    let path = state.paths.base.join("web_runs.sqlite");
    let key = agent.clone();
    let Ok(Ok(mut runs)) =
        blockcell_core::blocking::spawn_blocking(move || recent(&database(&path)?, &key)).await
    else {
        return Json(json!({"error":"暂时无法读取任务记录"})).into_response();
    };
    let pending = state.pending_confirms.lock().await;
    for run in &mut runs {
        if run["status"] != "accepted" {
            continue;
        }
        let id = run["id"].as_str().unwrap_or_default();
        let owner = if let Some(turn) = id.strip_prefix("desktop:") {
            let key = (
                agent.clone(),
                run["chat"].as_str().unwrap_or_default().to_owned(),
            );
            let live = pending.streams.live.read().unwrap();
            let Some(snapshot) = live.get(&key).filter(|snapshot| snapshot.turn == turn) else {
                continue;
            };
            snapshot.owner.clone()
        } else {
            format!("web2:{id}")
        };
        if pending.pending.values().any(|item| {
            !item.response_tx.is_closed()
                && item.scope.agent_id == agent
                && item.scope.chat_id == run["chat"]
                && item.scope.ws_connection_id.as_deref() == Some(&owner)
        }) {
            run["status"] = json!("waiting");
        }
    }
    drop(pending);
    (
        [(header::CACHE_CONTROL, "no-store")],
        Json(json!({"runs":runs})),
    )
        .into_response()
}

#[derive(Clone)]
struct Ticket {
    id: String,
    agent: String,
    chat: String,
    proof: Vec<u8>,
}

impl Ticket {
    fn parse(frame: &Value, agent: &str, chat: &str) -> Option<Self> {
        let id = frame["web_run"].as_str()?;
        let key = frame["resume_key"].as_str()?;
        if id.len() != 32
            || key.len() != 64
            || chat.is_empty()
            || chat == "default"
            || !id
                .bytes()
                .chain(key.bytes())
                .all(|byte| byte.is_ascii_hexdigit())
        {
            return None;
        }
        Some(Self {
            id: id.into(),
            agent: agent.into(),
            chat: chat.into(),
            proof: Sha256::digest(key).to_vec(),
        })
    }

    fn owner(&self) -> String {
        format!("web2:{}", self.id)
    }

    fn frame(&self, status: &str) -> Value {
        json!({"type":"web_status", "channel":"ws", "web_run":self.id, "agent_id":self.agent,
               "chat_id":self.chat, "status":status, "ws_connection_id":self.owner()})
    }

    fn lookup(&self, db: &Connection, payload: Option<&[u8]>) -> rusqlite::Result<Option<String>> {
        db.query_row("SELECT CASE WHEN status='accepted' AND instance<>?5 THEN 'interrupted' ELSE status END
            FROM web_runs WHERE id=?1 AND agent=?2 AND chat=?3 AND proof=?4 AND (?6 IS NULL OR payload=?6)",
            params![self.id,self.agent,self.chat,self.proof,instance(),payload], |row| row.get(0)).optional()
    }

    fn record(&self, db: &Connection, payload: &[u8]) -> rusqlite::Result<bool> {
        db.execute("DELETE FROM web_runs WHERE created < unixepoch()-2592000 AND (status<>'accepted' OR instance<>?1)", [instance()])?;
        db.execute(
            "INSERT INTO web_runs(id,agent,chat,proof,payload,instance,status)
            VALUES (?1,?2,?3,?4,?5,?6,'accepted') ON CONFLICT(id) DO NOTHING",
            params![
                self.id,
                self.agent,
                self.chat,
                self.proof,
                payload,
                instance()
            ],
        )
        .map(|rows| rows == 1)
    }
}

pub(super) async fn handle(
    state: &GatewayState,
    frame: &Value,
    agent: &str,
    chat: &str,
    inbound: Option<InboundMessage>,
) -> Value {
    let unavailable = || {
        json!({"type":"web_status","channel":"ws","agent_id":agent,"chat_id":chat,
        "web_run":frame["web_run"],"status":"unavailable"})
    };
    let Some(ticket) = Ticket::parse(frame, agent, chat) else {
        return unavailable();
    };
    let path = state.paths.base.join("web_runs.sqlite");
    let permit = if inbound.is_some() {
        match state.inbound_tx.try_reserve() {
            Ok(permit) => Some(permit),
            Err(_) => return ticket.frame("busy"),
        }
    } else {
        None
    };
    let payload = inbound
        .as_ref()
        .map(|_| Sha256::digest(frame.to_string()).to_vec());
    let row = ticket.clone();
    let file = path.clone();
    let registry = state.web_projects.clone();
    let base = state.paths.base.clone();
    let project = frame.get("web_project").cloned();
    let guard: Option<OwnedMutexGuard<()>> = inbound
        .as_ref()
        .and_then(|_| gate(agent, chat).try_lock_owned().ok());
    let occupied = inbound.is_some() && guard.is_none();
    let result = blockcell_core::blocking::spawn_blocking(move || -> rusqlite::Result<_> {
        let mut db = database(&file)?;
        if let Some(bytes) = &payload {
            if occupied {
                let existing = row.lookup(&db, Some(bytes))?;
                if existing.is_some() || row.lookup(&db, None)?.is_some() {
                    return Ok((false, existing, None));
                }
                return Ok((false, Some("busy".into()), None));
            }
            let tx = db.transaction()?;
            if row.record(&tx, bytes)? {
                let Ok(token) = super::web_projects::authorize(
                    &tx,
                    &registry.snapshot(),
                    &row.agent,
                    &row.chat,
                    project.as_ref(),
                    &base,
                    &row.id,
                )?
                else {
                    return Ok((false, Some("project_denied".to_owned()), None));
                };
                tx.commit()?;
                return Ok((true, Some("accepted".to_owned()), token));
            }
        }
        Ok((false, row.lookup(&db, payload.as_deref())?, None))
    })
    .await;
    let Ok(Ok((fresh, status, project_ticket))) = result else {
        return ticket.frame("storage_error");
    };
    let Some(status) = status else {
        return unavailable();
    };
    if fresh {
        let mut message = inbound.expect("new record requires message");
        if let Some(token) = project_ticket {
            message.metadata["project_ticket"] = json!(token);
        }
        let (receipt, result) = register_message_receipt();
        message.metadata[MESSAGE_RECEIPT_ID] = json!(receipt);
        message.metadata["ws_connection_id"] = json!(ticket.owner());
        let confirmations = state.pending_confirms.clone();
        let push = super::web_push::Target::new(&state.paths.base, agent, &ticket.id, frame);
        confirmations
            .lock()
            .await
            .web_receipts
            .insert(ticket.id.clone(), (receipt.clone(), push.clone()));
        let mut start = ticket.frame("accepted");
        start["type"] = json!("turn_begin");
        start["question"] = json!(message.content);
        let _ = state.ws_broadcast.send(start.to_string());
        permit
            .expect("new record requires queue reservation")
            .send(message);
        let events = state.ws_broadcast.clone();
        let task = ticket.clone();
        tokio::spawn(async move {
            let status = terminal(result.await, &receipt).await;
            confirmations.lock().await.web_receipts.remove(&task.id);
            save_status(path, task.id.clone(), status).await;
            let _ = events.send(task.frame(status).to_string());
            drop(guard);
            if let Some(target) = push {
                target.notify(status);
            }
        });
    }
    let mut reply = ticket.frame(&status);
    if status != "accepted" {
        return reply;
    }
    let scope = PendingWsConfirmScope {
        agent_id: agent.into(),
        chat_id: chat.into(),
        ws_connection_id: Some(ticket.owner()),
    };
    let mut confirmations = state.pending_confirms.lock().await;
    if frame["type"] == "web_cancel" {
        if let Some((receipt, _)) = confirmations.web_receipts.get(&ticket.id) {
            cancel_message_receipt_with_ack(receipt);
        }
        return reply;
    }
    let pending = &mut confirmations.pending;
    if frame["type"] == "web_decision" {
        let request = frame["request_id"].as_str().unwrap_or_default();
        let sent = frame["approved"].as_bool().is_some_and(|approved| {
            pending.get(request).is_some_and(|item| {
                item.scope == scope && may_decide(&item.prompt, super::mcp::is_desktop())
            }) && pending
                .remove(request)
                .is_some_and(|item| item.response_tx.send(approved).is_ok())
        });
        reply["decision"] = json!(sent);
        if sent {
            let _ = state.ws_broadcast.send(change(agent, chat, "approval"));
        }
    }
    reply["approvals"] = Value::Array(
        pending
            .values()
            .filter(|item| {
                item.scope == scope
                    && !item.response_tx.is_closed()
                    && may_decide(&item.prompt, super::mcp::is_desktop())
            })
            .map(|item| item.prompt.clone())
            .collect(),
    );
    reply
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coding_team_resume_replaces_progress_without_changing_answers() {
        let mut snapshot = Snapshot::default();
        snapshot.apply(&mut json!({"type":"token","delta":"answer"}));
        for stage in ["working", "reviewing"] {
            let mut event = json!({"type":"coding_team","coding_team":{"stage":stage,"members":[]}});
            snapshot.apply(&mut event);
            assert_eq!(event["seq"], snapshot.seq);
            assert_eq!(json!(snapshot)["coding_team"], event["coding_team"]);
        }
        assert_eq!(snapshot.seq, 3);
        assert_eq!(snapshot.answer, "answer");
        assert!(snapshot.steps.is_empty());
        snapshot.apply(&mut json!({"type":"tool_call_result","tool":"update_plan","outcome":"succeeded",
            "result":{"steps":[{"step":"Inspect sources","status":"in_progress","target":"private"}]}}));
        snapshot.apply(&mut json!({"type":"tool_call_result","tool":"update_plan","outcome":"failed","result":{"steps":[]}}));
        assert_eq!(json!(snapshot)["plan"], json!([{"step":"Inspect sources","status":"in_progress"}]));
    }

    #[test]
    fn receipts_are_durable_scoped_and_never_redispatched() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("runs.sqlite");
        let frame = json!({"web_run":"a".repeat(32),"resume_key":"b".repeat(64)});
        let ticket = Ticket::parse(&frame, "default", "chat").unwrap();
        assert!(ticket.record(&database(&path).unwrap(), b"first").unwrap());
        let db = database(&path).unwrap();
        assert!(!ticket.record(&db, b"first").unwrap());
        assert_eq!(
            ticket.lookup(&db, Some(b"first")).unwrap().as_deref(),
            Some("accepted")
        );
        assert_eq!(ticket.lookup(&db, Some(b"other")).unwrap(), None);
        for mut other in [
            Ticket::parse(&frame, "ops", "chat").unwrap(),
            Ticket::parse(&frame, "default", "other").unwrap(),
        ] {
            assert_eq!(other.lookup(&db, None).unwrap(), None);
            other.agent = ticket.agent.clone();
            other.chat = ticket.chat.clone();
            other.proof.clear();
            assert_eq!(other.lookup(&db, None).unwrap(), None);
        }
        db.execute("UPDATE web_runs SET instance='old'", [])
            .unwrap();
        assert!(recent(&db, "other").unwrap().is_empty());
        let activity = recent(&db, "default").unwrap();
        assert_eq!(activity[0]["status"], "interrupted");
        assert_eq!(activity[0].as_object().unwrap().len(), 4);
        assert_eq!(
            ticket.lookup(&db, None).unwrap().as_deref(),
            Some("interrupted")
        );
    }
}
