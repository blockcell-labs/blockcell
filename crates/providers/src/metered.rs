use crate::Provider;
use blockcell_core::{
    token_usage::Record,
    types::{ChatMessage, LLMResponse, StreamChunk},
    Result,
};
use serde_json::Value;
use tokio::sync::mpsc;

pub(crate) struct Metered {
    pub inner: Box<dyn Provider>,
    pub agent: String,
    pub model: String,
    pub provider: String,
    pub separate_cache: bool,
}

impl Metered {
    fn begin(&self) -> Record {
        Record::begin(&self.agent, &self.provider, &self.model)
    }
}

#[async_trait::async_trait]
impl Provider for Metered {
    async fn chat(&self, messages: &[ChatMessage], tools: &[Value]) -> Result<LLMResponse> {
        let response = self.inner.chat(messages, tools).await;
        let usage = response
            .as_ref()
            .map(|reply| &reply.usage)
            .unwrap_or(&Value::Null);
        self.begin().finish(usage, self.separate_cache);
        response
    }

    async fn chat_stream(
        &self,
        messages: &[ChatMessage],
        tools: &[Value],
    ) -> Result<mpsc::Receiver<StreamChunk>> {
        let record = self.begin();
        let separate_cache = self.separate_cache;
        let mut stream = match self.inner.chat_stream(messages, tools).await {
            Ok(stream) => stream,
            Err(error) => {
                record.finish(&Value::Null, separate_cache);
                return Err(error);
            }
        };
        let (sender, receiver) = mpsc::channel(16);
        crate::stream_task::spawn_stream(sender.clone(), async move {
            while let Some(chunk) = stream.recv().await {
                let usage = match &chunk {
                    StreamChunk::Done { response } => Some(&response.usage),
                    StreamChunk::RequestFailed { usage, .. } => Some(usage),
                    StreamChunk::Error { .. } => Some(&Value::Null),
                    _ => None,
                };
                if let Some(usage) = usage {
                    record.finish(usage, separate_cache);
                    let _ = sender.send(chunk).await;
                    return;
                }
                if sender.send(chunk).await.is_err() {
                    return;
                }
            }
            record.finish(&Value::Null, separate_cache);
        });
        Ok(receiver)
    }
}
