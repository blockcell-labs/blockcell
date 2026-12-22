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
        let owner = format!("web2:{}", run["id"].as_str().unwrap_or_default());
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
    let result = blockcell_core::blocking::spawn_blocking(move || -> rusqlite::Result<_> {
        let mut db = database(&file)?;
        if let Some(bytes) = &payload {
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
        permit
            .expect("new record requires queue reservation")
            .send(message);
        let events = state.ws_broadcast.clone();
        let task = ticket.clone();
        tokio::spawn(async move {
            let status = match result.await {
                Ok(Ok(())) => "completed",
                Ok(Err(_)) => "failed",
                Err(_) => {
                    if let Some(cancelled) = cancel_message_receipt_with_ack(&receipt) {
                        cancelled.wait().await;
                    }
                    "cancelled"
                }
            };
            confirmations.lock().await.web_receipts.remove(&task.id);
            let id = task.id.clone();
            let saved = blockcell_core::blocking::spawn_blocking(move || {
                database(&path)?.execute(
                    "UPDATE web_runs SET status=?1 WHERE id=?2 AND instance=?3",
                    params![status, id, instance()],
                )
            })
            .await;
            if !matches!(saved, Ok(Ok(1))) {
                tracing::warn!("Web run terminal status was not persisted");
            }
            let _ = events.send(task.frame(status).to_string());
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
            pending.get(request).is_some_and(|item| item.scope == scope)
                && pending
                    .remove(request)
                    .is_some_and(|item| item.response_tx.send(approved).is_ok())
        });
        reply["decision"] = json!(sent);
    }
    reply["approvals"] = Value::Array(
        pending
            .values()
            .filter(|item| item.scope == scope && !item.response_tx.is_closed())
            .map(|item| item.prompt.clone())
            .collect(),
    );
    reply
}
