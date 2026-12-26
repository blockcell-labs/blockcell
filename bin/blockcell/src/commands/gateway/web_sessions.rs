use super::*;
use blockcell_core::session_key::build_session_key;
use blockcell_storage::SessionStore;
use serde_json::{json, Value};

#[derive(Deserialize)]
pub(super) struct Search {
    agent: String,
    chats: Vec<String>,
    query: String,
}

fn snippet(content: &Value, query: &str) -> Option<String> {
    let text = match content {
        Value::String(text) => text.clone(),
        Value::Array(parts) => parts
            .iter()
            .filter(|part| part["type"] == "text")
            .filter_map(|part| part["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n"),
        _ => return None,
    };
    let lower = text.to_lowercase();
    let offset = lower.find(query)?;
    let start = lower[..offset].chars().count().saturating_sub(28);
    Some(text.chars().skip(start).take(112).collect())
}

fn latest(store: &SessionStore, chat: &str, query: &str) -> anyhow::Result<Option<String>> {
    let key = build_session_key("ws", chat);
    let mut before = None;
    loop {
        let page = store.history_page(&key, before, 100, false)?;
        for message in page.messages.iter().rev() {
            if message.role != "user"
                && !(message.role == "assistant"
                    && message.tool_calls.as_ref().is_none_or(Vec::is_empty))
            {
                continue;
            }
            if let Some(text) = snippet(&message.content, query) {
                return Ok(Some(text));
            }
        }
        if page.start == 0 {
            return Ok(None);
        }
        anyhow::ensure!(before.is_none_or(|end| (page.start as usize) < end));
        before = Some(page.start as usize);
    }
}

pub(super) async fn search(
    State(state): State<GatewayState>,
    Json(body): Json<Search>,
) -> Response {
    let Ok(agent) = resolve_requested_agent_id(&state.config, Some(&body.agent)) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    let query = body.query.trim().to_lowercase();
    if query.is_empty() || query.chars().count() > 128 || body.chats.len() > 20 {
        return StatusCode::BAD_REQUEST.into_response();
    }
    let store = SessionStore::new(state.paths.for_agent(&agent));
    let result = blockcell_core::blocking::spawn_blocking(move || {
        let mut matches = Vec::new();
        let mut skipped = 0;
        for chat in body.chats {
            if chat.is_empty() || chat == "default" || chat.starts_with("account:") {
                skipped += 1;
                continue;
            }
            match latest(&store, &chat, &query) {
                Ok(Some(text)) => matches.push(json!({"chat":chat,"text":text})),
                Ok(None) => (),
                Err(_) => skipped += 1,
            }
        }
        json!({"matches":matches,"skipped":skipped})
    })
    .await;
    match result {
        Ok(data) => ([(header::CACHE_CONTROL, "no-store")], Json(data)).into_response(),
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

#[derive(Deserialize)]
pub(super) struct Remove {
    agent: String,
    chat: String,
    updated_at: String,
}

fn web_chat(chat: &str) -> bool {
    let Some(suffix) = chat.strip_prefix("s-web2-") else {
        return false;
    };
    let parts: Vec<_> = suffix.split('-').collect();
    parts.len() == 4
        && parts.iter().all(|part| {
            part.parse::<u32>()
                .is_ok_and(|value| value.to_string() == *part)
        })
}

pub(super) async fn remove(
    State(state): State<GatewayState>,
    Json(body): Json<Remove>,
) -> Response {
    let Ok(agent) = resolve_requested_agent_id(&state.config, Some(&body.agent)) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    if !web_chat(&body.chat) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let paths = state.paths.for_agent(&agent);
    let database = state.paths.base.join("web_runs.sqlite");
    let changed = web_runs::change(&agent, &body.chat, "deleted");
    let result = blockcell_core::blocking::spawn_blocking(move || -> anyhow::Result<Value> {
        let mut db = web_runs::database(&database)?;
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let active: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM web_runs WHERE agent=?1 AND chat=?2 AND instance=?3 AND status='accepted')",
            rusqlite::params![agent, body.chat, web_runs::instance()], |row| row.get(0))?;
        if active { return Ok(json!({"error":"会话仍有任务执行或等待授权，请稍后再删除。"})); }
        let key = build_session_key("ws", &body.chat);
        let modified = std::fs::metadata(paths.session_file(&key))?.modified()?;
        if chrono::DateTime::<chrono::Utc>::from(modified).to_rfc3339() != body.updated_at {
            return Ok(json!({"error":"会话已有更新，请刷新后再删除。"}));
        }
        anyhow::ensure!(SessionStore::new(paths).clear(&key)?);
        tx.commit()?;
        Ok(json!({"deleted":true}))
    }).await;
    match result {
        Ok(Ok(value)) => {
            if value["deleted"] == true {
                let _ = state.ws_broadcast.send(changed);
            }
            Json(value).into_response()
        }
        _ => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remove_only_web_chat_ids() {
        assert!(web_chat("s-web2-1-2-3-4294967295"));
        for value in [
            "default",
            "s-web2-1-2-3",
            "s-web2-1-2-3-4/..",
            "ws:s-web2-1-2-3-4",
        ] {
            assert!(!web_chat(value));
        }
    }

    #[test]
    fn snippets_only_use_text_parts() {
        let message =
            json!([{"type":"image","text":"secret"},{"type":"text","text":"中文 Report"}]);
        assert_eq!(snippet(&message, "report").as_deref(), Some("中文 Report"));
        assert_eq!(snippet(&message, "secret"), None);
    }
}
