//! Model provider contracts, pool routing, and stream lifecycle mechanisms.

pub mod attempt;
pub mod pool;
#[doc(hidden)]
pub mod stream_task;

use async_trait::async_trait;
use blockcell_core::types::{ChatMessage, LLMResponse, StreamChunk};
use blockcell_core::Result;
use serde_json::Value;
use tokio::sync::mpsc;

#[async_trait]
pub trait Provider: Send + Sync {
    /// 非流式调用
    async fn chat(&self, messages: &[ChatMessage], tools: &[Value]) -> Result<LLMResponse>;

    /// 流式调用（默认实现：将非流式转换为流式）
    async fn chat_stream(
        &self,
        messages: &[ChatMessage],
        tools: &[Value],
    ) -> Result<mpsc::Receiver<StreamChunk>> {
        // 默认实现：调用非流式方法并转换为流式
        let response = self.chat(messages, tools).await?;
        let (tx, rx) = mpsc::channel(16);
        crate::stream_task::spawn_stream(tx.clone(), async move {
            // 发送文本内容
            if let Some(content) = &response.content {
                if !content.is_empty() {
                    let _ = tx
                        .send(StreamChunk::TextDelta {
                            delta: content.clone(),
                        })
                        .await;
                }
            }
            // 发送推理内容
            if let Some(reasoning) = &response.reasoning_content {
                if !reasoning.is_empty() {
                    let _ = tx
                        .send(StreamChunk::ReasoningDelta {
                            delta: reasoning.clone(),
                        })
                        .await;
                }
            }
            // 发送完成事件
            let _ = tx.send(StreamChunk::Done { response }).await;
        });
        Ok(rx)
    }
}

pub use blockcell_core::config::RoutingStrategy;
pub use pool::{
    CallResult, EntryHealth, PoolEntryStatus, ProviderPool, ProviderPoolEntry, RoutingContext,
    ServedBy,
};
