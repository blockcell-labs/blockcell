mod git;
mod files;
mod recent;
mod plugin;
pub(crate) use plugin::{plugin_files, verify_plugin_project};
mod review;
mod runner;
mod search;
#[cfg(test)]
mod tests;

use crate::dialog::{Choice, Dialog, Prompt};
use rustix::fs::{openat, renameat, unlinkat, AtFlags, Dir, FileType, Mode, OFlags};
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    fs::File,
    io::{Read, Write},
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    sync::{Arc, LazyLock, Mutex},
};
use uuid::Uuid;

type Result<T> = std::result::Result<T, String>;
type Registry = HashMap<String, Arc<Project>>;
static PROJECTS: LazyLock<Mutex<Registry>> = LazyLock::new(Mutex::default);
pub(super) fn shutdown() {
    let projects = std::mem::take(&mut *PROJECTS.lock().unwrap_or_else(|error| error.into_inner()));
    for project in projects.values() {
        project.close();
    }
}
const LIMIT: usize = 1024 * 1024;

struct Project {
    root: PathBuf,
    recent_id: Option<String>,
    handle: File,
    trusted: bool,
    trust_history: Option<PathBuf>,
    review_dir: Option<PathBuf>,
    review_undo: Mutex<Vec<review::Undo>>,
    watcher: Option<notify::RecommendedWatcher>,
    revision: Arc<std::sync::atomic::AtomicU64>,
    runners: [Arc<Mutex<runner::Console>>; 4],
    replacement: Mutex<Option<files::Replacement>>,
    search_request: std::sync::atomic::AtomicUsize,
    git_operation_lock: Mutex<()>,
    closed: std::sync::atomic::AtomicBool,
}

fn error(reason: impl std::fmt::Display) -> String {
    reason.to_string()
}

fn valid(name: &str) -> bool {
    !matches!(name, "" | "." | "..")
        && !name.eq_ignore_ascii_case(".git")
        && !name.contains(['/', '\\', ':'])
        && !name.chars().any(char::is_control)
}

impl Project {
    fn open(root: &Path, trusted: bool) -> Result<Self> {
        let root = root.canonicalize().map_err(error)?;
        if !root.is_dir()
            || root.parent().is_none()
            || root.iter().any(|part| part.eq_ignore_ascii_case(".git"))
        {
            return Err("请选择项目目录，而非磁盘根目录或 Git 元数据目录".into());
        }
        let handle = File::open(&root).map_err(error)?;
        Ok(Self {
            root,
            recent_id: None,
            handle,
            trusted,
            trust_history: None,
            review_dir: None,
            review_undo: Default::default(),
            watcher: None,
            revision: Arc::default(),
            runners: Default::default(),
            replacement: Default::default(),
            search_request: Default::default(),
            git_operation_lock: Default::default(),
            closed: false.into(),
        })
    }

    fn directory(&self, path: &str) -> Result<File> {
        let mut dir = self.handle.try_clone().map_err(error)?;
        if !path.is_empty() {
            for name in path.split('/') {
                if !valid(name) {
                    return Err("无效项目路径".into());
                }
                dir = openat(
                    &dir,
                    name,
                    OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                    Mode::empty(),
                )
                .map_err(error)?
                .into();
            }
        }
        Ok(dir)
    }

    fn list(&self, path: &str) -> Result<Vec<Value>> {
        let dir = self.directory(path)?;
        let mut files = Vec::new();
        for item in Dir::read_from(&dir).map_err(error)? {
            let item = item.map_err(error)?;
            let Ok(name) = item.file_name().to_str() else {
                continue;
            };
            if !valid(name)
                || !matches!(
                    item.file_type(),
                    FileType::Directory | FileType::RegularFile
                )
            {
                continue;
            }
            let folder = item.file_type() == FileType::Directory;
            if folder && matches!(name, "node_modules" | "target" | ".venv" | "__pycache__") {
                continue;
            }
            if files.len() == 5000 {
                return Err("目录超过 5000 项，请打开更小的项目目录".into());
            }
            files.push(json!({"name": name, "folder": folder}));
        }
        Ok(files)
    }

    fn file_parent<'path>(&self, path: &'path str) -> Result<(File, &'path str)> {
        let (parent, name) = path.rsplit_once('/').unwrap_or(("", path));
        if path.starts_with('/') || !valid(name) || parent.ends_with('/') {
            return Err("无效项目路径".into());
        }
        Ok((self.directory(parent)?, name))
    }

    fn location(&self, path: &str) -> Result<PathBuf> {
        let current = self.root.symlink_metadata().map_err(error)?;
        let original = self.handle.metadata().map_err(error)?;
        if !current.is_dir() || (current.dev(), current.ino()) != (original.dev(), original.ino()) {
            return Err("项目目录已变化，请重新打开".into());
        }
        if !path.is_empty() && self.directory(path).is_err() {
            let (parent, name) = self.file_parent(path)?;
            Self::regular(&parent, name)?;
        }
        Ok(self.root.join(path))
    }

    fn read(&self, path: &str) -> Result<String> {
        let (parent, name) = self.file_parent(path)?;
        Self::text(&parent, name).map(|(text, _)| text)
    }

    fn regular(parent: &File, name: &str) -> Result<(File, std::fs::Metadata)> {
        let file: File = openat(
            parent,
            name,
            OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map_err(error)?
        .into();
        let meta = file.metadata().map_err(error)?;
        if !meta.is_file() || meta.nlink() != 1 {
            return Err("只支持普通非链接文件".into());
        }
        Ok((file, meta))
    }

    fn text(parent: &File, name: &str) -> Result<(String, Mode)> {
        let (file, meta) = Self::regular(parent, name)?;
        if meta.len() > LIMIT as u64 {
            return Err("文件大于 1 MiB".into());
        }
        let mut text = String::new();
        file.take(LIMIT as u64 + 1)
            .read_to_string(&mut text)
            .map_err(|_| "仅支持 UTF-8 文本")?;
        if text.len() > LIMIT || text.contains('\0') {
            return Err("仅支持 1 MiB 以内的文本文件".into());
        }
        Ok((text, Mode::from_bits_truncate((meta.mode() & 0o777) as u16)))
    }

    fn save(&self, path: &str, base: &str, text: &str) -> Result<()> {
        static WRITES: Mutex<()> = Mutex::new(());
        let _guard = WRITES.lock().map_err(error)?;
        if !self.trusted || text.len() > LIMIT || text.contains('\0') {
            return Err("项目只读或文本不符合保存要求".into());
        }
        let (parent, name) = self.file_parent(path)?;
        let (current, mode) = Self::text(&parent, name)?;
        if current != base {
            return Err("磁盘内容已更新，未覆盖。请对比磁盘版本后重试".into());
        }
        let temp = format!(".blockcell-{}", Uuid::new_v4());
        let mut file: File = openat(
            &parent,
            &temp,
            OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::CLOEXEC,
            Mode::RUSR | Mode::WUSR,
        )
        .map_err(error)?
        .into();
        let result = (|| {
            file.write_all(text.as_bytes()).map_err(error)?;
            rustix::fs::fchmod(&file, mode).map_err(error)?;
            file.sync_all().map_err(error)?;
            if Self::text(&parent, name)?.0 != base {
                return Err("保存期间文件已更新，未覆盖".into());
            }
            renameat(&parent, &temp, &parent, name).map_err(error)
        })();
        if result.is_err() {
            let _ = unlinkat(&parent, &temp, AtFlags::empty());
        }
        result
    }
}

#[tauri::command]
pub(super) fn recent_projects(window: tauri::WebviewWindow) -> Result<Value> {
    recent::list(&recent_path(&window)?)
}

#[tauri::command]
pub(super) fn recent_project_action(window: tauri::WebviewWindow, id: String, action: String, value: Option<String>) -> Result<Value> {
    let history = recent_path(&window)?;
    match action.as_str() {
        "location" => return Ok(json!(recent::resolve(&history, &id)?)),
        "reveal" => {
            let root = recent::resolve(&history, &id)?;
            if !root.is_dir() { return Err("项目目录不可用，请重新选择".into()); }
            crate::workspace_files::show(&root, false)?;
        }
        _ => recent::edit(&history, &id, &action, value.as_deref())?,
    }
    Ok(Value::Null)
}

fn recent_path(window: &tauri::WebviewWindow) -> Result<PathBuf> {
    use tauri::Manager;
    if window.label() != "main" {
        return Err("仅主窗口可选择项目".into());
    }
    Ok(window
        .path()
        .app_config_dir()
        .map_err(error)?
        .join("recent-projects.json"))
}

#[tauri::command]
pub(super) async fn choose_project(
    dialog: Dialog,
    window: tauri::WebviewWindow,
    recent_id: Option<String>,
    resume: Option<bool>,
) -> Result<Value> {
    if window.label() != "main" {
        return Err("仅主窗口可选择项目".into());
    }
    let history = recent_path(&window)?;
    let restoring = resume == Some(true) && recent_id.is_some();
    let root = if let Some(id) = recent_id {
        recent::resolve(&history, &id)?
    } else if let Some(selection) = rfd::AsyncFileDialog::new()
        .set_title("打开项目文件夹")
        .pick_folder()
        .await
    {
        selection.path().to_owned()
    } else {
        return Ok(Value::Null);
    };
    let mut project = Project::open(&root, false)?;
    project.trusted = recent::trusted(&history, &project);
    let mut temporary_trust = false;
    if !project.trusted && !restoring {
        let details = format!("{}\n只读模式限制编辑器和 AI，手动打开的终端仍能以你的系统权限读写文件。信任后，此目录将成为当前对话的工作目录。AI 可读写文件、运行命令，读取的内容可能发送给模型供应商。仍遵循会话审批，Shell 并非仅限此目录，Git 可能执行仓库配置的程序。本机会记住此目录。", project.root.display());
        let choice = Prompt::new("信任此项目？", details, "只读打开", false)
            .alternative("信任并编辑", false).ask(&dialog).await?;
        match choice {
            Choice::Alternative => {
                temporary_trust = recent::set_trust(&history, &project, true).is_err();
                project.trusted = true;
            }
            Choice::Confirm => (),
            _ => return Ok(Value::Null),
        }
    }
    project.recent_id = recent::remember(&history, &project.root).ok();
    register_project(project, history, temporary_trust)
}

#[tauri::command]
pub(super) async fn prepare_plugin_project(
    window: tauri::WebviewWindow,
    source: Option<String>,
    revision: Option<String>,
    name: Option<String>,
    names: Option<Vec<String>>,
) -> Result<Value> {
    use tauri::Manager;
    let history = recent_path(&window)?;
    let data = window.path().app_data_dir().map_err(error)?.join("plugins");
    tauri::async_runtime::spawn_blocking(move || {
        let draft = Uuid::new_v4().to_string();
        if let Some(items) = &names {
            if source.is_some() || !(2..=8).contains(&items.len()) || items.iter().any(|item| !valid(item) || item.trim().is_empty() || item.chars().count() > 40)
                || items.iter().collect::<std::collections::HashSet<_>>().len() != items.len() {
                return Err("无效的批量插件名称".into());
            }
        }
        std::fs::create_dir_all(&data).map_err(error)?;
        let (name, files) = match (source, revision) {
            (Some(source), Some(revision)) => {
                let files = crate::plugins::commands::fork_files(&data, &source, &revision, &draft)?;
                let manifest: Value = serde_json::from_slice(files.get("manifest.json").ok_or("缺少插件清单")?).map_err(error)?;
                (manifest["name"].as_str().ok_or("缺少插件名称")?.to_owned(), files)
            }
            (None, None) => (name.unwrap_or_else(|| "新插件".into()), Default::default()),
            _ => return Err("插件来源不完整".into()),
        };
        let name = if valid(&name) && !name.starts_with('.') { &name } else { "插件项目" };
        let mut project = plugin::create_copy(&data, &history, name, &draft, &files)?;
        let mut batch = Vec::new();
        for (index, name) in names.into_iter().flatten().enumerate() {
            let child = if index == 0 { draft.clone() } else { Uuid::new_v4().to_string() };
            rustix::fs::mkdirat(&project.handle, format!("plugin-{child}"), rustix::fs::Mode::RWXU).map_err(error)?;
            batch.push(json!({"draft":child,"name":name}));
        }
        project.recent_id = Some(recent::remember(&history, &project.root)?);
        let mut info = register_project(project, history, false)?;
        info["draft"] = json!(draft);
        info["batch"] = json!(batch);
        Ok(info)
    }).await.map_err(error)?
}

fn register_project(mut project: Project, history: PathBuf, temporary_trust: bool) -> Result<Value> {
    let id = Uuid::new_v4().to_string();
    let recent_id = project.recent_id.clone();
    if project.trusted {
        let meta = project.handle.metadata().map_err(error)?;
        let identity = format!("{}:{}:{}", project.root.display(), meta.dev(), meta.ino());
        project.review_dir = Some(history.with_file_name("change-review").join(blockcell_change_review::key(&identity)));
    }
    if project.trusted && !temporary_trust {
        project.trust_history = Some(history);
    }
    project.watch();
    let info = json!({"id": id, "name": project.root.file_name().unwrap().to_string_lossy(), "trusted": project.trusted, "temporaryTrust": temporary_trust, "recentId":recent_id,"watching":project.watcher.is_some()});
    PROJECTS
        .lock()
        .map_err(error)?
        .insert(id, Arc::new(project));
    Ok(info)
}

#[tauri::command]
pub(super) async fn project_ticket(
    window: tauri::WebviewWindow,
    id: String,
    agent: String,
    chat: String,
    turn: String,
    plugin: Option<String>,
    batch: Option<Vec<Value>>,
    plugin_delivery: Option<bool>,
) -> Result<String> {
    use tauri::Manager;
    if window.label() != "main"
        || agent.is_empty()
        || chat.is_empty()
        || chat.len() > 1024
        || agent.len() > 256
        || turn.is_empty() || turn.len() > 128
    {
        return Err("无效项目会话".into());
    }
    let project = PROJECTS
        .lock()
        .map_err(error)?
        .get(&id)
        .cloned()
        .ok_or("项目已关闭")?;
    if !project.trusted {
        return Err("只读项目不能执行任务".into());
    }
    let batch = batch.unwrap_or_default();
    let plugin_delivery = plugin_delivery.unwrap_or(false);
    if batch.len() > 8 || ((plugin_delivery || !batch.is_empty()) && plugin.is_none())
        || plugin.as_deref().is_some_and(|draft| !Uuid::parse_str(draft).is_ok_and(|id| id.to_string() == draft)) {
        return Err("无效的插件项目列表".into());
    }
    for item in &batch {
        let draft = item["draft"].as_str().ok_or("缺少插件标识")?;
        if !Uuid::parse_str(draft).is_ok_and(|id| id.to_string() == draft)
            || !item["name"].as_str().is_some_and(|name| valid(name) && name.chars().count() <= 40) {
            return Err("无效的插件项目".into());
        }
        project.directory(&format!("plugin-{draft}"))?;
    }
    let current = project.root.metadata().map_err(error)?;
    let original = project.handle.metadata().map_err(error)?;
    if (current.dev(), current.ino()) != (original.dev(), original.ino()) {
        return Err("项目目录已变化，请重新打开".into());
    }
    let token = Uuid::new_v4().to_string();
    let app = window.app_handle().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let review = blockcell_change_review::Scope {
            directory: project.review_dir.clone().ok_or("无法定位审阅目录")?,
            turn,
        };
        let grant = json!({"token":token,"id":id,"agent":agent,"chat":chat,"root":project.root,"dev":current.dev(),"ino":current.ino(),"review":review,"plugin":plugin,"batch":batch,"plugin_delivery":plugin_delivery});
        let state = app.state::<crate::DesktopState>();
        let mut gateway = state.gateway.lock().map_err(error)?;
        gateway.grant_project(grant)?;
        Ok(token)
    })
    .await
    .map_err(error)?
}

#[tauri::command]
pub(super) async fn project_action(
    window: tauri::WebviewWindow,
    id: String,
    action: String,
    path: String,
    base: Option<String>,
    text: Option<String>,
    slot: Option<usize>,
    filters: Option<search::Options>,
    progress: Option<tauri::ipc::JavaScriptChannelId>,
    dialog: Option<tauri::ipc::JavaScriptChannelId>,
) -> Result<Value> {
    if window.label() != "main" {
        return Err("仅主窗口可以操作项目".into());
    }
    let project = {
        let mut registry = PROJECTS.lock().map_err(error)?;
        if action == "close" {
            let project = registry.remove(&id);
            drop(registry);
            if let Some(project) = project {
                project.close();
            }
            return Ok(Value::Null);
        }
        registry.get(&id).cloned().ok_or("请重新打开项目")?
    };
    if action == "forget_trust" {
        recent::set_trust(&recent_path(&window)?, &project, false)?;
        return Ok(Value::Null);
    }
    let mut options = filters.unwrap_or_default();
    options.progress = progress.map(|id| id.channel_on(window.as_ref().clone()));
    if action == "cancel_search" {
        let _ = project.search_request.compare_exchange(options.request, 0, std::sync::atomic::Ordering::Relaxed, std::sync::atomic::Ordering::Relaxed);
        return Ok(Value::Null);
    }
    if options.request != 0 && matches!(action.as_str(), "names" | "search" | "code_index") {
        project.search_request.store(options.request, std::sync::atomic::Ordering::Relaxed);
    }
    let dialog: Option<Dialog> = dialog.map(|id| id.channel_on(window.as_ref().clone()));
    let ask = move |title: &str, body: String, button: &str, danger: bool| -> Result<bool> {
        let channel = dialog.as_ref().ok_or("缺少确认通道")?;
        Ok(Prompt::new(title, body, button, danger).wait(channel)? == Choice::Confirm)
    };
    tauri::async_runtime::spawn_blocking(move || match action.as_str() {
        "plugin_check" => {
            let result = crate::plugins::commands::inspect_project(&id, &path);
            if let Some(request) = base {
                use tauri::Manager;
                if Uuid::parse_str(&request).is_err() {
                    return Err("无效的插件校验请求".into());
                }
                let mut reply = if project.check_plugin_target(&path).is_ok() {
                    plugin::check_status(&result)
                } else {
                    json!({"status":"unavailable"})
                };
                reply["plugin_check"] = json!(request);
                reply["project"] = json!(id);
                reply["draft"] = json!(path);
                let state = window.state::<crate::DesktopState>();
                state.gateway.lock().map_err(error)?.grant_project(reply)?;
                return Ok(Value::Null);
            }
            result
        }
        "review_list" | "review_decide" | "review_undo" => project.review(&action, text.as_deref()),
        "location" => Ok(json!(project.location(&path)?)),
        "open_document" => {
            let target = project.location(&path)?;
            if !project.trusted && crate::workspace_files::is_html(&target) {
                return Err("请先信任项目再打开网页".into());
            }
            crate::workspace_files::open_document(&target).map(|_| Value::Null)
        }
        "reveal" => crate::workspace_files::show(&project.location(&path)?, !path.is_empty())
            .map(|_| Value::Null),
        "shell" => project.shell(slot.ok_or("缺少终端编号")?).map(|_| Value::Null),
        "console" => project.console_since(slot.ok_or("缺少终端编号")?, base.as_deref()),
        "input" | "resize" => project.pty_event(
            slot.ok_or("缺少终端编号")?,
            &path,
            &action,
            &text.ok_or("缺少终端输入")?,
        ),
        "console_statuses" => project.console_statuses().map(|states| json!(states)),
        "stop_console" => project
            .stop_console(slot.ok_or("缺少终端编号")?)
            .map(|_| Value::Null),
        "git_overview" => project.git_overview(),
        "discard_worktree" => project.discard(&text.ok_or("缺少文件清单")?, ask),
        "git_stats" => project.git_stats(),
        "new_diff" => {
            let content = project.read(&path)?;
            let patch = similar::TextDiff::from_lines("", &content)
                .unified_diff()
                .header("/dev/null", &path)
                .to_string();
            Ok(Value::String(patch))
        }
        "git_index" => project.commit_plan(),
        "git_history" => project.history_page(&path, slot.unwrap_or_default()),
        "stash_diff" => project.stash_diff(&path).map(Value::String),
        "git_graph" => project.git_graph().map(Value::String),
        "git_operation" => project.git_operation(&path, &text.ok_or("缺少 Git 操作信息")?, ask),
        "move" | "copy" => project
            .transfer(&path, &text.ok_or("缺少目标路径")?, action == "copy")
            .map(|_| Value::Null),
        "file_history" => project.file_history(&path),
        "file_version" => project
            .file_version(&path, &base.ok_or("缺少版本")?)
            .map(Value::String),
        "commits" => project.commits(),
        "revision_diff" => project
            .revision_diff(&path, base.as_deref())
            .map(Value::String),
        "revision" => project.disk_stamp(&path),
        "trash" => project.trash(&path).map(|_| Value::Null),
        "list" => Ok(Value::Array(project.list(&path)?)),
        "code_index" => project.code_index(&options),
        "names" => project.scan_with(&path, "names", None, &options),
        "search" => project.scan_with(&path, base.as_deref().unwrap_or("literal"), text.as_deref(), &options),
        "apply_replace" => project.apply_replace(&path, &text.ok_or("缺少替换范围")?),
        "media" => project.media(&path).map(Value::String),
        "create" | "mkdir" => project
            .create(&path, action == "mkdir")
            .map(|_| Value::Null),
        "rename" => project
            .rename(&path, &text.ok_or("缺少名称")?)
            .map(|_| Value::Null),
        "commit" | "amend" => project.confirm_commit(
            &text.ok_or("缺少提交说明")?,
            &base.ok_or("缺少仓库标识")?,
            action == "amend",
            ask,
        ),
        "stage_batch" | "unstage_batch" => project
            .stage_batch(&text.ok_or("缺少文件清单")?, action == "stage_batch")
            .map(Value::String),
        "read" => Ok(Value::String(project.read(&path)?)),
        "save" => {
            project.save(
                &path,
                &base.ok_or("缺少原始版本")?,
                &text.ok_or("缺少内容")?,
            )?;
            Ok(Value::Null)
        }
        "status" => project.status(),
        "stage" | "unstage" => project.stage(&path, action == "stage").map(Value::String),
        "staged" | "working" => project.diff(&path, action == "staged").map(Value::String),
        "draft" => {
            let draft = text.ok_or("缺少草稿")?;
            if draft.len() > LIMIT {
                return Err("草稿超过 1 MiB".into());
            }
            let disk = project.read(&path)?;
            let patch = similar::TextDiff::configure()
                .timeout(std::time::Duration::from_secs(1))
                .diff_lines(&disk, &draft)
                .unified_diff()
                .header("磁盘", "草稿")
                .to_string();
            Ok(json!({"disk": disk, "patch": patch}))
        }
        _ => Err("不支持的项目操作".into()),
    })
    .await
    .map_err(error)?
}
