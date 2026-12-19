use super::{JsonRpcResponse, MAX_FRAME};
use blockcell_core::{Error, Result};
use reqwest::{
    header::{HeaderMap, HeaderName, HeaderValue},
    Client, RequestBuilder, Response, Url,
};
use serde_json::Value;
use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicBool, Ordering},
        OnceLock,
    },
    time::Duration,
};

pub(super) struct HttpTransport {
    client: Client,
    url: Url,
    session: OnceLock<HeaderValue>,
    version: OnceLock<String>,
    closed: AtomicBool,
}

fn invalid() -> Error {
    Error::Tool("Invalid MCP HTTP response".into())
}

impl HttpTransport {
    pub(super) fn new(address: &str, headers: &HashMap<String, String>) -> Result<Self> {
        let url = Url::parse(address).map_err(|_| Error::Config("Invalid MCP URL".into()))?;
        let mut defaults = HeaderMap::new();
        for (key, value) in headers {
            let key = HeaderName::from_bytes(key.as_bytes())
                .map_err(|_| Error::Config("Invalid HTTP header".into()))?;
            let mut value = HeaderValue::from_str(value)
                .map_err(|_| Error::Config("Invalid HTTP header value".into()))?;
            value.set_sensitive(true);
            defaults.insert(key, value);
        }
        let mut builder = Client::builder()
            .default_headers(defaults)
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never());
        if url.scheme() == "http" {
            builder = builder.no_proxy();
        }
        let client = builder
            .build()
            .map_err(|_| Error::Tool("MCP HTTP client unavailable".into()))?;
        Ok(Self {
            client,
            url,
            session: OnceLock::new(),
            version: OnceLock::new(),
            closed: AtomicBool::new(false),
        })
    }

    pub(super) fn is_connected(&self) -> bool {
        !self.closed.load(Ordering::Acquire)
    }

    fn scoped(&self, mut request: RequestBuilder) -> RequestBuilder {
        if let Some(session) = self.session.get() {
            request = request.header("Mcp-Session-Id", session.clone());
        }
        if let Some(version) = self.version.get() {
            request = request.header("MCP-Protocol-Version", version);
        }
        request
    }

    pub(super) async fn post(
        &self,
        body: String,
        id: Option<u64>,
        initialize: bool,
    ) -> Result<Value> {
        if !self.is_connected() {
            return Err(Error::Tool(
                "MCP HTTP session closed; reconnect the service".into(),
            ));
        }
        let response = self
            .scoped(self.client.post(self.url.clone()))
            .header("Content-Type", "application/json")
            .header("Accept", "application/json, text/event-stream")
            .body(body)
            .send()
            .await
            .map_err(|_| {
                self.closed.store(true, Ordering::Release);
                Error::Tool("MCP HTTP connection failed".into())
            })?;
        let status = response.status();
        if !status.is_success() {
            if matches!(status.as_u16(), 401 | 403 | 404 | 410) {
                self.closed.store(true, Ordering::Release);
            }
            return Err(Error::Tool(format!("MCP HTTP {}", status.as_u16())));
        }
        let Some(id) = id else { return Ok(Value::Null) };
        let session = response.headers().get("Mcp-Session-Id").cloned();
        let result = read_reply(response, id).await?;
        if initialize {
            let version = result["protocolVersion"].as_str().ok_or_else(invalid)?;
            if !matches!(version, "2025-03-26" | "2025-06-18" | "2025-11-25") {
                return Err(Error::Tool("Unsupported MCP HTTP protocol version".into()));
            }
            self.version
                .set(version.to_owned())
                .map_err(|_| invalid())?;
            if let Some(mut session) = session {
                if session.is_empty() || !session.as_bytes().iter().all(u8::is_ascii_graphic) {
                    return Err(invalid());
                }
                session.set_sensitive(true);
                self.session.set(session).map_err(|_| invalid())?;
            }
        }
        Ok(result)
    }
}

impl Drop for HttpTransport {
    fn drop(&mut self) {
        if self.session.get().is_some() && self.is_connected() {
            if let Ok(runtime) = tokio::runtime::Handle::try_current() {
                let request = self
                    .scoped(self.client.delete(self.url.clone()))
                    .timeout(Duration::from_secs(2));
                runtime.spawn(async move {
                    let _ = request.send().await;
                });
            }
        }
    }
}

fn reply(bytes: &[u8], id: u64) -> Result<Option<Value>> {
    let response: JsonRpcResponse = serde_json::from_slice(bytes).map_err(|_| invalid())?;
    if response.jsonrpc != "2.0" {
        return Err(invalid());
    }
    if response.id != Some(id) {
        return Ok(None);
    }
    if let Some(error) = response.error {
        return Err(Error::Tool(format!("MCP HTTP RPC error {}", error.code)));
    }
    response.result.map(Some).ok_or_else(invalid)
}

async fn read_reply(mut response: Response, id: u64) -> Result<Value> {
    let kind = response
        .headers()
        .get("Content-Type")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split(';').next())
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    let stream = match kind.as_str() {
        "application/json" => false,
        "text/event-stream" => true,
        _ => return Err(invalid()),
    };
    let mut buffer = Vec::new();
    let mut event = Vec::new();
    let mut total = 0;
    while let Some(chunk) = response.chunk().await.map_err(|_| invalid())? {
        total += chunk.len();
        if total > MAX_FRAME {
            return Err(Error::Tool("MCP HTTP response exceeds frame limit".into()));
        }
        if !stream {
            buffer.extend_from_slice(&chunk);
            continue;
        }
        for byte in chunk {
            if byte != b'\n' {
                buffer.push(byte);
                continue;
            }
            let line = buffer.strip_suffix(b"\r").unwrap_or(&buffer);
            if line.is_empty() {
                if !event.is_empty() {
                    if let Some(result) = reply(&event, id)? {
                        return Ok(result);
                    }
                    event.clear();
                }
            } else if let Some(data) = line.strip_prefix(b"data:") {
                let data = data.strip_prefix(b" ").unwrap_or(data);
                if !data.is_empty() {
                    event.extend_from_slice(data);
                    event.push(b'\n');
                }
            }
            buffer.clear();
        }
    }
    if stream {
        return Err(invalid());
    }
    reply(&buffer, id)?.ok_or_else(invalid)
}
