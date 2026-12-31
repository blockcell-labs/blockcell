use crate::plugins::{commands, package};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, HashMap},
    fs::{self, File},
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::{Arc, LazyLock, Mutex},
};
use tauri::{Manager, WebviewWindow};
use uuid::Uuid;

type Result<T> = std::result::Result<T, String>;
type Files = BTreeMap<String, Vec<u8>>;
static PROJECTS: LazyLock<Mutex<HashMap<String, Arc<Project>>>> = LazyLock::new(Mutex::default);

fn error(reason: impl std::fmt::Display) -> String {
    reason.to_string()
}

fn valid_id(id: &str) -> bool {
    Uuid::parse_str(id).is_ok_and(|parsed| parsed.to_string() == id)
}

fn display_path(path: &Path) -> String {
    let text = path.to_string_lossy();
    let short = text.strip_prefix(r"\\?\").unwrap_or(&text);
    if let Some(network) = short.strip_prefix(r"UNC\") {
        format!(r"\\{network}")
    } else {
        short.to_owned()
    }
}

#[derive(Serialize, Deserialize)]
struct Record {
    name: String,
    batch: Vec<Value>,
    created: std::time::SystemTime,
}

struct Project {
    draft: String,
    root: PathBuf,
    record: Record,
    _directory: File,
}

fn data_dir(window: &WebviewWindow) -> Result<PathBuf> {
    if window.label() != "main" {
        return Err("仅主窗口可以操作插件项目".into());
    }
    let data = window.path().app_data_dir().map_err(error)?.join("plugins");
    fs::create_dir_all(&data).map_err(error)?;
    package::open_entry(&data, true).map_err(error)?;
    fs::create_dir_all(data.join("projects")).map_err(error)?;
    package::open_entry(&data.join("projects"), true).map_err(error)?;
    Ok(data)
}

fn record_path(data: &Path, draft: &str) -> Result<PathBuf> {
    if !valid_id(draft) {
        return Err("无效的插件项目标识".into());
    }
    Ok(data.join("projects").join(format!("{draft}.json")))
}

fn record(data: &Path, draft: &str) -> Result<Record> {
    let file = package::open_entry(&record_path(data, draft)?, false).map_err(error)?;
    serde_json::from_reader(file.take(16384)).map_err(error)
}

impl Project {
    fn open(data: &Path, draft: &str) -> Result<Self> {
        let record = record(data, draft)?;
        let root = data.join("projects").join(draft);
        let directory = package::open_entry(&root, true).map_err(error)?;
        if directory
            .metadata()
            .and_then(|meta| meta.created())
            .map_err(error)?
            != record.created
        {
            return Err("插件项目目录已被替换，请重新创建".into());
        }
        Ok(Self {
            draft: draft.into(),
            root: root.canonicalize().map_err(error)?,
            record,
            _directory: directory,
        })
    }

    fn register(self) -> Result<Value> {
        let id = Uuid::new_v4().to_string();
        let info = json!({"id":id,"recentId":self.draft,"draft":self.draft,"batch":self.record.batch,
            "name":self.record.name,"trusted":true,"watching":false,"pluginOnly":true});
        PROJECTS.lock().map_err(error)?.insert(id, Arc::new(self));
        Ok(info)
    }

    fn target(&self, draft: &str) -> Result<PathBuf> {
        if self.record.batch.is_empty() && self.draft == draft {
            return Ok(self.root.clone());
        }
        if valid_id(draft)
            && self
                .record
                .batch
                .iter()
                .any(|entry| entry["draft"] == draft)
        {
            let folder = self.root.join(format!("plugin-{draft}"));
            package::open_entry(&folder, true).map_err(error)?;
            return Ok(folder);
        }
        Err("插件不属于当前项目".into())
    }

    fn location(&self, path: &str) -> Result<PathBuf> {
        if path.is_empty() {
            return Ok(self.root.clone());
        }
        let (root, file) = if self.record.batch.is_empty() {
            (self.root.clone(), path)
        } else {
            let (folder, file) = path.split_once('/').unwrap_or((path, ""));
            (
                self.target(folder.strip_prefix("plugin-").ok_or("无效插件目录")?)?,
                file,
            )
        };
        if file.is_empty() {
            return Ok(root);
        }
        if !matches!(
            file,
            "manifest.json" | "main.js" | "styles.css" | "README.md" | "LICENSE"
        ) {
            return Err("仅支持查看插件源码文件".into());
        }
        let location = root.join(file);
        package::open_entry(&location, false).map_err(error)?;
        Ok(location)
    }
}

fn project(id: &str) -> Result<Arc<Project>> {
    PROJECTS
        .lock()
        .map_err(error)?
        .get(id)
        .cloned()
        .ok_or_else(|| "插件项目已关闭".into())
}

pub(crate) fn plugin_files(id: &str, draft: &str) -> Result<Files> {
    let project = project(id)?;
    package::collect(&project.target(draft)?, package::DirectoryKind::Project).map_err(error)
}

pub(crate) fn verify_plugin_project(id: &str, recent_id: &str) -> Result<()> {
    if project(id)?.draft != recent_id {
        return Err("项目来源不匹配，请重新打开原项目".into());
    }
    Ok(())
}

#[tauri::command]
pub(super) async fn prepare_plugin_project(
    window: WebviewWindow,
    source: Option<String>,
    revision: Option<String>,
    name: Option<String>,
    names: Option<Vec<String>>,
) -> Result<Value> {
    commands::blocking(move || {
        let data = data_dir(&window)?;
        let draft = Uuid::new_v4().to_string();
        if let Some(items) = &names {
            if source.is_some()
                || !(2..=8).contains(&items.len())
                || items.iter().any(|item| {
                    item.trim().is_empty()
                        || item.chars().count() > 40
                        || item.chars().any(char::is_control)
                })
                || items.iter().collect::<std::collections::HashSet<_>>().len() != items.len()
            {
                return Err("无效的批量插件名称".into());
            }
        }
        let (name, files) = match (source, revision) {
            (Some(source), Some(revision)) => {
                let files = commands::fork_files(&data, &source, &revision, &draft)?;
                let manifest: Value =
                    serde_json::from_slice(files.get("manifest.json").ok_or("缺少插件清单")?)
                        .map_err(error)?;
                (
                    manifest["name"].as_str().ok_or("缺少插件名称")?.to_owned(),
                    files,
                )
            }
            (None, None) => (name.unwrap_or_else(|| "新插件".into()), Files::new()),
            _ => return Err("插件来源不完整".into()),
        };
        if name.trim().is_empty() || name.len() > 512 || name.chars().any(char::is_control) {
            return Err("无效的插件名称".into());
        }
        let root = data.join("projects").join(&draft);
        fs::create_dir(&root).map_err(error)?;
        let directory = package::open_entry(&root, true).map_err(error)?;
        let created = directory
            .metadata()
            .and_then(|meta| meta.created())
            .map_err(error)?;
        for (file, bytes) in files {
            if !package::allowed(&file, false) {
                return Err("无效插件文件".into());
            }
            let path = root.join(file);
            fs::create_dir_all(path.parent().ok_or("无效插件目录")?).map_err(error)?;
            File::create_new(path)
                .and_then(|mut file| file.write_all(&bytes))
                .map_err(error)?;
        }
        let mut batch = Vec::new();
        for (index, name) in names.into_iter().flatten().enumerate() {
            let child = if index == 0 {
                draft.clone()
            } else {
                Uuid::new_v4().to_string()
            };
            fs::create_dir(root.join(format!("plugin-{child}"))).map_err(error)?;
            batch.push(json!({"draft":child,"name":name}));
        }
        let metadata = File::create_new(record_path(&data, &draft)?).map_err(error)?;
        serde_json::to_writer(
            metadata,
            &Record {
                name,
                batch,
                created,
            },
        )
        .map_err(error)?;
        Project::open(&data, &draft)?.register()
    })
    .await
}

#[tauri::command]
pub(super) async fn recent_projects(window: WebviewWindow) -> Result<Value> {
    commands::blocking(move || {
        let data = data_dir(&window)?;
        let mut entries = Vec::new();
        for item in fs::read_dir(data.join("projects"))
            .map_err(error)?
            .flatten()
        {
            let file = item.file_name();
            let Some(id) = file.to_str().and_then(|name| name.strip_suffix(".json")) else {
                continue;
            };
            if let Ok(record) = record(&data, id) {
                entries.push(json!({"id":id, "name":record.name}));
            }
        }
        Ok(Value::Array(entries))
    })
    .await
}

#[tauri::command]
pub(super) fn recent_project_action(
    window: WebviewWindow,
    id: String,
    action: String,
) -> Result<Value> {
    let project = Project::open(&data_dir(&window)?, &id)?;
    match action.as_str() {
        "location" => return Ok(json!(display_path(&project.root))),
        "reveal" => crate::workspace_files::show(Path::new(&display_path(&project.root)), false)?,
        "touch" => (),
        _ => return Err("不支持此插件项目操作".into()),
    }
    Ok(Value::Null)
}

#[tauri::command]
pub(super) fn choose_project(window: WebviewWindow, recent_id: Option<String>) -> Result<Value> {
    let Some(id) = recent_id else {
        return Ok(Value::Null);
    };
    Project::open(&data_dir(&window)?, &id)?.register()
}

#[tauri::command]
pub(super) async fn project_ticket(
    window: WebviewWindow,
    id: String,
    agent: String,
    chat: String,
    turn: String,
    plugin: Option<String>,
    batch: Option<Vec<Value>>,
    plugin_delivery: Option<bool>,
) -> Result<String> {
    commands::blocking(move || {
        let project = project(&id)?;
        let batch = batch.unwrap_or_default();
        if agent.is_empty()
            || agent.len() > 256
            || chat.is_empty()
            || chat.len() > 1024
            || !valid_id(&turn)
            || plugin.as_deref() != Some(&project.draft)
            || batch.len() > 8
            || batch
                .iter()
                .any(|entry| !project.record.batch.contains(entry))
            || (plugin_delivery == Some(true)
                && !project.record.batch.is_empty()
                && batch.is_empty())
        {
            return Err("插件项目与本轮对话不匹配".into());
        }
        for entry in &batch {
            project.target(entry["draft"].as_str().ok_or("无效插件标识")?)?;
        }
        let token = Uuid::new_v4().to_string();
        let directory = data_dir(&window)?
            .join("change-review")
            .join(&project.draft);
        let grant = json!({"token":token,"id":id,"agent":agent,"chat":chat,"root":project.root,
            "dev":0,"ino":0,"review":{"directory":directory,"turn":turn},"plugin":plugin,
            "batch":batch,"plugin_delivery":plugin_delivery.unwrap_or(false)});
        let state = window.state::<crate::DesktopState>();
        state.gateway.lock().map_err(error)?.grant_project(grant)?;
        Ok(token)
    })
    .await
}

#[tauri::command]
pub(super) async fn project_action(
    window: WebviewWindow,
    id: String,
    action: String,
    path: String,
    base: Option<String>,
) -> Result<Value> {
    commands::blocking(move || {
        if action == "close" {
            PROJECTS.lock().map_err(error)?.remove(&id);
            return Ok(Value::Null);
        }
        let project = project(&id)?;
        match action.as_str() {
            "plugin_check" => {
                let result = commands::inspect_project(&id, &path);
                let Some(request) = base else { return result };
                if !valid_id(&request) {
                    return Err("无效的插件校验请求".into());
                }
                let mut reply = if project.target(&path).is_ok() {
                    commands::check_status(&result)
                } else {
                    json!({"status":"unavailable"})
                };
                reply["plugin_check"] = json!(request);
                reply["project"] = json!(id);
                reply["draft"] = json!(path);
                let state = window.state::<crate::DesktopState>();
                state.gateway.lock().map_err(error)?.grant_project(reply)?;
                Ok(Value::Null)
            }
            "location" => Ok(json!(display_path(&project.location(&path)?))),
            "reveal" => crate::workspace_files::show(
                Path::new(&display_path(&project.location(&path)?)),
                !path.is_empty(),
            )
            .map(|_| Value::Null),
            "read" => {
                let file = package::open_entry(&project.location(&path)?, false).map_err(error)?;
                let mut text = String::new();
                file.take(1024 * 1024 + 1)
                    .read_to_string(&mut text)
                    .map_err(error)?;
                if text.len() > 1024 * 1024 {
                    return Err("插件文件过大".into());
                }
                Ok(Value::String(text))
            }
            "list" => {
                let mut entries = Vec::new();
                for item in fs::read_dir(project.location(&path)?)
                    .map_err(error)?
                    .flatten()
                    .take(5000)
                {
                    let name = item.file_name().to_string_lossy().to_string();
                    let child = if path.is_empty() {
                        name.clone()
                    } else {
                        format!("{path}/{name}")
                    };
                    if let Ok(location) = project.location(&child) {
                        entries.push(json!({"name":name,"folder":location.is_dir()}));
                    }
                }
                Ok(Value::Array(entries))
            }
            _ => Err("此操作不适用于 Windows 插件项目".into()),
        }
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_registered_plugin_directories_can_be_reopened() {
        let data = tempfile::tempdir().unwrap();
        let draft = Uuid::new_v4().to_string();
        let root = data.path().join("projects").join(&draft);
        fs::create_dir_all(&root).unwrap();
        assert!(Project::open(data.path(), &draft).is_err());
        assert!(Project::open(data.path(), "../elsewhere").is_err());
        let metadata = Record {
            name: "番茄钟".into(),
            batch: vec![],
            created: root.metadata().unwrap().created().unwrap(),
        };
        fs::write(
            record_path(data.path(), &draft).unwrap(),
            serde_json::to_vec(&metadata).unwrap(),
        )
        .unwrap();
        let project = Project::open(data.path(), &draft).unwrap();
        assert_eq!(
            project.target(&draft).unwrap(),
            root.canonicalize().unwrap()
        );
        assert!(project.target(&Uuid::new_v4().to_string()).is_err());
        assert!(project.location("../main.js").is_err());
        let outside = data.path().join("outside.js");
        fs::write(&outside, "secret").unwrap();
        fs::hard_link(outside, root.join("main.js")).unwrap();
        assert!(project.location("main.js").is_err());
        assert!(package::collect(&project.root, package::DirectoryKind::Project).is_err());
    }
}
