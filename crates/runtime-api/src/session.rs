//! Synchronous session persistence contract shared by runtimes and storage adapters.

use blockcell_core::types::ChatMessage;
use blockcell_core::Result;
use serde_json::Value;
use std::sync::Arc;

/// Session IO operations, preserving the concrete store's return conventions.
pub trait SessionStoreOps: Send + Sync {
    /// Enumerate exact session keys owned by this backend. No local fallback.
    fn list_session_keys(&self) -> Result<Vec<String>>;
    fn load(&self, session_key: &str) -> Result<Vec<ChatMessage>>;
    fn load_snapshot(&self, session_key: &str) -> Result<(Vec<ChatMessage>, Value)>;
    fn load_timestamps(&self, session_key: &str) -> Result<(Option<String>, Option<String>)>;
    fn load_metadata(&self, session_key: &str) -> Result<Value>;
    fn save(&self, session_key: &str, messages: &[ChatMessage]) -> Result<()>;
    fn save_with_metadata(
        &self,
        session_key: &str,
        messages: &[ChatMessage],
        metadata: &Value,
    ) -> Result<()>;
    fn append(&self, session_key: &str, message: &ChatMessage) -> Result<()>;
    fn update_reply_draft(&self, session_key: &str, turn_id: &str, text: &str) -> Result<()>;
    fn clear(&self, session_key: &str) -> Result<bool>;
    /// Returns whether this call newly counted the session, including legacy metadata handling.
    fn mark_dream_counted(&self, session_key: &str) -> bool;
    fn clear_dream_counted_marker(&self, session_key: &str);
    fn set_session_name_if_new(&self, session_key: &str, content: &str) -> Option<String>;
}

pub type SessionStoreHandle = Arc<dyn SessionStoreOps>;

pub fn materialize_pending_reply(history: &mut Vec<ChatMessage>, metadata: &mut Value) {
    let Some(pending) = metadata
        .as_object_mut()
        .and_then(|map| map.remove("pending_reply"))
    else {
        return;
    };
    let (Some(turn), Some(anchor)) = (pending["turn_id"].as_str(), pending["after_id"].as_str())
    else {
        return;
    };
    let Some(index) = history
        .iter()
        .position(|row| row.id.as_deref() == Some(anchor))
    else {
        return;
    };
    let id = format!("{turn}:incomplete");
    if history.iter().any(|row| row.id.as_deref() == Some(&id)) {
        return;
    }
    let mut reply = ChatMessage::assistant(pending["text"].as_str().unwrap_or_default());
    reply.id = Some(id.clone());
    history.insert(index + 1, reply);
    if !metadata["message_annotations"].is_object() {
        metadata["message_annotations"] = serde_json::json!({});
    }
    metadata["message_annotations"][id] = serde_json::json!({"outcome":"incomplete"});
}
