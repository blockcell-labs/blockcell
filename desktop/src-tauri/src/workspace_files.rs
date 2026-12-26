use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};
use tauri::Manager;

pub(super) fn local_roots() -> Option<HashMap<String, PathBuf>> {
    let home = dirs::home_dir()?;
    let base = home.join(".blockcell");
    let text = std::fs::read_to_string(base.join("config.json5")).ok()?;
    let config: serde_json::Value = json5::from_str(&text).ok()?;
    Some(configured_roots(&home, &config))
}

fn configured_roots(home: &Path, config: &serde_json::Value) -> HashMap<String, PathBuf> {
    let base = home.join(".blockcell");
    let mut roots = HashMap::new();
    let workspace = config["agents"]["defaults"]["workspace"]
        .as_str()
        .unwrap_or("~/.blockcell/workspace");
    if !workspace.is_empty() && !workspace.contains("${") {
        let path = if workspace.starts_with('~') {
            PathBuf::from(workspace.replacen('~', &home.to_string_lossy(), 1))
        } else {
            PathBuf::from(workspace)
        };
        if let Ok(root) = path.canonicalize() {
            roots.insert("default".into(), root);
        }
    }
    for spec in config["agents"]["list"].as_array().into_iter().flatten() {
        let Some(id) = spec["id"].as_str().map(str::trim) else {
            continue;
        };
        if matches!(id, "" | "default" | "." | "..") {
            continue;
        }
        let name = if id
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.'))
        {
            id.to_owned()
        } else {
            format!(
                "agent-{:.16}",
                format!("{:x}", Sha256::digest(id.as_bytes()))
            )
        };
        let path = base.join("agents").join(name).join("workspace");
        roots.insert(id.to_owned(), path);
    }
    roots
}

fn resolve(root: &Path, relative: &str) -> Result<PathBuf, String> {
    if relative != "."
        && (relative.contains(['\\', ':'])
            || relative.chars().any(char::is_control)
            || relative
                .split('/')
                .any(|part| matches!(part, "" | "." | "..")))
    {
        return Err("工作区路径不合法".into());
    }
    let canonical = root.canonicalize().map_err(|_| "工作区不存在或不可访问")?;
    if canonical != root || !canonical.is_dir() {
        return Err("工作区位置已变化，请重新连接".into());
    }
    let target = root
        .join(relative)
        .canonicalize()
        .map_err(|_| "文件或目录不存在，请刷新后重试")?;
    if !target.starts_with(root) {
        return Err("不能访问工作区之外的位置".into());
    }
    Ok(target)
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Operation {
    OpenDirectory,
    OpenDocument,
    RevealFile,
    CopyPath,
}

#[tauri::command]
pub async fn workspace_file(
    window: tauri::WebviewWindow,
    agent: String,
    path: String,
    operation: Operation,
) -> Result<String, String> {
    if window.label() != "main" {
        return Err("仅主窗口可以访问工作区".into());
    }
    let app = window.app_handle().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let root = app
            .state::<crate::DesktopState>()
            .gateway
            .lock()
            .map_err(|_| "网关不可用")?
            .workspace(&agent)?;
        let target = resolve(&root, &path)?;
        match operation {
            Operation::OpenDocument => return open_document(&target).map(|_| String::new()),
            Operation::CopyPath => return Ok(target.to_string_lossy().into_owned()),
            Operation::OpenDirectory if !target.is_dir() => return Err("目标不是文件夹".into()),
            Operation::RevealFile if !target.is_file() => return Err("目标不是普通文件".into()),
            _ => {}
        }
        show(&target, matches!(operation, Operation::RevealFile))?;
        Ok(String::new())
    })
    .await
    .map_err(|error| error.to_string())?
}

#[cfg(target_os = "macos")]
pub(crate) fn is_html(target: &Path) -> bool {
    target.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("html") || ext.eq_ignore_ascii_case("htm"))
}

#[cfg(target_os = "macos")]
fn document_allowed(target: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    let extension = target.extension().and_then(|part| part.to_str()).unwrap_or_default().to_ascii_lowercase();
    (is_html(target) || matches!(extension.as_str(), "pdf" | "docx" | "xlsx" | "pptx" | "txt" | "md" | "csv" | "png" | "jpg" | "jpeg" | "gif" | "webp" | "mp3" | "wav" | "mp4" | "mov"))
        && target.symlink_metadata().is_ok_and(|info| info.is_file() && info.permissions().mode() & 0o111 == 0)
}

pub(crate) fn open_document(target: &Path) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    if document_allowed(target) {
        return std::process::Command::new("/usr/bin/open")
            .arg(target)
            .status()
            .map_err(|error| error.to_string())?
            .success()
            .then_some(())
            .ok_or_else(|| "未能用系统应用打开文件".into());
    }
    #[cfg(not(target_os = "macos"))]
    let _ = target;
    Err("请使用内置预览查看此文件".into())
}

pub(crate) fn show(target: &Path, reveal: bool) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    let status = {
        let mut command = std::process::Command::new("/usr/bin/open");
        if reveal {
            command.arg("-R");
        } else {
            command.args(["-a", "Finder"]);
        }
        command.arg(target).status()
    };
    #[cfg(target_os = "windows")]
    let status = {
        let mut command = std::process::Command::new("explorer.exe");
        if reveal {
            command.arg("/select,");
        }
        command.arg(target).spawn().map(|_| true)
    };
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    let status = std::process::Command::new("xdg-open")
        .arg(if reveal {
            target.parent().ok_or("无法定位目录")?
        } else {
            target
        })
        .status();
    #[cfg(not(target_os = "windows"))]
    let status = status.map(|result| result.success());
    if status.unwrap_or(false) {
        Ok(())
    } else {
        Err("无法打开系统文件管理器".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "macos")]
    #[test]
    fn system_open_accepts_regular_html_files() {
        assert!(matches!(serde_json::from_str::<Operation>(r#""open_document""#), Ok(Operation::OpenDocument)));
        use std::os::unix::fs::PermissionsExt;
        let directory = tempfile::tempdir().unwrap();
        for name in ["网页 #1.HTML", "demo.htm", "demo.html.command"] {
            let file = directory.path().join(name);
            std::fs::write(&file, "<html></html>").unwrap();
            assert_eq!(document_allowed(&file), matches!(name, "网页 #1.HTML" | "demo.htm"));
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
            assert!(!document_allowed(&file));
        }
        let folder = directory.path().join("folder.html");
        std::fs::create_dir(&folder).unwrap();
        assert!(!document_allowed(&folder));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn only_regular_non_executable_documents_can_open() {
        use std::os::unix::fs::PermissionsExt;
        let directory = tempfile::tempdir().unwrap();
        let file = directory.path().join("report.MD");
        std::fs::write(&file, "hello").unwrap();
        assert!(document_allowed(&file));
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(!document_allowed(&file));
        let script = directory.path().join("run.command");
        std::fs::write(&script, "hello").unwrap();
        assert!(!document_allowed(&script));
    }

    #[test]
    fn workspace_paths_are_relative_and_confined() {
        let root = std::env::temp_dir().join(format!("blockcell-folder-{}", std::process::id()));
        std::fs::create_dir_all(root.join("子目录 test")).unwrap();
        let root = root.canonicalize().unwrap();
        let config = serde_json::json!({"agents":{"defaults":{"workspace":"~/子目录 test"}, "list":[{"id":"ops"}, {"id":"../outside"}]}});
        let roots = configured_roots(&root, &config);
        assert_eq!(roots["default"], root.join("子目录 test"));
        assert_eq!(roots["ops"], root.join(".blockcell/agents/ops/workspace"));
        assert!(!roots["../outside"].to_string_lossy().contains(".."));
        assert_eq!(resolve(&root, ".").unwrap(), root);
        assert_eq!(
            resolve(&root, "子目录 test").unwrap(),
            root.join("子目录 test")
        );
        for path in ["", "..", "../other", "/", "a\\b", "missing", "file\nname"] {
            assert!(resolve(&root, path).is_err());
        }
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(root.parent().unwrap(), root.join("outside")).unwrap();
            assert!(resolve(&root, "outside").is_err());
        }
        std::fs::remove_dir_all(root).unwrap();
    }
}
