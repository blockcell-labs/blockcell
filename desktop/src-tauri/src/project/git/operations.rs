use super::*;

#[derive(serde::Deserialize)]
struct Request {
    branch: String,
    head: String,
    name: String,
    url: String,
    #[serde(default)]
    target: String,
}

fn confirmation(action: &str, trusted_push: bool) -> Option<(&'static str, &'static str)> {
    match action {
        "delete_branch" => Some(("删除本地分支？", "删除分支")),
        "drop_stash" => Some(("删除储藏后可能无法恢复，继续？", "删除储藏")),
        "add_remote" => Some(("添加此远端仓库？", "添加远端")),
        "remove_remote" => Some(("移除远端及本地跟踪引用？", "移除远端")),
        "push" if !trusted_push => Some(("允许推送到此远端分支？", "允许并推送")),
        "publish" => Some(("发布到此远端并建立跟踪关系？", "发布分支")),
        _ => None,
    }
}

#[test]
fn confirmations_only_interrupt_risky_operations() {
    for action in [
        "fetch",
        "pull",
        "stash",
        "apply_stash",
        "switch_branch",
        "create_branch",
        "rename_branch",
        "track_branch",
    ] {
        assert!(confirmation(action, false).is_none());
    }
    for action in [
        "push",
        "delete_branch",
        "drop_stash",
        "add_remote",
        "remove_remote",
    ] {
        assert!(confirmation(action, false).is_some());
    }
    assert!(confirmation("push", true).is_none());
}

fn https_url(value: &str) -> bool {
    value.starts_with("https://")
        && value.len() <= 1024
        && !value.contains(['@', '?', '#', '\\', '%'])
        && value.bytes().all(|byte| byte.is_ascii_graphic())
        && tauri::Url::parse(value).is_ok_and(|url| {
            url.host_str().is_some() && url.path().len() > 1 && url.as_str() == value
        })
}

fn remote_name(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 100
        && !value.starts_with(['-', '.'])
        && !value.contains("..")
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-_.".contains(&byte))
}

impl Project {
    pub(in crate::project) fn git_graph(&self) -> Result<String> {
        self.git(&[
            "log",
            "--graph",
            "-60",
            "--branches",
            "--remotes",
            "--no-show-signature",
            "--decorate=short",
            "--format=%h%d %s",
        ])
    }

    fn git_identity(&self) -> Result<(String, String)> {
        let branch = self.git(&["symbolic-ref", "HEAD"]).unwrap_or_default();
        let branch = branch
            .trim()
            .strip_prefix("refs/heads/")
            .unwrap_or_default();
        let head = self.git(&["rev-parse", "--revs-only", "HEAD"])?;
        Ok((branch.to_owned(), head.trim().to_owned()))
    }

    fn remote_url(&self, name: &str) -> Option<String> {
        if !remote_name(name) {
            return None;
        }
        let url = self.git(&["remote", "get-url", "--all", name]).ok()?;
        let push = self
            .git(&["remote", "get-url", "--push", "--all", name])
            .ok()?;
        let url = url.strip_suffix('\n')?;
        (https_url(url) && push.strip_suffix('\n') == Some(url)).then(|| url.to_owned())
    }

    fn stash_list(&self) -> Result<Vec<Value>> {
        let list = self.git(&["stash", "list", "-30", "--format=%H%x00%as%x00%s"])?;
        Ok(list
            .lines()
            .filter_map(|line| {
                let mut fields = line.splitn(3, '\0');
                Some(json!({"id":fields.next()?, "date":fields.next()?, "title":fields.next()?}))
            })
            .collect())
    }

    pub(in crate::project) fn stash_diff(&self, id: &str) -> Result<String> {
        if !self.stash_list()?.iter().any(|entry| entry["id"] == id) {
            return Err("储藏已变化，请刷新".into());
        }
        self.git(&[
            "diff",
            "--no-ext-diff",
            "--no-textconv",
            &format!("{id}^1"),
            id,
            "--",
        ])
    }

    fn remote_branches(&self) -> Result<Vec<String>> {
        Ok(self
            .git(&[
                "for-each-ref",
                "--format=%(refname:strip=2)%00%(symref)",
                "refs/remotes/",
            ])?
            .lines()
            .filter_map(|line| line.strip_suffix('\0').map(str::to_owned))
            .collect())
    }

    fn stash_ref(&self, id: &str) -> Result<String> {
        let index = self
            .stash_list()?
            .iter()
            .position(|entry| entry["id"] == id)
            .ok_or("储藏已变化，请刷新")?;
        Ok(format!("stash@{{{index}}}"))
    }

    fn upstream(&self, branch: &str) -> Result<Option<(String, String)>> {
        if branch.is_empty() {
            return Ok(None);
        }
        let output = self.git(&[
            "for-each-ref",
            "--format=%(refname)%00%(upstream:remotename)%00%(upstream:remoteref)",
            &format!("refs/heads/{branch}"),
        ])?;
        for line in output.lines() {
            let mut fields = line.split('\0');
            if fields.next() != Some(format!("refs/heads/{branch}").as_str()) {
                continue;
            }
            let name = fields.next().unwrap_or_default();
            if let Some(target) = fields
                .next()
                .and_then(|value| value.strip_prefix("refs/heads/"))
            {
                if remote_name(name) {
                    return Ok(Some((name.into(), target.into())));
                }
            }
        }
        Ok(None)
    }

    pub(in crate::project) fn git_overview(&self) -> Result<Value> {
        let (branch, head) = self.git_identity()?;
        let upstream = self.upstream(&branch)?;
        let branches = self
            .branches()?
            .lines()
            .map(str::to_owned)
            .collect::<Vec<_>>();
        let mut remotes = Vec::new();
        for name in self
            .git(&["remote"])?
            .lines()
            .filter(|name| remote_name(name))
            .take(20)
        {
            let target = upstream
                .as_ref()
                .filter(|(remote, _)| remote == name)
                .map_or(branch.as_str(), |(_, target)| target.as_str());
            let reference = format!("refs/remotes/{name}/{target}");
            let tip = self
                .git(&["rev-parse", "--verify", &reference])
                .unwrap_or_default();
            let counts = if head.is_empty() || tip.trim().is_empty() {
                None
            } else {
                self.git(&[
                    "rev-list",
                    "--count",
                    "--left-right",
                    &format!("{head}...{}", tip.trim()),
                    "--",
                ])
                .ok()
            };
            let mut counts = counts
                .as_deref()
                .unwrap_or_default()
                .split_whitespace()
                .filter_map(|value| value.parse::<usize>().ok());
            remotes.push(json!({"name":name, "branch":target, "tip":tip.trim(), "url":self.remote_url(name), "ahead":counts.next(), "behind":counts.next()}));
        }
        Ok(
            json!({"branch":branch, "head":head, "upstream":upstream.map(|(name, _)| name), "branches":branches, "remoteBranches":self.remote_branches()?, "remotes":remotes, "stashes":self.stash_list()?}),
        )
    }

    fn require_clean(&self) -> Result<()> {
        if !self
            .git(&[
                "status",
                "--porcelain=v1",
                "-z",
                "--untracked-files=normal",
                "--ignore-submodules=none",
            ])?
            .is_empty()
        {
            return Err("工作区不干净，请先提交或储藏修改，并处理未跟踪文件".into());
        }
        Ok(())
    }

    fn operation_plan(&self, action: &str, request: &Request) -> Result<String> {
        self.git_ready()?;
        if self.closed.load(std::sync::atomic::Ordering::Acquire) {
            return Err("项目已关闭".into());
        }
        if !matches!(action, "fetch" | "push" | "publish") && self.console_has_command()? {
            return Err("请等待终端前台命令结束".into());
        }
        let (branch, head) = self.git_identity()?;
        if branch != request.branch || head != request.head || branch.is_empty() || head.is_empty()
        {
            return Err("请确认当前为已提交的本地分支，刷新后重试".into());
        }
        let name = request.name.as_str();
        if name.len() > 240
            || name.starts_with('-')
            || name.chars().any(|ch| {
                ch.is_control() || matches!(ch, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
            })
        {
            return Err("无效名称".into());
        }
        let detail = match action {
            "track_branch" => {
                let (_, local) = name.split_once('/').ok_or("无效远端分支")?;
                if !self.remote_branches()?.iter().any(|item| item == name)
                    || local.starts_with('-')
                    || self.git(&["check-ref-format", "--branch", local])?.trim() != local
                {
                    return Err("远端分支不存在或名称无效".into());
                }
                let target =
                    self.git(&["rev-parse", "--verify", &format!("refs/remotes/{name}")])?;
                format!("创建本地分支 {local} 跟踪 {name}，不自动切换\n{target}")
            }
            "drop_stash" => format!("永久删除储藏 {}，无法撤销。\n{name}", self.stash_ref(name)?),
            "create_branch" | "switch_branch" | "delete_branch" | "rename_branch" => {
                if name == branch
                    || name.is_empty()
                    || name == "HEAD"
                    || self.git(&["check-ref-format", "--branch", name])?.trim() != name
                {
                    return Err("无效分支名或已在当前分支".into());
                }
                let reference = format!("refs/heads/{name}");
                if action == "rename_branch" {
                    format!("将当前分支 {branch} 重命名为 {name}，不修改远端")
                } else if action == "create_branch" {
                    format!("从当前提交创建本地分支 {name}，不自动切换")
                } else {
                    let target = self.git(&["rev-parse", "--verify", &reference])?;
                    if action == "switch_branch" {
                        self.require_clean()?;
                        format!("切换到 {name}，将更新工作区\n{target}")
                    } else {
                        self.git(&["merge-base", "--is-ancestor", target.trim(), &head])
                            .map_err(|_| "目标尚未合入当前分支，不能删除")?;
                        format!("删除已合并的本地分支 {name}，不删除远端分支\n{target}")
                    }
                }
            }
            "stash" => {
                let diff = self.git(&["status", "--porcelain=v1", "--untracked-files=no"])?;
                if diff.is_empty() {
                    return Err("没有已跟踪的修改可储藏".into());
                }
                if diff.len() > 2000 {
                    return Err("变更清单过长，请在外部储藏".into());
                }
                format!("储藏已跟踪文件和暂存区修改，未跟踪文件保持不变。\n{diff}")
            }
            "apply_stash" => {
                self.require_clean()?;
                if !self.stash_list()?.iter().any(|entry| entry["id"] == name) {
                    return Err("储藏已变化，请刷新".into());
                }
                format!("恢复储藏及原暂存状态，保留储藏记录。冲突需手动处理。\n{name}")
            }
            "add_remote" if remote_name(name) && https_url(&request.url) => {
                format!("添加远端 {name}\n{}", request.url)
            }
            "remove_remote" if remote_name(name) => {
                if self.remote_url(name).as_deref() != Some(&request.url) {
                    return Err("远端配置已变化或不受支持".into());
                }
                format!(
                    "移除远端 {name} 及本地跟踪引用，不删除服务器上的仓库。\n{}",
                    request.url
                )
            }
            "fetch" | "pull" | "push" | "publish" => {
                let upstream = self.upstream(&branch)?;
                let target = upstream
                    .as_ref()
                    .filter(|(remote, _)| remote == name)
                    .map_or(branch.as_str(), |(_, target)| target.as_str());
                if request.target != target
                    || target == "HEAD"
                    || self
                        .git(&["check-ref-format", &format!("refs/heads/{target}")])
                        .is_err()
                    || target.chars().any(|ch| {
                        ch.is_control()
                            || matches!(ch, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
                    })
                {
                    return Err("同步目标已变化或名称无效，请刷新后重试".into());
                }
                let url = self
                    .remote_url(name)
                    .ok_or("仅支持单一、不含凭据且读写一致的 HTTPS 远端")?;
                if url != request.url || self.git(&["ls-remote", "--get-url", &url])?.trim() != url
                {
                    return Err("远端地址发生变化或存在重写，请检查配置".into());
                }
                let label = match action {
                    "push" => "将当前提交和历史上传到以下远端分支，不强推",
                    "publish" => "上传当前提交和历史，并将当前分支的上游设置为以下目标，不强推",
                    "pull" => {
                        self.require_clean()?;
                        "获取并仅快进合入当前分支，不自动合并或变基"
                    }
                    _ => "更新本地跟踪引用，不修改工作区",
                };
                format!("{label}\n{name}/{target}\n{url}")
            }
            _ => return Err("不支持该操作或地址。请使用不含凭据的 HTTPS 仓库地址".into()),
        };
        Ok(format!(
            "{}\n当前分支：{branch} · {head}\n\n{detail}",
            self.root.display()
        ))
    }

    pub(in crate::project) fn git_operation(
        &self,
        action: &str,
        payload: &str,
        ask: impl FnOnce(&str, String, &str, bool) -> Result<bool>,
    ) -> Result<Value> {
        let _guard = self
            .git_operation_lock
            .try_lock()
            .map_err(|_| "已有 Git 操作在进行")?;
        let request: Request = serde_json::from_str(payload).map_err(error)?;
        let plan = self.operation_plan(action, &request)?;
        let name = request.name.as_str();
        let history = self.trust_history.as_deref();
        let trusted_push = action == "push"
            && history.is_some_and(|path| {
                recent::trusted_push(path, self, name, &request.target, &request.url)
                    && self
                        .git(&[
                            "show-ref",
                            "--verify",
                            &format!("refs/remotes/{name}/{}", request.target),
                        ])
                        .is_ok()
            });
        if let Some((title, button)) = confirmation(action, trusted_push) {
            let description = if matches!(action, "push" | "publish") && history.is_some() {
                format!("{plan}\n\n推送成功后，本机会记住此项目的远端地址和分支。")
            } else {
                plan.clone()
            };
            let danger = matches!(action, "delete_branch" | "drop_stash" | "remove_remote");
            if !ask(title, description, button, danger)? {
                return Ok(Value::Bool(false));
            }
            if self.operation_plan(action, &request)? != plan {
                return Err("仓库已变化，请刷新重试".into());
            }
        }
        match action {
            "rename_branch" => self.git(&["branch", "-m", "--", &request.branch, name])?,
            "track_branch" => self.git(&[
                "branch",
                "--track",
                "--",
                name.split_once('/').ok_or("无效远端分支")?.1,
                &format!("refs/remotes/{name}"),
            ])?,
            "drop_stash" => self.git(&["stash", "drop", &self.stash_ref(name)?])?,
            "create_branch" => self.git(&["branch", "--no-track", "--", name, &request.head])?,
            "switch_branch" => self.git(&[
                "checkout",
                "--no-guess",
                "--no-overwrite-ignore",
                name,
                "--",
            ])?,
            "delete_branch" => self.git(&["branch", "-d", "--", name])?,
            "stash" => self.git(&["stash", "push", "-m", "BlockCell Desktop"])?,
            "apply_stash" => self
                .git(&["stash", "apply", "--index", name])
                .map_err(|_| "恢复未完成，请检查工作区冲突，储藏仍保留")?,
            "add_remote" => self.git(&["remote", "add", name, &request.url])?,
            "remove_remote" => {
                if let Some(path) = history {
                    recent::update_push(path, self, name, None)?;
                }
                self.git(&["remote", "remove", name])?
            }
            "fetch" | "pull" | "push" | "publish" => {
                let branch = &request.target;
                let tracking = format!("refs/remotes/{name}/{branch}");
                let target = format!("refs/heads/{branch}");
                if matches!(action, "push" | "publish") {
                    self.git(&[
                        "push",
                        "--no-follow-tags",
                        "--recurse-submodules=no",
                        "--",
                        &request.url,
                        &format!("{}:{target}", request.head),
                    ])
                    .map_err(|_| "推送失败，请检查网络、凭据和远端进度；不会强推")?;
                    if let Some(path) = history.filter(|_| !trusted_push) {
                        let _ = recent::update_push(path, self, name, Some((branch, &request.url)));
                    }
                    if self.git(&["update-ref", &tracking, &request.head]).is_err() {
                        return Ok(json!({"warning":"推送成功，本地跟踪引用未更新，请重新获取"}));
                    }
                    if action == "publish"
                        && self
                            .git(&[
                                "branch",
                                &format!("--set-upstream-to={tracking}"),
                                "--",
                                &request.branch,
                            ])
                            .is_err()
                    {
                        return Ok(json!({"warning":"推送成功，但未能设置上游，请检查分支配置"}));
                    }
                    String::new()
                } else {
                    if self
                        .git(&[
                            "fetch",
                            "--no-tags",
                            "--no-recurse-submodules",
                            "--",
                            &request.url,
                            &format!("{target}:{tracking}"),
                        ])
                        .is_err()
                    {
                        if self
                            .git(&["ls-remote", "--refs", "--", &request.url, &target])
                            .is_ok_and(|output| output.is_empty())
                        {
                            return Ok(json!({"missing":true}));
                        }
                        return Err("获取失败，请检查网络、凭据及远端分支".into());
                    }
                    if action == "pull" {
                        if self.operation_plan(action, &request)? != plan {
                            return Err("已获取，但仓库已变化，未合入".into());
                        }
                        let revision = self.git(&["rev-parse", "--verify", &tracking])?;
                        let count = self.git(&[
                            "rev-list",
                            "--count",
                            &format!("{}..{}", request.head, revision.trim()),
                            "--",
                        ])?;
                        self.git(&[
                            "merge",
                            "--ff-only",
                            "--no-overwrite-ignore",
                            "--no-autostash",
                            revision.trim(),
                        ])
                        .map_err(|_| "已获取但无法快进，请在外部检查分叉和冲突")?;
                        return Ok(json!({"pulled":count.trim().parse::<usize>().map_err(error)?}));
                    } else {
                        String::new()
                    }
                }
            }
            _ => return Err("无效 Git 操作".into()),
        };
        Ok(Value::Bool(true))
    }
}
