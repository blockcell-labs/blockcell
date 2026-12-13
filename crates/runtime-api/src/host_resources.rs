//! Typed sources for host configuration, prompt documents and media bytes.
use async_trait::async_trait;
use blockcell_core::{
    path_policy::PathPolicy, tool_policy::ToolPolicy, types::ChatMessage, Config, Paths,
};
use std::{io, path::Path, sync::Arc};

#[derive(Clone, Copy)]
pub enum PromptDocument {
    Agents,
    Soul,
}

#[async_trait]
pub trait HostResourcesOps: Send + Sync {
    fn path_policy(&self) -> PathPolicy;
    fn tool_policy(&self) -> ToolPolicy;
    fn prompt_document(&self, document: PromptDocument) -> io::Result<Option<String>>;
    fn media_bytes(&self, path: &Path) -> io::Result<Vec<u8>>;
    async fn select_image(&self, history: &[ChatMessage]) -> Option<String>;
}
pub type HostResourcesHandle = Arc<dyn HostResourcesOps>;
pub type HostResourcesFactory = Arc<dyn Fn(&Paths, &Config) -> HostResourcesHandle + Send + Sync>;

#[derive(Debug, Clone, PartialEq)]
pub struct HookResult {
    pub success: bool,
    pub output: String,
    pub error: Option<String>,
}

#[async_trait]
pub trait HookExecutorOps: Send + Sync {
    async fn execute(&self, command: &str, cwd: &str, timeout_secs: f64) -> HookResult;
}
pub type HookExecutorHandle = Arc<dyn HookExecutorOps>;
