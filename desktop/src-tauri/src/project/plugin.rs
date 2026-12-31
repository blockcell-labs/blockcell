use super::{error, recent, Project, Result, PROJECTS};
use crate::plugins::package::{allowed, collect, DirectoryKind};
use rustix::fs::{mkdirat, openat, Mode, OFlags};
use serde_json::{json, Value};
use std::{collections::BTreeMap, fs::File, io::Write, sync::atomic::Ordering};

type Files = BTreeMap<String, Vec<u8>>;

pub(super) fn check_status(result: &Result<Value>) -> Value {
    match result {
        Ok(snapshot) if snapshot["runnable"] == true => json!({"status":"ok"}),
        Ok(_) => json!({"status":"entry"}),
        Err(reason) => {
            let location = reason.strip_prefix("main.js:")
                .and_then(|text| text.split_once(' '))
                .and_then(|(position, _)| position.split_once(':'))
                .and_then(|(line, column)| Some((line.parse::<u32>().ok()?, column.parse::<u32>().ok()?)));
            match location {
                Some((line, column)) => json!({"status":"syntax","line":line,"column":column}),
                None => json!({"status":"package"}),
            }
        }
    }
}

pub(super) fn create_copy(
    data: &std::path::Path,
    history: &std::path::Path,
    name: &str,
    draft: &str,
    files: &Files,
) -> Result<Project> {
    if !super::valid(name) {
        return Err("无效插件项目名称".into());
    }
    let data = Project::open(data, false)?;
    match mkdirat(&data.handle, "projects", Mode::RWXU) {
        Ok(()) | Err(rustix::io::Errno::EXIST) => (),
        Err(reason) => return Err(error(reason)),
    }
    let parent = data.directory("projects")?;
    let mut folder: String = name.chars().take(48).collect();
    match mkdirat(&parent, folder.as_str(), Mode::RWXU) {
        Ok(()) => (),
        Err(rustix::io::Errno::EXIST) => {
            folder.push_str(&format!(
                "-{}",
                &uuid::Uuid::new_v4().simple().to_string()[..8]
            ));
            mkdirat(&parent, folder.as_str(), Mode::RWXU).map_err(error)?;
        }
        Err(reason) => return Err(error(reason)),
    }
    let root = data.root.join("projects").join(folder);
    let project = Project::open(&root, true)?;
    if project.root != root {
        return Err("插件项目目录已变化".into());
    }
    project.seed_plugin(draft, files)?;
    recent::set_trust(history, &project, true)?;
    Ok(project)
}

pub(crate) fn plugin_files(id: &str, draft: &str) -> Result<Files> {
    let project = PROJECTS
        .lock()
        .map_err(error)?
        .get(id)
        .cloned()
        .ok_or("项目已关闭")?;
    project.plugin_files(draft)
}

pub(crate) fn verify_plugin_project(id: &str, recent_id: &str) -> Result<()> {
    let project = PROJECTS
        .lock()
        .map_err(error)?
        .get(id)
        .cloned()
        .ok_or("项目已关闭")?;
    if project.recent_id.as_deref() != Some(recent_id) || recent_id.is_empty() {
        return Err("项目来源不匹配，请重新打开原项目".into());
    }
    if let Some(history) = &project.trust_history {
        if recent::resolve(history, recent_id)? != project.root {
            return Err("原项目目录已变化，请重新选择".into());
        }
    }
    Ok(())
}

impl Project {
    pub(super) fn check_plugin_target(&self, draft: &str) -> Result<()> {
        if !self.trusted
            || self.closed.load(Ordering::Acquire)
            || self
                .trust_history
                .as_ref()
                .is_some_and(|history| !recent::trusted(history, self))
        {
            return Err("请重新打开并信任该插件项目".into());
        }
        if !uuid::Uuid::parse_str(draft).is_ok_and(|id| id.to_string() == draft) {
            return Err("无效插件项目标识".into());
        }
        self.location("")?;
        Ok(())
    }

    pub(super) fn seed_plugin(&self, draft: &str, files: &Files) -> Result<()> {
        self.check_plugin_target(draft)?;
        if files
            .keys()
            .any(|name| name == "signature.json" || !allowed(name, false))
        {
            return Err("不支持的插件文件".into());
        }
        for (name, data) in files {
            let mut parent = self.handle.try_clone().map_err(error)?;
            let mut parts = name.split('/').peekable();
            let leaf = loop {
                let part = parts.next().ok_or("无效插件文件名")?;
                if parts.peek().is_none() {
                    break part;
                }
                match mkdirat(&parent, part, Mode::RWXU) {
                    Ok(()) | Err(rustix::io::Errno::EXIST) => (),
                    Err(reason) => return Err(error(reason)),
                }
                parent = openat(
                    &parent,
                    part,
                    OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                    Mode::empty(),
                )
                .map_err(error)?
                .into();
            };
            let mut file: File = openat(
                &parent,
                leaf,
                OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::CLOEXEC | OFlags::NOFOLLOW,
                Mode::RUSR | Mode::WUSR,
            )
            .map_err(error)?
            .into();
            file.write_all(data).map_err(error)?;
        }
        Ok(())
    }

    pub(super) fn plugin_files(&self, draft: &str) -> Result<Files> {
        self.check_plugin_target(draft)?;
        let folder = format!("plugin-{draft}");
        let root = match openat(
            &self.handle,
            folder.as_str(),
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        ) {
            Ok(handle) => File::from(handle),
            Err(rustix::io::Errno::NOENT) => self.handle.try_clone().map_err(error)?,
            Err(reason) => return Err(error(reason)),
        };
        collect(&root, DirectoryKind::Project).map_err(error)
    }
}
