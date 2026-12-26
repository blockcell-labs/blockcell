use super::{field, Access};
use crate::plugins::registry::STORAGE_QUOTA;
use rusqlite::{
    hooks::{AuthAction, AuthContext, Authorization},
    limits::Limit,
    params,
    types::{Value as SqlValue, ValueRef},
    Connection, OptionalExtension,
};
use serde_json::{json, Value};
use std::time::{Duration, Instant};

fn valid_path(path: &str) -> bool {
    path.len() <= 240
        && !path.contains('\\')
        && !path.chars().any(char::is_control)
        && path.split('/').all(|part| !matches!(part, "" | "." | ".."))
}

fn failure(_: rusqlite::Error) -> String {
    "插件数据访问失败".into()
}

pub(super) fn handle(access: &Access, method: &str, args: &Value) -> Result<Value, String> {
    let database = method.starts_with("db.");
    access.require(if database { "db.sqlite" } else { "fs.private" })?;
    let path = field(args, if database { "name" } else { "path" })?;
    if !(valid_path(path) || method == "fs.list" && path.is_empty())
        || database && (path.contains('/') || !path.ends_with(".db"))
    {
        return Err("私有路径无效".into());
    }
    let key = format!("\u{1}{}:{path}", if database { "db" } else { "fs" });
    let installation = access
        .session
        .snapshot
        .installation
        .as_deref()
        .ok_or("缺少数据分区")?;
    let scope = access.scope;
    let transaction = access.registry.0.unchecked_transaction().map_err(failure)?;
    let binding = params![installation, scope, key];
    if method == "fs.list" {
        let prefix = if path.is_empty() {
            key
        } else {
            format!("{key}/")
        };
        let mut statement = transaction.prepare("SELECT key FROM plugin_data WHERE installation=? AND scope=? AND instr(key,?)=1 ORDER BY key LIMIT 1025").map_err(failure)?;
        let names = statement
            .query_map(params![installation, scope, prefix], |row| {
                row.get::<_, String>(0)
            })
            .map_err(failure)?
            .map(|row| row.map(|name| name[4..].to_string()))
            .collect::<Result<Vec<_>, _>>()
            .map_err(failure)?;
        if names.len() > 1024 {
            return Err("请缩小列举目录".into());
        }
        return Ok(json!(names));
    }
    let existing = transaction.query_row("SELECT CAST(value AS BLOB) FROM plugin_data WHERE installation=? AND scope=? AND key=?",binding,|row| row.get::<_,Vec<u8>>(0)).optional().map_err(failure)?;
    let (result, content) = match method {
        "fs.readText" => {
            return Ok(json!(existing
                .map(String::from_utf8)
                .transpose()
                .map_err(|_| "文件不是 UTF-8")?))
        }
        "fs.delete" => (Value::Null, None),
        "fs.writeText" => (Value::Null, Some(field(args, "text")?.as_bytes().to_vec())),
        "db.query" | "db.execute" | "db.transaction" => {
            let (result, bytes) = sql(existing.as_deref(), method, args)?;
            if method == "db.query" {
                return Ok(result);
            }
            (result, Some(bytes))
        }
        _ => return Err("不支持的数据操作".into()),
    };
    if let Some(bytes) = content {
        let used: usize = transaction.query_row("SELECT COALESCE(SUM(length(CAST(key AS BLOB))+length(CAST(value AS BLOB))),0) FROM plugin_data WHERE installation=? AND scope=? AND key<>?",binding,|row|row.get(0)).map_err(failure)?;
        if used + key.len() + bytes.len() > STORAGE_QUOTA {
            return Err("插件私有数据超过 5 MiB".into());
        }
        transaction
            .execute(
                "INSERT OR REPLACE INTO plugin_data VALUES(?,?,?,?)",
                params![installation, scope, key, bytes],
            )
            .map_err(failure)?;
    } else {
        transaction
            .execute(
                "DELETE FROM plugin_data WHERE installation=? AND scope=? AND key=?",
                binding,
            )
            .map_err(failure)?;
    }
    access.check()?;
    transaction.commit().map_err(failure)?;
    Ok(result)
}

fn sql(existing: Option<&[u8]>, method: &str, args: &Value) -> Result<(Value, Vec<u8>), String> {
    let file = tempfile::NamedTempFile::new().map_err(|_| "无法创建临时数据库")?;
    if let Some(bytes) = existing {
        std::fs::write(file.path(), bytes).map_err(|_| "无法恢复数据库")?;
    }
    let database = Connection::open(file.path()).map_err(failure)?;
    database.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA temp_store=MEMORY; PRAGMA journal_mode=MEMORY; PRAGMA max_page_count=1280;").map_err(failure)?;
    use Limit::*;
    for (limit, size) in [
        (SQLITE_LIMIT_ATTACHED, 0),
        (SQLITE_LIMIT_LENGTH, 400 * 1024),
        (SQLITE_LIMIT_SQL_LENGTH, 16384),
        (SQLITE_LIMIT_COLUMN, 128),
        (SQLITE_LIMIT_VARIABLE_NUMBER, 256),
        (SQLITE_LIMIT_EXPR_DEPTH, 64),
        (SQLITE_LIMIT_VDBE_OP, 50000),
        (SQLITE_LIMIT_COMPOUND_SELECT, 16),
    ] {
        database.set_limit(limit, size);
    }
    let deadline = Instant::now() + Duration::from_secs(2);
    database.progress_handler(1000, Some(move || Instant::now() > deadline));
    database.authorizer(Some(|context: AuthContext<'_>| {
        use AuthAction::*;
        match context.action {
            CreateIndex { .. }
            | CreateTable { .. }
            | DropIndex { .. }
            | DropTable { .. }
            | Read { .. }
            | Select
            | Insert { .. }
            | Delete { .. }
            | Update { .. }
            | AlterTable { .. }
            | Reindex { .. }
            | Recursive => Authorization::Allow,
            Function { function_name }
                if !matches!(
                    function_name.to_ascii_lowercase().as_str(),
                    "load_extension" | "readfile" | "writefile" | "fts3_tokenizer" | "sqlite_log"
                ) =>
            {
                Authorization::Allow
            }
            _ => Authorization::Deny,
        }
    }));
    let statements = if method == "db.transaction" {
        args["statements"]
            .as_array()
            .filter(|entries| entries.len() <= 64)
            .ok_or("事务最多 64 条语句")?
            .as_slice()
    } else {
        std::slice::from_ref(args)
    };
    let mut changes = 0;
    for entry in statements {
        let mut statement = database
            .prepare(field(entry, "sql")?)
            .map_err(|_| "SQL 无效或操作被禁止")?;
        let values = entry["params"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|value| {
                Ok(match value {
                    Value::Null => SqlValue::Null,
                    Value::Bool(flag) => SqlValue::Integer(i64::from(*flag)),
                    Value::String(text) => SqlValue::Text(text.clone()),
                    Value::Number(number) => number
                        .as_i64()
                        .map(SqlValue::Integer)
                        .unwrap_or_else(|| SqlValue::Real(number.as_f64().unwrap())),
                    _ => return Err("参数必须为标量"),
                })
            })
            .collect::<Result<Vec<_>, &str>>()?;
        let bindings = rusqlite::params_from_iter(values);
        if method != "db.query" {
            changes += statement
                .execute(bindings)
                .map_err(|_| "SQL 执行失败，修改已撤销")?;
            continue;
        }
        if !statement.readonly() {
            return Err("查询必须只读".into());
        }
        let names = statement
            .column_names()
            .into_iter()
            .map(str::to_owned)
            .collect::<Vec<_>>();
        let mut cursor = statement.query(bindings).map_err(failure)?;
        let mut rows = Vec::new();
        let mut size = 0;
        while let Some(row) = cursor.next().map_err(failure)? {
            let mut item = json!({});
            for (index, name) in names.iter().enumerate() {
                item[name] = match row.get_ref(index).map_err(failure)? {
                    ValueRef::Null => Value::Null,
                    ValueRef::Integer(number) => json!(number),
                    ValueRef::Real(number) => json!(number),
                    ValueRef::Text(text) => {
                        json!(std::str::from_utf8(text).map_err(|_| "无效文本")?)
                    }
                    ValueRef::Blob(_) => return Err("二进制字段请先使用 hex()".into()),
                };
            }
            size += item.to_string().len();
            if size > 400 * 1024 || rows.len() >= 1000 {
                return Err("查询结果过大，请分页".into());
            }
            rows.push(item);
        }
        return Ok((Value::Array(rows), Vec::new()));
    }
    drop(database);
    Ok((
        json!(changes),
        std::fs::read(file.path()).map_err(|_| "无法保存数据库")?,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn isolated_database_and_paths() {
        for path in ["../a", "/tmp/a", "a//b", "a/..", "a\\b"] {
            assert!(!valid_path(path));
        }
        let (_,bytes)=sql(None,"db.transaction",&json!({"statements":[{"sql":"CREATE TABLE notes(title TEXT)"},{"sql":"INSERT INTO notes VALUES(?)","params":["test"]}]})).unwrap();
        assert_eq!(
            sql(
                Some(&bytes),
                "db.query",
                &json!({"sql":"SELECT * FROM notes"})
            )
            .unwrap()
            .0,
            json!([{"title":"test"}])
        );
        for statement in [
            "ATTACH ':memory:' AS other",
            "PRAGMA database_list",
            "SELECT load_extension('x')",
            "VACUUM INTO 'x'",
            "DELETE FROM notes RETURNING title",
        ] {
            assert!(
                sql(Some(&bytes), "db.query", &json!({"sql":statement})).is_err(),
                "{statement}"
            );
        }
    }
}
