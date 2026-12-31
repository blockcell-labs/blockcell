use serde_json::{json, Value};
use std::future::Future;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

pub const BUFFERED_TIMEOUT: Duration = Duration::from_secs(300);

tokio::task_local! { static CURRENT: Arc<Attempt>; }

pub struct Attempt {
    started: Instant,
    pub buffered: bool,
    headers: OnceLock<(u64, u16, &'static str)>,
    first_byte: OnceLock<u64>,
    first_sse: OnceLock<(u64, &'static str)>,
    generation: OnceLock<u64>,
    first_tool_delta: OnceLock<u64>,
    first_output: OnceLock<u64>,
    pub timeout_phase: OnceLock<&'static str>,
}

impl Attempt {
    pub fn new(buffered: bool) -> Arc<Self> {
        Arc::new(Self {
            started: Instant::now(),
            buffered,
            headers: OnceLock::new(),
            first_byte: OnceLock::new(),
            first_sse: OnceLock::new(),
            generation: OnceLock::new(),
            first_tool_delta: OnceLock::new(),
            first_output: OnceLock::new(),
            timeout_phase: OnceLock::new(),
        })
    }

    pub async fn scope<Output>(self: &Arc<Self>, future: impl Future<Output = Output>) -> Output {
        CURRENT.scope(self.clone(), future).await
    }

    pub fn current() -> Option<Arc<Self>> {
        CURRENT.try_with(Arc::clone).ok()
    }

    pub fn elapsed_ms(&self) -> u64 {
        self.started.elapsed().as_millis() as u64
    }

    pub fn headers(&self, status: u16, content_type: &str) {
        let format = match content_type.split(';').next().unwrap_or_default().trim() {
            "text/event-stream" => "sse",
            "application/json" => "json",
            _ => "other",
        };
        let _ = self.headers.set((self.elapsed_ms(), status, format));
    }

    pub fn first_byte(&self) {
        self.first_byte.get_or_init(|| self.elapsed_ms());
    }

    pub fn sse(&self, kind: &'static str) {
        self.first_sse.get_or_init(|| (self.elapsed_ms(), kind));
    }

    pub fn generation(&self) {
        self.generation.get_or_init(|| self.elapsed_ms());
    }

    pub fn generation_started(&self) -> bool {
        self.generation.get().is_some()
    }

    pub fn tool_delta(&self) {
        self.first_tool_delta.get_or_init(|| self.elapsed_ms());
    }

    pub fn first_output(&self) {
        self.first_output.get_or_init(|| self.elapsed_ms());
    }

    pub fn snapshot(&self) -> Value {
        let headers = self.headers.get();
        let sse = self.first_sse.get();
        json!({
            "mode": if self.buffered { "buffered" } else { "stream" },
            "http_status": headers.map(|value| value.1),
            "content_type": headers.map(|value| value.2),
            "headers_ms": headers.map(|value| value.0),
            "first_byte_ms": self.first_byte.get(),
            "first_sse_ms": sse.map(|value| value.0),
            "first_sse_type": sse.map(|value| value.1),
            "generation_ms": self.generation.get(),
            "first_tool_delta_ms": self.first_tool_delta.get(),
            "first_output_ms": self.first_output.get(),
            "timeout_phase": self.timeout_phase.get(),
        })
    }
}
