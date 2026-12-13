use blockcell_core::{Config, InboundMessage, OutboundMessage, Result};
use serde::Serialize;
use std::{future::Future, path::PathBuf, pin::Pin, sync::Arc};
use tokio::sync::{broadcast, mpsc};

pub mod napcat;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub struct ChannelPluginInfo {
    pub id: &'static str,
    pub channel: &'static str,
    pub compiled: bool,
    pub listener: bool,
    pub webhook: bool,
}

#[derive(Clone, Debug, Eq, Hash, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChannelIdentity {
    pub channel: &'static str,
    pub account_id: Option<String>,
}

pub struct ChannelContext {
    pub identity: ChannelIdentity,
    pub owner: String,
    pub media_dir: PathBuf,
    pub config: Config,
    pub inbound: mpsc::Sender<InboundMessage>,
    pub shutdown: broadcast::Receiver<()>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListenerExit {
    Disabled,
    NotConfigured,
    Shutdown,
}

pub type ListenerFuture = Pin<Box<dyn Future<Output = Result<ListenerExit>> + Send>>;
pub type ChannelFactory = fn(ChannelContext) -> ChannelInstance;

#[async_trait::async_trait]
pub trait ChannelSender: Send + Sync {
    async fn deliver(&self, message: &OutboundMessage) -> Result<()>;
}

pub struct ChannelInstance {
    pub critical: bool,
    pub sender: Option<Arc<dyn ChannelSender>>,
    pub run: ListenerFuture,
}

pub struct ListenerTask {
    pub critical: bool,
    pub label: String,
    pub identity: ChannelIdentity,
    pub run: ListenerFuture,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ChannelState {
    NotCompiled,
    Excluded,
    Disabled,
    NotConfigured,
    Configured,
    WebhookReady,
    Starting,
    Running,
    Degraded,
    Failed,
    Stopped,
}

#[derive(Debug, Serialize)]
pub struct ChannelHealth {
    pub state: ChannelState,
    pub running: usize,
    pub planned: usize,
}
