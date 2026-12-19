use super::*;
use rusqlite::{params, Connection};

fn open(root: &Path) -> Result<Connection> {
    let db = Connection::open(database(root, "versions.sqlite")?)?;
    db.execute_batch("PRAGMA secure_delete=ON;
        CREATE TABLE IF NOT EXISTS versions(id INTEGER PRIMARY KEY AUTOINCREMENT, path TEXT NOT NULL, bin TEXT NOT NULL DEFAULT '', saved INTEGER NOT NULL, body TEXT NOT NULL);
        CREATE INDEX IF NOT EXISTS by_path ON versions(bin,path,id);")?;
    Ok(db)
}

pub(super) fn save(root: &Path, path: &str, text: &str) -> Result<()> {
    let mut db = open(root)?;
    let tx = db.transaction()?;
    tx.execute(
        "INSERT INTO versions(path,saved,body) VALUES(?,unixepoch(),?)",
        params![path, text],
    )?;
    tx.execute("DELETE FROM versions WHERE path=?1 AND bin='' AND id NOT IN (SELECT id FROM versions WHERE path=?1 AND bin='' ORDER BY id DESC LIMIT 20)",[path])?;
    tx.commit()?;
    Ok(())
}

pub(super) fn list(root: &Path, path: &str, current: &str) -> Result<Value> {
    let db = open(root)?;
    let mut query = db.prepare("SELECT id,saved,substr(body,1,160),length(body) FROM versions WHERE path=? AND bin='' ORDER BY id DESC LIMIT 20")?;
    let rows = query.query_map([path],|row| Ok(json!({"id":row.get::<_,i64>(0)?,"saved":row.get::<_,i64>(1)?*1000,"preview":row.get::<_,String>(2)?,"size":row.get::<_,i64>(3)?})))?;
    Ok(json!({"revision":revision(current),"entries":rows.collect::<rusqlite::Result<Vec<_>>>()?}))
}

pub(super) fn load(root: &Path, path: &str, id: i64) -> Result<String> {
    open(root)?
        .query_row(
            "SELECT body FROM versions WHERE path=? AND bin='' AND id=?",
            params![path, id],
            |row| row.get(0),
        )
        .context("历史版本已失效")
}

pub(super) fn relocate(
    root: &Path,
    from: &str,
    to: &str,
    old_bin: &str,
    new_bin: &str,
    change: impl FnOnce() -> std::io::Result<()>,
) -> Result<()> {
    let mut db = open(root)?;
    let tx = db.transaction()?;
    tx.execute("UPDATE versions SET path=?2||substr(path,length(?1)+1),bin=?4 WHERE bin=?3 AND (path=?1 OR instr(path,?1||'/')=1)",params![from,to,old_bin,new_bin])?;
    change()?;
    tx.commit()?;
    Ok(())
}

pub(super) fn purge(root: &Path, id: &str, remove: impl FnOnce() -> Result<()>) -> Result<()> {
    let mut db = open(root)?;
    let tx = db.transaction()?;
    tx.execute("DELETE FROM versions WHERE bin=?", [id])?;
    remove()?;
    tx.commit()?;
    Ok(())
}
