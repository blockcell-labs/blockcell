use blockcell_core::{Error, Paths, Result};
use blockcell_tool_api::write_observer;
use serde::Deserialize;
use std::{
    collections::HashMap,
    future::Future,
    io::{BufRead, Read},
    path::{Path, PathBuf},
    sync::{Arc, LazyLock, Mutex},
    time::{Duration, Instant},
};

#[derive(Clone, Deserialize)]
pub(crate) struct Grant {
    root: PathBuf,
    id: String,
    agent: String,
    chat: String,
    review: Option<blockcell_change_review::Scope>,
    dev: u64,
    ino: u64,
}

type Pending = HashMap<String, (Instant, Grant)>;
static PENDING: LazyLock<Mutex<Pending>> = LazyLock::new(Mutex::default);
tokio::task_local! { static CURRENT: Arc<Grant>; }

fn denied() -> Error {
    Error::PermissionDenied("项目授权无效、已过期或目录发生变化，请重新打开项目".into())
}

pub fn listen_to_desktop() {
    std::thread::spawn(|| {
        for line in std::io::stdin()
            .lock()
            .lines()
            .map_while(std::result::Result::ok)
        {
            if let Ok(value) = serde_json::from_str(&line) {
                let _ = register(value);
            }
        }
    });
}

fn register(value: serde_json::Value) -> Result<()> {
    let token = value["token"].as_str().ok_or_else(denied)?.to_owned();
    uuid::Uuid::parse_str(&token).map_err(|_| denied())?;
    let grant: Grant = serde_json::from_value(value).map_err(|_| denied())?;
    if !grant.valid_root()? {
        return Err(denied());
    }
    let mut pending = PENDING.lock().map_err(|_| denied())?;
    pending.retain(|_, (time, _)| time.elapsed() < Duration::from_secs(60));
    if pending.len() >= 128 {
        return Err(denied());
    }
    pending.insert(token, (Instant::now(), grant));
    Ok(())
}

pub(crate) async fn claim(token: &str, agent: &str, chat: &str) -> Result<Grant> {
    for attempt in 0..=20 {
        if attempt != 0 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let mut pending = PENDING.lock().map_err(|_| denied())?;
        if let Some((time, grant)) = pending.get(token) {
            if grant.agent != agent
                || grant.chat != chat
                || time.elapsed() >= Duration::from_secs(60)
                || !grant.valid_root()?
            {
                return Err(denied());
            }
            return pending
                .remove(token)
                .map(|(_, grant)| grant)
                .ok_or_else(denied);
        }
    }
    Err(denied())
}

pub(crate) async fn scope<F: Future>(grant: Grant, future: F) -> F::Output {
    let grant = Arc::new(grant);
    let writer = Arc::clone(&grant);
    let observer: write_observer::Observer =
        Arc::new(move |path, text| writer.validate_write(path, text));
    let task = write_observer::scope(observer, future);
    if grant.review.is_some() {
        let owner = grant.clone();
        let tracker: write_observer::Tracker = Arc::new(move |files| owner.track(files));
        CURRENT
            .scope(grant, write_observer::tracked(tracker, task))
            .await
    } else {
        CURRENT.scope(grant, task).await
    }
}

pub(crate) fn active() -> bool {
    CURRENT.try_with(|_| ()).is_ok()
}

pub(crate) fn current_grant() -> Option<Arc<Grant>> {
    CURRENT.try_with(Arc::clone).ok()
}

pub(crate) fn workspace(paths: &Paths) -> PathBuf {
    CURRENT
        .try_with(|grant| grant.root.clone())
        .unwrap_or_else(|_| paths.workspace())
}

pub(crate) fn shell_session(session: &str) -> String {
    CURRENT
        .try_with(|grant| format!("{session}:project:{}", grant.id))
        .unwrap_or_else(|_| session.to_owned())
}

pub(crate) fn validate(tool: &str, args: &serde_json::Value) -> Result<()> {
    CURRENT
        .try_with(|grant| {
            if !grant.valid_root()? {
                return Err(denied());
            }
            if matches!(
                tool,
                "read_file"
                    | "lsp"
                    | "write_file"
                    | "edit_file"
                    | "apply_patch"
                    | "list_dir"
                    | "exec"
            ) {
                let paths = [args["path"].as_str(), args["working_dir"].as_str()]
                    .into_iter()
                    .flatten()
                    .chain(
                        args["files"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .flat_map(|file| [file["path"].as_str(), file["move_to"].as_str()])
                            .flatten(),
                    )
                    .chain(
                        args["paths"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .filter_map(|path| path.as_str()),
                    );
                for path in paths {
                    grant.relative(&blockcell_tool_api::expand_path(path, &grant.root))?;
                }
            }
            Ok(())
        })
        .unwrap_or(Ok(()))
}

impl Grant {
    pub(crate) fn collaboration_key(&self) -> String {
        use sha2::{Digest, Sha256};
        let root = self.root.to_string_lossy().replace('\\', "/");
        format!(
            "{:x}",
            Sha256::digest(root.trim_end_matches('/').as_bytes())
        )
    }

    pub(crate) fn checked_scope(&self, paths: &[String]) -> Result<PathBuf> {
        if !self.valid_root()? || paths.len() > 64 {
            return Err(denied());
        }
        for raw in paths {
            let path = Path::new(raw);
            if raw.trim().is_empty()
                || raw.contains('\\')
                || path
                    .components()
                    .any(|part| !matches!(part, std::path::Component::Normal(_)))
            {
                return Err(denied());
            }
            self.relative(&self.root.join(path))?;
        }
        Ok(self.root.clone())
    }

    pub(crate) fn restrict_child(
        self: Arc<Self>,
        params: crate::forked::ForkedAgentParams,
    ) -> crate::forked::ForkedAgentParams {
        self.restrict_team_child(params, false)
    }

    pub(crate) fn restrict_team_child(
        self: Arc<Self>,
        mut params: crate::forked::ForkedAgentParams,
        writable: bool,
    ) -> crate::forked::ForkedAgentParams {
        use crate::forked::ToolPermission;
        params.working_dir = Some(self.root.clone());
        if let Some(task) = params
            .prompt_messages
            .iter_mut()
            .rev()
            .find(|msg| msg.role == "user")
        {
            if let Some(text) = task.content.as_str().filter(|_| !writable) {
                task.content = serde_json::Value::String(format!(
                    "Read-only project investigation. Start with a focused recursive grep (regex, path defaults to .) or glob **/filename. Avoid directory-by-directory listings. Read the matching source, report exact paths and symbols concisely, then stop.\n{text}"
                ));
            }
        }
        params.tool_schemas.retain(|schema| {
            (writable
                && matches!(
                    schema["function"]["name"].as_str(),
                    Some("write_file" | "edit_file")
                ))
                || matches!(
                    schema["function"]["name"].as_str(),
                    Some("read_file" | "list_dir" | "glob" | "grep")
                )
        });
        let parent = params.can_use_tool;
        params.can_use_tool = Arc::new(move |name, args| {
            if self.allows_child_read(name, args)
                || (writable && matches!(name, "write_file" | "edit_file"))
            {
                parent(name, args)
            } else {
                ToolPermission::Deny {
                    message:
                        "Desktop subagents may only inspect files inside the authorized project"
                            .into(),
                }
            }
        });
        params
    }

    fn allows_child_read(&self, name: &str, args: &serde_json::Value) -> bool {
        let path = match name {
            "read_file" => args.get("file_path"),
            "list_dir" => args.get("path").or_else(|| args.get("dir_path")),
            "glob" | "grep" => args.get("path"),
            _ => return false,
        };
        let path = path.and_then(serde_json::Value::as_str).unwrap_or(".");
        self.valid_root().unwrap_or(false) && self.relative(&self.root.join(path)).is_ok()
    }

    fn valid_root(&self) -> Result<bool> {
        let meta = self.root.symlink_metadata()?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if (meta.dev(), meta.ino()) != (self.dev, self.ino) {
                return Ok(false);
            }
        }
        #[cfg(not(unix))]
        let _ = (self.dev, self.ino);
        Ok(meta.is_dir() && self.root.parent().is_some() && self.root.canonicalize()? == self.root)
    }

    fn relative<'path>(&self, path: &'path Path) -> Result<&'path Path> {
        let relative = path.strip_prefix(&self.root).map_err(|_| denied())?;
        let mut current = self.root.clone();
        for part in relative.components() {
            let name = part.as_os_str();
            if name == ".." || name.eq_ignore_ascii_case(".git") {
                return Err(denied());
            }
            current.push(name);
            match current.symlink_metadata() {
                Ok(meta) if meta.is_symlink() => return Err(denied()),
                Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                    return Err(error.into())
                }
                _ => {}
            }
        }
        Ok(relative)
    }

    fn track(&self, files: &[(&Path, Option<&str>)]) -> Result<write_observer::Finish> {
        use blockcell_change_review::{eligible, Baseline, Check, Entry, Journal};
        let scope = self.review.as_ref().ok_or_else(denied)?;
        if !self.valid_root()? {
            return Err(denied());
        }
        let baseline = Baseline::read(&self.root)?;
        let journal = Journal::open(&scope.directory)?;
        let mut pending = Vec::new();
        for &(path, after) in files {
            let relative = self.relative(path)?.to_str().ok_or_else(denied)?;
            if !eligible(relative) {
                continue;
            }
            if baseline.unmerged(relative) {
                return Err(Error::Validation(format!(
                    "{relative} 存在 Git 合并冲突，请先处理"
                )));
            }
            let prior = journal.get(relative)?;
            let Some(after) = after else {
                pending.push((relative.to_owned(), None));
                continue;
            };
            let current = self.checked_text(path, after)?;
            if current.as_deref() == Some(after) {
                continue;
            }
            let before = if let Some(entry) = prior {
                match baseline.check(&entry)? {
                    Check::Pending if current.as_ref() == Some(&entry.after) => entry.before,
                    Check::Committed if current.as_ref() == Some(&entry.after) => current,
                    _ => {
                        return Err(Error::Validation(format!(
                            "{relative} 存在外部修改，请先审阅该文件"
                        )))
                    }
                }
            } else {
                current
            };
            let next = if before.as_deref() == Some(after) {
                None
            } else {
                Some(journal.prepare(&Entry {
                    path: relative.into(),
                    before,
                    after: after.into(),
                    turn: scope.turn.clone(),
                    head: baseline.head.clone(),
                    revision: uuid::Uuid::new_v4().to_string(),
                })?)
            };
            pending.push((relative.to_owned(), next));
        }
        Ok(Box::new(move || {
            for (path, entry) in pending {
                match entry {
                    Some(entry) => entry.publish()?,
                    None => journal.remove(&path)?,
                }
            }
            Ok(())
        }))
    }

    fn validate_write(&self, path: &Path, text: &str) -> Result<()> {
        self.checked_text(path, text).map(|_| ())
    }

    fn checked_text(&self, path: &Path, text: &str) -> Result<Option<String>> {
        const LIMIT: usize = 1024 * 1024;
        if !self.valid_root()? {
            return Err(denied());
        }
        self.relative(path)?;
        if text.len() > LIMIT || text.contains('\0') {
            return Err(Error::Validation(
                "项目仅支持写入不超过 1 MiB 的文本文件".into(),
            ));
        }
        match path.symlink_metadata() {
            Ok(meta) if meta.is_file() && meta.len() <= LIMIT as u64 => {
                #[cfg(unix)]
                if std::os::unix::fs::MetadataExt::nlink(&meta) != 1 {
                    return Err(denied());
                }
                let mut before = String::new();
                std::fs::File::open(path)?
                    .take(LIMIT as u64 + 1)
                    .read_to_string(&mut before)?;
                if before.len() > LIMIT || before.contains('\0') {
                    return Err(denied());
                }
                Ok(Some(before))
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            _ => Err(denied()),
        }
    }
}
