use super::*;
use serde::{Deserialize, Serialize};
use std::{fs, time::SystemTime};

#[derive(Serialize, Deserialize)]
struct Recent {
    id: String,
    root: PathBuf,
    #[serde(default)]
    alias: String,
    #[serde(default)]
    pinned: bool,
    #[serde(default)]
    hidden: bool,
}

#[derive(Serialize, Deserialize)]
struct PushTarget {
    remote: String,
    branch: String,
    url: String,
}

#[derive(Serialize, Deserialize)]
struct TrustedDirectory {
    root: PathBuf,
    device: u64,
    inode: u64,
    created: SystemTime,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pushes: Vec<PushTarget>,
}

impl TrustedDirectory {
    fn identify(project: &Project) -> Result<Self> {
        let metadata = project.handle.metadata().map_err(error)?;
        Ok(Self {
            root: project.root.clone(),
            device: metadata.dev(),
            inode: metadata.ino(),
            created: metadata.created().map_err(error)?,
            pushes: Vec::new(),
        })
    }

    fn matches(&self, other: &Self) -> bool {
        self.root == other.root
            && self.device == other.device
            && self.inode == other.inode
            && self.created == other.created
    }
}

static LOCK: Mutex<()> = Mutex::new(());

fn load<T: serde::de::DeserializeOwned>(path: &Path) -> Result<Vec<T>> {
    match fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(error),
        Err(reason) if reason.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(reason) => Err(error(reason)),
    }
}

pub(super) fn list(path: &Path) -> Result<Value> {
    Ok(Value::Array(load::<Recent>(path)?.into_iter().filter(|entry| !entry.hidden).map(|entry| {
        json!({"id":entry.id,"name":entry.root.file_name().unwrap_or_default().to_string_lossy(),"alias":entry.alias,"pinned":entry.pinned})
    }).collect()))
}

pub(super) fn resolve(path: &Path, id: &str) -> Result<PathBuf> {
    load::<Recent>(path)?
        .into_iter()
        .find(|entry| entry.id == id && !entry.hidden)
        .map(|entry| entry.root)
        .ok_or_else(|| "记录已失效，请重新选择项目".into())
}

pub(super) fn remember(path: &Path, root: &Path) -> Result<String> {
    let _guard = LOCK.lock().map_err(error)?;
    let mut entries = load::<Recent>(path)?;
    let mut entry = entries
        .iter()
        .position(|entry| entry.root == root)
        .map(|index| entries.remove(index))
        .unwrap_or_else(|| Recent {
            id: Uuid::new_v4().to_string(),
            root: root.to_owned(),
            alias: String::new(),
            pinned: false,
            hidden: false,
        });
    entry.hidden = false;
    let id = entry.id.clone();
    entries.insert(0, entry);
    save_recent(path, &mut entries)?;
    Ok(id)
}

fn save_recent(path: &Path, entries: &mut Vec<Recent>) -> Result<()> {
    entries.sort_by_key(|entry| (entry.hidden, !entry.pinned));
    for entry in entries.iter_mut().skip(20) {
        entry.hidden = true;
    }
    entries.truncate(100);
    write(path, entries)
}

pub(super) fn edit(path: &Path, id: &str, action: &str, value: Option<&str>) -> Result<()> {
    let _guard = LOCK.lock().map_err(error)?;
    let mut entries = load::<Recent>(path)?;
    let index = entries
        .iter()
        .position(|item| item.id == id && !item.hidden)
        .ok_or("最近项目已失效")?;
    let mut entry = entries.remove(index);
    match action {
        "rename" => {
            let alias = value.unwrap_or_default().trim();
            if alias.chars().count() > 64 || alias.chars().any(char::is_control) {
                return Err("项目显示名称无效".into());
            }
            entry.alias = alias.into();
        }
        "pin" => {
            if entries.iter().filter(|item| item.pinned).count() >= 19 {
                return Err("请先取消一个置顶项目".into());
            }
            entry.pinned = true;
        }
        "unpin" => entry.pinned = false,
        "remove" => {
            entry.hidden = true;
            entry.pinned = false;
            entry.alias.clear();
        }
        "touch" => (),
        _ => return Err("未知最近项目操作".into()),
    }
    entries.insert(if action == "touch" { 0 } else { index }, entry);
    save_recent(path, &mut entries)
}

pub(super) fn trusted(history: &Path, project: &Project) -> bool {
    trusted_entry(history, project).is_some()
}

fn trusted_entry(history: &Path, project: &Project) -> Option<TrustedDirectory> {
    let identity = TrustedDirectory::identify(project).ok()?;
    load::<TrustedDirectory>(&history.with_file_name("trusted-projects.json"))
        .ok()?
        .into_iter()
        .find(|entry| entry.matches(&identity))
}

pub(super) fn trusted_push(
    history: &Path,
    project: &Project,
    remote: &str,
    branch: &str,
    url: &str,
) -> bool {
    trusted_entry(history, project).is_some_and(|entry| {
        entry
            .pushes
            .iter()
            .any(|target| target.remote == remote && target.branch == branch && target.url == url)
    })
}

pub(super) fn update_push(
    history: &Path,
    project: &Project,
    remote: &str,
    target: Option<(&str, &str)>,
) -> Result<()> {
    let _guard = LOCK.lock().map_err(error)?;
    let path = history.with_file_name("trusted-projects.json");
    let mut entries = load::<TrustedDirectory>(&path)?;
    let identity = TrustedDirectory::identify(project)?;
    let Some(entry) = entries.iter_mut().find(|entry| entry.matches(&identity)) else {
        return Ok(());
    };
    entry.pushes.retain(|item| {
        item.remote != remote
            || target.is_some_and(|(branch, url)| item.branch != branch && item.url == url)
    });
    if let Some((branch, url)) = target {
        entry.pushes.insert(
            0,
            PushTarget {
                remote: remote.into(),
                branch: branch.into(),
                url: url.into(),
            },
        );
        entry.pushes.truncate(128);
    }
    write(&path, &entries)
}

pub(super) fn set_trust(history: &Path, project: &Project, enabled: bool) -> Result<()> {
    let _guard = LOCK.lock().map_err(error)?;
    let path = history.with_file_name("trusted-projects.json");
    let mut entries = load::<TrustedDirectory>(&path)?;
    entries.retain(|entry| entry.root != project.root);
    if enabled {
        entries.push(TrustedDirectory::identify(project)?);
    }
    write(&path, &entries)
}

fn write(path: &Path, entries: &[impl Serialize]) -> Result<()> {
    let folder = path.parent().ok_or("无效配置目录")?;
    fs::create_dir_all(folder).map_err(error)?;
    let mut temp = tempfile::NamedTempFile::new_in(folder).map_err(error)?;
    serde_json::to_writer(&mut temp, &entries).map_err(error)?;
    temp.persist(path).map_err(error)?;
    Ok(())
}
