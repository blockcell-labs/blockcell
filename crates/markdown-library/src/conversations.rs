use super::*;
use blockcell_core::types::ChatMessage;
use rusqlite::{params, Connection};

fn open(root: &Path) -> Result<Connection> {
    let db = Connection::open(database(root, "history.sqlite")?)?;
    db.execute_batch("PRAGMA secure_delete=ON;
        CREATE TABLE IF NOT EXISTS turns(id INTEGER PRIMARY KEY AUTOINCREMENT, thread TEXT NOT NULL, scope TEXT NOT NULL, question TEXT NOT NULL, answer TEXT NOT NULL, sources TEXT NOT NULL, model TEXT NOT NULL);
        CREATE INDEX IF NOT EXISTS conversation ON turns(thread,id);
        PRAGMA foreign_keys=ON;
        CREATE TABLE IF NOT EXISTS proposals(turn INTEGER NOT NULL REFERENCES turns(id) ON DELETE CASCADE, slot INTEGER NOT NULL, payload TEXT NOT NULL, created INTEGER NOT NULL DEFAULT (unixepoch()), PRIMARY KEY(turn,slot));")?;
    Ok(db)
}

fn thread(body: &Value) -> Result<String> {
    Ok(uuid::Uuid::parse_str(body["thread"].as_str().context("缺少问答会话")?)?.to_string())
}

pub fn record_answer(base: &Path, body: &Value, result: &Value) -> Result<String> {
    let root = root(base)?;
    let mut connection = open(&root)?;
    let db = connection.transaction()?;
    let answer = result["answer"].as_str().unwrap_or_default();
    let summary = if answer.is_empty() {
        "已生成文档草稿。"
    } else {
        answer
    };
    db.execute(
        "INSERT INTO turns(thread,scope,question,answer,sources,model) VALUES(?,?,?,?,?,?)",
        params![
            thread(body)?,
            body["scope"].to_string(),
            body["question"].as_str(),
            summary,
            result["sources"].to_string(),
            body["model_selection"].to_string()
        ],
    )?;
    let id = db.last_insert_rowid();
    for (slot, draft) in result["drafts"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
    {
        db.execute(
            "INSERT INTO proposals(turn,slot,payload) VALUES(?,?,?)",
            params![id, slot, draft.to_string()],
        )?;
    }
    db.commit()?;
    Ok(id.to_string())
}

pub(super) fn decide(
    root: &Path,
    body: &Value,
    save: impl FnOnce(Value) -> Result<Value>,
) -> Result<Value> {
    let mut connection = open(root)?;
    let db = connection.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let turn = body["turn"]
        .as_str()
        .context("缺少问答记录")?
        .parse::<i64>()?;
    let slot = body["index"].as_i64().context("缺少草稿编号")?;
    let raw:String=db.query_row("SELECT payload FROM proposals JOIN turns ON turns.id=proposals.turn WHERE thread=? AND turn=? AND slot=? AND created>=unixepoch()-2592000",params![thread(body)?,turn,slot],|row|row.get(0)).context("草稿不存在或已过期")?;
    let draft: Value = serde_json::from_str(&raw)?;
    ensure!(draft["decision"].is_null(), "草稿已处理");
    let receipt = match body["decision"].as_str() {
        Some("save") => {
            let path = if draft["revision"].is_string() {
                &draft["path"]
            } else {
                body.get("path").unwrap_or(&draft["path"])
            };
            save(
                json!({"action":"save","path":path,"revision":draft["revision"],"text":draft["text"]}),
            )?;
            json!({"path":path,"decision":"saved"})
        }
        Some("discard") => json!({"path":draft["path"],"decision":"discarded"}),
        _ => bail!("未知草稿操作"),
    };
    db.execute(
        "UPDATE proposals SET payload=? WHERE turn=? AND slot=?",
        params![receipt.to_string(), turn, slot],
    )?;
    db.commit()?;
    Ok(receipt)
}

pub(super) fn context(base: &Path, body: &Value) -> Result<Vec<ChatMessage>> {
    let db = open(&root(base)?)?;
    let mut statement = db.prepare(
        "SELECT question,answer FROM turns WHERE thread=? AND scope=? ORDER BY id DESC LIMIT 30",
    )?;
    let mut history = vec![];
    let mut budget: usize = 48000;
    let mut rows = statement.query(params![thread(body)?, body["scope"].to_string()])?;
    while let Some(row) = rows.next()? {
        let question: String = row.get(0)?;
        let answer: String = row.get(1)?;
        let answer: String = answer.chars().take(4000).collect();
        let Some(remaining) = budget.checked_sub(question.len() + answer.len()) else {
            break;
        };
        budget = remaining;
        history.push(ChatMessage::assistant(&answer));
        history.push(ChatMessage::user(&question));
    }
    history.reverse();
    Ok(history)
}

pub(super) fn manage(root: &Path, body: &Value) -> Result<Value> {
    let db = open(root)?;
    let before = body["before"]
        .as_str()
        .map(str::parse::<i64>)
        .transpose()?
        .unwrap_or(i64::MAX);
    if body["action"] == "threads" {
        let search = body["query"].as_str().unwrap_or_default().trim();
        let mut query=db.prepare("WITH grouped AS (SELECT thread,min(id) AS first,max(id) AS last FROM turns GROUP BY thread HAVING max(id) < ?1 AND max(instr(lower(question),lower(?2)) OR instr(lower(answer),lower(?2)))) SELECT turns.thread,substr(question,1,48),last FROM grouped JOIN turns ON turns.id=first ORDER BY last DESC LIMIT 101")?;
        let rows = query.query_map(params![before,search], |row| {
            Ok(json!({"id":row.get::<_,String>(0)?,"title":row.get::<_,String>(1)?,"cursor":row.get::<_,i64>(2)?.to_string()}))
        })?;
        let mut entries = rows.collect::<rusqlite::Result<Vec<_>>>()?;
        let more = entries.len() > 100;
        entries.truncate(100);
        return Ok(json!({"entries":entries,"more":more}));
    }
    let id = thread(body)?;
    if body["action"] == "delete_thread" {
        db.execute("DELETE FROM turns WHERE thread=?", [id])?;
        return Ok(json!({}));
    }
    db.execute("UPDATE proposals SET payload=json_object('path',json_extract(payload,'$.path'),'decision','expired') WHERE created<unixepoch()-2592000 AND json_extract(payload,'$.decision') IS NULL",[])?;
    let mut drafts = db.prepare("SELECT payload FROM proposals WHERE turn=? ORDER BY slot")?;
    let limit = body["limit"].as_u64().unwrap_or(50).clamp(1, 50) as usize;
    let mut query = db.prepare("SELECT id,scope,question,answer,sources,model FROM turns WHERE thread=? AND id<? ORDER BY id DESC LIMIT ?")?;
    let mut rows = query.query(params![id, before, limit + 1])?;
    let mut turns = vec![];
    while let Some(row) = rows.next()? {
        let parse = |column: usize| -> Result<Value> {
            Ok(serde_json::from_str(&row.get::<_, String>(column)?)?)
        };
        let turn = row.get::<_, i64>(0)?;
        let proposals = drafts
            .query_map([turn], |row| row.get::<_, String>(0))?
            .map(|raw| Ok(serde_json::from_str::<Value>(&raw?)?))
            .collect::<Result<Vec<_>>>()?;
        turns.push(json!({"id":turn.to_string(),"scope":parse(1)?,"question":row.get::<_,String>(2)?,"answer":row.get::<_,String>(3)?,"sources":parse(4)?,"route":parse(5)?,"drafts":proposals}));
    }
    let more = turns.len() > limit;
    turns.truncate(limit);
    turns.reverse();
    let mut older = Vec::new();
    if more && body["index"] == true {
        let mut ids = db.prepare("SELECT id FROM turns WHERE thread=? AND id<? ORDER BY id")?;
        older = ids
            .query_map(params![id, turns[0]["id"].as_str()], |row| {
                Ok(row.get::<_, i64>(0)?.to_string())
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
    }
    Ok(json!({"entries":turns,"more":more,"older":older}))
}
