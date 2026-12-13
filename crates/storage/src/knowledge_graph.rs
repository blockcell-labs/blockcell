use blockcell_core::{Error, Paths, Result};
use blockcell_runtime_api::knowledge_graph::{KnowledgeGraphHandle, KnowledgeGraphOps};
use rusqlite::{Connection, OpenFlags};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tracing::debug;

pub const DEFAULT_GRAPH: &str = "default";

/// Hard upper bound for `max_results`. Without it a caller (or an LLM) can ask
/// for `u64::MAX`, which effectively serializes the whole graph into one tool
/// response.
const MAX_QUERY_RESULTS: u64 = 1_000;

pub fn validate_graph_name(name: &str) -> Result<()> {
    if name.is_empty()
        || name.len() > 64
        || !name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        return Err(Error::Tool("invalid graph_name".into()));
    }
    Ok(())
}

fn graph_dir(workspace: &Path) -> Result<PathBuf> {
    let dir = match workspace.canonicalize() {
        Ok(root) => root.join("knowledge_graphs"),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            workspace.join("knowledge_graphs")
        }
        Err(err) => return Err(err.into()),
    };
    match dir.symlink_metadata() {
        Ok(metadata) if !metadata.is_dir() => {
            return Err(Error::Tool("invalid knowledge_graphs directory".into()))
        }
        Err(err) if err.kind() != std::io::ErrorKind::NotFound => return Err(err.into()),
        _ => {}
    }
    Ok(dir)
}

fn graph_path(workspace: &Path, name: &str) -> Result<PathBuf> {
    validate_graph_name(name)?;
    let path = graph_dir(workspace)?.join(format!("{name}.db"));
    match path.symlink_metadata() {
        Ok(metadata) if !metadata.is_file() => {
            return Err(Error::Tool("invalid graph database path".into()))
        }
        Err(err) if err.kind() != std::io::ErrorKind::NotFound => return Err(err.into()),
        _ => {}
    }
    Ok(path)
}

pub fn list_graphs(paths: &Paths) -> Result<Vec<(String, u64)>> {
    let dir = graph_dir(&paths.workspace())?;
    if !dir.try_exists()? {
        return Ok(Vec::new());
    }
    let mut graphs = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        if !entry.file_type()?.is_file() || path.extension().is_none_or(|ext| ext != "db") {
            continue;
        }
        if let Some(name) = path.file_stem().and_then(|stem| stem.to_str()) {
            if validate_graph_name(name).is_ok() {
                graphs.push((name.to_owned(), entry.metadata()?.len()));
            }
        }
    }
    graphs.sort_unstable();
    Ok(graphs)
}

pub struct GraphReader {
    db: Connection,
    name: String,
}

pub fn open_read_only(paths: &Paths, name: &str) -> Result<Option<GraphReader>> {
    let path = graph_path(&paths.workspace(), name)?;
    if !path.try_exists()? {
        return Ok(None);
    }
    Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )
    .map(|db| {
        Some(GraphReader {
            db,
            name: name.to_owned(),
        })
    })
    .map_err(|err| Error::Tool(format!("Failed to open graph database: {err}")))
}

impl GraphReader {
    pub fn stats(&self) -> Result<Value> {
        action_stats(&self.db)
    }

    pub fn export(&self, format: &str) -> Result<String> {
        if !matches!(format, "json" | "dot" | "mermaid") {
            return Err(Error::Tool(format!(
                "Unsupported format: {format}. Options: json, dot, mermaid"
            )));
        }
        let (content, _, _) = export_graph(&self.db, format, Some(&self.name))?;
        Ok(content)
    }

    pub fn search(&self, query: &str, limit: usize) -> Result<Vec<String>> {
        let query = query.trim();
        if query.is_empty() || limit == 0 {
            return Ok(Vec::new());
        }
        let entities = search_entities(
            &self.db,
            query,
            None,
            limit.min(MAX_QUERY_RESULTS as usize) as i64,
        )?;
        Ok(entities
            .iter()
            .map(|entity| {
                let name = entity["name"].as_str().unwrap_or_default();
                let kind = entity["entity_type"].as_str().unwrap_or_default();
                let id = entity["id"].as_str().unwrap_or_default();
                let mut line = format!("{name} [{kind}] — {id}");
                if let Some(description) = entity["properties"]["description"]
                    .as_str()
                    .filter(|text| !text.is_empty())
                {
                    line.push_str(": ");
                    line.extend(description.chars().take(200));
                }
                line
            })
            .collect())
    }
}

struct DefaultGraph(Paths);

pub fn open_default(paths: &Paths) -> Result<KnowledgeGraphHandle> {
    graph_path(&paths.workspace(), DEFAULT_GRAPH)?;
    Ok(Arc::new(DefaultGraph(paths.clone())))
}

impl KnowledgeGraphOps for DefaultGraph {
    fn search(&self, query: &str, limit: usize) -> Result<Vec<String>> {
        match open_read_only(&self.0, DEFAULT_GRAPH)? {
            Some(reader) => reader.search(query, limit),
            None => Ok(Vec::new()),
        }
    }
}

pub fn execute(workspace: &Path, params: &Value) -> Result<Value> {
    let graph_name = params
        .get("graph_name")
        .and_then(Value::as_str)
        .unwrap_or(DEFAULT_GRAPH);
    validate_graph_name(graph_name)?;
    std::fs::create_dir_all(graph_dir(workspace)?)?;
    let db_path = graph_path(workspace, graph_name)?;
    let action = params["action"].as_str().unwrap_or("");
    debug!(action, graph = graph_name, "knowledge_graph execute");
    let db = crate::sqlite::open(&db_path, "graph database", init_schema)
        .map_err(|err| Error::Tool(err.to_string()))?;

    match action {
        "add_entity" => action_add_entity(&db, params),
        "get_entity" => action_get_entity(&db, params),
        "update_entity" => action_update_entity(&db, params),
        "delete_entity" => action_delete_entity(&db, params),
        "search_entities" => action_search_entities(&db, params),
        "merge_entity" => action_merge_entity(&db, params),
        "add_relation" => action_add_relation(&db, params),
        "get_relations" => action_get_relations(&db, params),
        "delete_relation" => action_delete_relation(&db, params),
        "find_path" => action_find_path(&db, params),
        "subgraph" => action_subgraph(&db, params),
        "stats" => action_stats(&db),
        "export" => action_export(&db, params),
        "query" => action_query(&db, params),
        other => Err(Error::Tool(format!("Unknown action: {}", other))),
    }
}

fn init_schema(db: &rusqlite::Connection) -> Result<()> {
    db.execute_batch("
        CREATE TABLE IF NOT EXISTS entities (
            id TEXT PRIMARY KEY,
            entity_type TEXT NOT NULL DEFAULT '',
            name TEXT NOT NULL DEFAULT '',
            properties TEXT NOT NULL DEFAULT '{}',
            tags TEXT NOT NULL DEFAULT '[]',
            created_at TEXT NOT NULL DEFAULT (datetime('now')),
            updated_at TEXT NOT NULL DEFAULT (datetime('now'))
        );
        CREATE TABLE IF NOT EXISTS relations (
            id TEXT PRIMARY KEY,
            source_id TEXT NOT NULL,
            target_id TEXT NOT NULL,
            relation_type TEXT NOT NULL DEFAULT '',
            properties TEXT NOT NULL DEFAULT '{}',
            created_at TEXT NOT NULL DEFAULT (datetime('now')),
            FOREIGN KEY (source_id) REFERENCES entities(id) ON DELETE CASCADE,
            FOREIGN KEY (target_id) REFERENCES entities(id) ON DELETE CASCADE
        );
        CREATE INDEX IF NOT EXISTS idx_entities_type ON entities(entity_type);
        CREATE INDEX IF NOT EXISTS idx_entities_name ON entities(name);
        CREATE INDEX IF NOT EXISTS idx_relations_source ON relations(source_id);
        CREATE INDEX IF NOT EXISTS idx_relations_target ON relations(target_id);
        CREATE INDEX IF NOT EXISTS idx_relations_type ON relations(relation_type);

        CREATE VIRTUAL TABLE IF NOT EXISTS entities_fts USING fts5(
            id, name, entity_type, tags, properties,
            content=entities,
            content_rowid=rowid
        );

        -- Triggers to keep FTS in sync
        CREATE TRIGGER IF NOT EXISTS entities_ai AFTER INSERT ON entities BEGIN
            INSERT INTO entities_fts(rowid, id, name, entity_type, tags, properties)
            VALUES (new.rowid, new.id, new.name, new.entity_type, new.tags, new.properties);
        END;
        CREATE TRIGGER IF NOT EXISTS entities_ad AFTER DELETE ON entities BEGIN
            INSERT INTO entities_fts(entities_fts, rowid, id, name, entity_type, tags, properties)
            VALUES ('delete', old.rowid, old.id, old.name, old.entity_type, old.tags, old.properties);
        END;
        CREATE TRIGGER IF NOT EXISTS entities_au AFTER UPDATE ON entities BEGIN
            INSERT INTO entities_fts(entities_fts, rowid, id, name, entity_type, tags, properties)
            VALUES ('delete', old.rowid, old.id, old.name, old.entity_type, old.tags, old.properties);
            INSERT INTO entities_fts(rowid, id, name, entity_type, tags, properties)
            VALUES (new.rowid, new.id, new.name, new.entity_type, new.tags, new.properties);
        END;

    ").map_err(|e| Error::Tool(format!("Failed to initialize graph schema: {}", e)))?;
    Ok(())
}

// ─── Entity operations ──────────────────────────────────────────────────────

fn action_add_entity(db: &rusqlite::Connection, params: &Value) -> Result<Value> {
    let id = params
        .get("entity_id")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
        .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
    let entity_type = params
        .get("entity_type")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let name = params.get("name").and_then(|v| v.as_str()).unwrap_or("");
    let default_props = json!({});
    let default_tags = json!([]);
    let properties = params.get("properties").unwrap_or(&default_props);
    let tags = params.get("tags").unwrap_or(&default_tags);

    let props_str = serde_json::to_string(properties).unwrap_or_else(|_| "{}".to_string());
    let tags_str = serde_json::to_string(tags).unwrap_or_else(|_| "[]".to_string());

    db.execute(
        "INSERT INTO entities (id, entity_type, name, properties, tags) VALUES (?1, ?2, ?3, ?4, ?5)",
        rusqlite::params![id, entity_type, name, props_str, tags_str],
    ).map_err(|e| Error::Tool(format!("Failed to add entity: {}", e)))?;

    Ok(json!({
        "status": "created",
        "entity_id": id,
        "entity_type": entity_type,
        "name": name,
    }))
}

fn action_get_entity(db: &rusqlite::Connection, params: &Value) -> Result<Value> {
    let id = params
        .get("entity_id")
        .and_then(|v| v.as_str())
        .ok_or_else(|| Error::Tool("entity_id is required for get_entity".into()))?;

    let mut stmt = db.prepare(
        "SELECT id, entity_type, name, properties, tags, created_at, updated_at FROM entities WHERE id = ?1"
    ).map_err(|e| Error::Tool(format!("Query error: {}", e)))?;

    let entity = stmt
        .query_row(rusqlite::params![id], |row| {
            let props_str: String = row.get(3)?;
            let tags_str: String = row.get(4)?;
            Ok(json!({
                "id": row.get::<_, String>(0)?,
                "entity_type": row.get::<_, String>(1)?,
                "name": row.get::<_, String>(2)?,
                "properties": serde_json::from_str::<Value>(&props_str).unwrap_or(json!({})),
                "tags": serde_json::from_str::<Value>(&tags_str).unwrap_or(json!([])),
                "created_at": row.get::<_, String>(5)?,
                "updated_at": row.get::<_, String>(6)?,
            }))
        })
        .map_err(|e| Error::Tool(format!("Entity not found: {}", e)))?;

    // Also get relations
    let relations = get_entity_relations(db, id, "both")?;

    Ok(json!({
        "entity": entity,
        "relations": relations,
    }))
}

fn action_update_entity(db: &rusqlite::Connection, params: &Value) -> Result<Value> {
    let id = params
        .get("entity_id")
        .and_then(|v| v.as_str())
        .ok_or_else(|| Error::Tool("entity_id is required for update_entity".into()))?;

    // Build SET clause dynamically
    let mut sets = Vec::new();
    let mut values: Vec<Box<dyn rusqlite::types::ToSql>> = Vec::new();

    if let Some(name) = params.get("name").and_then(|v| v.as_str()) {
        sets.push("name = ?");
        values.push(Box::new(name.to_string()));
    }
    if let Some(entity_type) = params.get("entity_type").and_then(|v| v.as_str()) {
        sets.push("entity_type = ?");
        values.push(Box::new(entity_type.to_string()));
    }
    if let Some(properties) = params.get("properties") {
        sets.push("properties = ?");
        values.push(Box::new(
            serde_json::to_string(properties).unwrap_or_else(|_| "{}".to_string()),
        ));
    }
    if let Some(tags) = params.get("tags") {
        sets.push("tags = ?");
        values.push(Box::new(
            serde_json::to_string(tags).unwrap_or_else(|_| "[]".to_string()),
        ));
    }

    if sets.is_empty() {
        return Err(Error::Tool("No fields to update".into()));
    }

    sets.push("updated_at = datetime('now')");
    let sql = format!("UPDATE entities SET {} WHERE id = ?", sets.join(", "));
    values.push(Box::new(id.to_string()));

    let params_refs: Vec<&dyn rusqlite::types::ToSql> = values.iter().map(|v| v.as_ref()).collect();
    let affected = db
        .execute(&sql, params_refs.as_slice())
        .map_err(|e| Error::Tool(format!("Update failed: {}", e)))?;

    if affected == 0 {
        return Err(Error::Tool(format!("Entity '{}' not found", id)));
    }

    Ok(json!({"status": "updated", "entity_id": id, "fields_updated": sets.len() - 1}))
}

fn action_delete_entity(db: &rusqlite::Connection, params: &Value) -> Result<Value> {
    let id = params
        .get("entity_id")
        .and_then(|v| v.as_str())
        .ok_or_else(|| Error::Tool("entity_id is required for delete_entity".into()))?;

    // Delete relations first
    let relations_deleted = db
        .execute(
            "DELETE FROM relations WHERE source_id = ?1 OR target_id = ?1",
            rusqlite::params![id],
        )
        .map_err(|e| Error::Tool(format!("Failed to delete relations: {}", e)))?;

    let affected = db
        .execute("DELETE FROM entities WHERE id = ?1", rusqlite::params![id])
        .map_err(|e| Error::Tool(format!("Delete failed: {}", e)))?;

    Ok(json!({
        "status": if affected > 0 { "deleted" } else { "not_found" },
        "entity_id": id,
        "relations_deleted": relations_deleted,
    }))
}

fn action_search_entities(db: &rusqlite::Connection, params: &Value) -> Result<Value> {
    let query = params.get("query").and_then(|v| v.as_str()).unwrap_or("");
    let entity_type = params.get("entity_type").and_then(|v| v.as_str());
    let max_results = params
        .get("max_results")
        .and_then(|v| v.as_u64())
        .unwrap_or(50)
        .min(MAX_QUERY_RESULTS) as i64;

    let entities = search_entities(db, query, entity_type, max_results)?;
    Ok(json!({"entities": entities, "count": entities.len(), "query": query}))
}

fn search_entities(
    db: &Connection,
    query: &str,
    entity_type: Option<&str>,
    max_results: i64,
) -> Result<Vec<Value>> {
    let entities = if !query.is_empty() {
        // FTS search
        let fts_query = format!("\"{}\"", query.replace('"', "\"\""));
        if let Some(et) = entity_type {
            query_entities(
                db,
                "SELECT e.id, e.entity_type, e.name, e.properties, e.tags, e.created_at \
                 FROM entities_fts fts JOIN entities e ON fts.id = e.id \
                 WHERE entities_fts MATCH ?1 AND e.entity_type = ?2 LIMIT ?3",
                rusqlite::params![fts_query, et, max_results],
            )?
        } else {
            query_entities(
                db,
                "SELECT e.id, e.entity_type, e.name, e.properties, e.tags, e.created_at \
                 FROM entities_fts fts JOIN entities e ON fts.id = e.id \
                 WHERE entities_fts MATCH ?1 LIMIT ?2",
                rusqlite::params![fts_query, max_results],
            )?
        }
    } else if let Some(et) = entity_type {
        query_entities(
            db,
            "SELECT id, entity_type, name, properties, tags, created_at \
             FROM entities WHERE entity_type = ?1 LIMIT ?2",
            rusqlite::params![et, max_results],
        )?
    } else {
        query_entities(
            db,
            "SELECT id, entity_type, name, properties, tags, created_at \
             FROM entities ORDER BY updated_at DESC LIMIT ?1",
            rusqlite::params![max_results],
        )?
    };

    Ok(entities)
}

fn action_merge_entity(db: &rusqlite::Connection, params: &Value) -> Result<Value> {
    let id = params
        .get("entity_id")
        .and_then(|v| v.as_str())
        .ok_or_else(|| Error::Tool("entity_id is required for merge_entity".into()))?;

    // Check if entity exists
    let exists: bool = db
        .query_row(
            "SELECT COUNT(*) FROM entities WHERE id = ?1",
            rusqlite::params![id],
            |row| row.get::<_, i64>(0),
        )
        .map(|c| c > 0)
        .unwrap_or(false);

    if exists {
        // Update existing
        action_update_entity(db, params)
    } else {
        // Create new
        action_add_entity(db, params)
    }
}

// ─── Relation operations ────────────────────────────────────────────────────

fn action_add_relation(db: &rusqlite::Connection, params: &Value) -> Result<Value> {
    let source_id = params
        .get("source_id")
        .and_then(|v| v.as_str())
        .ok_or_else(|| Error::Tool("source_id is required for add_relation".into()))?;
    let target_id = params
        .get("target_id")
        .and_then(|v| v.as_str())
        .ok_or_else(|| Error::Tool("target_id is required for add_relation".into()))?;
    let relation_type = params
        .get("relation_type")
        .and_then(|v| v.as_str())
        .unwrap_or("related_to");
    let default_props = json!({});
    let properties = params.get("properties").unwrap_or(&default_props);
    let bidirectional = params
        .get("bidirectional")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);

    let props_str = serde_json::to_string(properties).unwrap_or_else(|_| "{}".to_string());

    // Verify both entities exist
    let source_exists: bool = db
        .query_row(
            "SELECT COUNT(*) FROM entities WHERE id = ?1",
            rusqlite::params![source_id],
            |row| row.get::<_, i64>(0),
        )
        .map(|c| c > 0)
        .unwrap_or(false);
    if !source_exists {
        return Err(Error::Tool(format!(
            "Source entity '{}' not found",
            source_id
        )));
    }

    let target_exists: bool = db
        .query_row(
            "SELECT COUNT(*) FROM entities WHERE id = ?1",
            rusqlite::params![target_id],
            |row| row.get::<_, i64>(0),
        )
        .map(|c| c > 0)
        .unwrap_or(false);
    if !target_exists {
        return Err(Error::Tool(format!(
            "Target entity '{}' not found",
            target_id
        )));
    }

    let id = uuid::Uuid::new_v4().to_string();
    let tx = db
        .unchecked_transaction()
        .map_err(|e| Error::Tool(format!("Failed to begin relation transaction: {}", e)))?;
    tx.execute(
        "INSERT INTO relations (id, source_id, target_id, relation_type, properties) VALUES (?1, ?2, ?3, ?4, ?5)",
        rusqlite::params![id, source_id, target_id, relation_type, props_str],
    ).map_err(|e| Error::Tool(format!("Failed to add relation: {}", e)))?;

    let mut result = json!({
        "status": "created",
        "relation_id": id,
        "source_id": source_id,
        "target_id": target_id,
        "relation_type": relation_type,
    });

    if bidirectional {
        let reverse_id = uuid::Uuid::new_v4().to_string();
        tx.execute(
            "INSERT INTO relations (id, source_id, target_id, relation_type, properties) VALUES (?1, ?2, ?3, ?4, ?5)",
            rusqlite::params![reverse_id, target_id, source_id, relation_type, props_str],
        ).map_err(|e| Error::Tool(format!("Failed to add reverse relation: {}", e)))?;
        result["reverse_relation_id"] = json!(reverse_id);
        result["bidirectional"] = json!(true);
    }

    tx.commit()
        .map_err(|e| Error::Tool(format!("Failed to commit relation: {}", e)))?;

    Ok(result)
}

fn action_get_relations(db: &rusqlite::Connection, params: &Value) -> Result<Value> {
    let entity_id = params
        .get("entity_id")
        .or(params.get("source_id"))
        .and_then(|v| v.as_str());
    let relation_type = params.get("relation_type").and_then(|v| v.as_str());
    let direction = params
        .get("direction")
        .and_then(|v| v.as_str())
        .unwrap_or("both");

    let relations = if let Some(eid) = entity_id {
        get_entity_relations(db, eid, direction)?
    } else if let Some(rt) = relation_type {
        query_relations_full(
            db,
            "SELECT r.id, r.source_id, r.target_id, r.relation_type, r.properties, r.created_at, \
             s.name as source_name, t.name as target_name \
             FROM relations r \
             LEFT JOIN entities s ON r.source_id = s.id \
             LEFT JOIN entities t ON r.target_id = t.id \
             WHERE r.relation_type = ?1 LIMIT 100",
            rusqlite::params![rt],
        )?
    } else {
        let sql =
            "SELECT r.id, r.source_id, r.target_id, r.relation_type, r.properties, r.created_at, \
             s.name as source_name, t.name as target_name \
             FROM relations r \
             LEFT JOIN entities s ON r.source_id = s.id \
             LEFT JOIN entities t ON r.target_id = t.id \
             LIMIT 100";
        query_relations_full(db, sql, [])?
    };

    // Filter by relation_type if both entity_id and relation_type are specified
    let filtered = if let (Some(_), Some(rt)) = (entity_id, relation_type) {
        relations
            .into_iter()
            .filter(|r| r.get("relation_type").and_then(|v| v.as_str()) == Some(rt))
            .collect()
    } else {
        relations
    };

    Ok(json!({"relations": filtered, "count": filtered.len()}))
}

fn action_delete_relation(db: &rusqlite::Connection, params: &Value) -> Result<Value> {
    let id = params
        .get("relation_id")
        .and_then(|v| v.as_str())
        .ok_or_else(|| Error::Tool("relation_id is required for delete_relation".into()))?;

    let affected = db
        .execute("DELETE FROM relations WHERE id = ?1", rusqlite::params![id])
        .map_err(|e| Error::Tool(format!("Delete failed: {}", e)))?;

    Ok(json!({
        "status": if affected > 0 { "deleted" } else { "not_found" },
        "relation_id": id,
    }))
}

// ─── Graph traversal ────────────────────────────────────────────────────────

fn action_find_path(db: &rusqlite::Connection, params: &Value) -> Result<Value> {
    let source_id = params
        .get("source_id")
        .and_then(|v| v.as_str())
        .ok_or_else(|| Error::Tool("source_id is required for find_path".into()))?;
    let target_id = params
        .get("target_id")
        .and_then(|v| v.as_str())
        .ok_or_else(|| Error::Tool("target_id is required for find_path".into()))?;
    let max_depth = params.get("depth").and_then(|v| v.as_u64()).unwrap_or(2) as usize;

    if source_id == target_id {
        let exists: bool = db
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM entities WHERE id = ?1)",
                [source_id],
                |row| row.get(0),
            )
            .map_err(|e| Error::Tool(format!("Query error: {}", e)))?;
        if exists {
            return Ok(
                json!({"found":true,"source_id":source_id,"target_id":target_id,"path":[{"entity_id":source_id}],"length":0}),
            );
        }
    }

    // BFS shortest path
    let mut visited = std::collections::HashSet::new();
    let mut queue = std::collections::VecDeque::new();
    let mut parent: std::collections::HashMap<String, (String, String, String)> =
        std::collections::HashMap::new(); // node -> (parent, relation_id, relation_type)

    visited.insert(source_id.to_string());
    queue.push_back((source_id.to_string(), 0usize));

    let mut found = false;

    // Prepared once: the statement is identical for every node, and BFS over a
    // large graph visits each node at most once, so re-preparing per node paid
    // the parse cost O(nodes) times (P3-052).
    let mut neighbor_stmt = db
        .prepare(
            "SELECT id, source_id, target_id, relation_type FROM relations \
             WHERE source_id = ?1 OR target_id = ?1",
        )
        .map_err(|e| Error::Tool(format!("Query error: {}", e)))?;

    while let Some((current, depth)) = queue.pop_front() {
        if depth >= max_depth {
            continue;
        }

        // Get neighbors (both directions)
        let neighbors: Vec<(String, String, String)> = neighbor_stmt
            .query_map(rusqlite::params![current], |row| {
                let rel_id: String = row.get(0)?;
                let src: String = row.get(1)?;
                let tgt: String = row.get(2)?;
                let rel_type: String = row.get(3)?;
                let neighbor = if src == current { tgt } else { src };
                Ok((neighbor, rel_id, rel_type))
            })
            .map_err(|e| Error::Tool(format!("Query error: {}", e)))?
            .filter_map(|r| r.ok())
            .collect();

        for (neighbor, rel_id, rel_type) in neighbors {
            if visited.contains(&neighbor) {
                continue;
            }
            visited.insert(neighbor.clone());
            parent.insert(neighbor.clone(), (current.clone(), rel_id, rel_type));

            if neighbor == target_id {
                found = true;
                break;
            }
            queue.push_back((neighbor, depth + 1));
        }

        if found {
            break;
        }
    }

    if !found {
        return Ok(json!({
            "found": false,
            "source_id": source_id,
            "target_id": target_id,
            "max_depth": max_depth,
        }));
    }

    // Reconstruct path
    let mut path = Vec::new();
    let mut current = target_id.to_string();
    while current != source_id {
        if let Some((prev, rel_id, rel_type)) = parent.get(&current) {
            path.push(json!({
                "entity_id": current,
                "relation_id": rel_id,
                "relation_type": rel_type,
                "from": prev,
            }));
            current = prev.clone();
        } else {
            break;
        }
    }
    path.reverse();

    // Enrich with entity names
    let mut enriched_path = vec![get_entity_brief(db, source_id)];
    for step in &path {
        let eid = step["entity_id"].as_str().unwrap_or("");
        let mut node = get_entity_brief(db, eid);
        node["via_relation"] = step["relation_type"].clone();
        enriched_path.push(node);
    }

    Ok(json!({
        "found": true,
        "path": enriched_path,
        "length": path.len(),
        "source_id": source_id,
        "target_id": target_id,
    }))
}

fn action_subgraph(db: &rusqlite::Connection, params: &Value) -> Result<Value> {
    let entity_id = params
        .get("entity_id")
        .and_then(|v| v.as_str())
        .ok_or_else(|| Error::Tool("entity_id is required for subgraph".into()))?;
    let depth = params.get("depth").and_then(|v| v.as_u64()).unwrap_or(2) as usize;
    let format = params
        .get("format")
        .and_then(|v| v.as_str())
        .unwrap_or("json");

    // BFS to collect neighborhood
    let mut visited = std::collections::HashSet::new();
    let mut queue = std::collections::VecDeque::new();
    let mut entities = Vec::new();
    let mut relations = Vec::new();

    visited.insert(entity_id.to_string());
    queue.push_back((entity_id.to_string(), 0usize));

    while let Some((current, d)) = queue.pop_front() {
        entities.push(get_entity_brief(db, &current));

        if d >= depth {
            continue;
        }

        let mut stmt = db.prepare(
            "SELECT id, source_id, target_id, relation_type, properties FROM relations WHERE source_id = ?1 OR target_id = ?1"
        ).map_err(|e| Error::Tool(format!("Query error: {}", e)))?;

        let rels: Vec<(String, String, String, String, String)> = stmt
            .query_map(rusqlite::params![current], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, String>(4)?,
                ))
            })
            .map_err(|e| Error::Tool(format!("Query error: {}", e)))?
            .filter_map(|r| r.ok())
            .collect();

        for (rel_id, src, tgt, rel_type, _props) in rels {
            let neighbor = if src == current { &tgt } else { &src };
            relations.push(json!({
                "id": rel_id,
                "source_id": src,
                "target_id": tgt,
                "relation_type": rel_type,
            }));
            if !visited.contains(neighbor) {
                visited.insert(neighbor.clone());
                queue.push_back((neighbor.clone(), d + 1));
            }
        }
    }

    // Deduplicate relations
    let mut seen_rels = std::collections::HashSet::new();
    relations.retain(|r| {
        let id = r["id"].as_str().unwrap_or("");
        seen_rels.insert(id.to_string())
    });

    match format {
        "dot" => {
            let dot = export_dot(&entities, &relations);
            Ok(
                json!({"format": "dot", "content": dot, "entities": entities.len(), "relations": relations.len()}),
            )
        }
        "mermaid" => {
            let mermaid = export_mermaid(&entities, &relations);
            Ok(
                json!({"format": "mermaid", "content": mermaid, "entities": entities.len(), "relations": relations.len()}),
            )
        }
        _ => Ok(json!({
            "center": entity_id,
            "depth": depth,
            "entities": entities,
            "relations": relations,
            "entity_count": entities.len(),
            "relation_count": relations.len(),
        })),
    }
}

// ─── Stats & Export ─────────────────────────────────────────────────────────

fn action_stats(db: &rusqlite::Connection) -> Result<Value> {
    let entity_count: i64 = db
        .query_row("SELECT COUNT(*) FROM entities", [], |row| row.get(0))
        .unwrap_or(0);
    let relation_count: i64 = db
        .query_row("SELECT COUNT(*) FROM relations", [], |row| row.get(0))
        .unwrap_or(0);

    // Entity types distribution
    let mut stmt = db.prepare("SELECT entity_type, COUNT(*) FROM entities GROUP BY entity_type ORDER BY COUNT(*) DESC")
        .map_err(|e| Error::Tool(format!("Query error: {}", e)))?;
    let types: Vec<Value> = stmt
        .query_map([], |row| {
            Ok(json!({"type": row.get::<_, String>(0)?, "count": row.get::<_, i64>(1)?}))
        })
        .map_err(|e| Error::Tool(format!("Query error: {}", e)))?
        .filter_map(|r| r.ok())
        .collect();

    // Relation types distribution
    let mut stmt = db.prepare("SELECT relation_type, COUNT(*) FROM relations GROUP BY relation_type ORDER BY COUNT(*) DESC")
        .map_err(|e| Error::Tool(format!("Query error: {}", e)))?;
    let rel_types: Vec<Value> = stmt
        .query_map([], |row| {
            Ok(json!({"type": row.get::<_, String>(0)?, "count": row.get::<_, i64>(1)?}))
        })
        .map_err(|e| Error::Tool(format!("Query error: {}", e)))?
        .filter_map(|r| r.ok())
        .collect();

    // Most connected entities
    let mut stmt = db
        .prepare(
            "SELECT e.id, e.name, e.entity_type, \
         (SELECT COUNT(*) FROM relations WHERE source_id = e.id OR target_id = e.id) as degree \
         FROM entities e ORDER BY degree DESC LIMIT 10",
        )
        .map_err(|e| Error::Tool(format!("Query error: {}", e)))?;
    let top_entities: Vec<Value> = stmt
        .query_map([], |row| {
            Ok(json!({
                "id": row.get::<_, String>(0)?,
                "name": row.get::<_, String>(1)?,
                "type": row.get::<_, String>(2)?,
                "degree": row.get::<_, i64>(3)?,
            }))
        })
        .map_err(|e| Error::Tool(format!("Query error: {}", e)))?
        .filter_map(|r| r.ok())
        .collect();

    Ok(json!({
        "entity_count": entity_count,
        "relation_count": relation_count,
        "entity_types": types,
        "relation_types": rel_types,
        "most_connected": top_entities,
    }))
}

fn action_export(db: &rusqlite::Connection, params: &Value) -> Result<Value> {
    let format = params
        .get("format")
        .and_then(|v| v.as_str())
        .unwrap_or("json");

    let (content, entities, relations) = export_graph(db, format, None)?;
    Ok(json!({"format": format, "content": content, "entities": entities, "relations": relations}))
}

fn export_graph(
    db: &Connection,
    format: &str,
    name: Option<&str>,
) -> Result<(String, usize, usize)> {
    // Get all entities and relations
    let entities = query_entities(
        db,
        "SELECT id, entity_type, name, properties, tags, created_at FROM entities",
        [],
    )?;
    let relations = query_relations_full(
        db,
        "SELECT r.id, r.source_id, r.target_id, r.relation_type, r.properties, r.created_at, \
         s.name as source_name, t.name as target_name \
         FROM relations r \
         LEFT JOIN entities s ON r.source_id = s.id \
         LEFT JOIN entities t ON r.target_id = t.id",
        [],
    )?;

    let content = match format {
        "dot" => export_dot(&entities, &relations),
        "mermaid" => export_mermaid(&entities, &relations),
        _ => {
            let mut graph = json!({"entities": entities, "relations": relations});
            if let Some(name) = name {
                graph["graph"] = json!(name);
            }
            serde_json::to_string_pretty(&graph).map_err(|err| Error::Tool(err.to_string()))?
        }
    };

    Ok((content, entities.len(), relations.len()))
}

fn action_query(db: &rusqlite::Connection, params: &Value) -> Result<Value> {
    let query = params
        .get("query")
        .and_then(|v| v.as_str())
        .ok_or_else(|| Error::Tool("query is required".into()))?;
    let max_results = params
        .get("max_results")
        .and_then(|v| v.as_u64())
        .unwrap_or(50)
        .min(MAX_QUERY_RESULTS) as i64;

    // Simple pattern matching: "entity_type:person" or "tag:important" or free text
    if query.starts_with("type:") || query.starts_with("entity_type:") {
        let et = query.split_once(':').map(|x| x.1).unwrap_or("");
        let entities = query_entities(
            db,
            "SELECT id, entity_type, name, properties, tags, created_at \
             FROM entities WHERE entity_type = ?1 LIMIT ?2",
            rusqlite::params![et, max_results],
        )?;
        Ok(json!({"entities": entities, "count": entities.len()}))
    } else if query.starts_with("tag:") {
        let tag = query.split_once(':').map(|x| x.1).unwrap_or("");
        let tag_pattern = format!("%\"{}%", tag);
        let entities = query_entities(
            db,
            "SELECT id, entity_type, name, properties, tags, created_at \
             FROM entities WHERE tags LIKE ?1 LIMIT ?2",
            rusqlite::params![tag_pattern, max_results],
        )?;
        Ok(json!({"entities": entities, "count": entities.len()}))
    } else if query.starts_with("relation:") {
        let rt = query.split_once(':').map(|x| x.1).unwrap_or("");
        let relations = query_relations_full(
            db,
            "SELECT r.id, r.source_id, r.target_id, r.relation_type, r.properties, r.created_at, \
             s.name as source_name, t.name as target_name \
             FROM relations r \
             LEFT JOIN entities s ON r.source_id = s.id \
             LEFT JOIN entities t ON r.target_id = t.id \
             WHERE r.relation_type = ?1 LIMIT ?2",
            rusqlite::params![rt, max_results],
        )?;
        Ok(json!({"relations": relations, "count": relations.len()}))
    } else {
        // Full-text search
        action_search_entities(db, params)
    }
}

// ─── Helpers ────────────────────────────────────────────────────────────────

fn query_entities<P: rusqlite::Params>(
    db: &rusqlite::Connection,
    sql: &str,
    params: P,
) -> Result<Vec<Value>> {
    let mut stmt = db
        .prepare(sql)
        .map_err(|e| Error::Tool(format!("Query error: {}", e)))?;
    let entities: Vec<Value> = stmt
        .query_map(params, |row| {
            let props_str: String = row.get(3)?;
            let tags_str: String = row.get(4)?;
            Ok(json!({
                "id": row.get::<_, String>(0)?,
                "entity_type": row.get::<_, String>(1)?,
                "name": row.get::<_, String>(2)?,
                "properties": serde_json::from_str::<Value>(&props_str).unwrap_or(json!({})),
                "tags": serde_json::from_str::<Value>(&tags_str).unwrap_or(json!([])),
                "created_at": row.get::<_, String>(5)?,
            }))
        })
        .map_err(|e| Error::Tool(format!("Query error: {}", e)))?
        .filter_map(|r| r.ok())
        .collect();
    Ok(entities)
}

fn query_relations_full<P: rusqlite::Params>(
    db: &rusqlite::Connection,
    sql: &str,
    params: P,
) -> Result<Vec<Value>> {
    let mut stmt = db
        .prepare(sql)
        .map_err(|e| Error::Tool(format!("Query error: {}", e)))?;
    let relations: Vec<Value> = stmt
        .query_map(params, |row| {
            let props_str: String = row.get(4)?;
            Ok(json!({
                "id": row.get::<_, String>(0)?,
                "source_id": row.get::<_, String>(1)?,
                "target_id": row.get::<_, String>(2)?,
                "relation_type": row.get::<_, String>(3)?,
                "properties": serde_json::from_str::<Value>(&props_str).unwrap_or(json!({})),
                "created_at": row.get::<_, String>(5)?,
                "source_name": row.get::<_, String>(6).unwrap_or_default(),
                "target_name": row.get::<_, String>(7).unwrap_or_default(),
            }))
        })
        .map_err(|e| Error::Tool(format!("Query error: {}", e)))?
        .filter_map(|r| r.ok())
        .collect();
    Ok(relations)
}

fn get_entity_relations(
    db: &rusqlite::Connection,
    entity_id: &str,
    direction: &str,
) -> Result<Vec<Value>> {
    let sql = match direction {
        "outgoing" => {
            "SELECT r.id, r.source_id, r.target_id, r.relation_type, r.properties, r.created_at, \
             s.name, t.name FROM relations r \
             LEFT JOIN entities s ON r.source_id = s.id LEFT JOIN entities t ON r.target_id = t.id \
             WHERE r.source_id = ?1"
        }
        "incoming" => {
            "SELECT r.id, r.source_id, r.target_id, r.relation_type, r.properties, r.created_at, \
             s.name, t.name FROM relations r \
             LEFT JOIN entities s ON r.source_id = s.id LEFT JOIN entities t ON r.target_id = t.id \
             WHERE r.target_id = ?1"
        }
        _ => {
            "SELECT r.id, r.source_id, r.target_id, r.relation_type, r.properties, r.created_at, \
             s.name, t.name FROM relations r \
             LEFT JOIN entities s ON r.source_id = s.id LEFT JOIN entities t ON r.target_id = t.id \
             WHERE r.source_id = ?1 OR r.target_id = ?1"
        }
    };
    query_relations_full(db, sql, rusqlite::params![entity_id])
}

fn get_entity_brief(db: &rusqlite::Connection, id: &str) -> Value {
    db.query_row(
        "SELECT id, entity_type, name FROM entities WHERE id = ?1",
        rusqlite::params![id],
        |row| {
            Ok(json!({
                "id": row.get::<_, String>(0)?,
                "entity_type": row.get::<_, String>(1)?,
                "name": row.get::<_, String>(2)?,
            }))
        },
    )
    .unwrap_or(json!({"id": id, "name": "unknown"}))
}

fn export_dot(entities: &[Value], relations: &[Value]) -> String {
    let mut dot = String::from(
        "digraph KnowledgeGraph {\n  rankdir=LR;\n  node [shape=box, style=rounded];\n\n",
    );
    for e in entities {
        let id = e["id"].as_str().unwrap_or("");
        let name = e["name"].as_str().unwrap_or(id);
        let etype = e["entity_type"].as_str().unwrap_or("");
        let label = if etype.is_empty() {
            name.to_string()
        } else {
            format!("{}\\n[{}]", name, etype)
        };
        dot.push_str(&format!(
            "  \"{}\" [label=\"{}\"];\n",
            id,
            label.replace('"', "\\\"")
        ));
    }
    dot.push('\n');
    for r in relations {
        let src = r["source_id"].as_str().unwrap_or("");
        let tgt = r["target_id"].as_str().unwrap_or("");
        let rtype = r["relation_type"].as_str().unwrap_or("");
        dot.push_str(&format!(
            "  \"{}\" -> \"{}\" [label=\"{}\"];\n",
            src, tgt, rtype
        ));
    }
    dot.push_str("}\n");
    dot
}

fn export_mermaid(entities: &[Value], relations: &[Value]) -> String {
    /// Entity names come from user/model input and are interpolated into a
    /// quoted Mermaid label. Escape the characters that terminate the label
    /// (`"`, `[`, `]`) using Mermaid's entity syntax.
    fn mermaid_label(value: &str) -> String {
        value
            .replace('"', "#quot;")
            .replace('[', "#91;")
            .replace(']', "#93;")
    }

    let mut md = String::from("graph LR\n");
    for e in entities {
        let id = e["id"].as_str().unwrap_or("");
        let name = e["name"].as_str().unwrap_or(id);
        // Sanitize for mermaid (replace special chars)
        let safe_id = id.replace(['-', ' '], "_");
        md.push_str(&format!("  {}[\"{}\"]\n", safe_id, mermaid_label(name)));
    }
    for r in relations {
        let src = r["source_id"]
            .as_str()
            .unwrap_or("")
            .replace(['-', ' '], "_");
        let tgt = r["target_id"]
            .as_str()
            .unwrap_or("")
            .replace(['-', ' '], "_");
        let rtype = r["relation_type"].as_str().unwrap_or("");
        if rtype.is_empty() {
            md.push_str(&format!("  {} --> {}\n", src, tgt));
        } else {
            md.push_str(&format!(
                "  {} -->|\"{}\"| {}\n",
                src,
                tgt,
                mermaid_label(rtype)
            ));
        }
    }
    md
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn p3_mermaid_labels_escape_quotes_and_brackets() {
        let entities = vec![json!({"id":"a-1","name":"a\"b[c]d"})];
        let relations = vec![json!({"source_id":"a-1","target_id":"a-1","relation_type":"r\"x"})];
        let out = export_mermaid(&entities, &relations);
        assert!(out.contains("#quot;b#91;c#93;d"), "{out}");
        assert!(out.contains("r#quot;x"), "{out}");
    }

    #[test]
    fn p3_bidirectional_insert_is_atomic() {
        let db = rusqlite::Connection::open_in_memory().unwrap();
        init_schema(&db).unwrap();
        for id in ["a", "b"] {
            action_add_entity(&db, &json!({"entity_id":id,"entity_type":"test","name":id}))
                .unwrap();
        }
        db.execute_batch("CREATE TRIGGER reject_reverse BEFORE INSERT ON relations WHEN NEW.source_id = 'b' BEGIN SELECT RAISE(ABORT, 'reverse rejected'); END;").unwrap();
        assert!(action_add_relation(
            &db,
            &json!({"source_id":"a","target_id":"b","relation_type":"links","bidirectional":true})
        )
        .is_err());
        let count: i64 = db
            .query_row("SELECT COUNT(*) FROM relations", [], |row| row.get(0))
            .unwrap();
        assert_eq!(count, 0);
    }

    #[test]
    fn p3_self_path_exists_only_for_existing_entity() {
        let db = rusqlite::Connection::open_in_memory().unwrap();
        init_schema(&db).unwrap();
        action_add_entity(
            &db,
            &json!({"entity_id":"a","entity_type":"test","name":"A"}),
        )
        .unwrap();
        assert_eq!(
            action_find_path(&db, &json!({"source_id":"a","target_id":"a"})).unwrap()["found"],
            true
        );
        assert_eq!(
            action_find_path(&db, &json!({"source_id":"missing","target_id":"missing"})).unwrap()
                ["found"],
            false
        );
    }

    #[test]
    fn p3_find_path_default_depth_matches_schema() {
        let db = rusqlite::Connection::open_in_memory().unwrap();
        init_schema(&db).unwrap();
        for id in ["a", "b", "c", "d"] {
            action_add_entity(&db, &json!({"entity_id":id,"entity_type":"test","name":id}))
                .unwrap();
        }
        for (a, b) in [("a", "b"), ("b", "c"), ("c", "d")] {
            action_add_relation(
                &db,
                &json!({"source_id":a,"target_id":b,"relation_type":"links"}),
            )
            .unwrap();
        }
        assert_eq!(
            action_find_path(&db, &json!({"source_id":"a","target_id":"d"})).unwrap()["found"],
            false
        );
        assert_eq!(
            action_find_path(&db, &json!({"source_id":"a","target_id":"d","depth":3})).unwrap()
                ["found"],
            true
        );
    }

    #[test]
    fn test_in_memory_graph_operations() {
        let db = rusqlite::Connection::open_in_memory().unwrap();
        init_schema(&db).unwrap();

        // Add entities
        let r1 = action_add_entity(
            &db,
            &json!({
                "entity_id": "alice", "entity_type": "person", "name": "Alice",
                "properties": {"age": 30}, "tags": ["engineer"]
            }),
        )
        .unwrap();
        assert_eq!(r1["status"], "created");

        let r2 = action_add_entity(
            &db,
            &json!({
                "entity_id": "bob", "entity_type": "person", "name": "Bob"
            }),
        )
        .unwrap();
        assert_eq!(r2["status"], "created");

        let r3 = action_add_entity(
            &db,
            &json!({
                "entity_id": "rust", "entity_type": "skill", "name": "Rust Programming"
            }),
        )
        .unwrap();
        assert_eq!(r3["status"], "created");

        // Add relations
        let rel1 = action_add_relation(
            &db,
            &json!({
                "source_id": "alice", "target_id": "bob", "relation_type": "knows"
            }),
        )
        .unwrap();
        assert_eq!(rel1["status"], "created");

        let rel2 = action_add_relation(
            &db,
            &json!({
                "source_id": "alice", "target_id": "rust", "relation_type": "has_skill"
            }),
        )
        .unwrap();
        assert_eq!(rel2["status"], "created");

        // Get entity with relations
        let entity = action_get_entity(&db, &json!({"entity_id": "alice"})).unwrap();
        assert_eq!(entity["entity"]["name"], "Alice");
        assert!(entity["relations"].as_array().unwrap().len() >= 2);

        // Search
        let search = action_search_entities(&db, &json!({"query": "Alice"})).unwrap();
        assert!(search["count"].as_u64().unwrap() >= 1);

        // Find path
        let path =
            action_find_path(&db, &json!({"source_id": "bob", "target_id": "rust"})).unwrap();
        assert_eq!(path["found"], true);
        assert!(path["length"].as_u64().unwrap() >= 1);

        // Stats
        let stats = action_stats(&db).unwrap();
        assert_eq!(stats["entity_count"], 3);
        assert_eq!(stats["relation_count"], 2);

        // Subgraph
        let sg = action_subgraph(&db, &json!({"entity_id": "alice", "depth": 1})).unwrap();
        assert!(sg["entity_count"].as_u64().unwrap() >= 2);

        // Export mermaid
        let mermaid = action_subgraph(
            &db,
            &json!({"entity_id": "alice", "depth": 2, "format": "mermaid"}),
        )
        .unwrap();
        assert!(mermaid["content"].as_str().unwrap().contains("graph LR"));

        // Update entity
        let upd = action_update_entity(&db, &json!({"entity_id": "alice", "name": "Alice Smith"}))
            .unwrap();
        assert_eq!(upd["status"], "updated");

        // Delete relation
        let rel_id = rel1["relation_id"].as_str().unwrap();
        let del_rel = action_delete_relation(&db, &json!({"relation_id": rel_id})).unwrap();
        assert_eq!(del_rel["status"], "deleted");

        // Delete entity
        let del = action_delete_entity(&db, &json!({"entity_id": "bob"})).unwrap();
        assert_eq!(del["status"], "deleted");

        // Verify stats after deletion
        let stats2 = action_stats(&db).unwrap();
        assert_eq!(stats2["entity_count"], 2);
    }

    #[test]
    fn test_get_relations_does_not_allow_entity_id_sql_injection() {
        let db = rusqlite::Connection::open_in_memory().unwrap();
        init_schema(&db).unwrap();

        action_add_entity(
            &db,
            &json!({"entity_id": "alice", "entity_type": "person", "name": "Alice"}),
        )
        .unwrap();
        action_add_entity(
            &db,
            &json!({"entity_id": "bob", "entity_type": "person", "name": "Bob"}),
        )
        .unwrap();
        action_add_relation(
            &db,
            &json!({
                "source_id": "alice",
                "target_id": "bob",
                "relation_type": "knows"
            }),
        )
        .unwrap();

        let result = action_get_relations(
            &db,
            &json!({"entity_id": "x' OR '1'='1", "direction": "both"}),
        )
        .unwrap();

        assert_eq!(result["count"], 0);
        assert!(result["relations"].as_array().unwrap().is_empty());
    }

    #[test]
    fn test_search_entities_does_not_allow_entity_type_sql_injection() {
        let db = rusqlite::Connection::open_in_memory().unwrap();
        init_schema(&db).unwrap();
        action_add_entity(
            &db,
            &json!({"entity_id": "alice", "entity_type": "person", "name": "Alice"}),
        )
        .unwrap();

        let result = action_search_entities(
            &db,
            &json!({"entity_type": "x' OR '1'='1", "max_results": 50}),
        )
        .unwrap();

        assert_eq!(result["count"], 0);
    }

    #[test]
    fn test_pattern_query_does_not_allow_relation_type_sql_injection() {
        let db = rusqlite::Connection::open_in_memory().unwrap();
        init_schema(&db).unwrap();
        action_add_entity(
            &db,
            &json!({"entity_id": "alice", "entity_type": "person", "name": "Alice"}),
        )
        .unwrap();
        action_add_entity(
            &db,
            &json!({"entity_id": "bob", "entity_type": "person", "name": "Bob"}),
        )
        .unwrap();
        action_add_relation(
            &db,
            &json!({
                "source_id": "alice",
                "target_id": "bob",
                "relation_type": "knows"
            }),
        )
        .unwrap();

        let result = action_query(
            &db,
            &json!({"query": "relation:x' OR '1'='1", "max_results": 50}),
        )
        .unwrap();

        assert_eq!(result["count"], 0);
    }

    #[test]
    fn test_merge_entity() {
        let db = rusqlite::Connection::open_in_memory().unwrap();
        init_schema(&db).unwrap();

        // First merge creates
        let r1 = action_merge_entity(
            &db,
            &json!({"entity_id": "test1", "name": "Test", "entity_type": "thing"}),
        )
        .unwrap();
        assert_eq!(r1["status"], "created");

        // Second merge updates
        let r2 = action_merge_entity(&db, &json!({"entity_id": "test1", "name": "Test Updated"}))
            .unwrap();
        assert_eq!(r2["status"], "updated");
    }

    #[test]
    fn test_export_dot() {
        let entities = vec![json!({"id": "a", "name": "A", "entity_type": "node"})];
        let relations = vec![json!({"source_id": "a", "target_id": "b", "relation_type": "links"})];
        let dot = export_dot(&entities, &relations);
        assert!(dot.contains("digraph"));
        assert!(dot.contains("\"a\""));
    }
}
#[cfg(test)]
mod reader_tests {
    use super::*;

    #[test]
    fn missing_default_is_lazy_and_isolated_by_workspace_and_name() {
        let root = tempfile::tempdir().unwrap();
        let paths = Paths::with_base(root.path().to_owned());
        let reader = open_default(&paths).unwrap();
        assert!(reader.search("Alice", 5).unwrap().is_empty());
        assert!(!paths.workspace().exists());
        for (scope, graph) in [
            (paths.for_agent("other"), "default"),
            (paths.clone(), "other"),
        ] {
            execute(
                &scope.workspace(),
                &json!({
                    "action": "add_entity", "graph_name": graph, "name": "Alice"
                }),
            )
            .unwrap();
        }
        assert!(reader.search("Alice", 5).unwrap().is_empty());
        assert!(!paths
            .workspace()
            .join("knowledge_graphs/default.db")
            .exists());
        execute(
            &paths.workspace(),
            &json!({
                "action": "add_entity", "name": "Alice", "properties": {"description": "Engineer"}
            }),
        )
        .unwrap();
        let hits = reader.search("Alice", 5).unwrap();
        assert_eq!(hits.len(), 1);
        assert!(hits[0].contains("Engineer"));
        assert!(reader.search("  ", 5).unwrap().is_empty());
        assert!(reader.search("Alice", 0).unwrap().is_empty());
    }

    #[test]
    fn named_reader_uses_tool_schema_without_write_access() {
        let root = tempfile::tempdir().unwrap();
        let paths = Paths::with_base(root.path().to_owned());
        execute(
            &paths.workspace(),
            &json!({
                "action": "add_entity", "graph_name": "team", "name": "Alice"
            }),
        )
        .unwrap();
        let reader = open_read_only(&paths, "team").unwrap().unwrap();
        assert!(reader.db.is_readonly(rusqlite::DatabaseName::Main).unwrap());
        assert_eq!(reader.stats().unwrap()["entity_count"], 1);
        assert_eq!(reader.search("Alice", 1).unwrap().len(), 1);
        let export: Value = serde_json::from_str(&reader.export("json").unwrap()).unwrap();
        assert_eq!(export["graph"], "team");
        assert_eq!(export["entities"][0]["name"], "Alice");
        assert_eq!(list_graphs(&paths).unwrap()[0].0, "team");
    }

    #[test]
    fn search_caps_large_limits_before_sql_conversion() {
        let root = tempfile::tempdir().unwrap();
        let paths = Paths::with_base(root.path().to_owned());
        execute(&paths.workspace(), &json!({"action": "stats"})).unwrap();
        let db = rusqlite::Connection::open(paths.workspace().join("knowledge_graphs/default.db"))
            .unwrap();
        db.execute_batch(
            "WITH RECURSIVE ids(num) AS (VALUES(1) UNION ALL SELECT num+1 FROM ids WHERE num<1001)
            INSERT INTO entities(id,name) SELECT num,'Alice' FROM ids",
        )
        .unwrap();
        let reader = open_default(&paths).unwrap();
        assert_eq!(reader.search("Alice", 2).unwrap().len(), 2);
        assert_eq!(reader.search("Alice", usize::MAX).unwrap().len(), 1000);
    }

    #[cfg(unix)]
    #[test]
    fn rejects_directory_and_database_symlinks_and_traversal() {
        use std::os::unix::fs::symlink;
        let root = tempfile::tempdir().unwrap();
        let paths = Paths::with_base(root.path().to_owned());
        let workspace = paths.workspace();
        let dir = workspace.join("knowledge_graphs");
        std::fs::create_dir(&workspace).unwrap();
        assert!(open_read_only(&paths, "../other").is_err());
        symlink(root.path(), &dir).unwrap();
        assert!(open_default(&paths).is_err());
        assert!(list_graphs(&paths).is_err());
        std::fs::remove_file(&dir).unwrap();
        std::fs::create_dir(&dir).unwrap();
        symlink(root.path().join("outside.db"), dir.join("default.db")).unwrap();
        assert!(open_default(&paths).is_err());
        assert!(execute(&workspace, &json!({"action": "stats"})).is_err());
        assert!(!root.path().join("outside.db").exists());
    }
}
