use std::fs;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::thread::sleep;
use std::time::{Duration, Instant};

#[derive(Default)]
pub struct GatewayManager {
    pub config_dir: Option<PathBuf>,
    handle: Option<GatewayHandle>,
    closed: bool,
}

impl GatewayManager {
    #[cfg(any(windows, target_os = "macos"))]
    pub fn plugin_workspace(&self, agent: &str) -> Result<PathBuf, String> {
        self.handle.as_ref().and_then(|handle| handle.workspaces.get(agent)).cloned()
            .ok_or_else(|| "本地工作区尚未就绪，请稍后重试".into())
    }

    #[cfg(any(windows, target_os = "macos"))]
    pub fn plugin_endpoint(&mut self, agent: &str) -> Result<(u16, String, String), String> {
        self.workspace(agent)?;
        let handle = self.handle.as_ref().ok_or("本地网关未连接")?;
        Ok((handle.port, handle.token.clone().filter(|value| !value.is_empty()).ok_or("本地网关尚未就绪")?, handle.mcp_key.clone()))
    }

    pub fn reminder_inboxes(&self) -> Vec<PathBuf> {
        let Some(handle) = &self.handle else {
            return Vec::new();
        };
        let Some(home) = dirs::home_dir() else {
            return Vec::new();
        };
        let base = home.join(".blockcell");
        let mut inboxes = vec![base.join("cron/inbox.json")];
        for (agent, workspace) in &handle.workspaces {
            if agent != "default" && workspace.starts_with(base.join("agents")) {
                if let Some(root) = workspace.parent() {
                    inboxes.push(root.join("cron/inbox.json"));
                }
            }
        }
        inboxes
    }

    #[cfg(any(windows, target_os = "macos"))]
    pub fn grant_project(&mut self, grant: serde_json::Value) -> Result<(), String> {
        let pipe = self
            .handle
            .as_mut()
            .and_then(|handle| handle.child.as_mut())
            .and_then(|child| child.stdin.as_mut())
            .ok_or("本地网关未连接")?;
        writeln!(pipe, "{grant}").map_err(|_| "项目授权失败，请重新连接本地网关".into())
    }

    pub fn workspace(&mut self, agent: &str) -> Result<PathBuf, String> {
        let handle = self.handle.as_mut().ok_or("本地网关未连接")?;
        if !handle.running()? {
            return Err("本地网关已退出".into());
        }
        handle
            .workspaces
            .get(agent)
            .cloned()
            .ok_or_else(|| "未找到该智能体的本地工作区，请检查配置并重启桌面端".into())
    }

    pub fn ensure(&mut self, progress: impl Fn(&'static str)) -> Result<serde_json::Value, String> {
        if self.closed {
            return Err("桌面端正在退出".into());
        }
        if let Some(handle) = self.handle.as_mut() {
            if handle.running()? {
                progress("health");
                if !health_ok(handle.port) {
                    return Err("网关进程仍在运行，但暂时没有响应，请稍后重试".into());
                }
                return Ok(handle.connection());
            }
            self.handle.take();
        }
        progress("spawn");
        let handle = GatewayHandle::spawn(progress, self.config_dir.as_deref())?;
        let connection = handle.connection();
        self.handle = Some(handle);
        Ok(connection)
    }

    pub fn restart(&mut self) -> Result<(), String> {
        self.handle.take();
        self.ensure(|_| ()).map(|_| ())
    }

    pub fn shutdown(&mut self) {
        self.closed = true;
        self.handle.take();
    }
}

pub struct GatewayHandle {
    workspaces: std::collections::HashMap<String, PathBuf>,
    child: Option<Child>,
    port: u16,
    token: Option<String>,
    mcp_key: String,
}

impl GatewayHandle {
    fn spawn(progress: impl Fn(&'static str), config_dir: Option<&std::path::Path>) -> Result<Self, String> {
        let port = free_port().map_err(|e| format!("找不到可用端口: {e}"))?;
        #[cfg(not(windows))]
        let binary = resolve_binary()?;
        #[cfg(windows)]
        let binary = std::env::current_exe().map_err(|error| format!("无法定位桌面程序: {error}"))?;
        let mut command = Command::new(&binary);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            command
                .creation_flags(CREATE_NO_WINDOW)
                .arg(crate::launch::GATEWAY_FLAG)
                .arg(port.to_string());
        }
        command.env_remove("BLOCKCELL_DESKTOP_CONFIG_DIR");
        if let Some(directory) = config_dir {
            command.env("BLOCKCELL_DESKTOP_CONFIG_DIR", directory);
        }
        #[cfg(not(windows))]
        command.args(crate::launch::gateway_args(port));
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        let mut child = command
            .spawn()
            .map_err(|e| format!("启动 {} 失败: {e}", binary.display()))?;

        let stderr = child.stderr.take().ok_or("无法读取网关启动信息")?;
        let mut handle = Self {
            workspaces: Default::default(),
            child: Some(child),
            port,
            token: None,
            mcp_key: uuid::Uuid::new_v4().to_string(),
        };
        let pipe = handle
            .child
            .as_mut()
            .and_then(|child| child.stdin.as_mut())
            .ok_or("网关输入不可用")?;
        writeln!(pipe, "{}", handle.mcp_key).map_err(|_| "无法初始化本地 MCP 管理通道")?;
        let (sender, reason) = std::sync::mpsc::channel();
        std::thread::Builder::new()
            .name("gateway-stderr".into())
            .spawn(move || {
                let _ = sender.send(forward_stderr(stderr, std::io::stderr()));
            })
            .map_err(|error| format!("无法读取网关启动信息: {error}"))?;
        progress("health");
        if let Err(message) = handle.wait_healthy(Duration::from_secs(12)) {
            if let Ok(Some(cause)) = reason.recv_timeout(Duration::from_millis(100)) {
                return Err(format!("{cause}：{message}"));
            }
            return Err(message);
        }
        handle.workspaces = crate::workspace_files::local_roots().unwrap_or_default();
        handle.token = Some(
            read_api_token()
                .ok_or("无法读取网关令牌，请检查 gateway.apiToken 或 BLOCKCELL_API_TOKEN")?,
        );
        Ok(handle)
    }

    /// 探活：连不上就重试，超时则杀掉进程并报错（不静默失败）。
    fn wait_healthy(&mut self, timeout: Duration) -> Result<(), String> {
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            if let Some(status) = self
                .child
                .as_mut()
                .and_then(|c| c.try_wait().ok().flatten())
            {
                return Err(format!("网关进程提前退出（{status}）"));
            }
            if health_ok(self.port) {
                return Ok(());
            }
            sleep(Duration::from_millis(250));
        }
        Err(format!(
            "网关在 {:?} 内没有就绪：{}",
            timeout,
            self.health_hint()
        ))
    }

    fn health_hint(&self) -> String {
        match self.child.as_ref() {
            Some(_) => format!("127.0.0.1:{} /v1/health 无响应", self.port),
            None => "进程未启动".to_string(),
        }
    }

    pub fn api_base(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    pub fn ws_url(&self) -> String {
        format!("ws://127.0.0.1:{}/v1/ws", self.port)
    }

    fn running(&mut self) -> Result<bool, String> {
        let Some(child) = self.child.as_mut() else {
            return Ok(false);
        };
        child
            .try_wait()
            .map(|status| status.is_none())
            .map_err(|error| error.to_string())
    }

    fn connection(&self) -> serde_json::Value {
        serde_json::json!({
            "apiBase": self.api_base(),
            "wsUrl": self.ws_url(),
            "token": self.token.clone().unwrap_or_default(),
            "mcpKey": self.mcp_key,
            "version": env!("CARGO_PKG_VERSION"),
            "platform": std::env::consts::OS,
        })
    }
}

impl Drop for GatewayHandle {
    fn drop(&mut self) {
        let Some(mut child) = self.child.take() else {
            return;
        };
        if let Ok(Some(_)) = child.try_wait() {
            return;
        }
        #[cfg(target_os = "macos")]
        if Command::new("/bin/kill")
            .arg("-INT")
            .arg(child.id().to_string())
            .status()
            .is_ok_and(|status| status.success())
        {
            let deadline = Instant::now() + Duration::from_secs(4);
            while Instant::now() < deadline {
                if let Ok(Some(_)) = child.try_wait() {
                    return;
                }
                sleep(Duration::from_millis(50));
            }
        }
        let _ = child.kill();
        let _ = child.wait();
    }
}

fn forward_stderr(mut input: impl Read, mut output: impl Write) -> Option<&'static str> {
    let mut buffer = [0; 4096];
    let mut tail = Vec::new();
    loop {
        match input.read(&mut buffer) {
            Ok(0) => break,
            Ok(count) => {
                let _ = output.write_all(&buffer[..count]);
                tail.extend_from_slice(&buffer[..count]);
                tail.drain(..tail.len().saturating_sub(8192));
            }
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }
    let text = String::from_utf8_lossy(&tail).to_ascii_lowercase();
    if text.contains("failed to load config") || text.contains("failed to parse config") {
        Some("网关配置读取失败")
    } else if text.contains("providerpool: no usable entries") {
        Some("没有可用的模型供应商")
    } else if text.contains("address already in use") || text.contains("端口已被占用") {
        Some("网关端口已被占用")
    } else {
        None
    }
}

fn free_port() -> std::io::Result<u16> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let port = listener.local_addr()?.port();
    drop(listener);
    Ok(port)
}

/// sidecar 位置：环境变量优先（便于开发时指向 target/release），
/// 其次是打包后的 externalBin（binaries/blockcell-<triple>），最后是 PATH。
#[cfg(not(windows))]
fn resolve_binary() -> Result<PathBuf, String> {
    if let Some(path) = std::env::var_os("BLOCKCELL_BIN") {
        let path = PathBuf::from(path);
        if path.exists() {
            return Ok(path);
        }
        return Err(format!(
            "BLOCKCELL_BIN 指向的文件不存在: {}",
            path.display()
        ));
    }

    let suffix = std::env::consts::EXE_SUFFIX;
    let installed = format!("blockcell{suffix}");
    let development = format!("blockcell-{}{suffix}", target_triple());
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join(&installed));
            candidates.push(dir.join(&development));
        }
    }
    candidates.push(PathBuf::from("binaries").join(installed));
    candidates.push(PathBuf::from("binaries").join(development));
    for candidate in candidates {
        if candidate.exists() {
            return Ok(candidate);
        }
    }
    Err(
        "找不到 blockcell sidecar：设置 BLOCKCELL_BIN，或先跑 scripts/prepare-sidecar.sh"
            .to_string(),
    )
}

#[cfg(not(windows))]
fn target_triple() -> &'static str {
    if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        "aarch64-apple-darwin"
    } else if cfg!(all(target_os = "macos", target_arch = "x86_64")) {
        "x86_64-apple-darwin"
    } else {
        "x86_64-unknown-linux-gnu"
    }
}

/// 最小 HTTP 探活：只发一次 GET，读状态行。避免为一个健康检查引入 HTTP 客户端依赖。
fn health_ok(port: u16) -> bool {
    let addr = std::net::SocketAddr::from(([127, 0, 0, 1], port));
    let Ok(mut stream) = TcpStream::connect_timeout(&addr, Duration::from_millis(600)) else {
        return false;
    };
    let _ = stream.set_read_timeout(Some(Duration::from_millis(600)));
    let _ = stream.set_write_timeout(Some(Duration::from_millis(600)));
    let request = format!("GET /v1/health HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n");
    if stream.write_all(request.as_bytes()).is_err() {
        return false;
    }
    let mut status = [0; 12];
    stream.read_exact(&mut status).is_ok() && matches!(&status, b"HTTP/1.1 200" | b"HTTP/1.0 200")
}

fn read_api_token() -> Option<String> {
    let root = dirs::home_dir()?.join(".blockcell");
    let text = fs::read_to_string(root.join("config.json5")).ok()?;
    let config: serde_json::Value = json5::from_str(&text).ok()?;
    let env = fs::read_to_string(root.join(".env")).unwrap_or_default();
    let lookup = |name: &str| {
        env.lines()
            .rev()
            .find_map(|line| {
                let line = line.trim();
                let (key, value) = line
                    .strip_prefix("export ")
                    .unwrap_or(line)
                    .split_once('=')?;
                let value = value.trim();
                let value = value
                    .strip_prefix('"')
                    .and_then(|inner| inner.strip_suffix('"'))
                    .or_else(|| {
                        value
                            .strip_prefix('\'')
                            .and_then(|inner| inner.strip_suffix('\''))
                    })
                    .unwrap_or(value);
                (key.trim() == name && !value.is_empty()).then(|| value.to_owned())
            })
            .or_else(|| std::env::var(name).ok())
            .filter(|value| !value.trim().is_empty())
    };
    let token = config["gateway"]["apiToken"].as_str().unwrap_or_default();
    if let Some(expr) = token
        .strip_prefix("${")
        .and_then(|rest| rest.strip_suffix('}'))
    {
        let (key, fallback) = expr.split_once(":-").unwrap_or((expr, ""));
        return lookup(key.trim())
            .or_else(|| (!fallback.is_empty()).then(|| fallback.to_owned()))
            .or_else(|| lookup("BLOCKCELL_API_TOKEN"));
    }
    if token.trim().is_empty() {
        lookup("BLOCKCELL_API_TOKEN")
    } else {
        Some(token.to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shutdown_prevents_late_start() {
        let mut manager = GatewayManager::default();
        manager.shutdown();
        assert_eq!(manager.ensure(|_| {}).unwrap_err(), "桌面端正在退出");
    }

    #[test]
    fn startup_errors_only_expose_categories() {
        let input = b"Error: Failed to load config: token=private";
        let mut output = Vec::new();
        assert_eq!(
            forward_stderr(&input[..], &mut output),
            Some("网关配置读取失败")
        );
        assert_eq!(output, input);
        assert_eq!(
            forward_stderr(&b"Address already in use"[..], Vec::new()),
            Some("网关端口已被占用")
        );
        assert_eq!(
            forward_stderr(
                &b"Error: ProviderPool: no usable entries could be built from config"[..],
                Vec::new()
            ),
            Some("没有可用的模型供应商")
        );
        assert_eq!(forward_stderr(&b"other"[..], Vec::new()), None);
    }

    #[cfg(not(windows))]
    #[test]
    #[ignore = "requires an isolated HOME and BLOCKCELL_BIN; run tests/test_desktop_sidecar.py"]
    fn sidecar_lifecycle() {
        let expected = std::env::var("BLOCKCELL_TEST_EXPECTED_TOKEN").unwrap();
        let mut manager = GatewayManager::default();
        let stages = std::cell::RefCell::new(Vec::new());
        let payload = manager
            .ensure(|stage| stages.borrow_mut().push(stage))
            .unwrap();
        assert_eq!(stages.take(), ["spawn", "health"]);
        let reused = manager
            .ensure(|stage| stages.borrow_mut().push(stage))
            .unwrap();
        assert_eq!(stages.take(), ["health"]);
        assert_eq!(reused["wsUrl"], payload["wsUrl"]);
        let handle = manager.handle.as_mut().unwrap();
        let port = handle.port;
        assert!(health_ok(port));
        assert_eq!(payload["apiBase"], handle.api_base());
        assert_eq!(payload["wsUrl"], handle.ws_url());
        let token = payload["token"].as_str().unwrap();
        if expected.is_empty() {
            assert!(token.starts_with("bc_") && token.len() == 64);
        } else {
            assert!(token == expected, "sidecar token mismatch");
        }
        let mut connection = TcpStream::connect(("127.0.0.1", port)).unwrap();
        connection
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        write!(connection, "GET /v1/config HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer {token}\r\nConnection: close\r\n\r\n").unwrap();
        let mut status = [0; 12];
        connection.read_exact(&mut status).unwrap();
        assert_eq!(&status, b"HTTP/1.1 200");
        drop(connection);
        let body = serde_json::json!({"key":payload["mcpKey"],"action":"list"}).to_string();
        let mut probe = TcpStream::connect(("127.0.0.1", port)).unwrap();
        probe
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        write!(probe, "POST /v1/desktop/mcp HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer {token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
        let mut response = String::new();
        probe.read_to_string(&mut response).unwrap();
        let directory: serde_json::Value =
            serde_json::from_str(response.split_once("\r\n\r\n").unwrap().1).unwrap();
        if std::env::var_os("BLOCKCELL_TEST_SLOW_MCP").is_some() {
            assert_eq!(directory["invalid"], serde_json::json!(["mcp.d/invalid.json"]));
            assert_eq!(directory["servers"][0]["name"], "slow");
            assert_eq!(directory["servers"][0]["state"], "connecting");
        } else {
            assert_eq!(directory["servers"], serde_json::json!([]));
        }
        assert!(directory["agents"].is_array());
        let child = handle.child.as_mut().unwrap();
        let pid = child.id();
        child.kill().unwrap();
        child.wait().unwrap();
        assert!(!health_ok(port));
        let recovered = manager.ensure(|_| {}).unwrap();
        assert!(recovered["mcpKey"] != payload["mcpKey"]);
        let replacement = manager.handle.as_ref().unwrap();
        assert_ne!(replacement.child.as_ref().unwrap().id(), pid);
        let new_port = replacement.port;
        assert_eq!(recovered["wsUrl"], replacement.ws_url());
        assert!(health_ok(new_port));
        manager.shutdown();
        assert!(!health_ok(new_port));
        assert!(manager.ensure(|_| {}).is_err());
    }
}
