use std::collections::{HashMap, HashSet};
use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Child, ChildStdin, ChildStdout, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use blockcell_core::Error;
use blockcell_tool_api::mcp::McpToolTarget;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::oneshot;
use tokio::time::timeout;
use tracing::{debug, warn};

mod http;

const MAX_FRAME: usize = 8 * 1024 * 1024;
const MAX_PAGES: usize = 128;
const MAX_CATALOG_BYTES: usize = 32 * 1024 * 1024;
const MAX_TOOLS: usize = 16_384;

#[derive(Debug, Serialize)]
struct JsonRpcRequest {
    jsonrpc: &'static str,
    id: u64,
    method: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    params: Option<Value>,
}

#[derive(Debug, Deserialize)]
struct JsonRpcResponse {
    jsonrpc: String,
    id: Option<u64>,
    result: Option<Value>,
    error: Option<JsonRpcError>,
}

#[derive(Debug, Deserialize)]
struct JsonRpcError {
    code: i64,
}

// ─── MCP tool schema types ────────────────────────────────────────────────────

#[derive(Debug, Clone, Deserialize)]
pub struct McpTool {
    #[serde(default)]
    pub annotations: Value,
    pub name: String,
    pub description: Option<String>,
    #[serde(rename = "inputSchema")]
    pub input_schema: Value,
}

// ─── MCP Client ───────────────────────────────────────────────────────────────

type PendingMap = Arc<Mutex<HashMap<u64, oneshot::Sender<std::result::Result<Value, String>>>>>;

const READER_SHUTDOWN_TIMEOUT: Duration = Duration::from_millis(250);

fn reap_child(child: &Mutex<Child>, server_name: &str) {
    let mut child = child.lock().unwrap_or_else(|error| {
        warn!(server = %server_name, "MCP: recovering poisoned child lock for cleanup");
        error.into_inner()
    });
    if let Err(error) = child.kill() {
        debug!(server = %server_name, %error, "MCP: child kill failed or child already exited");
    }
    if let Err(error) = child.wait() {
        warn!(server = %server_name, %error, "MCP: child wait failed; child reaping unconfirmed");
    }
}

struct StartupChild<'a> {
    child: Arc<Mutex<Child>>,
    server_name: &'a str,
    armed: bool,
}

impl Drop for StartupChild<'_> {
    fn drop(&mut self) {
        if self.armed {
            reap_child(&self.child, self.server_name);
        }
    }
}

struct ReaderOwner {
    handle: JoinHandle<()>,
    exited: Mutex<mpsc::Receiver<()>>,
}

impl ReaderOwner {
    fn finish(self, server_name: &str) {
        let deadline = Instant::now() + READER_SHUTDOWN_TIMEOUT;
        let exited = self
            .exited
            .into_inner()
            .unwrap_or_else(|error| error.into_inner());
        let receipt = exited.recv_timeout(deadline.saturating_duration_since(Instant::now()));
        while !self.handle.is_finished() {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                warn!(
                    server = %server_name,
                    receipt = ?receipt,
                    timeout_ms = READER_SHUTDOWN_TIMEOUT.as_millis(),
                    "MCP: reader unreclaimed; detaching after shutdown timeout; inherited stdout may remain open"
                );
                return;
            }
            std::thread::sleep(remaining.min(Duration::from_millis(1)));
        }
        if self.handle.join().is_err() {
            warn!(server = %server_name, "MCP: reader joined after panic");
        } else {
            debug!(server = %server_name, receipt = ?receipt, "MCP: reader exited and joined");
        }
    }
}

struct PendingRequest<'a> {
    pending: &'a PendingMap,
    id: u64,
}

impl Drop for PendingRequest<'_> {
    fn drop(&mut self) {
        self.pending
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .remove(&self.id);
    }
}

struct WriteGuard<'a> {
    client: &'a McpClient,
    completed: bool,
}

impl Drop for WriteGuard<'_> {
    fn drop(&mut self) {
        if !self.completed {
            self.client.closed.store(true, Ordering::Release);
            if let Transport::Stdio { child, .. } = &self.client.transport {
                reap_child(child, &self.client.server_name);
            }
        }
    }
}

enum Transport {
    Stdio {
        stdin: Arc<tokio::sync::Mutex<ChildStdin>>,
        child: Arc<Mutex<Child>>,
        reader: Option<ReaderOwner>,
    },
    Http(Box<http::HttpTransport>),
}

pub struct McpClient {
    server_name: String,
    transport: Transport,
    closed: Arc<AtomicBool>,
    next_id: AtomicU64,
    pending: PendingMap,
    tools: Arc<Mutex<Vec<McpTool>>>,
    call_timeout: Duration,
}

impl McpClient {
    pub async fn connect(
        server_name: &str,
        config: &blockcell_core::mcp_config::McpServerConfig,
    ) -> blockcell_core::Result<Self> {
        config.endpoint.validate(
            &config.command,
            !config.args.is_empty() || !config.env.is_empty() || config.cwd.is_some(),
        )?;
        let startup = Duration::from_secs(config.startup_timeout_secs.clamp(1, 86400));
        let call_timeout = Duration::from_secs(config.call_timeout_secs.clamp(1, 86400));
        let Some(address) = &config.endpoint.url else {
            return Self::start(
                server_name,
                &config.command,
                &config.args,
                &config.env,
                config.cwd.as_deref(),
                startup,
                call_timeout,
            )
            .await;
        };
        if !blockcell_core::mcp_config::valid_mcp_server_name(server_name) {
            return Err(Error::Config("Invalid MCP server name".into()));
        }
        let client = Self {
            server_name: server_name.into(),
            transport: Transport::Http(Box::new(http::HttpTransport::new(
                address,
                &config.endpoint.headers,
            )?)),
            closed: Default::default(),
            next_id: AtomicU64::new(1),
            pending: Default::default(),
            tools: Default::default(),
            call_timeout,
        };
        client.handshake(startup).await
    }

    /// Launch an MCP server child process and perform the MCP initialization handshake.
    pub async fn start(
        server_name: &str,
        command: &str,
        args: &[String],
        env: &HashMap<String, String>,
        cwd: Option<&str>,
        startup_timeout: Duration,
        call_timeout: Duration,
    ) -> blockcell_core::Result<Self> {
        if !blockcell_core::mcp_config::valid_mcp_server_name(server_name) {
            return Err(Error::Config("Invalid MCP server name".into()));
        }
        let mut cmd = blockcell_core::background::command(command);
        cmd.args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());

        for (k, v) in env {
            cmd.env(k, v);
        }
        if let Some(dir) = cwd {
            cmd.current_dir(dir);
        }

        let child = cmd.spawn().map_err(|e| {
            blockcell_core::Error::Tool(format!(
                "MCP[{}]: failed to spawn: {}",
                server_name,
                e.kind()
            ))
        })?;

        let mut startup_child = StartupChild {
            child: Arc::new(Mutex::new(child)),
            server_name,
            armed: true,
        };
        let (stdin, stdout) = {
            let mut child = startup_child
                .child
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            let stdin = child.stdin.take().ok_or_else(|| {
                blockcell_core::Error::Tool(format!("MCP[{}]: no stdin", server_name))
            })?;
            let stdout = child.stdout.take().ok_or_else(|| {
                blockcell_core::Error::Tool(format!("MCP[{}]: no stdout", server_name))
            })?;
            (stdin, stdout)
        };

        let pending: PendingMap = Arc::new(Mutex::new(HashMap::new()));
        let pending_clone = pending.clone();
        let closed = Arc::new(AtomicBool::new(false));
        let reader_closed = closed.clone();
        let reader_child = startup_child.child.clone();
        let server_name_owned = server_name.to_string();
        let (exit_tx, exit_rx) = mpsc::channel();
        let reader = std::thread::Builder::new()
            .name(format!("mcp-reader-{}", server_name))
            .spawn(move || {
                Self::reader_thread(stdout, pending_clone, &server_name_owned, reader_closed);
                reap_child(&reader_child, &server_name_owned);
                let _ = exit_tx.send(());
            })
            .map_err(|e| {
                blockcell_core::Error::Tool(format!(
                    "MCP[{}]: failed to spawn reader thread: {}",
                    server_name, e
                ))
            })?;

        let client = Self {
            server_name: server_name.to_string(),
            transport: Transport::Stdio {
                stdin: Arc::new(tokio::sync::Mutex::new(stdin)),
                child: startup_child.child.clone(),
                reader: Some(ReaderOwner {
                    handle: reader,
                    exited: Mutex::new(exit_rx),
                }),
            },
            closed,
            next_id: AtomicU64::new(1),
            pending,
            tools: Arc::new(Mutex::new(Vec::new())),
            call_timeout,
        };
        startup_child.armed = false;
        client.handshake(startup_timeout).await
    }

    async fn handshake(self, startup_timeout: Duration) -> blockcell_core::Result<Self> {
        timeout(startup_timeout, async {
            self.initialize().await?;
            self.refresh_tools().await?;
            Ok::<(), blockcell_core::Error>(())
        })
        .await
        .map_err(|_| {
            blockcell_core::Error::Tool(format!(
                "MCP[{}]: startup timed out after {}s",
                self.server_name,
                startup_timeout.as_secs()
            ))
        })??;

        Ok(self)
    }

    pub(super) fn is_connected(&self) -> bool {
        !self.closed.load(Ordering::Acquire)
            && match &self.transport {
                Transport::Http(http) => http.is_connected(),
                Transport::Stdio { child, .. } => child
                    .lock()
                    .unwrap_or_else(|error| error.into_inner())
                    .try_wait()
                    .is_ok_and(|status| status.is_none()),
            }
    }

    pub(super) fn has_schema(&self, name: &str, schema: &Value) -> bool {
        self.tools.lock().is_ok_and(|tools| {
            tools
                .iter()
                .any(|tool| tool.name == name && tool.input_schema == *schema)
        })
    }

    async fn write_line(&self, mut line: String) -> blockcell_core::Result<()> {
        let Transport::Stdio { stdin, .. } = &self.transport else {
            return Err(Error::Tool("Expected stdio transport".into()));
        };
        let mut stdin = stdin.clone().lock_owned().await;
        if self.closed.load(Ordering::Acquire) {
            return Err(Error::Tool(format!(
                "MCP[{}]: server closed",
                self.server_name
            )));
        }
        let mut guard = WriteGuard {
            client: self,
            completed: false,
        };
        line.push('\n');
        blockcell_core::blocking::spawn_blocking(move || {
            stdin.write_all(line.as_bytes())?;
            stdin.flush()
        })
        .await
        .map_err(|_| Error::Tool(format!("MCP[{}]: write task failed", self.server_name)))?
        .map_err(|_| {
            Error::Tool(format!(
                "MCP[{}]: server closed during write",
                self.server_name
            ))
        })?;
        guard.completed = true;
        Ok(())
    }

    async fn call(&self, method: &str, params: Option<Value>) -> blockcell_core::Result<Value> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let line = serde_json::to_string(&JsonRpcRequest {
            jsonrpc: "2.0",
            id,
            method: method.to_string(),
            params,
        })?;
        if line.len() >= MAX_FRAME {
            return Err(Error::Validation("MCP request exceeds frame limit".into()));
        }
        if let Transport::Http(http) = &self.transport {
            return timeout(
                self.call_timeout,
                http.post(line, Some(id), method == "initialize"),
            )
            .await
            .map_err(|_| Error::Tool(format!("MCP call '{method}' timed out")))?;
        }
        let (sender, receiver) = oneshot::channel();
        {
            let mut pending = self
                .pending
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            if self.closed.load(Ordering::Acquire) {
                return Err(Error::Tool(format!(
                    "MCP[{}]: server closed",
                    self.server_name
                )));
            }
            pending.insert(id, sender);
        }
        let _request = PendingRequest {
            pending: &self.pending,
            id,
        };
        debug!(server = %self.server_name, id, method, "MCP request");
        timeout(self.call_timeout, async {
            self.write_line(line).await?;
            receiver
                .await
                .map_err(|_| Error::Tool(format!("MCP[{}]: server closed", self.server_name)))?
                .map_err(|message| Error::Tool(format!("MCP[{}]: {message}", self.server_name)))
        })
        .await
        .map_err(|_| {
            Error::Tool(format!(
                "MCP[{}]: call '{method}' timed out",
                self.server_name
            ))
        })?
    }

    /// MCP initialize + initialized notification
    async fn initialize(&self) -> blockcell_core::Result<()> {
        let params = serde_json::json!({
            "protocolVersion": if matches!(self.transport, Transport::Http(_)) { "2025-11-25" } else { "2024-11-05" },
            "capabilities": {},
            "clientInfo": {
                "name": "blockcell",
                "version": env!("CARGO_PKG_VERSION")
            }
        });
        self.call("initialize", Some(params)).await?;
        let notif = serde_json::json!({
            "jsonrpc": "2.0",
            "method": "notifications/initialized"
        });
        match &self.transport {
            Transport::Stdio { .. } => self.write_line(notif.to_string()).await,
            Transport::Http(http) => http.post(notif.to_string(), None, false).await.map(|_| ()),
        }
    }

    pub async fn refresh_tools(&self) -> blockcell_core::Result<()> {
        let mut tools = Vec::new();
        let mut names = HashSet::new();
        let mut cursors = HashSet::new();
        let mut params = None;
        let mut bytes = 0;
        loop {
            let mut page = self.call("tools/list", params.take()).await?;
            bytes += serde_json::to_vec(&page)?.len();
            if bytes > MAX_CATALOG_BYTES {
                return Err(Error::Config("MCP tool catalog exceeds byte limit".into()));
            }
            let items = page
                .get_mut("tools")
                .ok_or_else(|| Error::Config("Missing MCP tools list".into()))?
                .take();
            let items: Vec<McpTool> = serde_json::from_value(items)
                .map_err(|_| Error::Config("Invalid MCP tools list".into()))?;
            if tools.len() + items.len() > MAX_TOOLS {
                return Err(Error::Config("MCP tool count exceeds limit".into()));
            }
            for tool in items {
                let qualified = format!("{}__{}", self.server_name, tool.name);
                if McpToolTarget::parse(&qualified).is_none() || !tool.input_schema.is_object() {
                    return Err(Error::Config(format!(
                        "MCP[{}]: invalid tool definition",
                        self.server_name
                    )));
                }
                if !names.insert(tool.name.clone()) {
                    return Err(Error::Config(format!("Duplicate MCP tool: {qualified}")));
                }
                tools.push(tool);
            }
            match page.get("nextCursor") {
                None | Some(Value::Null) => break,
                Some(Value::String(cursor))
                    if !cursor.is_empty()
                        && cursors.len() < MAX_PAGES - 1
                        && cursors.insert(cursor.clone()) =>
                {
                    params = Some(serde_json::json!({"cursor":cursor}));
                }
                _ => {
                    return Err(Error::Config(
                        "Invalid, repeated or excessive MCP cursor".into(),
                    ))
                }
            }
        }
        debug!(server = %self.server_name, count = tools.len(), "MCP tools loaded");
        *self.tools.lock().map_err(|_| {
            blockcell_core::Error::Tool(format!("MCP[{}]: tools lock poisoned", self.server_name))
        })? = tools;
        Ok(())
    }

    /// Return cached tool list.
    pub async fn list_tools(&self) -> Vec<McpTool> {
        self.tools
            .lock()
            .map(|tools| tools.clone())
            .unwrap_or_default()
    }

    /// Call tools/call on the MCP server.
    pub async fn call_tool(
        &self,
        tool_name: &str,
        arguments: Value,
    ) -> blockcell_core::Result<Value> {
        if !arguments.is_object() {
            return Err(Error::Validation("MCP arguments must be an object".into()));
        }
        let params = serde_json::json!({
            "name": tool_name,
            "arguments": arguments
        });
        let result = self.call("tools/call", Some(params)).await?;

        if let Some(true) = result.get("isError").and_then(|v| v.as_bool()) {
            return Err(Error::Tool(format!(
                "MCP[{}]: tool returned an error",
                self.server_name
            )));
        }

        let content = result.get("content").cloned().unwrap_or(Value::Null);
        if let Some(arr) = content.as_array() {
            let text: String = arr
                .iter()
                .filter_map(|item| {
                    if item.get("type").and_then(|t| t.as_str()) == Some("text") {
                        item.get("text")
                            .and_then(|t| t.as_str())
                            .map(|s| s.to_string())
                    } else {
                        None
                    }
                })
                .collect::<Vec<_>>()
                .join("\n");
            if !text.is_empty() {
                return Ok(Value::String(text));
            }
        }
        Ok(content)
    }

    fn reader_thread(
        stdout: ChildStdout,
        pending: PendingMap,
        server_name: &str,
        closed: Arc<AtomicBool>,
    ) {
        let mut reader = BufReader::new(stdout);
        let mut buf = Vec::new();
        loop {
            buf.clear();
            match reader
                .by_ref()
                .take(MAX_FRAME as u64 + 1)
                .read_until(b'\n', &mut buf)
            {
                Ok(0) | Err(_) => break,
                Ok(size) if size > MAX_FRAME => {
                    warn!(server = %server_name, "MCP frame limit exceeded");
                    break;
                }
                Ok(_) => {}
            }
            let Ok(response) = serde_json::from_slice::<JsonRpcResponse>(&buf) else {
                warn!(server = %server_name, "Invalid MCP frame");
                continue;
            };
            let Some(id) = response.id else { continue };
            let sender = pending
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .remove(&id);
            if let Some(sender) = sender {
                let payload = match (response.jsonrpc.as_str(), response.error, response.result) {
                    ("2.0", Some(error), None) => Err(format!("JSON-RPC error {}", error.code)),
                    ("2.0", None, Some(result)) => Ok(result),
                    _ => Err("Invalid MCP response".into()),
                };
                let _ = sender.send(payload);
            }
        }
        closed.store(true, Ordering::Release);
        let mut map = pending.lock().unwrap_or_else(|error| {
            warn!(server = %server_name, "MCP: recovering poisoned pending map for reader cleanup");
            error.into_inner()
        });
        for (_, tx) in map.drain() {
            let _ = tx.send(Err("MCP server stdout closed".to_string()));
        }
    }
}

impl Drop for McpClient {
    fn drop(&mut self) {
        if let Transport::Stdio { child, reader, .. } = &mut self.transport {
            reap_child(child, &self.server_name);
            if let Some(reader) = reader.take() {
                reader.finish(&self.server_name);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[cfg(unix)]
    mod lifecycle;

    const PAGED: &str = r#"
import json, sys, time
for line in sys.stdin:
    req = json.loads(line)
    if 'id' not in req:
        continue
    result = {}
    if req['method'] == 'tools/list':
        cursor = req.get('params', {}).get('cursor')
        result['tools'] = [{'name': cursor or 'first', 'inputSchema': {'type':'object'}}]
        if not cursor:
            result['nextCursor'] = 'second'
    if req['method'] == 'tools/call':
        time.sleep(5)
    print(json.dumps({'jsonrpc':'2.0', 'id':req['id'], 'result':result}), flush=True)
"#;

    #[tokio::test]
    async fn pages_and_cancelled_calls_release_pending_requests() {
        let mut client = start_server("paged", PAGED, Duration::from_secs(5)).await;
        let tools = client.list_tools().await;
        assert_eq!(tools.len(), 2);
        assert_eq!(tools[1].name, "second");
        let short = Duration::from_millis(100);
        assert!(
            timeout(short, client.call_tool("first", serde_json::json!({})))
                .await
                .is_err()
        );
        assert!(client.pending.lock().unwrap().is_empty());
        client.call_timeout = short;
        let args = serde_json::json!({"large":"x".repeat(1024 * 1024)});
        let error = client.call_tool("second", args).await.unwrap_err();
        assert!(error.to_string().contains("timed out"));
        assert!(client.pending.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn oversized_unterminated_frame_disconnects_without_waiting_for_eof() {
        let body = PAGED.replace(
            "time.sleep(5)",
            "sys.stdout.write('x' * 9000000); sys.stdout.flush(); time.sleep(10)",
        );
        let client = start_server("oversized", &body, Duration::from_secs(5)).await;
        let error = timeout(
            Duration::from_secs(5),
            client.call_tool("first", serde_json::json!({})),
        )
        .await
        .unwrap()
        .unwrap_err();
        assert!(error.to_string().contains("closed"));
        assert!(!client.is_connected());
        assert!(client.pending.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn reject_duplicate_tools_and_cursor_cycles() {
        for body in [
            PAGED.replace("cursor or 'first'", "'first'"),
            PAGED.replace("if not cursor:", "if True:"),
        ] {
            let script = write_server("bad_pages", &body);
            let result = McpClient::start(
                "fake",
                "python3",
                &[script.to_string_lossy().into_owned()],
                &HashMap::new(),
                None,
                Duration::from_secs(5),
                Duration::from_secs(5),
            )
            .await;
            assert!(matches!(result, Err(blockcell_core::Error::Config(_))));
        }
    }

    /// Minimal stdio MCP server used to exercise the real protocol path.
    const FAKE_SERVER: &str = r#"
import json
import sys


def send(payload):
    sys.stdout.write(json.dumps(payload) + "\n")
    sys.stdout.flush()


for raw in sys.stdin:
    raw = raw.strip()
    if not raw:
        continue
    try:
        req = json.loads(raw)
    except json.JSONDecodeError:
        continue
    method = req.get("method")
    rid = req.get("id")
    if rid is None:
        # Notification (notifications/initialized): no response is expected.
        continue
    params = req.get("params") or {}
    if method == "initialize":
        send({"jsonrpc": "2.0", "id": rid, "result": {
            "protocolVersion": "2024-11-05",
            "capabilities": {"tools": {}},
            "serverInfo": {"name": "fake", "version": "0.0.1"},
        }})
    elif method == "tools/list":
        send({"jsonrpc": "2.0", "id": rid, "result": {"tools": [{
            "name": "echo",
            "description": "echo the provided text",
            "inputSchema": {"type": "object", "properties": {"text": {"type": "string"}}},
        }]}})
    elif method == "tools/call":
        name = params.get("name")
        if name == "echo":
            text = (params.get("arguments") or {}).get("text", "")
            send({"jsonrpc": "2.0", "id": rid,
                  "result": {"content": [{"type": "text", "text": text}]}})
        elif name == "boom":
            send({"jsonrpc": "2.0", "id": rid, "result": {
                "isError": True,
                "content": [{"type": "text", "text": "boom failed"}],
            }})
        elif name == "rpc_error":
            send({"jsonrpc": "2.0", "id": rid,
                  "error": {"code": -32601, "message": "method not found"}})
        elif name == "exit":
            sys.exit(0)
        else:
            send({"jsonrpc": "2.0", "id": rid,
                  "error": {"code": -32602, "message": "unknown tool"}})
    else:
        send({"jsonrpc": "2.0", "id": rid,
              "error": {"code": -32601, "message": "unknown method"}})
"#;

    fn write_server(tag: &str, body: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "blockcell_mcp_{}_{}_{}",
            tag,
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).expect("create mcp test dir");
        let path = dir.join("fake_server.py");
        std::fs::write(&path, body).expect("write fake server");
        path
    }

    async fn start_server(tag: &str, body: &str, startup: Duration) -> McpClient {
        let script = write_server(tag, body);
        McpClient::start(
            "fake",
            "python3",
            &[script.to_string_lossy().to_string()],
            &HashMap::new(),
            None,
            startup,
            Duration::from_secs(10),
        )
        .await
        .expect("fake MCP server should start")
    }

    fn expect_start_error(result: blockcell_core::Result<McpClient>) -> blockcell_core::Error {
        match result {
            Ok(_) => panic!("expected MCP startup to fail"),
            Err(error) => error,
        }
    }

    #[tokio::test]
    async fn initialize_handshake_caches_the_server_tool_list() {
        let client = start_server("handshake", FAKE_SERVER, Duration::from_secs(10)).await;

        let tools = client.list_tools().await;

        assert_eq!(tools.len(), 1);
        assert_eq!(tools[0].name, "echo");
        assert_eq!(
            tools[0].description.as_deref(),
            Some("echo the provided text")
        );
        assert_eq!(tools[0].input_schema["type"], "object");
    }

    #[tokio::test]
    async fn call_tool_returns_the_text_content() {
        let client = start_server("call", FAKE_SERVER, Duration::from_secs(10)).await;

        let result = client
            .call_tool("echo", serde_json::json!({"text": "hello mcp"}))
            .await
            .expect("echo succeeds");

        assert_eq!(result, Value::String("hello mcp".to_string()));
    }

    #[tokio::test]
    async fn call_tool_surfaces_an_is_error_payload_as_failure() {
        let client = start_server("iserror", FAKE_SERVER, Duration::from_secs(10)).await;

        let error = client
            .call_tool("boom", serde_json::json!({}))
            .await
            .expect_err("isError payload must not be reported as success");

        assert!(
            error.to_string().contains("tool returned an error"),
            "{error}"
        );
        assert!(!error.to_string().contains("boom failed"));
    }

    #[tokio::test]
    async fn call_tool_surfaces_a_json_rpc_error() {
        let client = start_server("rpcerr", FAKE_SERVER, Duration::from_secs(10)).await;

        let error = client
            .call_tool("rpc_error", serde_json::json!({}))
            .await
            .expect_err("JSON-RPC errors must propagate");

        let message = error.to_string();
        assert!(message.contains("JSON-RPC error -32601"), "{message}");
        assert!(!message.contains("method not found"), "{message}");
    }

    #[tokio::test]
    async fn call_tool_fails_when_the_server_exits_mid_call() {
        let client = start_server("exit", FAKE_SERVER, Duration::from_secs(10)).await;

        let error = client
            .call_tool("exit", serde_json::json!({}))
            .await
            .expect_err("a closed server must not hang the caller");

        assert!(error.to_string().contains("closed"), "{error}");
    }

    #[tokio::test]
    async fn start_reports_a_missing_server_binary() {
        let error = expect_start_error(
            McpClient::start(
                "missing",
                "blockcell-definitely-not-a-real-binary",
                &[],
                &HashMap::new(),
                None,
                Duration::from_secs(5),
                Duration::from_secs(5),
            )
            .await,
        );

        assert!(error.to_string().contains("failed to spawn"), "{error}");
    }

    #[tokio::test]
    async fn start_times_out_when_the_server_never_answers_initialize() {
        let error = expect_start_error(
            McpClient::start(
                "silent",
                "python3",
                &[
                    write_server("silent", "import time\nwhile True:\n    time.sleep(1)\n")
                        .to_string_lossy()
                        .to_string(),
                ],
                &HashMap::new(),
                None,
                Duration::from_millis(500),
                Duration::from_secs(5),
            )
            .await,
        );

        assert!(error.to_string().contains("startup timed out"), "{error}");
    }
}
