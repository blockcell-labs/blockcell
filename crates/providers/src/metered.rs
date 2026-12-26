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

#[cfg(test)]
mod tests {
    use super::*;

    struct Fake;
    #[async_trait::async_trait]
    impl Provider for Fake {
        async fn chat(&self, _: &[ChatMessage], _: &[Value]) -> Result<LLMResponse> {
            Ok(LLMResponse {
                usage: serde_json::json!({"total_tokens":17}),
                ..Default::default()
            })
        }
    }

    #[tokio::test]
    async fn token_usage_records_once_per_response() {
        let (sender, mut records) = mpsc::unbounded_channel();
        blockcell_core::token_usage::install(move |record| {
            if record.agent == "usage-test" {
                let _ = sender.send(record);
            }
        });
        let provider = Metered {
            inner: Box::new(Fake),
            agent: "usage-test".into(),
            provider: "test".into(),
            model: "test".into(),
            separate_cache: false,
        };
        blockcell_core::token_usage::scope("project", None, async {
            provider.chat(&[], &[]).await.unwrap();
            let mut stream = provider.chat_stream(&[], &[]).await.unwrap();
            assert!(matches!(
                stream.recv().await,
                Some(StreamChunk::Done { .. })
            ));
            assert!(stream.recv().await.is_none());
        })
        .await;
        let first = records.try_recv().unwrap();
        let second = records.try_recv().unwrap();
        assert_eq!(first.turn, second.turn);
        assert_eq!(second.source, "project");
        assert_eq!(second.tokens.total, Some(17));
        assert!(records.try_recv().is_err());
    }
}
