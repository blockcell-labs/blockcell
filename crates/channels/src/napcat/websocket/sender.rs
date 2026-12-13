use std::collections::{HashMap, HashSet};
use std::time::Duration;

use async_trait::async_trait;
use blockcell_channel_api::napcat::{NapCatApi, NapCatHandle};
use serde_json::Value;
use tokio::sync::{mpsc, oneshot, Mutex};
use tokio::time::timeout;

use super::super::types::{ApiRequest, ApiResponse, StreamChunkData};

const QUEUE_CAPACITY: usize = 256;

tokio::task_local! {
    pub(super) static SESSION: NapCatHandle;
}

pub(crate) fn media_api() -> Result<NapCatHandle, String> {
    SESSION
        .try_with(Clone::clone)
        .map_err(|_| "No active NapCat media session".into())
}

pub(super) async fn is_duplicate(cache: &Mutex<HashSet<String>>, id: &str) -> bool {
    let mut seen = cache.lock().await;
    if seen.contains(id) {
        return true;
    }
    if seen.len() >= 10_000 {
        for key in seen.iter().take(5_000).cloned().collect::<Vec<_>>() {
            seen.remove(&key);
        }
    }
    seen.insert(id.to_owned());
    false
}

pub(super) enum Command {
    Send(ApiRequest),
    Call(ApiRequest, oneshot::Sender<ApiResponse>),
    Stream(ApiRequest, mpsc::Sender<StreamChunkData>),
}

struct Sender(mpsc::Sender<Command>);

pub(super) fn connection() -> (NapCatHandle, mpsc::Receiver<Command>) {
    let (sender, receiver) = mpsc::channel(QUEUE_CAPACITY);
    (std::sync::Arc::new(Sender(sender)), receiver)
}

impl Sender {
    async fn enqueue(&self, command: Command) -> Result<(), String> {
        self.0
            .send(command)
            .await
            .map_err(|_| "NapCat connection closed".into())
    }
}

#[async_trait]
impl NapCatApi for Sender {
    async fn send(&self, request: ApiRequest) -> Result<(), String> {
        self.enqueue(Command::Send(request)).await
    }

    async fn call(&self, request: ApiRequest) -> Result<ApiResponse, String> {
        let (sender, receiver) = oneshot::channel();
        self.enqueue(Command::Call(request, sender)).await?;
        timeout(Duration::from_secs(60), receiver)
            .await
            .map_err(|_| "API call timeout")?
            .map_err(|_| "API response channel closed".into())
    }

    async fn stream(&self, request: ApiRequest, max_bytes: usize) -> Result<Vec<u8>, String> {
        let (sender, mut receiver) = mpsc::channel(64);
        self.enqueue(Command::Stream(request, sender)).await?;
        let mut chunks = HashMap::new();
        let mut identity = None;
        let mut size = 0usize;
        loop {
            let chunk = timeout(Duration::from_secs(120), receiver.recv())
                .await
                .map_err(|_| "Stream download timeout")?
                .ok_or("Stream closed before completion")?;
            let total = chunk.total_chunks;
            let index = chunk.chunk_index;
            let key = (chunk.stream_id.clone(), total);
            if index < 0 || index >= total || identity.get_or_insert_with(|| key.clone()) != &key {
                return Err("Invalid NapCat stream chunk".into());
            }
            let bytes = chunk.decode_data().map_err(|err| err.to_string())?;
            size -= chunks
                .remove(&index)
                .map_or(0, |previous: Vec<u8>| previous.len());
            if bytes.len() > max_bytes - size {
                return Err(format!(
                    "Stream download exceeds size limit of {max_bytes} bytes"
                ));
            }
            size += bytes.len();
            chunks.insert(index, bytes);
            if chunks.len() == total as usize {
                let mut data = Vec::with_capacity(size);
                for position in 0..total {
                    data.extend(chunks.remove(&position).unwrap());
                }
                return Ok(data);
            }
        }
    }
}

#[derive(Default)]
pub(super) struct Responses {
    sequence: u64,
    calls: HashMap<String, oneshot::Sender<ApiResponse>>,
    streams: HashMap<String, (Option<String>, mpsc::Sender<StreamChunkData>)>,
}

impl Responses {
    pub(super) fn encode(&mut self, command: Command) -> serde_json::Result<String> {
        self.calls.retain(|_, sender| !sender.is_closed());
        self.streams.retain(|_, (_, sender)| !sender.is_closed());
        self.sequence += 1;
        let echo = self.sequence.to_string();
        let mut request = match command {
            Command::Send(request) => request,
            Command::Call(request, sender) => {
                self.calls.insert(echo.clone(), sender);
                request
            }
            Command::Stream(request, sender) => {
                self.streams.insert(echo.clone(), (None, sender));
                request
            }
        };
        request.echo = Some(echo);
        serde_json::to_string(&request)
    }

    pub(super) async fn dispatch(&mut self, event: Value) {
        let echo = event.get("echo").and_then(|value| {
            value
                .as_str()
                .map(str::to_owned)
                .or_else(|| value.as_i64().map(|id| id.to_string()))
        });
        if let Some(chunk) = event
            .get("data")
            .and_then(|data| serde_json::from_value::<StreamChunkData>(data.clone()).ok())
        {
            let key = echo.or_else(|| {
                let mut matches = self.streams.iter().filter(|(_, (id, sender))| {
                    !sender.is_closed() && id.as_ref() == Some(&chunk.stream_id)
                });
                if let Some((key, _)) = matches.next() {
                    return matches.next().is_none().then(|| key.clone());
                }
                let mut waiting = self
                    .streams
                    .iter()
                    .filter(|(_, (id, sender))| !sender.is_closed() && id.is_none());
                let (key, _) = waiting.next()?;
                waiting.next().is_none().then(|| key.clone())
            });
            if let Some((id, sender)) = key.and_then(|key| self.streams.get_mut(&key)) {
                if id.get_or_insert_with(|| chunk.stream_id.clone()) == &chunk.stream_id {
                    let _ = sender.send(chunk).await;
                }
            }
        } else if let Some(key) = echo {
            if event["status"] == "failed" {
                self.streams.remove(&key);
            } else if let Some((id, _)) = self.streams.get_mut(&key) {
                if let Some(stream_id) = event["data"]["stream_id"].as_str() {
                    id.get_or_insert_with(|| stream_id.to_owned());
                }
            }
            if let Some(sender) = self.calls.remove(&key) {
                if let Ok(response) = serde_json::from_value(event) {
                    let _ = sender.send(response);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use blockcell_channel_api::napcat::NapCatRegistry;

    #[tokio::test]
    async fn reconnect_drops_pending_requests_and_does_not_retarget_old_handles() {
        let registry = NapCatRegistry::default();
        let registration = registry.register(None);
        let (old, mut receiver) = connection();
        let guard = registration.connect(old.clone()).unwrap();
        let caller = old.clone();
        let pending = tokio::spawn(async move { caller.call(ApiRequest::get_status(None)).await });
        let mut responses = Responses::default();
        responses.encode(receiver.recv().await.unwrap()).unwrap();
        drop(guard);
        drop(receiver);
        drop(responses);
        let (new, mut receiver) = connection();
        let _connected = registration.connect(new).unwrap();
        assert!(pending.await.unwrap().is_err());
        assert!(old.send(ApiRequest::get_status(None)).await.is_err());
        assert!(receiver.try_recv().is_err());
    }

    #[tokio::test]
    async fn simultaneous_streams_match_echo_and_enforce_individual_limits() {
        let (api, mut receiver) = connection();
        let mut responses = Responses::default();
        let mut calls = Vec::new();
        for limit in [1, 0] {
            let handle = api.clone();
            let call = tokio::spawn(async move {
                let request = ApiRequest::download_file_stream("url", None, None, None);
                handle.stream(request, limit).await
            });
            let text = responses.encode(receiver.recv().await.unwrap()).unwrap();
            let request: ApiRequest = serde_json::from_str(&text).unwrap();
            calls.push((request.echo.unwrap(), call));
        }
        for (echo, _) in calls.iter().rev() {
            responses
                .dispatch(serde_json::json!({
                    "echo": echo, "status": "ok", "retcode": 0, "data": {"stream_id": echo}
                }))
                .await;
            responses.dispatch(serde_json::json!({
                "data": {"stream_id": echo, "chunk_data": "YQ==", "chunk_index": 0, "total_chunks": 1}
            })).await;
        }
        assert!(calls
            .pop()
            .unwrap()
            .1
            .await
            .unwrap()
            .unwrap_err()
            .contains("size limit"));
        assert_eq!(calls.pop().unwrap().1.await.unwrap().unwrap(), b"a");
    }

    #[tokio::test]
    async fn workspace_is_part_of_identity_across_tasks() {
        let mut config = blockcell_core::Config::default();
        config.agents.defaults.workspace = "napcat-test-first".into();
        let registry = NapCatRegistry::for_config(&config);
        let registration = registry.register(Some("same".into()));
        let (api, mut receiver) = connection();
        let _guard = registration.connect(api).unwrap();
        let mut second = config.clone();
        second.agents.defaults.workspace = "napcat-test-second".into();
        assert!(NapCatRegistry::for_config(&second)
            .lookup(Some("same"))
            .is_err());
        tokio::spawn(async move {
            let api = NapCatRegistry::for_config(&config)
                .lookup(Some("same"))
                .unwrap();
            api.send(ApiRequest::get_status(None)).await.unwrap();
        })
        .await
        .unwrap();
        assert!(matches!(receiver.try_recv(), Ok(Command::Send(_))));
    }

    #[tokio::test]
    async fn sessions_are_isolated_and_stale_drop_cannot_remove_replacement() {
        let registry = NapCatRegistry::default();
        let first = registry.register(Some("first".into()));
        let second = registry.register(Some("second".into()));
        let (old, mut old_rx) = connection();
        let (other, mut other_rx) = connection();
        let old_guard = first.connect(old.clone()).unwrap();
        let _other_guard = second.connect(other).unwrap();
        let replacement = registry.register(Some("first".into()));
        let (new, mut new_rx) = connection();
        let _new_guard = replacement.connect(new).unwrap();
        assert!(first.connect(old).is_err());
        drop(old_guard);
        drop(first);
        assert!(registry.lookup(None).is_err());
        let api = registry.lookup(Some("first")).unwrap();
        api.send(ApiRequest::get_status(None)).await.unwrap();
        assert!(matches!(new_rx.try_recv(), Ok(Command::Send(_))));
        assert!(other_rx.try_recv().is_err());
        assert!(old_rx.try_recv().is_err());
        drop(_new_guard);
        assert!(registry.lookup(Some("first")).is_err());
        assert!(registry.lookup(Some("second")).is_ok());
    }
}
