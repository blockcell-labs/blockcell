use super::{denied, WebProject};
use blockcell_change_review::{eligible, key, Journal, Scope};
use blockcell_core::{
    path_policy::{PathOp, PathPolicy, PolicyAction},
    Result,
};
use serde_json::{json, Value};
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
};

impl WebProject {
    pub(super) fn review_scope(&self, base: &Path, chat: &str, run: &str) -> Scope {
        Scope {
            directory: base
                .join("web_reviews")
                .join(self.id())
                .join(key(chat))
                .join(key(run)),
            turn: run.to_owned(),
        }
    }

    fn checked(&self, policy: &PathPolicy, path: &str, op: PathOp) -> Result<PathBuf> {
        if !self.0.valid_root()?
            || !eligible(path)
            || path.contains(['\\', ':'])
            || path.chars().any(char::is_control)
        {
            return Err(denied());
        }
        let mut target = self.0.root.clone();
        if policy.evaluate(&target, PathOp::List) == PolicyAction::Deny {
            return Err(denied());
        }
        if path.is_empty() && op == PathOp::List {
            return Ok(target);
        }
        let mut parts = path.split('/').peekable();
        while let Some(part) = parts.next() {
            if part.is_empty() || part.starts_with('.') || part.trim() != part {
                return Err(denied());
            }
            target.push(part);
            let operation = if parts.peek().is_some() {
                PathOp::List
            } else {
                op
            };
            if policy.evaluate(&target, operation) == PolicyAction::Deny {
                return Err(denied());
            }
        }
        self.0.relative(&target)?;
        Ok(target)
    }

    pub fn entries(&self, policy: &PathPolicy, path: &str) -> Result<Value> {
        let directory = self.checked(policy, path, PathOp::List)?;
        let mut items = Vec::new();
        let mut truncated = false;
        for item in fs::read_dir(&directory)? {
            let item = item?;
            let Ok(name) = item.file_name().into_string() else {
                continue;
            };
            let relative = if path.is_empty() {
                name.clone()
            } else {
                format!("{path}/{name}")
            };
            let kind = item.file_type()?;
            let op = if kind.is_dir() {
                PathOp::List
            } else {
                PathOp::Read
            };
            if !(kind.is_dir() || kind.is_file()) || self.checked(policy, &relative, op).is_err() {
                continue;
            }
            let meta = item.metadata()?;
            #[cfg(unix)]
            if kind.is_file() && std::os::unix::fs::MetadataExt::nlink(&meta) != 1 {
                continue;
            }
            if items.len() == 500 {
                truncated = true;
                break;
            }
            items.push(json!({"name":name,"directory":kind.is_dir(),"size":meta.len()}));
        }
        self.checked(policy, path, PathOp::List)?;
        Ok(json!({"items":items,"truncated":truncated}))
    }

    pub fn contents(&self, policy: &PathPolicy, path: &str, limit: u64) -> Result<Vec<u8>> {
        let target = self.checked(policy, path, PathOp::Read)?;
        let meta = target.symlink_metadata()?;
        if !meta.is_file() || meta.len() > limit {
            return Err(denied());
        }
        let mut options = fs::OpenOptions::new();
        options.read(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::custom_flags(
            &mut options,
            libc::O_NOFOLLOW | libc::O_NONBLOCK,
        );
        let file = options.open(&target)?;
        let opened = file.metadata()?;
        if !opened.is_file() || target.canonicalize()? != target {
            return Err(denied());
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let current = target.symlink_metadata()?;
            let identity = |item: &fs::Metadata| (item.dev(), item.ino(), item.nlink());
            if opened.nlink() != 1
                || identity(&opened) != identity(&meta)
                || identity(&opened) != identity(&current)
            {
                return Err(denied());
            }
        }
        self.checked(policy, path, PathOp::Read)?;
        let mut bytes = Vec::new();
        file.take(limit + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 > limit {
            return Err(denied());
        }
        Ok(bytes)
    }

    pub fn changes(
        &self,
        base: &Path,
        policy: &PathPolicy,
        chat: &str,
        run: &str,
        path: Option<&str>,
    ) -> Result<Vec<Value>> {
        let scope = self.review_scope(base, chat, run);
        if !scope.directory.is_dir() {
            return Ok(Vec::new());
        }
        let journal = Journal::open(&scope.directory)?;
        if let Some(path) = path {
            self.checked(policy, path, PathOp::Read)?;
            let entry = journal.get(path)?.ok_or_else(denied)?;
            if entry.turn != run || entry.path != path {
                return Err(denied());
            }
            return Ok(vec![json!({"before":entry.before,"after":entry.after})]);
        }
        Ok(journal
            .list()?
            .into_iter()
            .filter(|entry| {
                entry.turn == run && self.checked(policy, &entry.path, PathOp::Read).is_ok()
            })
            .map(|entry| json!({"path":entry.path,"run":run,"created":entry.before.is_none()}))
            .collect())
    }
}
