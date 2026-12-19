use super::*;
use rusqlite::{params, Connection};
use std::collections::BTreeSet;

use std::time::{Duration, Instant};

#[derive(Default)]
pub(super) struct Index {
    db: Option<Connection>,
    fresh: Option<(Scope, Instant)>,
}

fn connect(root: &Path) -> Result<Connection> {
    let path = database(root, "index.sqlite")?;
    let initialize = || -> rusqlite::Result<Connection> {
        let db = Connection::open(&path)?;
        db.execute_batch("PRAGMA secure_delete=ON; CREATE TABLE IF NOT EXISTS docs(path TEXT PRIMARY KEY,stamp TEXT); CREATE TEMP TABLE allowed(path TEXT PRIMARY KEY); CREATE VIRTUAL TABLE IF NOT EXISTS parts USING fts5(filename,heading,terms,path UNINDEXED,title UNINDEXED,line UNINDEXED,body UNINDEXED);")?;
        Ok(db)
    };
    match initialize() {
        Err(rusqlite::Error::SqliteFailure(error, _))
            if matches!(
                error.code,
                rusqlite::ErrorCode::DatabaseCorrupt | rusqlite::ErrorCode::NotADatabase
            ) =>
        {
            fs::remove_file(path.as_path())?;
            Ok(initialize()?)
        }
        result => Ok(result?),
    }
}

fn terms(input: &str) -> BTreeSet<String> {
    let mut keys = BTreeSet::new();
    for word in input
        .split(|ch: char| !ch.is_alphanumeric())
        .filter(|word| !word.is_empty())
    {
        if word.is_ascii() {
            keys.insert(word.to_ascii_lowercase());
            continue;
        }
        let chars: Vec<_> = word.chars().collect();
        for pair in chars.windows(2) {
            keys.insert(pair.iter().collect());
        }
        if chars.len() == 1 {
            keys.insert(word.to_owned());
        }
    }
    keys
}

fn tokens(text: &str) -> String {
    terms(text).into_iter().collect::<Vec<_>>().join(" ")
}

fn sections(text: &str) -> Vec<(usize, String, String)> {
    let mut chunks = vec![];
    let mut title = String::new();
    let mut buffer = String::new();
    let mut first = 1;
    let mut fence: Option<(char, usize)> = None;
    let mut parents: Vec<(usize, String)> = vec![];
    for (index, line) in text.lines().enumerate() {
        let trimmed = line.trim_start();
        let inside = fence.is_some();
        if let Some(marker @ ('`' | '~')) = trimmed.chars().next() {
            let count = trimmed.chars().take_while(|ch| *ch == marker).count();
            if count >= 3 {
                match fence {
                    None => fence = Some((marker, count)),
                    Some((open, width))
                        if open == marker
                            && count >= width
                            && trimmed[count..].trim().is_empty() =>
                    {
                        fence = None
                    }
                    _ => (),
                }
            }
        }
        let level = line.chars().take_while(|ch| *ch == '#').count();
        let heading = !inside && (1..=6).contains(&level) && line[level..].starts_with(' ');
        let table = trimmed.starts_with('|');
        let boundary =
            !inside && (heading || fence.is_some() || (!table && buffer.len() + line.len() > 2400));
        if boundary && !buffer.trim().is_empty() {
            chunks.push((first, title.clone(), std::mem::take(&mut buffer)));
            first = index + 1;
        }
        if heading {
            parents.retain(|(depth, _)| *depth < level);
            let name = line
                .trim_start_matches('#')
                .trim()
                .chars()
                .take(100)
                .collect();
            parents.push((level, name));
            title = parents
                .iter()
                .map(|(_, name)| name.as_str())
                .collect::<Vec<_>>()
                .join(" / ");
        }
        for ch in line.chars() {
            if buffer.len() >= 8192 {
                chunks.push((first, title.clone(), std::mem::take(&mut buffer)));
                first = index + 1;
            }
            buffer.push(ch);
        }
        buffer.push('\n');
    }
    if !buffer.trim().is_empty() {
        chunks.push((first, title, buffer));
    }
    chunks
}

impl Index {
    pub(super) fn invalidate(&mut self) {
        self.fresh = None;
    }

    pub(super) fn discard(&mut self, root: &Path, path: &str) -> Result<()> {
        self.invalidate();
        if self.db.is_none() && database(root, "index.sqlite")?.exists() {
            self.db = Some(connect(root)?);
        }
        if let Some(db) = &mut self.db {
            let tx = db.transaction()?;
            tx.execute(
                "DELETE FROM parts WHERE path=?1 OR instr(path,?1||'/')=1",
                [path],
            )?;
            tx.execute(
                "DELETE FROM docs WHERE path=?1 OR instr(path,?1||'/')=1",
                [path],
            )?;
            tx.commit()?;
        }
        Ok(())
    }

    pub(super) fn search(
        &mut self,
        root: &Path,
        scope: &Scope,
        query: &str,
        limit: usize,
    ) -> Result<Value> {
        if self.db.is_none() {
            self.db = Some(connect(root)?);
        }
        let db = self.db.as_mut().unwrap();
        let warm = self.fresh.as_ref().is_some_and(|(previous, stamp)| {
            previous == scope && stamp.elapsed() < Duration::from_secs(5)
        });
        let mut hits = vec![];
        let mut previews = vec![];
        if !warm {
            self.fresh = None;
            let entries = scope.files(root)?;
            let tx = db.transaction()?;
            tx.execute("DELETE FROM allowed", [])?;
            let mut pinned = BTreeSet::new();
            let mut bytes = 0;
            for file in entries.iter().filter(|item| !item.folder) {
                let path = &file.path;
                let explicit = limit <= 8
                    && scope
                        .0
                        .iter()
                        .any(|entry| matches!(entry,Selection::File{path:target} if target==path));
                let target = match resolve(root, path, false) {
                    Ok(target) => target,
                    Err(_) if !explicit => continue,
                    Err(error) => return Err(error),
                };
                bytes += target.metadata()?.len();
                ensure!(bytes <= 128 * 1024 * 1024, "资料过多，请缩小检索范围");
                let cached: bool = tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM docs WHERE path=? AND stamp=?)",
                    params![path, file.stamp],
                    |row| row.get(0),
                )?;
                if !cached || explicit {
                    let text = match read(&target) {
                        Ok(text) => text,
                        Err(_) if !explicit => continue,
                        Err(error) => return Err(error),
                    };
                    if explicit && text.chars().count() <= 6000 / scope.0.len() {
                        hits.push(json!({"path":path,"line":1,"text":text}));
                        pinned.insert(path.clone());
                    } else if explicit {
                        let excerpt = text.chars().take(900).collect::<String>();
                        previews.push(json!({"path":path,"line":1,"text":excerpt}));
                    }
                    if !cached {
                        tx.execute("DELETE FROM parts WHERE path=?", [path])?;
                        tx.execute(
                            "INSERT OR REPLACE INTO docs VALUES(?,?)",
                            params![path, file.stamp],
                        )?;
                        let filename = tokens(path);
                        let mut insert = tx.prepare("INSERT INTO parts VALUES(?,?,?,?,?,?,?)")?;
                        for (line, title, body) in sections(&text) {
                            insert.execute(params![
                                filename,
                                tokens(&title),
                                tokens(&body),
                                path,
                                title,
                                line,
                                body
                            ])?;
                        }
                    }
                }
                if !pinned.contains(path) {
                    tx.execute("INSERT INTO allowed VALUES(?)", [path])?;
                }
            }
            if matches!(scope.0.as_slice(), [Selection::All]) {
                tx.execute_batch("DELETE FROM parts WHERE path NOT IN (SELECT path FROM allowed);DELETE FROM docs WHERE path NOT IN (SELECT path FROM allowed);")?;
            }
            tx.commit()?;
            if !scope
                .0
                .iter()
                .any(|entry| matches!(entry, Selection::File { .. }))
            {
                self.fresh = Some((scope.clone(), Instant::now()));
            }
        }
        let needle = query
            .trim()
            .chars()
            .take(256)
            .collect::<String>()
            .to_lowercase();
        let expression = terms(&needle)
            .into_iter()
            .take(48)
            .map(|key| format!("\"{key}\"*"))
            .collect::<Vec<_>>()
            .join(" OR ");
        if !expression.is_empty() {
            let mut statement=db.prepare("SELECT path,title,line,body FROM parts WHERE parts MATCH ?1 AND path IN (SELECT path FROM allowed) ORDER BY (instr(lower(path),?2)>0) DESC, (instr(lower(title),?2)>0) DESC, bm25(parts,8,4,1), path,line LIMIT ?3")?;
            let rows=statement.query_map(params![expression,needle,limit],|row|Ok(json!({"path":row.get::<_,String>(0)?,"title":row.get::<_,String>(1)?,"line":row.get::<_,usize>(2)?,"text":row.get::<_,String>(3)?})))?;
            for row in rows {
                hits.push(row?);
            }
        }
        if hits.is_empty() && !needle.is_empty() {
            let mut statement=db.prepare("SELECT path,title,line,body FROM parts WHERE path IN (SELECT path FROM allowed) AND (instr(lower(path),?1) OR instr(lower(body),?1)) LIMIT ?2")?;
            let rows=statement.query_map(params![needle,limit],|row|Ok(json!({"path":row.get::<_,String>(0)?,"title":row.get::<_,String>(1)?,"line":row.get::<_,usize>(2)?,"text":row.get::<_,String>(3)?})))?;
            for row in rows {
                hits.push(row?);
            }
        }
        for mut preview in previews {
            if let Some(position) = hits.iter().position(|row| row["path"] == preview["path"]) {
                preview = hits.remove(position);
            }
            hits.insert(0, preview);
        }
        hits.truncate(limit);
        if warm
            && hits.iter().any(|hit| {
                let path = hit["path"].as_str().unwrap_or_default();
                let Ok(target) = resolve(root, path, false) else {
                    return true;
                };
                let Ok(meta) = target.metadata() else {
                    return true;
                };
                let Ok(modified) = meta.modified() else {
                    return true;
                };
                db.query_row("SELECT stamp FROM docs WHERE path=?", [path], |row| {
                    row.get::<_, String>(0)
                })
                .ok()
                    != Some(format!("{}:{modified:?}", meta.len()))
            })
        {
            self.invalidate();
            return self.search(root, scope, query, limit);
        }
        Ok(Value::Array(hits))
    }
}
