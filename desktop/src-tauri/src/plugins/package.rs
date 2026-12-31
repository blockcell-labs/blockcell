use semver::Version;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashSet},
    io::{Cursor, Read, Write},
};
use zip::{write::SimpleFileOptions, CompressionMethod, ZipArchive, ZipWriter};

pub(super) const MAX_ARCHIVE: usize = 10 * 1024 * 1024;
pub(super) const MAX_FILE: u64 = 8 * 1024 * 1024;
pub(super) const MAX_TOTAL: usize = 32 * 1024 * 1024;

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Manifest {
    pub id: String,
    pub name: String,
    pub version: String,
    api_version: u32,
    min_app_version: String,
    entry: String,
    styles: Option<String>,
    description: String,
    pub author: String,
    #[serde(default = "default_sidebar")]
    pub show_in_sidebar: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon_color: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub commands: Vec<PluginCommand>,
    pub capabilities: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    storage_version: Option<u32>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    storage_migrations: Vec<StorageMigration>,
    activation_events: Vec<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub(super) struct PluginCommand {
    pub id: String,
    title: String,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct StorageMigration {
    from: u32,
    rename: Vec<KeyRename>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub(super) struct KeyRename {
    pub from: String,
    pub to: String,
}

pub(super) fn valid_storage_key(key: &str) -> bool {
    !key.is_empty() && key.len() <= 128 && !key.chars().any(char::is_control)
}

fn default_sidebar() -> bool {
    true
}

fn valid_label(text: &str, max: usize) -> bool {
    !text.trim().is_empty()
        && text.len() <= max
        && !text.chars().any(|value| {
            value.is_control() || matches!(value, '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
}

static ICONS: std::sync::LazyLock<serde_json::Value> = std::sync::LazyLock::new(|| {
    serde_json::from_str(include_str!("../../../plugin-sdk/icons.json"))
        .expect("plugin icon catalog")
});

impl Manifest {
    pub fn window_identity(&self) -> String {
        let label = self.name.to_lowercase();
        let icons = &ICONS["icons"];
        let matched = self.icon.as_deref().or_else(|| {
            ICONS["priority"]
                .as_array()?
                .iter()
                .filter_map(|key| key.as_str())
                .find(|key| {
                    icons[*key]["keywords"].as_array().is_some_and(|words| {
                        words
                            .iter()
                            .filter_map(|word| word.as_str())
                            .any(|word| label.contains(word))
                    })
                })
        });
        let icon = &icons[matched.unwrap_or("puzzle")];
        let palette = ICONS["palette"].as_array().unwrap();
        let hash = self.id.encode_utf16().fold(0u32, |sum, letter| {
            sum.wrapping_mul(31).wrapping_add(letter as u32)
        });
        let color = self
            .icon_color
            .as_deref()
            .or_else(|| matched.and_then(|_| icon["color"].as_str()))
            .unwrap_or_else(|| palette[hash as usize % palette.len()].as_str().unwrap());
        serde_json::json!({"id":self.id,"name":self.name,"symbol":icon["symbol"],"color":ICONS["colors"][color]}).to_string()
    }

    pub fn storage_version(&self) -> u32 {
        self.storage_version.unwrap_or(1)
    }

    pub fn migration_from(&self, current: &Manifest) -> Result<Option<&[KeyRename]>, String> {
        let version = current.storage_version();
        if !current.private_storage()
            || !self.private_storage()
            || version == self.storage_version()
        {
            return Ok(None);
        }
        if version > self.storage_version() {
            return Err("更新不能降低数据版本，请使用回滚切换历史数据".into());
        }
        self.storage_migrations
            .iter()
            .find(|rule| rule.from == version)
            .map(|rule| Some(rule.rename.as_slice()))
            .ok_or_else(|| {
                format!(
                    "缺少数据格式 v{version} → v{} 的迁移规则，请安装兼容版本",
                    self.storage_version()
                )
            })
    }

    fn check_storage(&self) -> Result<(), String> {
        if self.storage_version == Some(0)
            || self.storage_migrations.len() > 32
            || (!self.private_storage()
                && (self.storage_version.is_some() || !self.storage_migrations.is_empty()))
        {
            return Err("数据版本必须为正整数，迁移规则最多 32 条且需要私有存储权限".into());
        }
        let mut versions = HashSet::new();
        for rule in &self.storage_migrations {
            if rule.from == 0
                || rule.from >= self.storage_version()
                || !versions.insert(rule.from)
                || rule.rename.len() > 64
            {
                return Err("迁移来源版本无效、重复或重命名超过 64 项".into());
            }
            let mut keys = HashSet::new();
            for rename in &rule.rename {
                for key in [&rename.from, &rename.to] {
                    if !valid_storage_key(key) || !keys.insert(key) {
                        return Err("迁移键无效，源键与目标键不能重复或交叉".into());
                    }
                }
            }
        }
        Ok(())
    }

    pub(super) fn workspace_view(&self) -> Result<&str, String> {
        self.check_metadata()?;
        let [event] = self.activation_events.as_slice() else {
            return Err("当前运行时仅支持一个工作区视图".into());
        };
        if !self.capabilities.iter().any(|name| name == "ui.workspace") {
            return Err("缺少工作区视图权限".into());
        }
        event
            .strip_prefix("onView:")
            .ok_or_else(|| "工作区视图入口无效".into())
    }

    pub fn requires_signature(&self) -> bool {
        self.id.starts_with("blockcell.market.")
    }
    pub fn note_search(&self) -> bool {
        self.capabilities
            .iter()
            .any(|name| name == "mcp.call:locknote:search_notes")
    }
    pub fn private_storage(&self) -> bool {
        self.capabilities.iter().any(|name| {
            matches!(
                name.as_str(),
                "storage.private" | "fs.private" | "db.sqlite"
            )
        })
    }
    pub fn sdk_bridge(&self) -> bool {
        self.capabilities.iter().any(|name| name != "ui.workspace")
    }
    pub fn added_capabilities(&self, current: &Manifest) -> Vec<&str> {
        self.capabilities
            .iter()
            .filter(|name| !current.capabilities.contains(name))
            .map(String::as_str)
            .collect()
    }

    pub(super) fn check_metadata(&self) -> Result<(), String> {
        self.check_storage()?;
        if self
            .icon
            .as_ref()
            .is_some_and(|key| ICONS["icons"].get(key).is_none())
            || self
                .icon_color
                .as_ref()
                .is_some_and(|key| ICONS["colors"].get(key).is_none())
        {
            return Err("插件图标或颜色不在支持列表中".into());
        }
        if self.icon_path.as_deref().is_some_and(|path| {
            path.len() > 2048
                || !path.starts_with(['M', 'm'])
                || !path.bytes().any(|byte| byte.is_ascii_digit())
                || !path
                    .bytes()
                    .all(|byte| b"MmLlHhVvCcSsQqTtAaZz0123456789., +-".contains(&byte))
        }) {
            return Err("插件图标只支持 24×24 的 SVG 路径数据".into());
        }
        let mut ids = HashSet::new();
        if self.commands.len() > 12
            || self.commands.iter().any(|command| {
                command.id.len() > 48
                    || !command
                        .id
                        .starts_with(|letter: char| letter.is_ascii_lowercase())
                    || !command.id.bytes().all(|byte| {
                        byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-'
                    })
                    || !ids.insert(&command.id)
                    || !valid_label(&command.title, 96)
            })
        {
            return Err("插件命令最多 12 项，标识须唯一且以小写字母开头，标题不能为空".into());
        }
        if self.id.len() > 128
            || !self.id.contains('.')
            || (self.id.starts_with("blockcell.") && !self.requires_signature())
            || self.id.starts_with("dev.blockcell.")
            || !self.id.split('.').all(|part| {
                !part.is_empty()
                    && part.bytes().all(|byte| {
                        byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-'
                    })
            })
        {
            return Err("插件标识无效或属于官方保留空间".into());
        }
        if !valid_label(&self.name, 128)
            || !valid_label(&self.author, 128)
            || !valid_label(&self.description, 1024)
        {
            return Err("插件名称、作者或描述无效".into());
        }
        if self.version.len() > 64
            || Version::parse(&self.version).is_err()
            || self.api_version != 1
            || Version::parse(&self.min_app_version).map_err(|_| "最低版本格式无效")?
                > Version::parse(env!("CARGO_PKG_VERSION")).unwrap()
        {
            return Err("插件版本无效，或当前 Desktop 不支持所需版本".into());
        }
        if self.entry != "main.js"
            || self
                .styles
                .as_deref()
                .is_some_and(|name| name != "styles.css")
        {
            return Err("插件入口或样式文件无效".into());
        }
        let mut distinct = HashSet::new();
        for capability in &self.capabilities {
            if self.capabilities.len() > 32
                || !super::sdk::valid_capability(capability)
                || !distinct.insert(capability.as_str())
            {
                return Err("存在重复或不支持的插件权限".into());
            }
        }
        if self.show_in_sidebar
            && (self.activation_events.is_empty() || !distinct.contains("ui.workspace"))
        {
            return Err("侧栏插件需要 ui.workspace 和 onView 入口".into());
        }
        if self.activation_events.iter().any(|event| {
            if !distinct.insert(event) {
                return true;
            }
            !event.strip_prefix("onView:").is_some_and(|id| {
                !id.is_empty()
                    && id.len() <= 64
                    && id
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || b"-_".contains(&byte))
            })
        }) {
            return Err("插件激活入口无效".into());
        }
        Ok(())
    }
}

#[derive(Clone)]
pub(super) struct Package {
    pub signer: Option<String>,
    pub runnable: bool,
    pub manifest: Manifest,
    pub digest: String,
    pub files: BTreeMap<String, Vec<u8>>,
}

fn entry_count(bytes: &[u8]) -> Result<usize, String> {
    if bytes.len() > MAX_ARCHIVE || bytes.len() < 22 {
        return Err("ZIP 无效或超过 10 MiB".into());
    }
    let tail = &bytes[bytes.len().saturating_sub(65535 + 22)..];
    let record = tail
        .windows(22)
        .enumerate()
        .rev()
        .find_map(|(offset, header)| {
            let comment = u16::from_le_bytes([header[20], header[21]]) as usize;
            (header.starts_with(b"PK\x05\x06") && offset + 22 + comment == tail.len())
                .then_some(header)
        })
        .ok_or("找不到 ZIP 目录")?;
    let count = u16::from_le_bytes([record[10], record[11]]) as usize;
    if !(1..=256).contains(&count) || record[4..8] != [0; 4] || record[8..10] != record[10..12] {
        return Err("仅支持单卷 ZIP，最多 256 项".into());
    }
    Ok(count)
}

pub(crate) fn portable_component(name: &str) -> bool {
    let stem = name
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_uppercase();
    !matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        && !stem
            .strip_prefix("COM")
            .or_else(|| stem.strip_prefix("LPT"))
            .is_some_and(|number| number.len() == 1 && number.as_bytes()[0].is_ascii_digit())
}

pub(crate) fn allowed(name: &str, directory: bool) -> bool {
    if !directory
        && matches!(
            name,
            "manifest.json" | "signature.json" | "main.js" | "styles.css" | "README.md" | "LICENSE"
        )
    {
        return true;
    }
    if !directory && name.ends_with('/') {
        return false;
    }
    let Some(relative) = name.strip_prefix("assets/") else {
        return false;
    };
    if directory && relative.is_empty() {
        return true;
    }
    let path = relative.strip_suffix('/').unwrap_or(relative);
    name.len() <= 240
        && path.split('/').all(|part| {
            !part.is_empty()
                && portable_component(part)
                && !part.starts_with('.')
                && !part.ends_with('.')
                && part
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"-_ .".contains(&byte))
                && part.trim() == part
        })
        && (directory
            || matches!(
                path.rsplit_once('.').map(|pair| pair.1),
                Some("png" | "jpg" | "jpeg" | "webp")
            ))
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum DirectoryKind {
    Installed,
    Project,
    #[cfg(any(test, feature = "market-publisher"))]
    Publisher,
}

#[cfg(unix)]
pub(crate) fn collect(
    root: &std::fs::File,
    source: DirectoryKind,
) -> Result<BTreeMap<String, Vec<u8>>, Box<dyn std::error::Error>> {
    use rustix::fs::{openat, Dir, FileType, Mode, OFlags};
    use std::{fs::File, os::unix::fs::MetadataExt};
    let mut pending = vec![(String::new(), root.try_clone()?)];
    let mut files = BTreeMap::new();
    let mut total = 0;
    let mut count = 0;
    let flags = OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::NONBLOCK;
    while let Some((prefix, dir)) = pending.pop() {
        for item in Dir::read_from(&dir)? {
            let item = item?;
            let leaf = item.file_name().to_str()?;
            let kind = item.file_type();
            let name = format!("{prefix}{leaf}");
            if matches!(leaf, "." | "..")
                || (leaf == ".DS_Store" && kind == FileType::RegularFile)
                || (source == DirectoryKind::Project && name == ".git")
            {
                continue;
            }
            count += 1;
            let folder = kind == FileType::Directory;
            if count > 32768
                || (source != DirectoryKind::Installed && name == "signature.json")
                || !(folder && name == "assets" || allowed(&name, folder))
                || (!folder && kind != FileType::RegularFile)
            {
                return Err(format!("源码目录包含禁止条目或超过数量限制：{name}").into());
            }
            if folder {
                let child = openat(&dir, leaf, flags | OFlags::DIRECTORY, Mode::empty())?;
                pending.push((format!("{name}/"), child.into()));
                continue;
            }
            let file: File = openat(&dir, leaf, flags, Mode::empty())?.into();
            let metadata = file.metadata()?;
            if !metadata.is_file() || metadata.nlink() != 1 || metadata.len() > MAX_FILE {
                return Err(format!("非法文件或超过大小限制：{name}").into());
            }
            collect_file(&mut files, &mut total, name, file, metadata.len())?;
        }
    }
    Ok(files)
}

fn collect_file(
    files: &mut BTreeMap<String, Vec<u8>>,
    total: &mut usize,
    name: String,
    file: std::fs::File,
    size: u64,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut data = Vec::new();
    file.take(MAX_FILE + 1).read_to_end(&mut data)?;
    *total += data.len();
    if data.len() as u64 != size || *total > MAX_TOTAL {
        return Err("文件已变化或源码过大".into());
    }
    if files.len() >= 256
        || (name == "manifest.json" && data.len() > 65536)
        || (name == "signature.json" && data.len() > 131072)
    {
        return Err("插件文件数量或大小超限".into());
    }
    if !name.starts_with("assets/") {
        std::str::from_utf8(&data)?;
    }
    files.insert(name, data);
    Ok(())
}

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub(crate) use windows::{collect, open_entry};

#[cfg(test)]
#[test]
fn rejects_windows_device_aliases_in_packages() {
    for path in [
        "assets/con.png",
        "assets/Lpt3/a.jpg",
        "assets/PRN .png",
        "assets/aux.webp",
    ] {
        assert!(!allowed(path, false));
    }
    assert!(allowed("assets/controls/console.png", false));
}

impl Package {
    pub(super) fn resources(&self) -> Result<(Vec<u8>, Vec<u8>), String> {
        let read = |name: &str| self.files.get(name).cloned().ok_or("预览资源不存在");
        let script = read("main.js")?;
        let style = self
            .manifest
            .styles
            .as_deref()
            .map(read)
            .transpose()?
            .unwrap_or_default();
        Ok((script, style))
    }

    pub fn read(bytes: &[u8]) -> Result<Self, String> {
        Self::read_with_key(bytes, super::signature::Keyring::configured().ok())
    }

    pub(super) fn read_with_key(
        bytes: &[u8],
        trusted: Option<&super::signature::Keyring>,
    ) -> Result<Self, String> {
        let count = entry_count(bytes)?;
        let mut archive = ZipArchive::new(Cursor::new(bytes)).map_err(|_| "无法解析 ZIP")?;
        if archive.len() != count
            || archive.offset() != 0
            || archive
                .has_overlapping_files()
                .map_err(|_| "ZIP 目录损坏")?
        {
            return Err("ZIP 包含重复或重叠条目".into());
        }
        let mut files = BTreeMap::new();
        let mut names = HashSet::new();
        let mut total = 0;
        for index in 0..count {
            let file = archive.by_index(index).map_err(|_| "无法读取 ZIP 条目")?;
            let name = file.name().to_owned();
            let kind = file.unix_mode().unwrap_or_default() & 0o170000;
            if file.encrypted()
                || file.is_symlink()
                || !matches!(kind, 0 | 0o100000 | 0o040000)
                || !matches!(
                    file.compression(),
                    CompressionMethod::Stored | CompressionMethod::Deflated
                )
                || file.name_raw() != name.as_bytes()
                || !allowed(&name, file.is_dir())
                || !names.insert(name.trim_end_matches('/').to_ascii_lowercase())
            {
                return Err("包含不允许的路径、文件类型或重复条目".into());
            }
            if file.is_dir() {
                continue;
            }
            let size = file.size();
            if size > MAX_FILE
                || total + size as usize > MAX_TOTAL
                || (name == "signature.json" && size > 131072)
                || (name == "manifest.json" && size > 65536)
            {
                return Err("插件解压大小超限".into());
            }
            let mut data = Vec::new();
            file.take(size + 1)
                .read_to_end(&mut data)
                .map_err(|_| "文件校验失败")?;
            if data.len() as u64 != size {
                return Err("文件长度与目录不符".into());
            }
            if !name.starts_with("assets/") {
                std::str::from_utf8(&data).map_err(|_| "插件文本必须为 UTF-8")?;
            }
            total += data.len();
            files.insert(name, data);
        }
        let package = Self::from_files(files, trusted)?;
        package.archive()?;
        Ok(package)
    }

    pub(super) fn bundled(search: bool) -> Result<Self, String> {
        let (manifest, script, style) = super::runtime::sample(!search, search);
        Self::from_files(
            BTreeMap::from([
                ("manifest.json".into(), manifest.as_bytes().to_vec()),
                ("main.js".into(), script.to_vec()),
                ("styles.css".into(), style.to_vec()),
            ]),
            None,
        )
    }

    pub(super) fn from_files(
        files: BTreeMap<String, Vec<u8>>,
        trusted: Option<&super::signature::Keyring>,
    ) -> Result<Self, String> {
        let manifest: Manifest = serde_json::from_slice(
            files
                .get("manifest.json")
                .ok_or("ZIP 根目录缺少 manifest.json")?,
        )
        .map_err(|_| "插件清单字段或格式无效")?;
        manifest.check_metadata()?;
        if files.get("main.js").is_none_or(Vec::is_empty)
            || manifest
                .styles
                .as_ref()
                .is_some_and(|name| !files.contains_key(name))
        {
            return Err("插件入口或样式文件无效".into());
        }
        let signer = if manifest.requires_signature() {
            Some(super::signature::verify(&files, trusted)?)
        } else if files.contains_key("signature.json") {
            return Err("签名包必须使用 blockcell.market.* 标识".into());
        } else {
            None
        };
        let runnable = if manifest.id.starts_with("local.demo.") {
            super::runtime::reviewed(&manifest, &files)
        } else {
            manifest.workspace_view().is_ok()
                && files["main.js"].len() <= 1024 * 1024
                && std::str::from_utf8(&files["main.js"]).is_ok_and(super::syntax::compatible)
                && files.get("styles.css").is_none_or(|data| {
                    data.len() <= 1024 * 1024 && std::str::from_utf8(data).is_ok()
                })
        };
        let mut hash = Sha256::new();
        for (path, data) in &files {
            hash.update((path.len() as u64).to_le_bytes());
            hash.update(path.as_bytes());
            hash.update((data.len() as u64).to_le_bytes());
            hash.update(data);
        }
        Ok(Self {
            signer,
            runnable,
            manifest,
            digest: format!("{:x}", hash.finalize()),
            files,
        })
    }

    pub fn archive(&self) -> Result<Vec<u8>, String> {
        let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
        for (path, data) in &self.files {
            writer
                .start_file(
                    path,
                    SimpleFileOptions::default().compression_method(CompressionMethod::Deflated),
                )
                .map_err(|_| "打包失败")?;
            writer.write_all(data).map_err(|_| "写入插件包失败")?;
        }
        let bytes = writer.finish().map_err(|_| "生成插件包失败")?.into_inner();
        if bytes.len() > MAX_ARCHIVE {
            return Err("规范化后的 ZIP 超过 10 MiB".into());
        }
        Ok(bytes)
    }
}
