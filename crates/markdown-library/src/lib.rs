use anyhow::{bail, ensure, Context, Result};
use blockcell_knowledge::{KnowledgeRequest, KnowledgeSource};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::{Arc, LazyLock, Mutex},
};

mod conversations;
mod index;
mod question;
mod recycle;
mod versions;
pub use conversations::record_answer;
pub use question::{create_draft, draft_schema, Question};
#[cfg(test)]
mod tests;

const MAX_BYTES: usize = 1024 * 1024;
type Library = Arc<Mutex<index::Index>>;
static LIBRARIES: LazyLock<Mutex<std::collections::HashMap<PathBuf, Library>>> =
    LazyLock::new(Default::default);

fn library(root: &Path) -> Result<Library> {
    let mut libraries = LIBRARIES
        .lock()
        .map_err(|_| anyhow::anyhow!("知识库服务不可用"))?;
    if libraries.len() >= 32 && !libraries.contains_key(root) {
        libraries.retain(|_, entry| Arc::strong_count(entry) > 1);
    }
    Ok(libraries.entry(root.into()).or_default().clone())
}

fn database(root: &Path, name: &str) -> Result<PathBuf> {
    let dir = root.with_file_name("knowledge-data");
    fs::create_dir_all(&dir)?;
    ensure!(dir.symlink_metadata()?.is_dir(), "知识库数据目录无效");
    for suffix in ["", "-wal", "-shm", "-journal"] {
        let file = dir.join(format!("{name}{suffix}"));
        match file.symlink_metadata() {
            Ok(meta) => {
                ensure!(meta.is_file(), "知识库数据库路径无效");
                #[cfg(unix)]
                {
                    use std::os::unix::fs::MetadataExt;
                    ensure!(meta.nlink() == 1, "知识库数据库不支持硬链接");
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => (),
            Err(error) => return Err(error.into()),
        }
    }
    Ok(dir.join(name))
}

fn validate(path: &str) -> Result<()> {
    ensure!(
        path.len() <= 1024
            && path.split('/').count() <= 20
            && path.split('/').all(|part| {
                !part.is_empty()
                    && part.trim() == part
                    && !part.starts_with('.')
                    && part.len() <= 240
                    && !part.contains(['\\', ':', '*', '?', '"', '<', '>', '|'])
                    && !part.chars().any(char::is_control)
            }),
        "知识库路径无效"
    );
    Ok(())
}

fn markdown(path: &str) -> bool {
    path.to_ascii_lowercase().ends_with(".md")
}

fn root(base: &Path) -> Result<PathBuf> {
    let path = base.join("knowledge");
    fs::create_dir_all(&path)?;
    ensure!(path.symlink_metadata()?.is_dir(), "知识库目录不能是链接");
    Ok(path.canonicalize()?)
}

fn resolve(root: &Path, path: &str, create_parents: bool) -> Result<PathBuf> {
    validate(path)?;
    let mut target = root.to_path_buf();
    let mut parts = path.split('/').peekable();
    while let Some(part) = parts.next() {
        target.push(part);
        match target.symlink_metadata() {
            Ok(meta) => {
                ensure!(
                    meta.is_dir() || (parts.peek().is_none() && meta.is_file() && markdown(path)),
                    "只允许普通 Markdown 文件和文件夹"
                );
                #[cfg(unix)]
                {
                    use std::os::unix::fs::MetadataExt;
                    ensure!(!meta.is_file() || meta.nlink() == 1, "不支持硬链接");
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                if parts.peek().is_some() {
                    ensure!(create_parents, "上级文件夹不存在");
                    fs::create_dir(&target)?;
                }
            }
            Err(error) => return Err(error.into()),
        }
    }
    Ok(target)
}

fn read(path: &Path) -> Result<String> {
    ensure!(path.symlink_metadata()?.is_file(), "文档不存在");
    let mut text = String::new();
    fs::File::open(path)?
        .take(MAX_BYTES as u64 + 1)
        .read_to_string(&mut text)
        .context("请使用 UTF-8 编码的 Markdown")?;
    ensure!(
        text.len() <= MAX_BYTES && !text.contains('\0'),
        "仅支持 1 MiB 以内的 Markdown 文本"
    );
    Ok(text)
}

fn revision(text: &str) -> String {
    format!("{:x}", Sha256::digest(text.as_bytes()))
}

#[derive(Serialize)]
struct Entry {
    path: String,
    folder: bool,
    stamp: String,
}

fn walk(root: &Path, dir: &str, entries: &mut Vec<Entry>, strict: bool) -> Result<()> {
    for item in fs::read_dir(root.join(dir))? {
        let item = item?;
        let name = item.file_name().to_string_lossy().to_string();
        let path = if dir.is_empty() {
            name
        } else {
            format!("{dir}/{name}")
        };
        let kind = item.file_type()?;
        if validate(&path).is_err() || !(kind.is_dir() || kind.is_file() && markdown(&path)) {
            ensure!(!strict, "目录包含非 Markdown 文件或链接，请先移出");
            continue;
        }
        ensure!(entries.len() < 10000, "知识库条目超过 10000 个");
        let meta = item.metadata()?;
        let stamp = format!("{}:{:?}", meta.len(), meta.modified()?);
        entries.push(Entry {
            path: path.clone(),
            folder: kind.is_dir(),
            stamp,
        });
        if kind.is_dir() {
            walk(root, &path, entries, strict)?;
        }
    }
    Ok(())
}

fn trash_dir(root: &Path) -> Result<PathBuf> {
    let bin = root.join(".trash");
    fs::create_dir_all(&bin)?;
    ensure!(bin.symlink_metadata()?.is_dir(), "回收站不可用");
    Ok(bin)
}

fn trash_info(bin: &Path, id: &str) -> Result<(PathBuf, String)> {
    let slot = bin.join(uuid::Uuid::parse_str(id)?.to_string());
    ensure!(slot.symlink_metadata()?.is_dir(), "回收记录无效");
    let path = read(&slot.join("original"))?;
    validate(&path)?;
    let target = slot.join("entry");
    let meta = target.symlink_metadata()?;
    ensure!(
        meta.is_dir() || (meta.is_file() && markdown(&path)),
        "回收记录无效"
    );
    Ok((target, path))
}

pub fn manage(base: &Path, body: Value) -> Result<Value> {
    let root = root(base)?;
    let service = library(&root)?;
    let mut index = service
        .lock()
        .map_err(|_| anyhow::anyhow!("知识库服务不可用"))?;
    let action = body["action"].as_str().context("缺少操作")?;
    if matches!(
        action,
        "save" | "move" | "trash" | "restore" | "purge" | "restore_version" | "mkdir"
    ) {
        index.invalidate();
    }
    manage_locked(&root, &mut index, body)
}

fn manage_locked(root: &Path, index: &mut index::Index, body: Value) -> Result<Value> {
    let action = body["action"].as_str().context("缺少操作")?;
    let path = body["path"].as_str().unwrap_or_default();
    match action {
        "threads" | "thread" | "delete_thread" => conversations::manage(root, &body),
        "decide_draft" => conversations::decide(root, &body, |save| {
            index.invalidate();
            manage_locked(root, index, save)
        }),
        "list" => {
            let mut entries = Vec::new();
            walk(root, "", &mut entries, false)?;
            Ok(json!({"entries":entries}))
        }
        "search" => {
            let scope = Scope(vec![Selection::All]);
            index.search(
                root,
                &scope,
                body["query"].as_str().unwrap_or_default(),
                100,
            )
        }
        "versions" | "restore_version" => {
            ensure!(markdown(path), "只支持 .md 文档");
            let current = read(&resolve(root, path, false)?)?;
            if action == "versions" {
                return versions::list(root, path, &current);
            }
            let expected = body["revision"].as_str().context("缺少版本")?;
            ensure!(revision(&current) == expected, "文档已变化，请刷新后再恢复");
            let text = versions::load(root, path, body["id"].as_i64().context("版本无效")?)?;
            manage_locked(
                root,
                index,
                json!({"action":"save","path":path,"revision":expected,"text":text}),
            )
        }
        "read" => {
            ensure!(markdown(path), "只支持 .md 文档");
            let text = read(&resolve(root, path, false)?)?;
            Ok(json!({"text":text,"revision":revision(&text)}))
        }
        "mkdir" => {
            let target = resolve(root, path, true)?;
            fs::create_dir(target).context("文件夹已存在或无法创建")?;
            Ok(json!({}))
        }
        "save" => {
            ensure!(markdown(path), "只支持 .md 文档");
            let text = body["text"].as_str().context("缺少正文")?;
            ensure!(
                text.len() <= MAX_BYTES && !text.contains('\0'),
                "仅支持 1 MiB 以内的 Markdown 文本"
            );
            let expected = body["revision"].as_str();
            let target = resolve(root, path, expected.is_none())?;
            let mut file = tempfile::NamedTempFile::new_in(target.parent().context("路径无效")?)?;
            file.write_all(text.as_bytes())?;
            file.as_file().sync_all()?;
            if let Some(expected) = expected {
                let previous = read(&target)?;
                ensure!(
                    revision(&previous) == expected,
                    "文件已被外部修改，请复制编辑内容后重新加载"
                );
                if previous != text {
                    versions::save(root, path, &previous)?;
                }
                file.persist(&target)?;
            } else {
                file.persist_noclobber(&target)
                    .context("文档已存在或无法创建，请更换文件名")?;
            }
            Ok(json!({"revision":revision(text)}))
        }
        "move" | "trash" => {
            let target = resolve(root, path, false)?;
            let folder = target.symlink_metadata()?.is_dir();
            let mut children = Vec::new();
            if folder {
                walk(root, path, &mut children, true)?;
            }
            index.discard(root, path)?;
            if action == "move" {
                let to = body["to"].as_str().context("缺少目标位置")?;
                ensure!(
                    (folder || markdown(to)) && !Path::new(to).starts_with(path),
                    "目标位置无效"
                );
                for child in children {
                    validate(&format!("{to}{}", &child.path[path.len()..]))?;
                }
                let dest = resolve(root, to, false)?;
                ensure!(!dest.try_exists()?, "目标已存在");
                versions::relocate(root, path, to, "", "", || fs::rename(target, dest))?;
                return Ok(json!({}));
            }
            let id = uuid::Uuid::new_v4().to_string();
            let slot = trash_dir(root)?.join(&id);
            fs::create_dir(&slot)?;
            fs::write(slot.join("original"), path)?;
            versions::relocate(root, path, path, "", &id, || {
                fs::rename(target, slot.join("entry"))
            })?;
            Ok(json!({"id":id}))
        }
        "recycle" => recycle::list(root),
        "restore" | "purge" => recycle::apply(root, &body, action == "restore"),
        _ => bail!("未知知识库操作"),
    }
}

#[derive(Clone, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "lowercase", deny_unknown_fields)]
enum Selection {
    All,
    Folder { path: String },
    File { path: String },
}

#[derive(Clone, PartialEq)]
pub struct Scope(Vec<Selection>);

pub trait PassageRanker: Send + Sync {
    fn rank(&self, query: &str, candidates: &[Value]) -> Vec<usize>;
}

impl Scope {
    pub fn ranked_search(
        &self,
        base: &Path,
        query: &str,
        ranker: &dyn PassageRanker,
    ) -> Result<Vec<Value>> {
        let rows = self.query(base, "knowledge_search", &json!({"query":query}))?;
        let candidates = rows.as_array().context("检索结果无效")?;
        let mut seen = std::collections::BTreeSet::new();
        Ok(ranker
            .rank(query, candidates)
            .into_iter()
            .chain(0..candidates.len())
            .filter(|&index| index < candidates.len() && seen.insert(index))
            .map(|index| candidates[index].clone())
            .collect())
    }
    pub fn parse(value: &Value) -> Result<Self> {
        let entries: Vec<Selection> = serde_json::from_value(value.clone())?;
        ensure!((1..=8).contains(&entries.len()), "每轮可引用 1 到 8 项");
        for item in &entries {
            match item {
                Selection::All => ensure!(entries.len() == 1, "全库引用不能与其他范围组合"),
                Selection::Folder { path } => validate(path)?,
                Selection::File { path } => {
                    validate(path)?;
                    ensure!(markdown(path), "只支持 .md 文档");
                }
            }
        }
        Ok(Self(entries))
    }
    fn allows(&self, path: &str) -> bool {
        self.0.iter().any(|entry| match entry {
            Selection::All => true,
            Selection::File { path: file } => file == path,
            Selection::Folder { path: dir } => path != dir && Path::new(path).starts_with(dir),
        })
    }
    fn files(&self, root: &Path) -> Result<Vec<Entry>> {
        let mut entries = vec![];
        for entry in &self.0 {
            match entry {
                Selection::All => walk(root, "", &mut entries, false)?,
                Selection::Folder { path } => {
                    ensure!(resolve(root, path, false)?.is_dir(), "引用的文件夹已失效");
                    walk(root, path, &mut entries, false)?;
                }
                Selection::File { path } => {
                    let meta = resolve(root, path, false)?
                        .metadata()
                        .context("引用的文档已失效")?;
                    ensure!(meta.is_file(), "引用的文档已失效");
                    entries.push(Entry {
                        path: path.clone(),
                        folder: false,
                        stamp: format!("{}:{:?}", meta.len(), meta.modified()?),
                    });
                }
            }
        }
        entries.sort_by(|left, right| left.path.cmp(&right.path));
        entries.dedup_by(|left, right| left.path == right.path);
        Ok(entries)
    }
    pub fn query(&self, base: &Path, tool: &str, args: &Value) -> Result<Value> {
        let root = root(base)?;
        let service = library(&root)?;
        let mut index = service
            .lock()
            .map_err(|_| anyhow::anyhow!("知识库服务不可用"))?;
        let offset = args["offset"].as_u64().unwrap_or(1).clamp(1, 1_100_000) as usize;
        match tool {
            "knowledge_list" => Ok(json!(self
                .files(&root)?
                .into_iter()
                .skip(offset - 1)
                .take(60)
                .map(|file| file.path)
                .collect::<Vec<_>>())),
            "knowledge_search" => index.search(
                &root,
                self,
                args["query"].as_str().context("缺少查询内容")?,
                8,
            ),
            "knowledge_read" => {
                let path = args["path"].as_str().context("缺少路径")?;
                ensure!(
                    self.allows(path) && markdown(path),
                    "文档不在本轮授权范围内"
                );
                let text = read(&resolve(&root, path, false)?)?;
                let limit = args["limit"].as_u64().unwrap_or(100).clamp(1, 200) as usize;
                let column = args["column"].as_u64().unwrap_or(0) as usize;
                let total = text.lines().count();
                ensure!(offset <= total.max(1), "起始行超出文档范围");
                let mut excerpt = String::new();
                let mut remaining = 5000;
                let mut end = offset;
                let mut next = offset + 1;
                let mut next_column = 0;
                for (index, line) in text.lines().enumerate().skip(offset - 1).take(limit) {
                    if remaining <= 1 {
                        break;
                    }
                    end = index + 1;
                    if end != offset {
                        excerpt.push('\n');
                        remaining -= 1;
                    }
                    let start = if end == offset { column } else { 0 };
                    ensure!(start <= line.chars().count(), "起始列超出文档范围");
                    let mut chars = line.chars().skip(start);
                    let part = chars.by_ref().take(remaining).collect::<String>();
                    let count = part.chars().count();
                    excerpt.push_str(&part);
                    remaining -= count;
                    if chars.next().is_some() {
                        next = end;
                        next_column = start + count;
                        break;
                    }
                    next = end + 1;
                }
                Ok(
                    json!([{"path":path,"line":offset,"startLine":offset,"endLine":end,"totalLines":total,"text":excerpt,
                    "hasMore":next<=total,"truncated":next_column>0,"nextOffset":next,"nextColumn":next_column}]),
                )
            }
            _ => bail!("知识库工具只允许读取"),
        }
    }
}

impl KnowledgeSource for Scope {
    fn id(&self) -> &'static str {
        "markdown-library"
    }
    fn search(&self, request: &KnowledgeRequest<'_>) -> blockcell_core::Result<Vec<String>> {
        let rows = self
            .query(
                &request.paths.base,
                "knowledge_search",
                &json!({"query":request.query}),
            )
            .map_err(|error| blockcell_core::Error::Storage(error.to_string()))?;
        Ok(rows
            .as_array()
            .into_iter()
            .flatten()
            .take(request.limit)
            .map(Value::to_string)
            .collect())
    }
}
