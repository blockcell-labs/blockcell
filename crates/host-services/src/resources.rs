//! Default local resource readers and hook process backend selected by the host.
use async_trait::async_trait;
use blockcell_core::{
    path_policy::PathPolicy, tool_policy::ToolPolicy, types::ChatMessage, Config, Paths,
};
use blockcell_runtime_api::host_resources::{
    HookExecutorOps, HookResult, HostResourcesOps, PromptDocument,
};
use regex::Regex;
use std::{
    path::Path,
    sync::{Arc, LazyLock},
};
use tracing::{info, warn};

pub struct LocalHostResources {
    paths: Paths,
    config: Config,
}
impl LocalHostResources {
    pub fn new(paths: Paths, config: Config) -> Self {
        Self { paths, config }
    }
}
#[async_trait]
impl HostResourcesOps for LocalHostResources {
    fn path_policy(&self) -> PathPolicy {
        load_path_policy(&self.config, &self.paths)
    }
    fn tool_policy(&self) -> ToolPolicy {
        ToolPolicy::load(&self.paths.base.join("tool_policy.yaml"))
    }
    fn prompt_document(&self, document: PromptDocument) -> std::io::Result<Option<String>> {
        let path = match document {
            PromptDocument::Agents => self.paths.agents_md(),
            PromptDocument::Soul => self.paths.soul_md(),
        };
        match std::fs::read_to_string(path) {
            Ok(text) => Ok(Some(text)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }
    fn media_bytes(&self, path: &Path) -> std::io::Result<Vec<u8>> {
        use std::io::{Error, ErrorKind, Read};
        if path.is_absolute() {
            return std::fs::read(path);
        }
        let root = self.paths.workspace().canonicalize()?;
        let target = root.join(path).canonicalize()?;
        if !target.starts_with(root) || !target.is_file() {
            return Err(Error::new(
                ErrorKind::PermissionDenied,
                "invalid workspace media",
            ));
        }
        const LIMIT: u64 = 10 * 1024 * 1024;
        let mut bytes = Vec::new();
        std::fs::File::open(target)?
            .take(LIMIT + 1)
            .read_to_end(&mut bytes)?;
        if bytes.len() as u64 > LIMIT {
            return Err(Error::new(ErrorKind::InvalidData, "media too large"));
        }
        Ok(bytes)
    }
    async fn select_image(&self, history: &[ChatMessage]) -> Option<String> {
        pick_image_path(&self.paths, history).await
    }
}
#[cfg(test)]
#[test]
fn media_reads_are_relative_to_the_selected_agent() {
    let temp = tempfile::tempdir().unwrap();
    let paths = Paths::with_base(temp.path().to_path_buf()).for_agent("support");
    let workspace = paths.workspace();
    std::fs::create_dir_all(workspace.join("media")).unwrap();
    std::fs::write(workspace.join("media/probe.png"), b"fixture").unwrap();
    std::fs::write(paths.base.join("outside.png"), b"outside").unwrap();
    let resources = LocalHostResources::new(paths, Config::default());
    assert_eq!(
        resources.media_bytes(Path::new("media/probe.png")).unwrap(),
        b"fixture"
    );
    assert!(resources.media_bytes(Path::new("../outside.png")).is_err());
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink("../outside.png", workspace.join("link.png")).unwrap();
        assert!(resources.media_bytes(Path::new("link.png")).is_err());
    }
}

fn chat_message_text(msg: &ChatMessage) -> String {
    match &msg.content {
        serde_json::Value::String(text) => text.clone(),
        serde_json::Value::Array(parts) => parts
            .iter()
            .filter_map(|p| p.get("text").and_then(|v| v.as_str()))
            .collect::<Vec<_>>()
            .join(" "),
        _ => String::new(),
    }
}
static IMAGE_ABS_PATH_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(/[^\s`"']+\.(?i:jpg|jpeg|png|gif|webp|bmp))"#)
        .expect("image abs path regex is valid")
});
static IMAGE_NAME_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"([A-Za-z0-9._-]+\.(?i:jpg|jpeg|png|gif|webp|bmp))"#)
        .expect("image name regex is valid")
});

async fn pick_image_path(paths: &Paths, history: &[ChatMessage]) -> Option<String> {
    let re_abs = &*IMAGE_ABS_PATH_RE;
    let re_name = &*IMAGE_NAME_RE;

    let media_dir = paths.media_dir();

    for msg in history.iter().rev() {
        let text = chat_message_text(msg);

        for cap in re_abs.captures_iter(&text) {
            let p = cap.get(1)?.as_str().to_string();
            if tokio::fs::metadata(&p).await.is_ok() {
                // 使用异步 canonicalize 避免阻塞 tokio runtime
                let cp = tokio::fs::canonicalize(&p).await.ok()?;
                let md = tokio::fs::canonicalize(&media_dir).await.ok()?;
                if cp.starts_with(md) {
                    return Some(p);
                }
            }
        }

        for cap in re_name.captures_iter(&text) {
            let file_name = cap.get(1)?.as_str();
            let p = media_dir.join(file_name);
            if tokio::fs::metadata(&p).await.is_ok() {
                return Some(p.display().to_string());
            }
        }
    }

    let mut rd = tokio::fs::read_dir(&media_dir).await.ok()?;
    while let Ok(Some(entry)) = rd.next_entry().await {
        let p = entry.path();
        if !p.is_file() {
            continue;
        }
        let ext = p
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_lowercase();
        if matches!(
            ext.as_str(),
            "jpg" | "jpeg" | "png" | "gif" | "webp" | "bmp"
        ) {
            return Some(p.display().to_string());
        }
    }

    None
}

fn load_path_policy(config: &Config, paths: &Paths) -> PathPolicy {
    use blockcell_core::path_policy::{default_policy_template, expand_tilde};

    let pa = &config.security.path_access;
    if !pa.enabled {
        return PathPolicy::safe_default();
    }

    // Resolve the configured policy-file path (supports ~/ expansion)
    let policy_path = if pa.policy_file.trim().is_empty() {
        paths.path_access_file()
    } else {
        expand_tilde(pa.policy_file.trim())
    };

    // Bootstrap: if the file doesn't exist, write the starter template
    if !policy_path.exists() {
        if let Some(parent) = policy_path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Err(e) = std::fs::write(&policy_path, default_policy_template()) {
            warn!(path = %policy_path.display(), error = %e, "Failed to write default path_access.json5 template");
        } else {
            info!(path = %policy_path.display(), "Wrote default path_access.json5 template");
        }
    }

    PathPolicy::load(&policy_path)
}

pub struct LocalHookExecutor;
#[async_trait]
impl HookExecutorOps for LocalHookExecutor {
    async fn execute(&self, command: &str, cwd: &str, timeout_secs: f64) -> HookResult {
        let mut process = if cfg!(windows) {
            let mut cmd = tokio::process::Command::new("cmd");
            cmd.arg("/C").arg(command);
            cmd
        } else {
            let mut cmd = tokio::process::Command::new("sh");
            cmd.arg("-c").arg(command);
            cmd
        };
        process.kill_on_drop(true);
        if !cwd.trim().is_empty() {
            process.current_dir(cwd);
        }
        let timeout = std::time::Duration::from_secs_f64(timeout_secs.max(0.001));
        match tokio::time::timeout(timeout, process.output()).await {
            Ok(Ok(output)) => {
                let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
                let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
                let success = output.status.success();
                HookResult {
                    success,
                    output: stdout,
                    error: (!success).then_some(stderr).filter(|v| !v.is_empty()),
                }
            }
            Ok(Err(error)) => HookResult {
                success: false,
                output: String::new(),
                error: Some(format!("Hook exec failed: {}", error)),
            },
            Err(_) => HookResult {
                success: false,
                output: String::new(),
                error: Some(format!("Hook timed out after {:.3}s", timeout_secs)),
            },
        }
    }
}

pub fn load_hook_manager(config_file: &Path) -> blockcell_agent::hooks::HookManager {
    let hooks = if !config_file.exists() {
        Vec::new()
    } else {
        match std::fs::read_to_string(config_file) {
            Ok(content) => {
                match serde_yaml::from_str::<blockcell_agent::hooks::HooksFileConfig>(&content) {
                    Ok(config) => {
                        info!(hooks = config.hooks.len(), "Loaded hook configuration");
                        config.hooks
                    }
                    Err(error) => {
                        warn!(path=%config_file.display(), %error, "Failed to parse hook configuration");
                        Vec::new()
                    }
                }
            }
            Err(error) => {
                warn!(path=%config_file.display(), %error, "Failed to read hook configuration");
                Vec::new()
            }
        }
    };
    blockcell_agent::hooks::HookManager::with_executor(hooks, Arc::new(LocalHookExecutor))
}

pub fn hook_manager(paths: &Paths) -> blockcell_agent::hooks::HookManager {
    load_hook_manager(&paths.base.join("hooks.yaml"))
}
