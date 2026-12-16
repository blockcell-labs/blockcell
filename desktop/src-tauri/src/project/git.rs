use super::*;
mod operations;
use std::os::unix::process::CommandExt;
use std::{
    process::{Command, Stdio},
    time::{Duration, Instant},
};

impl Project {
    fn repository(&self) -> Result<bool> {
        if !self.trusted {
            return Err("只读模式下不执行 Git".into());
        }
        let current = self.root.metadata().map_err(error)?;
        let original = self.handle.metadata().map_err(error)?;
        if (current.dev(), current.ino()) != (original.dev(), original.ino()) {
            return Err("项目位置已改变，请重新打开".into());
        }
        Ok(self
            .root
            .join(".git")
            .symlink_metadata()
            .is_ok_and(|meta| meta.is_dir()))
    }

    fn git(&self, args: &[&str]) -> Result<String> {
        self.git_command(args, false)
    }

    fn git_command(&self, args: &[&str], use_repository_hooks: bool) -> Result<String> {
        if !self.repository()? {
            return Err("请打开 Git 仓库根目录".into());
        }
        let mut command = Command::new("/usr/bin/git");
        for (key, _) in std::env::vars_os() {
            if key.to_string_lossy().starts_with("GIT_") {
                command.env_remove(key);
            }
        }
        if !use_repository_hooks {
            command.args(["-c", "core.hooksPath=/dev/null"]);
        }
        let network = matches!(args.first().copied(), Some("fetch" | "push" | "ls-remote"));
        if network {
            command
                .env("GIT_ALLOW_PROTOCOL", "https")
                .env("GCM_INTERACTIVE", "Never")
                .args([
                    "-c",
                    "http.followRedirects=false",
                    "-c",
                    "http.sslVerify=true",
                    "-c",
                    "push.followTags=false",
                ]);
        }
        let mut child = command
            .process_group(0)
            .current_dir(&self.root)
            .env("LC_ALL", "C")
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_OPTIONAL_LOCKS", "0")
            .args([
                "--no-pager",
                "--literal-pathspecs",
                "--git-dir=.git",
                "--work-tree=.",
                "-c",
                "core.fsmonitor=false",
                "-c",
                "core.quotePath=false",
                "-c",
                "color.ui=false",
                "-c",
                "diff.renames=false",
                "-c",
                "submodule.recurse=false",
            ])
            .args(args)
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .stdout(Stdio::piped())
            .spawn()
            .map_err(error)?;
        let output = child.stdout.take().unwrap();
        let reader = std::thread::spawn(move || {
            let mut bytes = Vec::new();
            output
                .take(2 * LIMIT as u64 + 1)
                .read_to_end(&mut bytes)
                .map_err(error)?;
            if bytes.len() > 2 * LIMIT {
                return Err("Git 输出过大，请在外部查看".into());
            }
            String::from_utf8(bytes).map_err(|_| "Git 输出不是 UTF-8 文本".into())
        });
        let start = Instant::now();
        loop {
            if let Some(status) = child.try_wait().map_err(error)? {
                if !status.success() {
                    return Err("Git 操作失败，请检查仓库状态、文件权限和 Git 安装".into());
                }
                return reader.join().map_err(|_| "Git 输出读取失败")?;
            }
            if start.elapsed() > Duration::from_secs(if network { 60 } else { 10 }) {
                use rustix::process::{kill_process_group, Pid, Signal};
                let _ = kill_process_group(Pid::from_child(&child), Signal::KILL);
                let _ = child.kill();
                let _ = child.wait();
                return Err("Git 操作超时，请刷新仓库状态".into());
            }
            std::thread::sleep(Duration::from_millis(15));
        }
    }

    pub(super) fn status(&self) -> Result<Value> {
        if !self.repository()? {
            return Ok(Value::Null);
        }
        let raw = self.git(&[
            "status",
            "--porcelain=v1",
            "-z",
            "--branch",
            "--no-renames",
            "--untracked-files=all",
            "--ignore-submodules=all",
        ])?;
        let mut entries = raw.split_terminator('\0');
        let branch = entries.next().unwrap_or_default().trim_start_matches("## ");
        let files = entries
            .filter_map(|row| {
                let path = row.get(3..)?;
                if !path.split('/').all(valid) {
                    return None;
                }
                Some(json!({"path": path, "code": row.get(..2)?}))
            })
            .collect::<Vec<_>>();
        Ok(json!({"branch": branch, "files": files}))
    }

    pub(super) fn branches(&self) -> Result<String> {
        self.git(&[
            "branch",
            "--list",
            "--sort=-committerdate",
            "--format=%(refname:strip=2)",
        ])
    }

    pub(super) fn commits(&self) -> Result<Value> {
        self.history_page("", 0)
    }

    pub(super) fn history_page(&self, branch: &str, offset: usize) -> Result<Value> {
        if offset > 100_000 {
            return Err("历史页超出范围".into());
        }
        let revision = match branch {
            "" => "HEAD".to_owned(),
            pending if pending.starts_with("pending:") => {
                let tip = &pending[8..];
                self.verify_commit(tip)?;
                format!("{tip}..HEAD")
            }
            "*" => "--all".to_owned(),
            name if self.branches()?.lines().any(|item| item == name) => {
                format!("refs/heads/{name}")
            }
            _ => return Err("请选择有效分支".into()),
        };
        if revision == "HEAD" && self.git(&["rev-parse", "--revs-only", "HEAD"])?.is_empty() {
            return Ok(json!([]));
        }
        self.log(&[&format!("--skip={offset}"), &revision, "--"])
    }

    pub(super) fn file_history(&self, path: &str) -> Result<Value> {
        if !path.split('/').all(valid) {
            return Err("无效文件路径".into());
        }
        self.log(&["--", path])
    }

    fn log(&self, scope: &[&str]) -> Result<Value> {
        let mut args = vec![
            "log",
            "-30",
            "-z",
            "--format=%H%x00%as%x00%an%x00%s",
            "--no-show-signature",
        ];
        args.extend_from_slice(scope);
        let log = self.git(&args)?;
        let fields = log.split_terminator('\0').collect::<Vec<_>>();
        Ok(Value::Array(
            fields
                .chunks_exact(4)
                .map(|row| json!({"id":row[0],"date":row[1],"author":row[2],"title":row[3]}))
                .collect(),
        ))
    }

    fn verify_commit(&self, hash: &str) -> Result<()> {
        if !matches!(hash.len(), 40 | 64)
            || !hash.bytes().all(|byte| byte.is_ascii_hexdigit())
            || self.git(&["cat-file", "-t", hash])?.trim() != "commit"
        {
            return Err("无效提交版本".into());
        }
        Ok(())
    }

    pub(super) fn file_version(&self, path: &str, id: &str) -> Result<String> {
        if !path.split('/').all(valid) {
            return Err("无效文件路径".into());
        }
        self.verify_commit(id)?;
        let text = self.git(&["cat-file", "blob", &format!("{id}:{path}")])?;
        if text.len() > LIMIT || text.contains('\0') {
            return Err("仅支持 1 MiB 以内的文本版本".into());
        }
        Ok(text)
    }

    pub(super) fn revision_diff(&self, id: &str, base: Option<&str>) -> Result<String> {
        for hash in std::iter::once(id).chain(base) {
            self.verify_commit(hash)?;
        }
        if let Some(base) = base {
            self.git(&[
                "diff",
                "--no-ext-diff",
                "--no-textconv",
                "--no-renames",
                base,
                id,
                "--",
            ])
        } else {
            self.git(&[
                "show",
                "--no-ext-diff",
                "--no-textconv",
                "--no-renames",
                "--no-show-signature",
                "--format=fuller",
                "--stat",
                "--patch",
                id,
                "--",
            ])
        }
    }

    fn git_ready(&self) -> Result<()> {
        if !self.repository()? {
            return Err("请打开 Git 仓库根目录".into());
        }
        for marker in [
            "MERGE_HEAD",
            "CHERRY_PICK_HEAD",
            "REVERT_HEAD",
            "rebase-apply",
            "rebase-merge",
            "sequencer",
            "index.lock",
        ] {
            if self
                .root
                .join(".git")
                .join(marker)
                .try_exists()
                .map_err(error)?
            {
                return Err("仓库有未完成的 Git 操作，请先在外部处理".into());
            }
        }
        Ok(())
    }

    pub(super) fn commit_plan(&self) -> Result<Value> {
        self.commit_plan_for(false)
    }

    fn commit_hooks(&self, amend: bool) -> Result<Vec<PathBuf>> {
        let configured = self.git_command(&["rev-parse", "--git-path", "hooks"], true)?;
        let directory = self.root.join(
            configured
                .strip_suffix('\n')
                .ok_or("无法解析 Git 钩子目录")?,
        );
        let mut hooks = Vec::new();
        if directory == Path::new("/dev/null") {
            return Ok(hooks);
        }
        for name in [
            "pre-commit",
            "prepare-commit-msg",
            "commit-msg",
            "post-commit",
            "post-rewrite",
            "reference-transaction",
            "post-index-change",
            "pre-auto-gc",
        ] {
            if name == "post-rewrite" && !amend {
                continue;
            }
            let path = directory.join(name);
            match path.metadata() {
                Ok(meta) if meta.is_file() && meta.mode() & 0o111 != 0 => hooks.push(path),
                Ok(_) => (),
                Err(reason) if reason.kind() == std::io::ErrorKind::NotFound => (),
                Err(reason) => return Err(error(reason)),
            }
        }
        Ok(hooks)
    }

    fn commit_plan_for(&self, amend: bool) -> Result<Value> {
        self.git_ready()?;
        let branch = self
            .git(&["symbolic-ref", "--short", "HEAD"])
            .map_err(|_| "请先切换到本地分支")?;
        let head = self.git(&["rev-parse", "--revs-only", "HEAD"])?;
        let tree = self.git(&["write-tree"])?;
        let names = self.git(&[
            "diff",
            "--cached",
            "--name-only",
            "--no-renames",
            "--ignore-submodules=none",
            "-z",
            "--",
        ])?;
        let paths: Vec<_> = names.split_terminator('\0').collect();
        if amend && head.trim().is_empty() {
            return Err("没有可修订的提交".into());
        }
        if paths.is_empty() && !amend {
            return Err("没有已暂存的修改".into());
        }
        if paths.len() > 25
            || names.len() > 1500
            || paths.iter().any(|path| !path.split('/').all(valid))
        {
            return Err("暂存清单过长或含特殊路径，请在外部检查并提交".into());
        }
        Ok(
            json!({"branch":branch.trim(), "head":head.trim(), "tree":tree.trim(), "paths":paths,"amend":amend,"hooks":self.commit_hooks(amend)?}),
        )
    }

    pub(super) fn commit(&self, plan: &Value, message: &str) -> Result<()> {
        if message.trim().is_empty() || message.len() > 4096 || message.contains('\0') {
            return Err("请输入有效的提交说明".into());
        }
        let amend = plan["amend"] == true;
        if &self.commit_plan_for(amend)? != plan {
            return Err("分支或暂存内容已变化，请重新检查".into());
        }
        let mut args = vec!["commit"];
        if amend {
            args.push("--amend");
        }
        args.extend(["-m", message.trim()]);
        self.git_command(
            &args,
            plan["hooks"]
                .as_array()
                .is_some_and(|hooks| !hooks.is_empty()),
        )
        .map_err(|reason| format!("{reason}。请检查 Git 身份、签名和项目钩子"))?;
        Ok(())
    }

    pub(super) fn confirm_commit(
        &self,
        message: &str,
        expected: &str,
        amend: bool,
    ) -> Result<Value> {
        let _guard = self
            .git_operation_lock
            .try_lock()
            .map_err(|_| "已有 Git 操作在进行")?;
        let plan = self.commit_plan_for(amend)?;
        let identity: Value = serde_json::from_str(expected).map_err(error)?;
        if plan["branch"] != identity["branch"] || plan["head"] != identity["head"] {
            return Err("分支或提交已变化，请刷新后重试".into());
        }
        let mut expected_paths: Vec<String> =
            serde_json::from_value(identity["paths"].clone()).map_err(error)?;
        expected_paths.sort();
        let mut paths: Vec<String> =
            serde_json::from_value(plan["paths"].clone()).map_err(error)?;
        paths.sort();
        if paths != expected_paths {
            return Err("暂存清单已变化，请刷新后重试".into());
        }
        static SENSITIVE: LazyLock<regex::Regex> = LazyLock::new(|| {
            regex::Regex::new(
            r"(?i)(^|/)(\.env(\.|$)|\.(ssh|aws|gnupg)/|\.(npmrc|netrc)$|id_(rsa|ed25519|ecdsa|dsa)|credentials(\.|$)|secrets?(\.|/|$))|\.(key|pem|p12|pfx|jks)$"
        ).unwrap()
        });
        let hooks: Vec<String> = serde_json::from_value(plan["hooks"].clone()).map_err(error)?;
        let mut warnings = Vec::new();
        if amend {
            warnings.push("修订上次提交会改写历史".to_owned());
        }
        if !hooks.is_empty() {
            warnings.push(format!(
                "本次提交可能运行以下 Git 钩子：\n{}",
                hooks.join("\n")
            ));
        }
        if paths.iter().any(|path| SENSITIVE.is_match(path)) {
            warnings.push("暂存清单可能包含敏感文件，请检查后再提交".to_owned());
        }
        if !warnings.is_empty() {
            let (title, button) = if amend {
                ("修订上次提交？", "修订提交")
            } else if !hooks.is_empty() {
                ("允许本次提交运行 Git 钩子？", "允许并提交")
            } else {
                ("提交可能包含敏感信息的文件？", "仍然提交")
            };
            let choice = rfd::MessageDialog::new()
                .set_title(title)
                .set_description(format!(
                    "{} · {}\n{}\n\n{}\n\n{}",
                    self.root.display(),
                    plan["branch"].as_str().unwrap(),
                    warnings.join("\n"),
                    paths.join("\n"),
                    message
                ))
                .set_buttons(rfd::MessageButtons::OkCancelCustom(
                    button.into(),
                    "取消".into(),
                ))
                .show();
            if choice != rfd::MessageDialogResult::Custom(button.into()) {
                return Ok(Value::Bool(false));
            }
        }
        self.commit(&plan, message)?;
        let head = self.git(&["rev-parse", "HEAD"]).unwrap_or_default();
        let head = head.trim();
        let verified = !amend
            && !head.is_empty()
            && self
                .git(&[
                    "show",
                    "-s",
                    "--no-show-signature",
                    "--format=%T:%P",
                    head,
                    "--",
                ])
                .is_ok_and(|value| {
                    value.trim()
                        == format!(
                            "{}:{}",
                            plan["tree"].as_str().unwrap(),
                            plan["head"].as_str().unwrap()
                        )
                });
        Ok(json!({"head":head,"verified":verified}))
    }

    pub(super) fn discard_plan(&self, payload: &str) -> Result<(Vec<String>, String)> {
        use sha2::{Digest, Sha256};
        self.git_ready()?;
        if self.console_has_command()? || self.closed.load(std::sync::atomic::Ordering::Acquire) {
            return Err("请确认项目仍打开，并等待终端命令结束".into());
        }
        let entries: Vec<Value> = serde_json::from_str(payload).map_err(error)?;
        if entries.is_empty() || entries.len() > 100 {
            return Err("每次可放弃 1 至 100 个已跟踪文件的修改".into());
        }
        let status = self.status()?;
        let files = status["files"].as_array().ok_or("未找到仓库")?;
        let mut paths = Vec::new();
        let mut digest = Sha256::new();
        digest.update(self.git(&["write-tree"])?);
        for entry in entries {
            let path = entry["path"].as_str().ok_or("缺少路径")?;
            let code = entry["code"].as_str().ok_or("缺少状态")?;
            if !matches!(code, " M" | "MM" | "AM" | " D" | "MD" | "AD") || !files.contains(&entry) {
                return Err("仅可放弃已跟踪文件的未暂存修改，请刷新后重试".into());
            }
            if code.ends_with('M') {
                let (parent, name) = self.file_parent(path)?;
                let (text, mode) = Self::text(&parent, name)?;
                digest.update(mode.bits().to_le_bytes());
                digest.update(Sha256::digest(text));
            } else {
                self.file_parent(path)?;
                if !matches!(self.root.join(path).symlink_metadata(), Err(reason) if reason.kind() == std::io::ErrorKind::NotFound)
                {
                    return Err("文件状态已改变，请刷新".into());
                }
            }
            paths.push(path.to_owned());
        }
        Ok((paths, format!("{:x}", digest.finalize())))
    }

    pub(super) fn restore_worktree(
        &self,
        payload: &str,
        plan: &(Vec<String>, String),
    ) -> Result<String> {
        if &self.discard_plan(payload)? != plan {
            return Err("文件或暂存内容已变化，未放弃修改".into());
        }
        let mut args = vec!["restore", "--worktree", "--"];
        args.extend(plan.0.iter().map(String::as_str));
        self.git(&args)
    }

    pub(super) fn discard(&self, payload: &str) -> Result<Value> {
        let _guard = self
            .git_operation_lock
            .try_lock()
            .map_err(|_| "已有 Git 操作在进行")?;
        let plan = self.discard_plan(payload)?;
        let choice = rfd::MessageDialog::new()
            .set_title(format!("放弃 {} 个文件的未暂存修改？", plan.0.len()))
            .set_description(format!(
                "将恢复为暂存区版本，已暂存内容不变。此操作无法撤销。\n{}\n\n{}",
                self.root.display(),
                plan.0.join("\n")
            ))
            .set_buttons(rfd::MessageButtons::OkCancelCustom(
                "放弃修改".into(),
                "取消".into(),
            ))
            .show();
        if choice != rfd::MessageDialogResult::Custom("放弃修改".into()) {
            return Ok(Value::Bool(false));
        }
        self.restore_worktree(payload, &plan)?;
        Ok(Value::Bool(true))
    }

    pub(super) fn stage(&self, path: &str, stage: bool) -> Result<String> {
        let _guard = self
            .git_operation_lock
            .try_lock()
            .map_err(|_| "已有 Git 操作在进行")?;
        let status = self.status()?;
        let entry = status["files"]
            .as_array()
            .and_then(|files| files.iter().find(|file| file["path"] == path))
            .ok_or("文件状态已改变，请刷新")?;
        self.stage_entries(&status, std::slice::from_ref(entry), stage)
    }

    pub(super) fn stage_batch(&self, payload: &str, stage: bool) -> Result<String> {
        let _guard = self
            .git_operation_lock
            .try_lock()
            .map_err(|_| "已有 Git 操作在进行")?;
        let entries: Vec<Value> = serde_json::from_str(payload).map_err(error)?;
        self.stage_entries(&self.status()?, &entries, stage)
    }

    fn stage_entries(&self, status: &Value, entries: &[Value], stage: bool) -> Result<String> {
        if entries.is_empty() || entries.len() > 512 {
            return Err("每次请选择 1 至 512 个文件".into());
        }
        let files = status["files"].as_array().ok_or("未找到仓库")?;
        let mut args = if stage {
            vec!["add", "--"]
        } else if status["branch"]
            .as_str()
            .is_some_and(|branch| branch.starts_with("No commits yet on "))
        {
            vec!["rm", "--cached", "--"]
        } else {
            vec!["restore", "--staged", "--"]
        };
        for entry in entries {
            let path = entry["path"].as_str().ok_or("缺少路径")?;
            let code = entry["code"].as_str().ok_or("缺少状态")?;
            if !path.split('/').all(valid)
                || !files.contains(entry)
                || (stage && code.ends_with(' '))
                || (!stage && code.starts_with([' ', '?']))
            {
                return Err("文件状态已改变，请刷新".into());
            }
            self.validate_stage(path, code, stage)?;
            args.push(path);
        }
        self.git(&args)
    }

    fn validate_stage(&self, path: &str, code: &str, stage: bool) -> Result<()> {
        if code.contains('U') || matches!(code, "AA" | "DD") {
            if !stage || !matches!(code, "UU" | "AA") {
                return Err("删除或特殊冲突请在外部处理".into());
            }
            if self.read(path)?.lines().any(|line| {
                ["<<<<<<<", "|||||||", "=======", ">>>>>>>"]
                    .iter()
                    .any(|mark| line.starts_with(mark))
            }) {
                return Err("仍有冲突标记，请解决并保存后再暂存".into());
            }
        }
        if stage {
            if code.ends_with('D') {
                if self.root.join(path).try_exists().map_err(error)? {
                    return Err("文件状态已改变，请刷新".into());
                }
            } else {
                self.read(path)?;
            }
        }
        Ok(())
    }

    pub(super) fn git_stats(&self) -> Result<Value> {
        let mut stats = json!({"working":{},"staged":{}});
        for group in ["working", "staged"] {
            let mut args = vec![
                "diff",
                "--numstat",
                "-z",
                "--no-renames",
                "--no-ext-diff",
                "--no-textconv",
                "--ignore-submodules=all",
            ];
            if group == "staged" {
                args.push("--cached");
            }
            args.push("--");
            for row in self.git(&args)?.split_terminator('\0') {
                let mut fields = row.splitn(3, '\t');
                if let (Some(added), Some(removed), Some(path)) = (
                    fields.next().and_then(|v| v.parse::<usize>().ok()),
                    fields.next().and_then(|v| v.parse::<usize>().ok()),
                    fields.next(),
                ) {
                    stats[group][path] = json!([added, removed]);
                }
            }
        }
        Ok(stats)
    }

    pub(super) fn diff(&self, path: &str, staged: bool) -> Result<String> {
        if !path.split('/').all(valid) {
            return Err("无效文件路径".into());
        }
        let mut args = vec![
            "diff",
            "--no-ext-diff",
            "--no-textconv",
            "--no-renames",
            "--ignore-submodules=all",
        ];
        if staged {
            args.push("--cached");
        }
        args.extend(["--", path]);
        self.git(&args)
    }
}
