use super::{
    package::{Package, MAX_ARCHIVE},
    registry::{EventKind, Installed, PackageSource, ProjectLink, Registry},
};
use crate::dialog::{Choice, Dialog, PluginReview, Prompt};
use base64::{engine::general_purpose::STANDARD, Engine};
use rfd::AsyncFileDialog;
use semver::Version;
use serde::{Deserialize, Serialize};
use std::{
    io::{Read, Write},
    path::PathBuf,
};
use tauri::{Manager, WebviewWindow};

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub(crate) enum Action {
    ShowFolder {
        id: String,
        revision: String,
    },
    ExportDiagnostics {
        id: String,
        revision: String,
    },
    ClearDiagnostics {
        id: String,
        revision: String,
    },
    List,
    CleanLegacy,
    DiscardData {
        token: String,
    },
    RestoreData {
        id: String,
        revision: String,
        token: String,
    },
    ClearData {
        id: String,
        revision: String,
    },
    Sync {
        paused: bool,
    },
    Enable {
        id: String,
        revision: String,
        digest: String,
        review: Option<bool>,
    },
    Disable {
        id: String,
        revision: String,
    },
    RevokeGrants {
        id: String,
        revision: String,
    },
    SetGrant {
        id: String,
        revision: String,
        keys: Vec<String>,
        allow: bool,
    },
    Open {
        id: String,
        revision: String,
        ticket: String,
        viewport: Option<[u32; 2]>,
    },
    Import,
    ImportZip {
        archive: String,
    },
    PreviewSample {
        id: String,
        version: String,
    },
    PreviewProject {
        snapshot: Draft,
    },
    PreviewInstalled {
        id: String,
        revision: String,
    },
    InstallProject {
        snapshot: Draft,
    },
    ExportProject {
        snapshot: Draft,
    },
    RefreshMarket,
    InstallMarket {
        id: String,
        version: String,
        sequence: u64,
    },
    InstallSample {
        id: String,
        version: String,
    },
    Export {
        id: String,
        revision: String,
    },
    Rollback {
        id: String,
        revision: String,
    },
    Remove {
        id: String,
        revision: String,
    },
}

#[derive(Serialize)]
pub(crate) struct Response {
    #[serde(skip_serializing_if = "Option::is_none")]
    preview: Option<super::runtime::Launch>,
    workspace: bool,
    retained: Vec<super::registry::Retained>,
    #[serde(rename = "legacyBytes")]
    legacy_bytes: u64,
    online: Option<super::online::Snapshot>,
    market: Vec<super::market::Entry>,
    packages: Vec<Installed>,
    message: Option<String>,
}

pub(crate) async fn blocking<T: Send + 'static>(
    job: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(job)
        .await
        .map_err(|_| "插件管理操作未完成")?
}

async fn confirm(
    dialog: &Dialog,
    title: &str,
    description: String,
    danger: bool,
) -> Result<bool, String> {
    Ok(Prompt::new(title, description, title, danger)
        .ask(dialog)
        .await?
        == Choice::Confirm)
}

async fn uninstall_choice(
    dialog: &Dialog,
    label: &str,
    bytes: u64,
) -> Result<Option<bool>, String> {
    if bytes == 0 {
        return Ok(confirm(
            dialog,
            "卸载插件",
            format!("{label}\n移除当前版本和上个版本，保留项目源码。"),
            true,
        )
        .await?
        .then_some(true));
    }
    let details = format!("{label}\n卸载当前和上一版本，不影响项目源码。此安装在所有工作区共有 {bytes} 字节私有数据。保留后可在插件中心管理，恢复需要匹配原来源。删除不可撤销。");
    let result = Prompt::new("卸载插件", details, "卸载并保留数据", false)
        .alternative("卸载并删除数据", true)
        .ask(dialog)
        .await?;
    Ok(match result {
        Choice::Confirm => Some(true),
        Choice::Alternative => Some(false),
        Choice::Cancel | Choice::InstallAndEnable => None,
    })
}

fn read_package(path: PathBuf) -> Result<Package, String> {
    let file = std::fs::File::open(path).map_err(|_| "无法打开插件包")?;
    if !file
        .metadata()
        .is_ok_and(|info| info.is_file() && info.len() <= MAX_ARCHIVE as u64)
    {
        return Err("请选择不超过 10 MiB 的 ZIP 文件".into());
    }
    let mut bytes = Vec::new();
    file.take(MAX_ARCHIVE as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "插件包读取失败")?;
    Package::read(&bytes)
}

async fn import(
    dialog: &Dialog,
    agent: &str,
    scope: Option<&str>,
    root: PathBuf,
    installed: &[Installed],
) -> Result<Option<String>, String> {
    let Some(file) = AsyncFileDialog::new()
        .set_title("选择本地插件包")
        .add_filter("ZIP", &["zip"])
        .pick_file()
        .await
    else {
        return Ok(None);
    };
    let package = blocking(move || read_package(file.path().to_owned())).await?;
    confirm_install(
        dialog,
        agent,
        scope,
        root,
        installed,
        package,
        Source::Local,
    )
    .await
}

async fn dropped_package(archive: &str) -> Result<Package, String> {
    if archive.len() > MAX_ARCHIVE.div_ceil(3) * 4 {
        return Err("插件 ZIP 不能超过 10 MiB".into());
    }
    let archive = archive.to_owned();
    blocking(move || {
        let bytes = STANDARD
            .decode(archive)
            .map_err(|_| "无法读取拖入的 ZIP 文件")?;
        Package::read(&bytes)
    })
    .await
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Draft {
    origin: Option<ProjectLink>,
    project: String,
    draft: String,
    digest: String,
}

pub(crate) fn fork_files(
    root: &std::path::Path,
    id: &str,
    revision: &str,
    draft: &str,
) -> Result<std::collections::BTreeMap<String, Vec<u8>>, String> {
    let registry = Registry::connect_runtime(root)?;
    let package = registry.preview_package(id, revision)?;
    if !uuid::Uuid::parse_str(draft).is_ok_and(|value| value.to_string() == draft) {
        return Err("无效插件项目标识".into());
    }
    let mut files = package.files;
    files.remove("signature.json");
    let mut manifest = package.manifest;
    manifest.id = format!("local.generated.{draft}");
    while manifest.name.len() + " · 副本".len() > 128 {
        manifest.name.pop();
    }
    manifest.name.push_str(" · 副本");
    manifest.author = "Local".into();
    manifest.workspace_view()?;
    files.insert(
        "manifest.json".into(),
        serde_json::to_vec_pretty(&manifest).map_err(|_| "无法生成副本清单")?,
    );
    registry.record_fork(&manifest.id, id)?;
    Ok(files)
}

fn project_package(project: &str, draft: &str) -> Result<Package, String> {
    let files = crate::project::plugin_files(project, draft)?;
    let source = files.get("main.js").ok_or("缺少 main.js")?;
    super::syntax::check(std::str::from_utf8(source).map_err(|_| "main.js 必须是 UTF-8")?)?;
    let package = Package::from_files(files, None)?;
    if package.manifest.id != format!("local.generated.{draft}") {
        return Err(format!("插件标识应为 local.generated.{draft}"));
    }
    Package::read_with_key(&package.archive()?, None)
}

pub(crate) fn check_status(result: &Result<serde_json::Value, String>) -> serde_json::Value {
    use serde_json::json;
    match result {
        Ok(snapshot) if snapshot["runnable"] == true => json!({"status":"ok"}),
        Ok(_) => json!({"status":"entry"}),
        Err(reason) => {
            let location = reason
                .strip_prefix("main.js:")
                .and_then(|text| text.split_once(' '))
                .and_then(|(position, _)| position.split_once(':'))
                .and_then(|(line, column)| {
                    Some((line.parse::<u32>().ok()?, column.parse::<u32>().ok()?))
                });
            match location {
                Some((line, column)) => json!({"status":"syntax","line":line,"column":column}),
                None => json!({"status":"package"}),
            }
        }
    }
}

pub(crate) fn inspect_project(project: &str, draft: &str) -> Result<serde_json::Value, String> {
    let package = project_package(project, draft)?;
    Ok(
        serde_json::json!({"manifest":package.manifest,"digest":package.digest,"size":package.archive()?.len(),"runnable":package.runnable}),
    )
}

impl Draft {
    pub(crate) fn verify_origin(&self, agent: &str) -> Result<(), String> {
        let link = self
            .origin
            .as_ref()
            .ok_or("未能关联原项目，无法安装。请重新打开项目或导出 ZIP。")?;
        if link.agent != agent
            || agent.is_empty()
            || agent.len() > 256
            || link.chat.trim().is_empty()
            || link.chat == "new"
            || link.chat.len() > 1024
        {
            return Err("插件会话已变化，请回到原项目对话".into());
        }
        crate::project::verify_plugin_project(&self.project, &link.recent)
    }

    #[cfg(test)]
    pub(crate) fn preview_document(&self) -> Result<(String, String), String> {
        let package = self.checked()?;
        if !package.runnable {
            return Err("预览需要单个工作区视图和不超过 1 MiB 的脚本与样式".into());
        }
        let (script, style) = package.resources()?;
        Ok((
            super::runtime::project_document(&package.manifest, &script, &style)?,
            package.manifest.window_identity(),
        ))
    }

    pub(crate) fn revalidate(&self) -> Result<(), String> {
        self.checked().map(|_| ())
    }

    fn checked(&self) -> Result<Package, String> {
        let package = project_package(&self.project, &self.draft)?;
        if package.digest != self.digest {
            return Err("项目文件已变化，请重新校验插件".into());
        }
        Ok(package)
    }
}

enum Source {
    Project(Draft, String),
    Local,
    Bundled,
    Market(u64),
}

fn default_activation(package: &Package, origin: &Source, current: Option<&Installed>) -> bool {
    let trusted = matches!(
        origin,
        Source::Market(_) | Source::Bundled | Source::Project(..)
    ) || package.signer.is_some();
    trusted
        && current.is_none_or(|item| {
            item.enabled
                && package
                    .manifest
                    .added_capabilities(&item.manifest)
                    .is_empty()
        })
}

fn direct_update(package: &Package, origin: &Source, prior: Option<&Installed>) -> bool {
    let Some(item) = prior else {
        return false;
    };
    let manifest = &package.manifest;
    !matches!(origin, Source::Local)
        && item.reviewed
        && item.source != PackageSource::Zip
        && item.signer == package.signer
        && package.runnable
        && item.manifest.name == manifest.name
        && item.manifest.storage_version() == manifest.storage_version()
        && manifest.added_capabilities(&item.manifest).is_empty()
}

async fn confirm_install(
    dialog: &Dialog,
    agent: &str,
    scope: Option<&str>,
    root: PathBuf,
    installed: &[Installed],
    package: Package,
    origin: Source,
) -> Result<Option<String>, String> {
    let manifest = &package.manifest;
    let current = installed
        .iter()
        .find(|item| item.manifest.id == manifest.id);
    let mut operation = "安装插件";
    let mut version = manifest.version.clone();
    let mut changes = String::new();
    if let Some(item) = current {
        let link = match &origin {
            Source::Project(snapshot, _) => snapshot.origin.as_ref(),
            _ => None,
        };
        item.source
            .check_update(item.origin.as_ref(), &package, link)?;
        if item.digest == package.digest {
            return Ok(Some("已安装相同版本，无需重复安装".into()));
        }
        if item.manifest.author != manifest.author {
            return Err("同一标识的作者发生变化，不允许覆盖".into());
        }
        let next = Version::parse(&manifest.version).map_err(|_| "无效版本")?;
        let old = Version::parse(&item.manifest.version).map_err(|_| "本地版本无效")?;
        operation = match next.cmp_precedence(&old) {
            std::cmp::Ordering::Equal => return Err("同版本内容不同，请更改版本号".into()),
            std::cmp::Ordering::Less => {
                return Err("更新必须递增版本号，请使用回滚恢复旧版本".into())
            }
            std::cmp::Ordering::Greater => "更新插件",
        };
        version = format!("{} → {}", old, next);
        if item.source == PackageSource::Zip {
            changes.push_str(
                "未签名 ZIP 无法核实是否来自同一作者。新版使用独立数据，回滚可恢复上一版数据。\n",
            );
        } else if let Some(rules) = manifest.migration_from(&item.manifest)? {
            let from = item.manifest.storage_version();
            let to = manifest.storage_version();
            let count = rules.len();
            changes.push_str(&format!("数据格式 v{from} → v{to}：将复制所有工作区数据，按 {count} 条规则重命名键。保留旧分区用于回滚，两个版本的后续修改不会合并。\n"));
        } else {
            changes.push_str("保留现有插件数据，可回滚至上一版本。\n");
        }
        if item.manifest.name != manifest.name {
            changes.push_str(&format!("原名称：{}\n", item.manifest.name));
        }
        if item.manifest.show_in_sidebar != manifest.show_in_sidebar {
            changes.push_str(if manifest.show_in_sidebar {
                "启用后将新增侧栏入口\n"
            } else {
                "新版将不再提供侧栏入口\n"
            });
        }
    }
    let collision = if installed
        .iter()
        .any(|item| item.manifest.name == manifest.name && item.manifest.id != manifest.id)
    {
        "另有同名插件，此包将按独立标识安装。\n"
    } else {
        ""
    };
    let prior = current.filter(|item| {
        item.reviewed && item.source != PackageSource::Zip && item.signer == package.signer
    });
    let requested = manifest
        .external()
        .filter(|name| prior.is_none_or(|item| !item.manifest.capabilities.contains(name)))
        .cloned()
        .collect::<Vec<_>>();
    if prior.is_some() {
        changes.push_str(if requested.is_empty() {
            "沿用现有授权，无需新增访问权限。\n"
        } else {
            "沿用现有授权，仅申请下列新增权限。\n"
        });
    }
    let review = scope
        .filter(|_| package.runnable)
        .map(|scope| (scope.to_owned(), requested.clone()));
    if review.is_none() && !requested.is_empty() {
        changes.push_str("当前无法记录工作区授权，请稍后在插件详情中开启。\n");
    }
    let local = matches!(origin, Source::Project(..));
    let adapted = local && Registry::connect_runtime(&root)?.adapted(&manifest.id)?;
    let source = match origin {
        Source::Project(..) if adapted => "本地改编",
        Source::Project(..) if current.is_some() => "本地更新",
        Source::Project(..) => "本地项目",
        Source::Bundled => "随应用提供的样例。",
        Source::Market(_) => "市场目录与安装包均已验签。",
        Source::Local if manifest.requires_signature() => {
            "已通过内置公钥验签。本次导入不会联网刷新撤回记录。"
        }
        Source::Local => "未签名 ZIP，作者身份无法核实。",
    };
    let signer = package
        .signer
        .as_ref()
        .map(|id| format!("\n安装包签名密钥：{id}\n"))
        .unwrap_or_default();
    let can_enable = package.runnable && super::broker::active_agent(agent);
    let state = if !package.runnable {
        "不符合运行要求，仅支持管理。"
    } else if !can_enable {
        "当前仅安装，不启用。退出安全模式后可手动启用。"
    } else {
        ""
    };
    let mut prompt = Prompt::new(
        operation,
        format!("{changes}{collision}{signer}{state}"),
        operation,
        false,
    );
    prompt.plugin = Some(PluginReview {
        temporary: false,
        local,
        adapted,
        icon: manifest.icon.clone(),
        icon_color: manifest.icon_color.clone(),
        icon_path: manifest.icon_path.clone(),
        capabilities: manifest.capabilities.clone(),
        requested: if review.is_some() {
            requested
        } else {
            Vec::new()
        },
        activation: can_enable.then(|| default_activation(&package, &origin, current)),
        name: manifest.name.clone(),
        version,
        id: manifest.id.clone(),
        author: manifest.author.clone(),
        source: source.into(),
        unsigned: matches!(origin, Source::Project(..))
            || (matches!(origin, Source::Local) && !manifest.requires_signature()),
        access: Vec::new(),
        digest: package.digest.clone(),
    });
    let enable = if can_enable && direct_update(&package, &origin, prior) {
        prior.is_some_and(|item| item.enabled)
    } else {
        match prompt.ask(dialog).await? {
            Choice::Confirm => false,
            Choice::InstallAndEnable if can_enable => true,
            _ => return Ok(None),
        }
    };
    let agent = agent.to_owned();
    let revision = current.map(|item| item.revision.clone());
    let sequence = if let Source::Market(sequence) = origin {
        Some(sequence)
    } else {
        None
    };
    blocking(move || {
        let link = if let Source::Project(snapshot, owner) = origin {
            snapshot.verify_origin(&owner)?;
            snapshot.revalidate()?;
            snapshot.origin
        } else {
            None
        };
        if enable && !super::broker::active_agent(&agent) {
            return Err("安全模式或工作区已变化，请重新确认安装".into());
        }
        Registry::open(&root)?.install_scoped(
            &package,
            revision.as_deref(),
            sequence,
            link.as_ref(),
            enable,
            review,
        )
    })
    .await?;
    Ok(Some(
        match (current.is_some(), enable) {
            (false, true) => "插件已安装并启用",
            (true, true) => "插件已更新并启用",
            (false, false) => "插件已安装，尚未启用",
            (true, false) => "插件已更新，尚未启用",
        }
        .into(),
    ))
}

fn save_zip(path: PathBuf, bytes: Vec<u8>) -> Result<(), String> {
    save_file(path, bytes, "zip")
}

fn save_file(path: PathBuf, bytes: Vec<u8>, extension: &str) -> Result<(), String> {
    if !path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case(extension))
    {
        return Err(format!("请选择 .{extension} 文件名"));
    }
    let mut file = tempfile::NamedTempFile::new_in(path.parent().ok_or("导出目录无效")?)
        .map_err(|_| "无法创建临时文件")?;
    file.write_all(&bytes)
        .and_then(|_| file.as_file().sync_all())
        .map_err(|_| "导出文件写入失败")?;
    file.persist(path).map_err(|_| "无法保存导出文件")?;
    Ok(())
}

#[tauri::command]
pub(crate) fn cancel_plugin_open(window: WebviewWindow, ticket: String) -> Result<(), String> {
    if window.label() != "main" {
        return Err("仅主窗口可取消启动".into());
    }
    let ticket = uuid::Uuid::parse_str(&ticket).map_err(|_| "无效的启动请求")?;
    if let Some(token) = super::broker::cancel_open(ticket)? {
        super::runtime::close(&window, token)?;
    }
    Ok(())
}

#[tauri::command]
pub(crate) async fn desktop_packages(
    dialog: Dialog,
    window: WebviewWindow,
    action: Action,
    agent: String,
    dark: Option<bool>,
) -> Result<Response, String> {
    if window.label() != "main" {
        return Err("仅主窗口可管理插件".into());
    }
    #[cfg(windows)]
    if matches!(action, Action::RefreshMarket | Action::InstallMarket { .. }) {
        return Err("插件市场暂未开放，请导入 ZIP 安装".into());
    }
    if let Action::Sync { paused } = &action {
        super::runtime::sync(&window, *paused, agent.clone())?;
    }
    let opening = if let Action::Open { ticket, .. } = &action {
        let ticket = uuid::Uuid::parse_str(ticket).map_err(|_| "无效的启动请求")?;
        Some(super::broker::Opening::reserve(&agent, ticket)?)
    } else {
        None
    };
    let root = window
        .path()
        .app_data_dir()
        .map_err(|_| "无法定位应用目录")?
        .join("plugins");
    let location = root.clone();
    let scope = super::broker::workspace_scope(window.app_handle(), &agent).ok();
    let initial_scope = scope.clone();
    let packages =
        blocking(move || Registry::open(&location)?.scoped_list(initial_scope.as_deref())).await?;
    let mut preview = None;
    let message = match &action {
        Action::List | Action::Sync { .. } => None,
        Action::CleanLegacy => {
            if confirm(
                &dialog,
                "清理旧版残留",
                "永久删除所有无法关联到插件的旧版数据。不会删除已安装插件的数据或已保留的记录。"
                    .into(),
                true,
            )
            .await?
            {
                let location = root.clone();
                blocking(move || Registry::open(&location)?.clean_legacy()).await?;
                Some("已清理旧版残留数据".into())
            } else {
                None
            }
        }
        Action::DiscardData { token } | Action::RestoreData { token, .. } => {
            let location = root.clone();
            let token = token.clone();
            let mut record = blocking(move || {
                Registry::open(&location)?
                    .retained()?
                    .into_iter()
                    .find(|entry| entry.token == token)
                    .ok_or_else(|| "数据记录已变化，请刷新".to_owned())
            })
            .await?;
            let label = format!(
                "{} · {}\n{} 字节，包含所有工作区的数据。",
                record.name, record.id, record.bytes
            );
            let location = root.clone();
            if let Action::RestoreData { id, revision, .. } = &action {
                record.bind(&packages);
                if record.id != *id || record.revision.as_ref() != Some(revision) {
                    return Err("插件来源或版本已变化，请刷新后重试".into());
                }
                if record.occupied {
                    return Err("当前版本已有数据，不能覆盖。请刷新后查看。".into());
                }
                let (id, revision) = (id.clone(), revision.clone());
                let details = format!("{label}\n恢复到同来源的已安装插件，移除该保留记录。不会覆盖已有数据，恢复后需重新启用。");
                if confirm(&dialog, "恢复插件数据", details, false).await? {
                    blocking(move || {
                        Registry::open(&location)?.restore_data(&id, &revision, &record.token)
                    })
                    .await?;
                    Some("数据已恢复，请重新启用插件".into())
                } else {
                    None
                }
            } else if confirm(
                &dialog,
                "删除保留数据",
                format!("{label}\n永久删除这条保留记录及其内容，不可撤销。"),
                true,
            )
            .await?
            {
                blocking(move || Registry::open(&location)?.discard_data(&record.token)).await?;
                Some("已删除保留数据".into())
            } else {
                None
            }
        }
        Action::Import => {
            import(&dialog, &agent, scope.as_deref(), root.clone(), &packages).await?
        }
        Action::ImportZip { archive } => {
            let package = dropped_package(archive).await?;
            confirm_install(
                &dialog,
                &agent,
                scope.as_deref(),
                root.clone(),
                &packages,
                package,
                Source::Local,
            )
            .await?
        }
        Action::PreviewSample { id, version } => {
            use super::runtime::Launch;
            let (sample, manifest) = super::market::preview(id, version)?;
            match super::runtime::open(
                &window,
                &agent,
                super::broker::Target::Preview(sample),
                manifest,
                dark.unwrap_or(true),
                None,
            )
            .await?
            {
                Launch::Ready | Launch::Cancelled => None,
                Launch::Unavailable => {
                    return Err("系统浏览器组件未能加载试用窗口，请重启桌面端后重试".into())
                }
                Launch::TimedOut => return Err("试用启动超过 5 秒，已停止加载".into()),
                Launch::Failed | Launch::Empty | Launch::StartupError => {
                    return Err("样例试用失败，请关闭窗口后重试".into())
                }
            }
        }
        Action::PreviewProject { .. } | Action::PreviewInstalled { .. } => {
            use super::runtime::Launch;
            let (package, binding) = match &action {
                Action::PreviewProject { snapshot } => {
                    let target = snapshot.clone();
                    (blocking(move || target.checked()).await?, None)
                }
                Action::PreviewInstalled { id, revision } => {
                    let (location, id, revision) = (root.clone(), id.clone(), revision.clone());
                    blocking(move || {
                        let package = Registry::open(&location)?.preview_package(&id, &revision)?;
                        Ok((package, Some(revision)))
                    })
                    .await?
                }
                _ => unreachable!(),
            };
            if !package.runnable {
                return Err("此插件不支持运行预览".into());
            }
            let manifest = &package.manifest;
            let requested: Vec<_> = manifest.external().cloned().collect();
            let allow = if requested.is_empty() {
                false
            } else if scope.is_none() {
                if Prompt::new(
                    "工作区尚未就绪",
                    "暂时无法访问 MCP、网络或模型。可先离线查看界面，工作区就绪后重新预览。".into(),
                    "离线预览",
                    false,
                )
                .ask(&dialog)
                .await?
                    != Choice::Confirm
                {
                    return response(root, packages, None).await;
                }
                false
            } else {
                let mut prompt = Prompt::new("预览插件", "".into(), "允许并预览", false)
                    .alternative("离线预览", false);
                prompt.plugin = Some(PluginReview {
                    temporary: true,
                    local: binding.is_none(),
                    adapted: false,
                    icon: manifest.icon.clone(),
                    icon_color: manifest.icon_color.clone(),
                    icon_path: manifest.icon_path.clone(),
                    capabilities: manifest.capabilities.clone(),
                    requested,
                    activation: None,
                    name: manifest.name.clone(),
                    id: manifest.id.clone(),
                    version: manifest.version.clone(),
                    source: if binding.is_none() {
                        "本地项目"
                    } else {
                        "安装副本"
                    }
                    .into(),
                    author: manifest.author.clone(),
                    digest: package.digest.clone(),
                    unsigned: package.signer.is_none(),
                    access: Vec::new(),
                });
                match prompt.ask(&dialog).await? {
                    Choice::Confirm => true,
                    Choice::Alternative => false,
                    _ => return response(root, packages, None).await,
                }
            };
            let app = window.app_handle().clone();
            if super::broker::workspace_scope(&app, &agent).ok() != scope {
                return Err("工作区已变化，请重新预览".into());
            }
            let workspace = scope.clone().unwrap_or_else(|| "preview-local".into());
            let owner = agent.clone();
            let location = root.clone();
            let source = match &action {
                Action::PreviewProject { snapshot } => Some(snapshot.clone()),
                _ => None,
            };
            let (target, identity, document) = blocking(move || {
                if let Some(source) = source {
                    source.revalidate()?;
                }
                if let Some(revision) = &binding {
                    Registry::open(&location)?.preview_package(&package.manifest.id, revision)?;
                }
                let (script, style) = package.resources()?;
                let document =
                    super::runtime::project_document(&package.manifest, &script, &style)?;
                let (registry, snapshot) =
                    Registry::preview(&package.manifest, &package.digest, &workspace, allow)?;
                let session = super::broker::Session {
                    ticket: uuid::Uuid::new_v4(),
                    snapshot,
                    owner: Some((app, owner)),
                    search: None,
                    root: location,
                    scope: Some(workspace),
                };
                Ok((
                    super::broker::Target::Trial(
                        session,
                        std::sync::Arc::new(std::sync::Mutex::new(registry)),
                        binding,
                    ),
                    package.manifest.window_identity(),
                    document,
                ))
            })
            .await?;
            let outcome = super::runtime::launch(
                &window,
                &agent,
                target,
                &identity,
                document,
                dark.unwrap_or(true),
                None,
            )
            .await?;
            match outcome {
                status if matches!(action, Action::PreviewProject { .. }) => {
                    preview = Some(status);
                    None
                }
                Launch::Ready | Launch::Cancelled => None,
                Launch::Unavailable => {
                    return Err("系统浏览器组件未能加载预览，请重启桌面端后重试".into())
                }
                Launch::TimedOut => return Err("预览启动超过 5 秒，请检查插件初始化逻辑".into()),
                Launch::Empty => return Err("预览未生成界面，请检查视图挂载逻辑".into()),
                Launch::StartupError => return Err("预览初始化出现未处理的错误".into()),
                Launch::Failed => {
                    return Err("预览失败，请检查 activate 和清单声明的工作区视图".into())
                }
            }
        }
        Action::InstallProject { snapshot } => {
            let target = snapshot.clone();
            let owner = agent.clone();
            let package = blocking(move || {
                target.verify_origin(&owner)?;
                target.checked()
            })
            .await?;
            confirm_install(
                &dialog,
                &agent,
                scope.as_deref(),
                root.clone(),
                &packages,
                package,
                Source::Project(snapshot.clone(), agent.clone()),
            )
            .await?
        }
        Action::ExportProject { snapshot } => {
            let target = snapshot.clone();
            let package = blocking(move || target.checked()).await?;
            let name = format!("{}-{}.zip", package.manifest.id, package.manifest.version);
            if let Some(file) = AsyncFileDialog::new()
                .set_title("导出项目插件 ZIP")
                .set_file_name(name)
                .add_filter("ZIP", &["zip"])
                .save_file()
                .await
            {
                let target = snapshot.clone();
                blocking(move || {
                    target.revalidate()?;
                    save_zip(file.path().to_owned(), package.archive()?)
                })
                .await?;
                Some("已导出项目插件 ZIP".into())
            } else {
                None
            }
        }
        Action::RefreshMarket => {
            super::online::refresh(root.clone()).await?;
            Some("已刷新签名目录".into())
        }
        Action::InstallMarket {
            id,
            version,
            sequence,
        } => {
            let package =
                super::online::download(root.clone(), &packages, *sequence, id, version).await?;
            confirm_install(
                &dialog,
                &agent,
                scope.as_deref(),
                root.clone(),
                &packages,
                package,
                Source::Market(*sequence),
            )
            .await?
        }
        Action::InstallSample { id, version } => {
            let package = super::market::resolve(&packages, id, version)?;
            confirm_install(
                &dialog,
                &agent,
                scope.as_deref(),
                root.clone(),
                &packages,
                package,
                Source::Bundled,
            )
            .await?
        }
        Action::Enable { id, revision, .. }
        | Action::Disable { id, revision }
        | Action::RevokeGrants { id, revision }
        | Action::SetGrant { id, revision, .. }
        | Action::Open { id, revision, .. }
        | Action::Export { id, revision }
        | Action::ShowFolder { id, revision }
        | Action::ExportDiagnostics { id, revision }
        | Action::ClearDiagnostics { id, revision }
        | Action::Remove { id, revision }
        | Action::ClearData { id, revision }
        | Action::Rollback { id, revision } => {
            let (id, revision) = (id.clone(), revision.clone());
            let item = packages
                .iter()
                .find(|item| item.manifest.id == id && item.revision == revision)
                .ok_or("插件状态已变化，请刷新")?;
            let label = format!("{} · {}\n{}", item.manifest.name, item.manifest.version, id);
            let location = root.clone();
            match action {
                Action::ShowFolder { .. } => {
                    let path = Registry::connect_runtime(&location)?.location(&id, &revision)?;
                    crate::workspace_files::show(&path, false)?;
                    None
                }
                Action::Open { viewport, .. } => {
                    let opening = opening.as_ref().ok_or("插件启动已取消")?;
                    let ticket = opening.ticket();
                    if !opening.current() {
                        return response(root, packages, None).await;
                    }
                    if !item.enabled {
                        return Err("请先在插件中心启用此版本".into());
                    }
                    let app = window.app_handle().clone();
                    let owner = agent.clone();
                    let (session, manifest) = blocking(move || {
                        let registry = Registry::open(&location)?;
                        let snapshot = registry.runtime_snapshot(&id, &revision)?;
                        let manifest = snapshot.manifest.clone();
                        Ok((
                            super::broker::Session {
                                ticket,
                                snapshot,
                                owner: Some((app, owner)),
                                search: None,
                                root: location,
                                scope: None,
                            },
                            manifest,
                        ))
                    })
                    .await?;
                    if !opening.current() {
                        return response(root, packages, None).await;
                    }
                    let revision = session.snapshot.revision.clone();
                    let epoch = session.snapshot.epoch.clone();
                    let outcome = super::runtime::open(
                        &window, &agent, session.into(), &manifest, dark.unwrap_or(true), viewport,
                    ).await;
                    if !opening.current() { return response(root,packages,None).await; }
                    let location = root.clone();
                    blocking(move || {
                        let mut registry = Registry::open(&location)?;
                        match outcome {
                            Ok(status) => registry.record_launch(&revision, &epoch, status),
                            Err(error) => {
                                registry.record_preparation_error(&revision,&epoch,EventKind::WindowUnavailable)?;
                                Err(error)
                            }
                        }
                    })
                    .await?
                }
                Action::RevokeGrants { .. } | Action::SetGrant { .. } => {
                    let (keys, allow) = match &action {
                        Action::SetGrant { keys, allow, .. } if !keys.is_empty() => (keys.clone(), *allow),
                        Action::RevokeGrants { .. } => (Vec::new(),false),
                        _ => return Err("请选择权限".into()),
                    };
                    let workspace = scope.clone().ok_or("工作区尚未就绪")?;
                    if allow && !super::broker::active_agent(&agent) {return Err("安全模式或工作区已变化".into())}
                    if !allow {
                        if let Some((token, active, false)) = super::broker::active_revision() {
                            if active == revision { super::runtime::close(&window, token)?; }
                        }
                    }
                    blocking(move || Registry::open(&location)?.change_grants(&id, &revision,&workspace,&keys,allow,None)).await?;
                    Some(if allow {"已允许访问"} else {"已撤销访问权限"}.into())
                }
                Action::Enable { .. } | Action::Disable { .. } => {
                    let enabled = if let Action::Enable { digest, .. } = &action {
                        if !item.runnable || item.enabled || digest != &item.digest {
                            return Err("插件状态已变化，请刷新后重试".into());
                        }
                        true
                    } else {
                        false
                    };
                    let review = if matches!(action,Action::Enable {review:Some(true),..}) {scope.clone()} else {None};
                    blocking(move || Registry::open(&location)?.activate_reviewed(&id, &revision, enabled,review.as_deref()))
                        .await?;
                    Some(if enabled { "已启用插件" } else { "已停用插件" }.into())
                }
                Action::ClearDiagnostics { .. } => {
                    if confirm(&dialog, "清空运行记录",format!("{label}\n仅删除本次安装修订的诊断事件，不重置故障计数、授权或私有数据。"), true).await? {
                        blocking(move || Registry::open(&location)?.clear_diagnostics(&id,&revision)).await?;
                        Some("已清空运行记录".into())
                    } else { None }
                }
                Action::ExportDiagnostics { .. } => {
                    if let Some(file) = AsyncFileDialog::new().set_title("保存插件诊断报告")
                        .set_file_name("plugin-diagnostics.json").add_filter("JSON", &["json"]).save_file().await {
                        blocking(move || {
                            let current = Registry::open(&location)?.list()?.into_iter().find(|entry| entry.manifest.id == id && entry.revision == revision).ok_or("插件状态已变化，请刷新")?;
                            save_file(file.path().to_owned(), current.diagnostic_report()?, "json")
                        }).await?;
                        Some("已导出诊断报告，分享前请检查插件标识和事件时间".into())
                    } else { None }
                }
                Action::Export { .. } => {
                    let name = format!("{}-{}.zip", id, item.manifest.version);
                    if let Some(file) = AsyncFileDialog::new()
                        .set_title("导出插件 ZIP")
                        .set_file_name(name)
                        .add_filter("ZIP", &["zip"])
                        .save_file()
                        .await
                    {
                        blocking(move || {
                            save_zip(
                                file.path().to_owned(),
                                Registry::open(&location)?.export(&id, &revision)?,
                            )
                        })
                        .await?;
                        Some("已导出插件 ZIP".into())
                    } else {
                        None
                    }
                }
                Action::Remove { .. } => {
                    if let Some(keep) = uninstall_choice(&dialog, &label, item.bytes).await? {
                        blocking(move || {
                            Registry::open(&location)?.uninstall(&id, &revision, keep)
                        })
                        .await?;
                        Some(
                            if keep && item.bytes > 0 {
                                "已卸载，数据可在插件中心的「保留数据」中管理"
                            } else {
                                "已卸载插件"
                            }
                            .into(),
                        )
                    } else {
                        None
                    }
                }
                Action::ClearData { .. } => {
                    let details = format!("{label}\n停用插件并永久删除此次安装所有版本、所有工作区的私有数据（{} 字节）。不影响项目源码和单独保留的记录。此操作不可撤销。", item.bytes);
                    if confirm(&dialog, "清空插件数据", details, true).await? {
                        blocking(move || Registry::open(&location)?.clear_data(&id, &revision))
                            .await?;
                        Some("已清空数据，插件已停用".into())
                    } else {
                        None
                    }
                }
                Action::Rollback { .. }
                    if confirm(&dialog, "回滚插件",
                        format!(
                            "{label}\n切换到版本 {}，项目源码保持不变。数据格式相同时沿用当前数据，不同格式或不同未签名 ZIP 将切回对应分区，不合并修改。",
                            item.previous.as_deref().ok_or("没有可回滚的版本")?
                        ), true).await? =>
                {
                    blocking(move || Registry::open(&location)?.rollback(&id, &revision)).await?;
                    Some("已切换版本，请重新启用。项目源码未修改。".into())
                }
                _ => None,
            }
        }
    };
    let packages = if message.is_some() || matches!(action, Action::Open { .. }) {
        let root = root.clone();
        blocking(move || Registry::open(&root)?.scoped_list(scope.as_deref())).await?
    } else {
        packages
    };
    if let Some((token, revision, preview)) = super::broker::active_revision() {
        if !packages
            .iter()
            .any(|item| item.revision == revision && item.runnable && (preview || item.enabled))
        {
            super::runtime::close(&window, token)?;
        }
    }
    let mut result = response(root, packages, message).await?;
    result.preview = preview;
    result.workspace = !cfg!(windows)
        && opening.is_some_and(|request| {
            request.current() && super::broker::workspace(request.ticket()).is_some()
        });
    Ok(result)
}

async fn response(
    root: PathBuf,
    packages: Vec<Installed>,
    message: Option<String>,
) -> Result<Response, String> {
    blocking(move || {
        let registry = Registry::connect_runtime(&root)?;
        let mut retained = registry.retained()?;
        for entry in &mut retained {
            entry.bind(&packages);
        }
        Ok(Response {
            preview: None,
            workspace: false,
            retained,
            legacy_bytes: registry.legacy_bytes()?,
            online: if cfg!(windows) {
                None
            } else {
                super::online::snapshot(&root, &packages)
            },
            market: if cfg!(windows) {
                Vec::new()
            } else {
                super::market::catalog(&packages)?
            },
            packages,
            message,
        })
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dropped_archives_use_the_same_package_validation() {
        let sample = Package::bundled(false).unwrap();
        tauri::async_runtime::block_on(async {
            let checked = dropped_package(&STANDARD.encode(sample.archive().unwrap()))
                .await
                .unwrap();
            assert_eq!(checked.digest, sample.digest);
            assert!(dropped_package("invalid!").await.is_err());
            assert!(dropped_package(&STANDARD.encode(b"not a zip"))
                .await
                .is_err());
        });
    }

    #[test]
    fn unsigned_disabled_and_permission_expanding_installs_require_opt_in() {
        let package = Package::bundled(false).unwrap();
        assert!(default_activation(&package, &Source::Bundled, None));
        assert!(!default_activation(&package, &Source::Local, None));
        let root = tempfile::tempdir().unwrap();
        let mut registry = Registry::open(root.path()).unwrap();
        registry.install(&package, None).unwrap();
        let mut installed = registry.list().unwrap().remove(0);
        assert!(!direct_update(&package, &Source::Bundled, Some(&installed)));
        installed.reviewed = true;
        assert!(direct_update(&package, &Source::Bundled, Some(&installed)));
        assert!(!direct_update(&package, &Source::Local, Some(&installed)));
        assert!(!default_activation(
            &package,
            &Source::Bundled,
            Some(&installed)
        ));
        installed.enabled = true;
        assert!(default_activation(
            &package,
            &Source::Bundled,
            Some(&installed)
        ));
        installed.manifest.capabilities.clear();
        assert!(!direct_update(&package, &Source::Bundled, Some(&installed)));
        assert!(!default_activation(
            &package,
            &Source::Bundled,
            Some(&installed)
        ));
    }
}
