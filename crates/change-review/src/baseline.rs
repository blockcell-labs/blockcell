use super::Entry;
use std::{
    collections::HashSet,
    io::{Error, ErrorKind, Read, Result},
    path::Path,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

#[derive(Debug, PartialEq)]
pub enum Check {
    Pending,
    Committed,
    Changed,
    Unmerged,
}

pub struct Baseline<'root> {
    root: &'root Path,
    pub head: String,
    unmerged: HashSet<Vec<u8>>,
}

impl<'root> Baseline<'root> {
    pub fn read(root: &'root Path) -> Result<Self> {
        let mut baseline = Self {
            root,
            head: String::new(),
            unmerged: HashSet::new(),
        };
        match root.join(".git").symlink_metadata() {
            Ok(meta) if meta.is_dir() => {}
            Ok(_) => return Ok(baseline),
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(baseline),
            Err(error) => return Err(error),
        }
        let head = git(root, &["rev-parse", "--revs-only", "HEAD"])?;
        baseline.head = format!("git:{}", String::from_utf8_lossy(&head).trim());
        let conflicts = git(root, &["ls-files", "--unmerged", "-z"])?;
        for record in conflicts
            .split(|byte| *byte == 0)
            .filter(|row| !row.is_empty())
        {
            let start = record
                .iter()
                .position(|byte| *byte == b'\t')
                .ok_or_else(invalid)?;
            baseline.unmerged.insert(record[start + 1..].to_vec());
        }
        Ok(baseline)
    }

    pub fn unmerged(&self, path: &str) -> bool {
        self.unmerged.contains(path.as_bytes())
    }

    pub fn check(&self, entry: &Entry) -> Result<Check> {
        if self.unmerged(&entry.path) {
            return Ok(Check::Unmerged);
        }
        if self.head == entry.head {
            return Ok(Check::Pending);
        }
        if !self.head.starts_with("git:") || !entry.head.starts_with("git:") {
            return Ok(Check::Changed);
        }
        let current = self.blob(&self.head, &entry.path)?;
        let index = git(self.root, &["ls-files", "--stage", "-z", "--", &entry.path])?;
        if object(&index, &entry.path, true)? != current {
            return Ok(Check::Changed);
        }
        let content = current
            .as_deref()
            .map(|id| git(self.root, &["cat-file", "blob", id]))
            .transpose()?;
        if content.as_deref() == entry.before.as_deref().map(str::as_bytes) {
            return Ok(Check::Pending);
        }
        if self.blob(&entry.head, &entry.path)? == current {
            return Ok(Check::Pending);
        }
        if content.as_deref() == Some(entry.after.as_bytes()) {
            return Ok(Check::Committed);
        }
        Ok(Check::Changed)
    }

    fn blob(&self, head: &str, path: &str) -> Result<Option<String>> {
        let revision = head.strip_prefix("git:").ok_or_else(invalid)?;
        if revision.is_empty() {
            return Ok(None);
        }
        if !valid_id(revision) {
            return Err(invalid());
        }
        let tree = git(self.root, &["ls-tree", "-z", revision, "--", path])?;
        object(&tree, path, false)
    }
}

fn valid_id(id: &str) -> bool {
    matches!(id.len(), 40 | 64) && id.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn invalid() -> Error {
    Error::other("无法安全确认文件的 Git 基线")
}

fn object(output: &[u8], path: &str, index: bool) -> Result<Option<String>> {
    if output.is_empty() {
        return Ok(None);
    }
    let row = std::str::from_utf8(output).map_err(|_| invalid())?;
    let (meta, name) = row.split_once('\t').ok_or_else(invalid)?;
    if name.strip_suffix('\0') != Some(path) {
        return Err(invalid());
    }
    let fields = meta.split_whitespace().collect::<Vec<_>>();
    let id = match fields.as_slice() {
        ["100644" | "100755", id, "0"] if index => *id,
        ["100644" | "100755", "blob", id] if !index => *id,
        _ => return Err(invalid()),
    };
    if !valid_id(id) {
        return Err(invalid());
    }
    Ok(Some(id.into()))
}

fn git(root: &Path, args: &[&str]) -> Result<Vec<u8>> {
    const LIMIT: u64 = 2 * 1024 * 1024;
    let mut command = Command::new("/usr/bin/git");
    #[cfg(windows)]
    blockcell_core::background::configure(&mut command);
    for (name, _) in std::env::vars_os() {
        if name.to_string_lossy().starts_with("GIT_") {
            command.env_remove(name);
        }
    }
    let mut child = command
        .current_dir(root)
        .env("GIT_ALLOW_PROTOCOL", "")
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_TERMINAL_PROMPT", "0")
        .args([
            "--no-pager",
            "--no-optional-locks",
            "--no-replace-objects",
            "--literal-pathspecs",
            "--git-dir=.git",
            "--work-tree=.",
            "-c",
            "core.fsmonitor=false",
            "-c",
            "core.hooksPath=/dev/null",
        ])
        .args(args)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()?;
    let stdout = child.stdout.take().ok_or_else(invalid)?;
    let reader = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        stdout.take(LIMIT + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 > LIMIT {
            return Err(invalid());
        }
        Ok(bytes)
    });
    let start = Instant::now();
    loop {
        if let Some(status) = child.try_wait()? {
            if !status.success() {
                return Err(invalid());
            }
            return reader.join().map_err(|_| invalid())?;
        }
        if start.elapsed() > Duration::from_secs(5) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(Error::new(ErrorKind::TimedOut, "读取 Git 基线超时"));
        }
        std::thread::sleep(Duration::from_millis(3));
    }
}
