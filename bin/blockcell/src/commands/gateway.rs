use blockcell_agent::{ConfirmRequest, MessageBus, TaskManager};
use blockcell_channels::ChannelManager;
use blockcell_core::{Config, InboundMessage, OutboundMessage, Paths};
use blockcell_memory::response_cache::ResponseCache;
use blockcell_scheduler::{CronJob, CronService, JobPayload, JobState};
use blockcell_skills::{EvolutionService, EvolutionServiceConfig};
use blockcell_tools::{MemoryStoreHandle, ToolRegistry};
use std::collections::HashMap;
use std::sync::{Arc, RwLock};
use tokio::sync::{broadcast, mpsc, Mutex};
use tracing::{debug, error, info, warn};

use axum::{
    extract::{
        ws::{Message as WsMessage, WebSocket, WebSocketUpgrade},
        DefaultBodyLimit, Path as AxumPath, Query, State,
    },
    http::{header, Request, StatusCode},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{delete, get, post, put},
    Json, Router,
};
#[cfg(any(feature = "webui-v2", feature = "webui-legacy"))]
use rust_embed::Embed;
use serde::{Deserialize, Serialize};

use super::agent_catalog;
use super::plugin_plan::{HostPluginPlan, Selection};
use super::runtime_builder::RuntimeBuilder;
use super::runtime_cron::prepare_agent_cron;
#[cfg(test)]
use super::worker_supervisor::report_critical_task_exit;
use super::worker_supervisor::{
    drain_blocking_operations, with_cleanup, ShutdownReport, TrackedWorker, WorkerSupervisor,
};
use super::worker_supervisor::{supervise_workers, WorkerKind};

mod alerts;
mod banner;
mod capabilities;
mod channel_ids;
mod channels;
mod chat;
mod config_api;
mod confirmation;
mod cors;
mod cron;
#[cfg(feature = "webui-v2")]
mod desktop_web;
#[cfg(test)]
mod failure_tests;
mod files;
mod hub;
mod inbound;
mod login;
mod markdown_library;
pub(crate) mod mcp;
mod memory;
mod message_router;
mod outbound;
mod progress;
mod sessions;
mod skills_install;
#[cfg(all(test, unix))]
mod startup_probe;
mod streams;
mod toggles;
mod trajectory;
mod util;
mod web_access;
mod web_push;
mod web_runs;
mod web_sessions;
mod web_projects;
mod web_workbench;
mod websocket;
mod webui;
#[cfg(test)]
mod workers;

use alerts::*;
use banner::*;
use capabilities::*;
use channel_ids::*;
use channels::*;
use chat::*;
use config_api::*;
use confirmation::{ChannelConfirms, ConfirmationService, PendingWsConfirmScope, WsConfirmations};
use cors::*;
use cron::*;
use files::*;
use login::*;
use memory::*;
use outbound::*;
use sessions::*;
use trajectory::*;
use skills_install::*;
use streams::*;
use toggles::*;
use util::*;
use websocket::*;

// ---------------------------------------------------------------------------
// WebSocket event types for structured protocol
// ---------------------------------------------------------------------------

/// Events broadcast from runtime to all connected WebSocket clients
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type")]
enum WsEvent {
    #[serde(rename = "session_bound")]
    SessionBound {
        channel: String,
        client_chat_id: String,
        chat_id: String,
        agent_id: String,
    },
    #[serde(rename = "agent_progress")]
    AgentProgress {
        #[serde(skip_serializing_if = "Option::is_none")]
        channel: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        agent_id: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        chat_id: Option<String>,
        task_id: String,
        progress_type: String,
        tokens_added: u64,
        tools_added: u64,
        total_tokens: u64,
        total_tools: u64,
    },
    /// 任务阶段进度（阶段描述 + 百分比）
    #[serde(rename = "agent_stage")]
    AgentStage {
        #[serde(skip_serializing_if = "Option::is_none")]
        channel: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        agent_id: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        chat_id: Option<String>,
        task_id: String,
        stage: String,
        percent: u8,
    },
    #[serde(rename = "error")]
    Error {
        channel: String,
        agent_id: String,
        chat_id: String,
        message: String,
    },
}

impl WsEvent {
    /// Serialize the event to a JSON string.
    ///
    /// This method is safe because all WsEvent variants contain only
    /// serializable types (String, usize, u64, Vec<String>).
    /// The serialization should never fail, but we handle it gracefully
    /// by returning a fallback error JSON string.
    fn to_json(&self) -> String {
        serde_json::to_string(self).unwrap_or_else(|_| {
            // Fallback: return a minimal error event
            r#"{"type":"error","chat_id":"","message":"Internal serialization error"}"#.to_string()
        })
    }

    /// Create an error event with the given chat_id and message
    fn error(
        agent_id: impl Into<String>,
        chat_id: impl Into<String>,
        message: impl Into<String>,
    ) -> Self {
        WsEvent::Error {
            channel: "ws".to_string(),
            agent_id: agent_id.into(),
            chat_id: chat_id.into(),
            message: message.into(),
        }
    }
}

// ---------------------------------------------------------------------------
// Shared state passed to HTTP/WS handlers
// ---------------------------------------------------------------------------

type ChatPools =
    HashMap<String, tokio::sync::watch::Sender<Option<Arc<blockcell_providers::ProviderPool>>>>;

#[derive(Clone)]
struct GatewayState {
    web_projects: Arc<web_projects::Catalog>,
    chat_pools: Arc<ChatPools>,
    needs_model_setup: bool,
    inbound_tx: mpsc::Sender<InboundMessage>,
    task_manager: TaskManager,
    config: Config,
    /// Serializes all config.json5 read/modify/write transactions.
    config_write_lock: Arc<Mutex<()>>,
    paths: Paths,
    api_token: Option<String>,
    /// Broadcast channel for streaming events to WebSocket clients
    ws_broadcast: broadcast::Sender<String>,
    /// Pending path-confirmation requests waiting for WebUI user response (keyed by request_id)
    pending_confirms: Arc<Mutex<WsConfirmations>>,
    /// Pending path-confirmation requests waiting for a matching non-ws sender reply.
    #[allow(dead_code)]
    pending_channel_confirms: ChannelConfirms,
    /// Default agent memory store handle
    memory_store: Option<MemoryStoreHandle>,
    /// Agent-scoped memory store handles
    memory_stores: Arc<HashMap<String, MemoryStoreHandle>>,
    /// Agent-scoped cron services
    cron_services: Arc<HashMap<String, Arc<CronService>>>,
    /// Tool registry for listing tools
    tool_registry: Arc<ToolRegistry>,
    evaluation: Arc<SkillEvaluation>,
    command_tools: Arc<HashMap<String, Arc<[blockcell_tool_api::ToolSearchEntry]>>>,
    /// Password for WebUI login (configured or auto-generated)
    web_password: String,
    /// Per-client failed login tracking for the public WebUI login endpoint.
    login_rate_limiter: Arc<Mutex<LoginRateLimiter>>,
    web_access: Arc<Mutex<web_access::Sessions>>,
    /// Channel manager for status reporting
    channel_manager: Arc<blockcell_channels::ChannelManager>,
    /// Shared EvolutionService for trigger/delete/status handlers
    evolution_service: Arc<Mutex<EvolutionService>>,
    /// Shared ResponseCache for all agents (for /clear command)
    response_caches: Arc<RwLock<HashMap<String, ResponseCache>>>,
}

impl axum::extract::FromRef<GatewayState> for Arc<ToolRegistry> {
    fn from_ref(state: &GatewayState) -> Self {
        Arc::clone(&state.tool_registry)
    }
}

impl GatewayState {
    fn chat_models(&self, agent: &str) -> Vec<blockcell_providers::PoolEntryStatus> {
        self.chat_pools
            .get(agent)
            .and_then(|sender| sender.borrow().clone())
            .map(|pool| pool.status_summary())
            .unwrap_or_default()
    }

    fn load_config_or_snapshot(&self) -> Config {
        Config::load(&self.paths.config_file()).unwrap_or_else(|_| self.config.clone())
    }
}

struct SkillEvaluation {
    config: Config,
    registry: ToolRegistry,
}

#[cfg(test)]
fn test_evaluation() -> Arc<SkillEvaluation> {
    Arc::new(SkillEvaluation {
        config: Config::default(),
        registry: ToolRegistry::new(),
    })
}

#[derive(Deserialize, Default)]
pub(super) struct AgentScopedQuery {
    #[serde(default)]
    pub agent: Option<String>,
}

fn memory_store_for_agent(
    state: &GatewayState,
    requested: Option<&str>,
) -> std::result::Result<(String, MemoryStoreHandle), String> {
    let agent_id = resolve_requested_agent_id(&state.config, requested)?;
    let store = state
        .memory_stores
        .get(&agent_id)
        .cloned()
        .ok_or_else(|| format!("Memory store not available for agent '{}'", agent_id))?;
    Ok((agent_id, store))
}

fn cron_service_for_agent(
    state: &GatewayState,
    requested: Option<&str>,
) -> std::result::Result<(String, Arc<CronService>), String> {
    let agent_id = resolve_requested_agent_id(&state.config, requested)?;
    let service = state
        .cron_services
        .get(&agent_id)
        .cloned()
        .ok_or_else(|| format!("Cron service not available for agent '{}'", agent_id))?;
    Ok((agent_id, service))
}

/// Create a session clear callback for CommandContext.
/// This callback is used by the /clear command to clear ResponseCache.
///
/// 使用 std::sync::RwLock 而非 tokio::sync::RwLock，使回调完全同步，
/// 避免 handle.block_on() 在 tokio worker 线程中 panic。
fn create_session_clear_callback(
    response_caches: Arc<RwLock<HashMap<String, ResponseCache>>>,
    agent_id: String,
    session_key: String,
) -> Arc<dyn Fn() -> bool + Send + Sync> {
    Arc::new(move || {
        // std::sync::RwLock 的 read() 是同步的，无需 block_on
        if let Ok(caches) = response_caches.read() {
            if let Some(cache) = caches.get(&agent_id) {
                cache.clear_session(&session_key);
                info!(
                    session_key = %session_key,
                    agent_id = %agent_id,
                    "[/clear] ResponseCache cleared"
                );
                true
            } else {
                warn!(
                    agent_id = %agent_id,
                    "[/clear] No ResponseCache found for agent"
                );
                false
            }
        } else {
            warn!("[/clear] ResponseCache RwLock poisoned");
            false
        }
    })
}

// ---------------------------------------------------------------------------
// Bearer token authentication middleware
// ---------------------------------------------------------------------------

async fn auth_middleware(
    State(state): State<GatewayState>,
    mut req: Request<axum::body::Body>,
    next: Next,
) -> Response {
    let token = match &state.api_token {
        Some(t) if !t.is_empty() => t,
        _ => return next.run(req).await,
    };

    let path = req.uri().path();
    if matches!(path, "/v1/health" | "/v1/auth/login" | "/v1/auth/web-login") {
        return next.run(req).await;
    }
    // Browser WebSockets cannot set Authorization. The upgrade handler validates
    // the token carried in the negotiated subprotocol and emits close code 4401.
    if path == "/v1/ws" {
        return next.run(req).await;
    }

    let auth_header = req
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok());

    let authorized_by_header = match auth_header {
        Some(h) if h.starts_with("Bearer ") => secure_eq(&h[7..], token.as_str()),
        _ => false,
    };

    if authorized_by_header {
        next.run(req).await
    } else if let Some(value) = auth_header.and_then(|value| value.strip_prefix("Bearer web2_")) {
        let Some(lease) = state.web_access.lock().await.authenticate(value) else {
            return StatusCode::UNAUTHORIZED.into_response();
        };
        if !web_access::allowed(&req) {
            return StatusCode::FORBIDDEN.into_response();
        }
        req.extensions_mut().insert(lease);
        next.run(req).await
    } else {
        (
            StatusCode::UNAUTHORIZED,
            "Unauthorized: invalid or missing Bearer token",
        )
            .into_response()
    }
}

#[derive(Debug, Eq, PartialEq)]
enum GatewayShutdownCause {
    Signal,
    ServerFailure(String),
}

fn drain_workers(
    handles: Vec<(String, TrackedWorker)>,
    grace: std::time::Duration,
) -> impl std::future::Future<Output = ()> {
    drain_gateway_workers(WorkerSupervisor::new(handles), grace)
}

async fn drain_gateway_workers(workers: WorkerSupervisor, grace: std::time::Duration) {
    let ShutdownReport {
        total,
        aborted,
        failed,
    } = workers.drain(grace).await;
    if failed == 0 {
        info!(total, aborted, "Gateway shutdown complete");
    } else {
        warn!(
            failed,
            total, aborted, "Gateway shutdown completed with task failures"
        );
    }
}

/// Grace period for stopping workers that were started before the gateway
/// became ready. Startup failures must not wait as long as an operator-driven
/// shutdown: nothing has served requests yet.
const STARTUP_ROLLBACK_GRACE: std::time::Duration = std::time::Duration::from_secs(10);

/// How a worker started during startup is supervised once the gateway is ready.
#[derive(Clone, Copy, PartialEq, Eq)]
enum WorkerRole {
    /// Exiting before shutdown is reported as a critical failure.
    Critical,
    /// A channel listener may return normally; a panic is still reported.
    ///
    /// Only constructed when at least one channel feature is compiled.
    #[allow(dead_code)]
    Channel,
    /// Internal loop that is only waited on at shutdown, never supervised.
    Plain,
}

impl From<super::runtime_jobs::JobCriticality> for WorkerRole {
    fn from(role: super::runtime_jobs::JobCriticality) -> Self {
        match role {
            super::runtime_jobs::JobCriticality::Critical => Self::Critical,
            super::runtime_jobs::JobCriticality::Optional => Self::Plain,
        }
    }
}

/// Workers spawned before the gateway can accept requests.
///
/// A failure in any later startup step must stop them: otherwise a half-built
/// entry keeps running against a process that never became ready, and its
/// listeners, registrations and background jobs outlive the failed start.
struct StartupWorkers {
    shutdown_started: Arc<std::sync::atomic::AtomicBool>,
    shutdown: broadcast::Sender<()>,
    workers: Vec<(WorkerRole, String, tokio::task::JoinHandle<()>)>,
}

impl StartupWorkers {
    fn new(
        shutdown_started: Arc<std::sync::atomic::AtomicBool>,
        shutdown: broadcast::Sender<()>,
    ) -> Self {
        Self {
            shutdown_started,
            shutdown,
            workers: Vec::new(),
        }
    }

    fn track(
        &mut self,
        role: WorkerRole,
        name: impl Into<String>,
        handle: tokio::task::JoinHandle<()>,
    ) {
        self.workers.push((role, name.into(), handle));
    }

    /// Stop everything started so far, then return the original startup error.
    ///
    /// The caller returns this error instead of the step result, so a failed
    /// start is reported with the step that failed rather than with a shutdown
    /// diagnostic.
    async fn rollback(&mut self, step: &str, error: anyhow::Error) -> anyhow::Error {
        self.rollback_with_grace(step, error, STARTUP_ROLLBACK_GRACE)
            .await
    }

    async fn rollback_with_grace(
        &mut self,
        step: &str,
        error: anyhow::Error,
        grace: std::time::Duration,
    ) -> anyhow::Error {
        use std::sync::atomic::Ordering;

        let workers = std::mem::take(&mut self.workers);
        let total = workers.len();
        error!(
            step = %step,
            workers = total,
            error = %error,
            "Gateway startup failed before ready; stopping started workers"
        );
        self.shutdown_started.store(true, Ordering::Release);
        let _ = self.shutdown.send(());
        let handles: Vec<(String, TrackedWorker)> = workers
            .into_iter()
            .map(|(_, name, handle)| (name, TrackedWorker::from(handle)))
            .collect();
        drain_workers(handles, grace).await;
        if let Err(cleanup_error) = drain_blocking_operations(grace).await {
            return error.context(format!(
                "Gateway startup rollback failed to drain blocking operations: {cleanup_error:#}"
            ));
        }
        info!(
            step = %step,
            workers = total,
            "Gateway startup rollback complete"
        );
        error
    }

    /// Split the tracked workers by supervision role. Called once, after the
    /// last fallible startup step, so a bind failure can still stop them.
    fn into_roles(
        mut self,
    ) -> (
        Vec<(String, tokio::task::JoinHandle<()>)>,
        Vec<(String, tokio::task::JoinHandle<()>)>,
        Vec<(String, tokio::task::JoinHandle<()>)>,
    ) {
        let mut critical = Vec::new();
        let mut channel = Vec::new();
        let mut plain = Vec::new();
        for (role, name, handle) in std::mem::take(&mut self.workers) {
            match role {
                WorkerRole::Critical => critical.push((name, handle)),
                WorkerRole::Channel => channel.push((name, handle)),
                WorkerRole::Plain => plain.push((name, handle)),
            }
        }
        (critical, channel, plain)
    }
}

impl Drop for StartupWorkers {
    /// A startup future that is cancelled before it reaches a rollback or the
    /// supervision hand-off must not leave workers attached to a process that
    /// never became ready. Rollback and `into_roles` take the tracked workers
    /// out first, so this only fires on an early drop.
    fn drop(&mut self) {
        for (_, name, handle) in &self.workers {
            if !handle.is_finished() {
                warn!(
                    task = %name,
                    "Gateway startup scope dropped before rollback; aborting worker"
                );
                handle.abort_handle().abort();
            }
        }
    }
}

async fn wait_for_gateway_shutdown(
    mut server_failure_rx: mpsc::UnboundedReceiver<String>,
) -> anyhow::Result<GatewayShutdownCause> {
    tokio::select! {
        signal = tokio::signal::ctrl_c() => {
            signal?;
            Ok(GatewayShutdownCause::Signal)
        }
        failure = server_failure_rx.recv() => Ok(GatewayShutdownCause::ServerFailure(
            failure.unwrap_or_else(|| "server failure monitor closed unexpectedly".to_string())
        )),
    }
}

// ---------------------------------------------------------------------------
// Main gateway entry point
// ---------------------------------------------------------------------------

fn gateway_provider_pool(
    config: &Config,
    desktop: bool,
) -> anyhow::Result<Option<Arc<blockcell_providers::ProviderPool>>> {
    let defaults = &config.agents.defaults;
    let first_run = desktop
        && config.runtime_agent.as_deref() == Some("default")
        && defaults.model_pool.is_empty()
        && defaults
            .provider
            .as_deref()
            .is_none_or(|name| name.trim().is_empty())
        && config.get_api_key().is_none();
    match blockcell_providers::create_provider_pool(config) {
        Ok(pool) => Ok(Some(pool)),
        Err(_) if first_run => {
            info!("Desktop is waiting for initial model setup");
            Ok(None)
        }
        Err(error) => Err(error),
    }
}

pub async fn run(
    cli_host: Option<String>,
    cli_port: Option<u16>,
    no_webui: bool,
    distribution: crate::Distribution,
) -> anyhow::Result<()> {
    run_with_plan(
        cli_host,
        cli_port,
        HostPluginPlan::all_compiled()?,
        Selection::default(),
        no_webui,
        distribution,
    )
    .await
}

pub(super) async fn run_with_plan(
    cli_host: Option<String>,
    cli_port: Option<u16>,
    host_plan: HostPluginPlan,
    default_agent_selection: Selection<'_>,
    no_webui: bool,
    distribution: crate::Distribution,
) -> anyhow::Result<()> {
    let no_webui = no_webui || !cfg!(any(feature = "webui-v2", feature = "webui-legacy"));
    let mut paths = Paths::new();
    let web_projects = Arc::new(web_projects::Catalog::Configured(Arc::new(web_projects::load()?)));
    let _host_activity = blockcell_core::host_activity::HostActivityGuard::shared(&paths)?;
    super::env_file::ensure_and_load_blockcell_env(&paths)?;
    let mut config = Config::load_or_default(&paths)?;
    paths.apply_workspace_config(&config.agents.defaults.workspace);
    let host_plan = host_plan.restricted_by_config(&config)?;
    debug!(
        selected = ?host_plan.selected_ids().collect::<Vec<_>>(),
        "Resolved host plugin selection"
    );
    let resolved_agents = config
        .resolved_agents()
        .into_iter()
        .map(|agent| {
            let selection = if agent.id == "default" {
                default_agent_selection
            } else {
                Selection::default()
            };
            let plan = host_plan.configured_agent(&agent.id, selection)?;
            Ok((agent, plan))
        })
        .collect::<anyhow::Result<Vec<_>>>()?;

    // Ensure autoUpgrade.manifestUrl has a value (migrates old configs with empty string)
    if config.auto_upgrade.manifest_url.is_empty() {
        config.auto_upgrade.manifest_url =
            "https://github.com/blockcell-labs/blockcell/releases/latest/download/manifest.json"
                .to_string();
        let _ = super::host_config::save(&config, &paths.config_file());
    }

    // Auto-generate and persist node_alias if not set (short 8-char hex, e.g. "54c6be7b").
    // This becomes the stable display name for this node in the community hub.
    if config.community_hub.node_alias.is_none() {
        let alias = uuid::Uuid::new_v4().to_string().replace('-', "")[..8].to_string();
        config.community_hub.node_alias = Some(alias.clone());
        if let Err(e) = super::host_config::save(&config, &paths.config_file()) {
            warn!("Failed to persist node_alias to config.json5: {}", e);
        } else {
            info!(node_alias = %alias, "Generated and persisted node_alias to config.json5");
        }
    }

    // If Community Hub is configured but apiKey is missing/empty, auto-register and persist.
    if let Some(hub_url) = config.community_hub_url() {
        if config.community_hub_api_key().is_none() {
            let register_url = format!("{}/v1/auth/register", hub_url.trim_end_matches('/'));
            let name = config
                .community_hub
                .node_alias
                .clone()
                .unwrap_or_else(|| "blockcell-gateway".to_string());

            let client = reqwest::Client::builder()
                .timeout(std::time::Duration::from_secs(15))
                .build()
                .unwrap_or_default();

            let body = serde_json::json!({
                "name": name,
                "email": null,
                "github_id": null,
            });

            match client.post(&register_url).json(&body).send().await {
                Ok(resp) => {
                    let status = resp.status();
                    let text = resp.text().await.unwrap_or_default();
                    if status.is_success() {
                        if let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) {
                            if let Some(api_key) = v.get("api_key").and_then(|x| x.as_str()) {
                                if !api_key.trim().is_empty() {
                                    config.community_hub.api_key = Some(api_key.trim().to_string());
                                    if let Err(e) =
                                        super::host_config::save(&config, &paths.config_file())
                                    {
                                        warn!(error = %e, "Failed to persist community hub apiKey to config file");
                                    } else {
                                        info!("Registered with Community Hub and persisted apiKey to config");
                                    }
                                }
                            }
                        }
                    } else {
                        warn!(status = %status, body = %text, "Community Hub register failed");
                    }
                }
                Err(e) => {
                    warn!(error = %e, "Failed to register with Community Hub");
                }
            }
        }
    }

    // Resolve host/port: CLI args override config values
    let host = cli_host.unwrap_or_else(|| config.gateway.host.clone());
    let port = cli_port.unwrap_or(config.gateway.port);

    // Auto-generate and persist api_token if not configured or empty.
    // This ensures a stable token across restarts without manual setup.
    let needs_token = config
        .gateway
        .api_token
        .as_deref()
        .map(|t| t.trim().is_empty())
        .unwrap_or(true);
    if needs_token {
        let env_token = std::env::var("BLOCKCELL_API_TOKEN")
            .ok()
            .filter(|t| !t.trim().is_empty());
        if let Some(token) = env_token {
            // Use env var but don't persist — user manages it externally
            config.gateway.api_token = Some(token);
        } else {
            // Generate a 64-char token (bc_ + 4×UUID hex = 3+32*4=131 chars, take first 61 for bc_+61=64)
            let raw = format!(
                "{}{}{}{}",
                uuid::Uuid::new_v4().to_string().replace('-', ""),
                uuid::Uuid::new_v4().to_string().replace('-', ""),
                uuid::Uuid::new_v4().to_string().replace('-', ""),
                uuid::Uuid::new_v4().to_string().replace('-', ""),
            );
            let generated = format!("bc_{}", &raw[..61]);
            config.gateway.api_token = Some(generated);
            if let Err(e) = super::host_config::save(&config, &paths.config_file()) {
                warn!(
                    "Failed to persist auto-generated apiToken to config.json5: {}",
                    e
                );
            } else {
                info!("Auto-generated apiToken persisted to config.json5");
            }
        }
    }

    // Enforce simplified routing invariant:
    // every enabled external channel must be bound to exactly one owner agent.
    validate_channel_owner_bindings(&config, &host_plan.selected_channels())?;

    info!(host = %host, port = port, "Starting blockcell gateway");

    let (server_failure_tx, server_failure_rx) = mpsc::unbounded_channel::<String>();
    let shutdown_started = Arc::new(std::sync::atomic::AtomicBool::new(false));

    // ── Create message bus ──
    let bus = MessageBus::new(100);
    let ((inbound_tx, inbound_rx), (outbound_tx, outbound_rx)) = bus.split();

    // ── Create WebSocket broadcast channel ──
    let (ws_broadcast_tx, _) = broadcast::channel::<String>(1000);

    // ── Create shutdown channel ──
    let (shutdown_tx, _) = broadcast::channel::<()>(1);

    // Every worker started from here on belongs to the startup scope: if a later
    // step fails, the entry must stop them instead of leaving them detached.
    let mut startup = StartupWorkers::new(Arc::clone(&shutdown_started), shutdown_tx.clone());

    // ── Create progress channel for agent execution updates ──
    let (progress_tx, progress_rx) = mpsc::channel::<blockcell_agent::AgentProgress>(100);

    // ── Create shared task manager with workspace and progress channel ──
    let (task_manager, cleanup_handle) = super::task_services::start_task_services(
        super::runtime_jobs::JobEntry::Gateway,
        &paths,
        progress_tx,
        &shutdown_tx,
    )
    .await;
    startup.track(WorkerRole::Plain, "cleanup_loop", cleanup_handle);

    // ── Bridge progress events to WebSocket broadcast + Channel forwarding ──
    let ws_broadcast_for_progress = ws_broadcast_tx.clone();
    let task_manager_for_progress = task_manager.clone();
    let outbound_tx_for_progress = outbound_tx.clone();
    let progress_handle = tokio::spawn(progress::forward_progress(
        progress_rx,
        task_manager_for_progress,
        ws_broadcast_for_progress,
        outbound_tx_for_progress,
        shutdown_tx.subscribe(),
    ));
    startup.track(WorkerRole::Plain, "progress", progress_handle);

    let mcp_manager = if mcp::is_desktop() {
        Arc::new(blockcell_tools::mcp::manager::McpManager::desktop())
    } else {
        match agent_catalog::load_gateway_mcp(&paths, resolved_agents.iter().map(|(_, plan)| plan))
            .await
        {
            Ok(manager) => manager,
            Err(error) => return Err(startup.rollback("mcp manager", error).await),
        }
    };

    // ── Create tool registry (shared for listing tools) ──
    let host_registry = match super::agent_catalog::build_host_tool_registry(
        &host_plan,
        &config,
        Some(&mcp_manager),
    )
    .await
    {
        Ok(mut registry) => {
            if let Some(live) = &mcp_manager.live {
                live.bind(
                    &mut registry,
                    "",
                    agent_catalog::ToolExecution::Host(&host_plan).allows_mcp(),
                    vec![],
                    vec![],
                );
            }
            Arc::new(registry)
        }
        Err(error) => return Err(startup.rollback("host tool catalog", error).await),
    };
    let tool_registry_shared = host_registry;

    let confirmations = ConfirmationService::default();
    confirmations.ws.lock().await.streams.start(ws_broadcast_tx.subscribe());
    let (confirm_tx, confirm_rx) = mpsc::channel(16);
    let confirm_handler_handle = tokio::spawn(confirmations.clone().run(
        confirm_rx,
        ws_broadcast_tx.clone(),
        outbound_tx.clone(),
        shutdown_tx.subscribe(),
    ));
    startup.track(WorkerRole::Plain, "confirm_handler", confirm_handler_handle);

    let mut caches = HashMap::new();
    let mut runtime_senders = HashMap::new();
    let mut agent_memory_stores = HashMap::new();
    let mut evaluation = None;
    let mut command_tools = HashMap::new();
    let mut cron_services_map = HashMap::new();
    let mut residents = Vec::with_capacity(resolved_agents.len());
    let mut chat_pools = ChatPools::new();
    let mut needs_model_setup = false;
    for (agent, plan) in &resolved_agents {
        let id = &agent.id;
        let setup = async {
            let (agent_config, agent_paths) =
                super::runtime_builder::resolve_agent(&config, &paths, id)?;
            agent_paths.ensure_dirs()?;
            let pool = gateway_provider_pool(&agent_config, mcp::is_desktop())?
                .unwrap_or_else(|| {
                    needs_model_setup = true;
                    blockcell_providers::ProviderPool::from_entries(Vec::new())
                });
            let mut prepared = RuntimeBuilder::Gateway
                .prepare(id, plan, &agent_config, &agent_paths, &pool, &mcp_manager)
                .await?;
            let (sender, receiver) = tokio::sync::watch::channel(
                (!agent_config.agents.defaults.model_pool.is_empty()).then_some(pool),
            );
            prepared.runtime.bind_chat_pool(receiver);
            chat_pools.insert(id.clone(), sender);
            Ok::<_, anyhow::Error>((prepared, agent_config, agent_paths))
        }
        .await;
        let (mut prepared, agent_config, agent_paths) = match setup {
            Ok(setup) => setup,
            Err(error) => return Err(startup.rollback("agent runtime", error).await),
        };
        let cron = match prepare_agent_cron(
            plan,
            &agent_config,
            agent_paths,
            (id != "default").then_some(id.as_str()),
            inbound_tx.clone(),
            Some(prepared.runtime.event_emitter_handle()),
        )
        .await
        {
            Ok(cron) => cron,
            Err(error) => return Err(startup.rollback("agent cron", error).await),
        };
        if let Some(registry) = prepared.evaluation.take() {
            evaluation = Some(Arc::new(SkillEvaluation {
                config: agent_config,
                registry,
            }));
        }
        residents.push((prepared, cron));
    }
    let Some(evaluation) = evaluation else {
        return Err(startup
            .rollback(
                "default agent",
                anyhow::anyhow!("Missing default agent assembly"),
            )
            .await);
    };
    for (prepared, _) in &mut residents {
        prepared
            .bind_resident(
                &task_manager,
                outbound_tx.clone(),
                confirm_tx.clone(),
                ws_broadcast_tx.clone(),
            )
            .await;
    }
    for (mut prepared, cron) in residents {
        let id = prepared.id.clone();
        let (sender, receiver) = mpsc::channel(100);
        runtime_senders.insert(id.clone(), sender);
        command_tools.insert(id.clone(), prepared.runtime.command_tools());
        caches.insert(id.clone(), prepared.runtime.response_cache().clone());
        info!(agent_id = %id, "ResponseCache registered for /clear command");
        if let Some(store) = prepared.memory.take() {
            agent_memory_stores.insert(id.clone(), store);
        }
        if let Some(service) = &cron {
            cron_services_map.insert(id, service.clone());
        }
        prepared.start(receiver, cron, &shutdown_tx, |name, role, handle| {
            startup.track(role.into(), name, handle)
        });
    }
    let response_caches = Arc::new(RwLock::new(caches));
    let default_memory_store_handle = agent_memory_stores.get("default").cloned();

    // ── Create channel manager for outbound dispatch ──
    let mut channel_manager = ChannelManager::assemble(
        config.clone(),
        paths.clone(),
        inbound_tx.clone(),
        &host_plan.selected_channels(),
    );

    if let Err(error) = super::runtime_jobs::start_process_jobs(
        super::runtime_jobs::ProcessJobContext {
            inbound: Some(&inbound_tx),
            host: &host_plan,
            config: &config,
            paths: &paths,
            pool: None,
            shutdown: &shutdown_tx,
            entry: super::runtime_jobs::JobEntry::Gateway,
        },
        |job, handle| {
            startup.track(job.criticality.into(), job.worker_name, handle);
        },
    ) {
        return Err(startup.rollback("process jobs", error).await);
    }

    if let Some(handle) = hub::start(&config, &host, port, shutdown_tx.subscribe()) {
        startup.track(WorkerRole::Plain, "hub_heartbeat", handle);
    }

    let (filtered_inbound_tx, filtered_inbound_rx) = mpsc::channel(100);
    let command_tools = Arc::new(command_tools);
    let router = message_router::MessageRouter {
        config: config.clone(),
        paths: paths.clone(),
        task_manager: task_manager.clone(),
        tools: command_tools.clone(),
        caches: response_caches.clone(),
        channels: confirmations.channels.clone(),
        outbound: outbound_tx.clone(),
    };
    let interceptor_handle =
        tokio::spawn(router.run(inbound_rx, filtered_inbound_tx, shutdown_tx.subscribe()));
    startup.track(WorkerRole::Plain, "interceptor", interceptor_handle);

    // ── Spawn runtime dispatcher ──
    let dispatcher_handle = tokio::spawn(inbound::dispatch_runtime_inbound_with_events(
        config.clone(),
        runtime_senders.clone(),
        filtered_inbound_rx,
        shutdown_tx.subscribe(),
        Some(ws_broadcast_tx.clone()),
    ));
    startup.track(WorkerRole::Plain, "dispatcher", dispatcher_handle);

    // Wrap channel_manager in Arc so it can be shared between the outbound bridge and gateway state
    let channel_tasks = channel_manager.prepare_listeners(&shutdown_tx, None);
    let channel_manager = Arc::new(channel_manager);

    // Outbound → WS broadcast bridge + external channel dispatch
    let ws_broadcast_for_bridge = ws_broadcast_tx.clone();
    let outbound_shutdown_rx = shutdown_tx.subscribe();
    let channel_manager_for_bridge = Arc::clone(&channel_manager);
    let outbound_handle = tokio::spawn(async move {
        outbound_to_ws_bridge(
            outbound_rx,
            ws_broadcast_for_bridge,
            channel_manager_for_bridge,
            outbound_shutdown_rx,
        )
        .await;
    });
    startup.track(WorkerRole::Plain, "outbound", outbound_handle);

    for task in channel_tasks {
        let failure = task.critical.then(|| server_failure_tx.clone());
        startup.track(
            WorkerRole::Channel,
            task.label.clone(),
            tokio::spawn(async move {
                if let Err(error) = task.run.await {
                    tracing::error!(listener = %task.label, %error, "Channel listener failed");
                    if let Some(failure) = failure {
                        let _ = failure
                            .send(format!("Channel listener failed: {}: {error}", task.label));
                    }
                }
            }),
        );
    }

    // ── Build HTTP/WebSocket server ──
    // Guarantee api_token is Some and non-empty — defensive fallback in case auto-gen above
    // somehow produced None or empty (e.g. env var was whitespace-only).
    if config
        .gateway
        .api_token
        .as_deref()
        .map(|t| t.trim().is_empty())
        .unwrap_or(true)
    {
        let raw = format!(
            "{}{}{}{}",
            uuid::Uuid::new_v4().to_string().replace('-', ""),
            uuid::Uuid::new_v4().to_string().replace('-', ""),
            uuid::Uuid::new_v4().to_string().replace('-', ""),
            uuid::Uuid::new_v4().to_string().replace('-', ""),
        );
        let fallback = format!("bc_{}", &raw[..61]);
        warn!("api_token was missing/empty before building GatewayState; using in-memory fallback");
        config.gateway.api_token = Some(fallback);
    }
    let api_token = config.gateway.api_token.clone();

    // Determine WebUI login password:
    // - If gateway.webuiPass is set in config → use it (stable across restarts)
    // - Otherwise → generate a random temp password printed at startup (NOT saved)
    let (web_password, webui_pass_is_temp) = match &config.gateway.webui_pass {
        Some(p) if !p.is_empty() => (p.clone(), false),
        _ => {
            let tmp = generate_temp_password();
            (tmp, true)
        }
    };

    let is_exposed = host == "0.0.0.0" || host == "::";

    // Create a shared EvolutionService for the HTTP handlers (trigger, delete, status).
    // This is separate from the one inside AgentRuntime but shares the same disk records.
    // 从 Config.evolution 转换配置，而非使用默认值
    let evo_service_config: EvolutionServiceConfig = config.evolution.clone().into();
    let shared_evo_service = Arc::new(Mutex::new(EvolutionService::new(
        paths.skills_dir(),
        evo_service_config,
    )));

    shared_evo_service.lock().await.sync_tool_names(
        &blockcell_runtime_api::skills::SkillToolSnapshot {
            known: blockcell_tools::BuiltinToolCatalog::known_tool_names()
                .map(str::to_owned)
                .collect(),
            available: tool_registry_shared.tool_names().into_iter().collect(),
            ..Default::default()
        },
    );
    if let Some(live) = &mcp_manager.live {
        mcp::start(live, &paths);
    }
    let gateway_state = GatewayState {
        web_projects,
        chat_pools: Arc::new(chat_pools),
        needs_model_setup,
        inbound_tx: inbound_tx.clone(),
        task_manager,
        config: config.clone(),
        config_write_lock: Arc::new(Mutex::new(())),
        paths: paths.clone(),
        api_token: api_token.clone(),
        ws_broadcast: ws_broadcast_tx.clone(),
        pending_confirms: confirmations.ws,
        pending_channel_confirms: confirmations.channels,
        memory_store: default_memory_store_handle.clone(),
        memory_stores: Arc::new(agent_memory_stores),
        cron_services: Arc::new(cron_services_map),
        tool_registry: tool_registry_shared,
        command_tools,
        evaluation,
        web_password: web_password.clone(),
        login_rate_limiter: Arc::new(Mutex::new(LoginRateLimiter::default())),
        web_access: Default::default(),
        channel_manager: Arc::clone(&channel_manager),
        evolution_service: shared_evo_service,
        response_caches: response_caches.clone(),
    };

    let app = Router::new();
    #[cfg(feature = "webui-legacy")]
    let app = app.route(
        "/v1/auth/login",
        post(handle_login).layer(DefaultBodyLimit::max(8192)),
    );
    let app = app
        .route(
            "/v1/auth/web-login",
            get(login_challenge)
                .post(handle_login)
                .layer(DefaultBodyLimit::max(8192)),
        )
        .route("/v1/web-access", get(web_access::list).post(web_access::revoke))
        .route("/v1/web-agents", get(web_access::agents))
        // P0: Core
        .route("/v1/chat", post(handle_chat))
        .route("/v1/health", get(handle_health))
        .route("/v1/tasks", get(handle_tasks))
        .route("/v1/token-usage", get(handle_token_usage))
        .route("/v1/session-stats", get(handle_session_stats))
        .route("/v1/session-trajectory", get(handle_trajectory))
        .route("/v1/web-runs", get(web_runs::list))
        .route("/v1/web-sessions/search", post(web_sessions::search).layer(DefaultBodyLimit::max(32768)))
        .route("/v1/web-sessions/remove", post(web_sessions::remove).layer(DefaultBodyLimit::max(4096)))
        .route(
            "/v1/web-push",
            get(web_push::config)
                .post(web_push::manage)
                .layer(DefaultBodyLimit::max(8192)),
        )
        .route(
            "/v1/tasks/:id",
            get(handle_task_get).delete(handle_task_delete),
        )
        .route("/v1/tasks/:id/cancel", post(handle_task_cancel))
        .route("/v1/ws", get(handle_ws_upgrade))
        // P0: Sessions
        .route("/v1/sessions", get(handle_sessions_list))
        .route("/v1/web-projects", get(web_projects::list))
        .route("/v1/web-projects/:id/workbench", get(web_workbench::handle))
        .route(
            "/v1/sessions/:id",
            get(handle_session_get).delete(handle_session_delete),
        )
        .route("/v1/sessions/:id/rename", put(handle_session_rename))
        .route("/v1/sessions/:id/outline", get(handle_session_outline))
        // P1: Config
        .route(
            "/v1/config",
            get(handle_config_get)
                .put(handle_config_update)
                .patch(handle_config_patch),
        )
        .route(
            "/v1/config/raw",
            get(handle_config_raw_get).put(handle_config_raw_put),
        )
        .route("/v1/config/reload", post(handle_config_reload))
        .route(
            "/v1/config/plugins",
            get(handle_plugin_catalog).put(handle_plugin_selection),
        )
        .route("/v1/config/provider-presets", get(handle_provider_presets))
        .route("/v1/config/provider-models", post(handle_provider_models))
        .route(
            "/v1/config/test-provider",
            post(handle_config_test_provider),
        )
        // Scheduled Ghost maintenance
        .route(
            "/v1/ghost/config",
            get(handle_ghost_config_get).put(handle_ghost_config_update),
        )
        .route("/v1/ghost/activity", get(handle_ghost_activity))
        .route("/v1/ghost/metrics", get(handle_ghost_metrics))
        .route(
            "/v1/ghost/model-options",
            get(handle_ghost_model_options_get),
        )
        // P1: Memory
        .route(
            "/v1/memory",
            get(handle_memory_list).post(handle_memory_create),
        )
        .route("/v1/memory/stats", get(handle_memory_stats))
        .route("/v1/memory/review", post(handle_memory_review))
        .route(
            "/v1/knowledge/documents",
            post(markdown_library::handle).layer(DefaultBodyLimit::max(7 * 1024 * 1024)),
        )
        .route("/v1/memory/:id", delete(handle_memory_delete))
        // P1: Tools / Skills / Evolution / Stats
        .route("/v1/tools", get(handle_tools))
        .route("/v1/skills", get(handle_skills))
        .route(
            "/v1/desktop/mcp",
            post(mcp::handle)
                .layer::<_, std::convert::Infallible>(axum::Extension(mcp_manager.clone()))
                .layer(DefaultBodyLimit::max(256 * 1024)),
        )
        .route("/v1/skills/search", post(handle_skills_search))
        .route("/v1/evolution", get(handle_evolution))
        .route(
            "/v1/evolution/tool-evolutions",
            get(handle_evolution_tool_evolutions),
        )
        .route("/v1/evolution/summary", get(handle_evolution_summary))
        .route("/v1/evolution/trigger", post(handle_evolution_trigger))
        .route("/v1/evolution/test", post(handle_evolution_test))
        .route(
            "/v1/evolution/test-suggest",
            post(handle_evolution_test_suggest),
        )
        .route(
            "/v1/evolution/versions/:skill",
            get(handle_evolution_versions),
        )
        .route(
            "/v1/evolution/tool-versions/:id",
            get(handle_evolution_tool_versions),
        )
        .route(
            "/v1/evolution/:id",
            get(handle_evolution_detail).delete(handle_evolution_delete),
        )
        .route("/v1/evolution/:id/stop", post(handle_evolution_stop))
        .route("/v1/evolution/:id/resume", post(handle_evolution_resume))
        .route("/v1/channels/status", get(handle_channels_status))
        .route("/v1/channels", get(handle_channels_list))
        .route("/v1/channels/:id", put(handle_channel_update))
        .route("/v1/channels/:id/config", put(handle_channel_config_update))
        .route("/v1/channel-owners", get(handle_channel_owners_get))
        .route(
            "/v1/channel-owners/:channel",
            put(handle_channel_owner_put).delete(handle_channel_owner_delete),
        )
        .route(
            "/v1/channel-owners/:channel/accounts/:account_id",
            put(handle_channel_account_owner_put).delete(handle_channel_account_owner_delete),
        )
        .route("/v1/skills/:name", delete(handle_skill_delete))
        .route("/v1/hub/skills", get(handle_hub_skills))
        .route(
            "/v1/hub/skills/:name/install",
            post(handle_hub_skill_install),
        )
        .route(
            "/v1/skills/install-external",
            post(handle_skill_install_external),
        )
        .route("/v1/stats", get(handle_stats))
        // P1: Cron
        .route("/v1/cron", get(handle_cron_list).post(handle_cron_create))
        .route(
            "/v1/cron/inbox",
            get(handle_cron_inbox).put(handle_cron_read),
        )
        .route(
            "/v1/cron/:id",
            delete(handle_cron_delete).put(handle_cron_update),
        )
        .route("/v1/cron/:id/run", post(handle_cron_run))
        .route("/v1/cron/:id/runs/:run_id", get(handle_cron_output))
        // Toggles
        .route(
            "/v1/toggles",
            get(handle_toggles_get).put(handle_toggles_update),
        )
        // P2: Alerts
        .route(
            "/v1/alerts",
            get(handle_alerts_list).post(handle_alerts_create),
        )
        .route("/v1/alerts/history", get(handle_alerts_history))
        .route(
            "/v1/alerts/:id",
            put(handle_alerts_update).delete(handle_alerts_delete),
        )
        // P2: Streams
        .route("/v1/streams", get(handle_streams_list))
        .route("/v1/streams/restore", post(handle_streams_restore))
        .route("/v1/streams/:id", delete(handle_stream_delete))
        .route("/v1/streams/:id/data", get(handle_stream_data))
        // Persona files (AGENTS.md, SOUL.md, USER.md, etc.)
        .route("/v1/persona/files", get(handle_persona_list))
        .route(
            "/v1/persona/file",
            get(handle_persona_read).put(handle_persona_write),
        )
        // Pool status
        .route("/v1/pool/status", get(handle_pool_status))
        .route("/v1/git/commit-message", post(handle_git_commit_message))
        // P2: Files
        .route("/v1/files", get(handle_files_list))
        .route("/v1/files/content", get(handle_files_content))
        .route("/v1/files/markdown", post(handle_markdown_document).layer(DefaultBodyLimit::max(4 * 1024 * 1024)))
        .route(
            "/v1/files/preview",
            post(handle_preview).layer(DefaultBodyLimit::max(16 * 1024)),
        )
        .route("/v1/files/download", get(handle_files_download))
        .route("/v1/files/serve", get(handle_files_serve))
        .route(
            "/v1/files/upload",
            post(handle_files_upload).layer(DefaultBodyLimit::max(MAX_FILE_UPLOAD_BODY_BYTES)),
        );
    let bind_addr = format!("{}:{}", host, port);
    #[cfg(all(test, unix))]
    if let Err(error) = startup_probe::checkpoint("before_api", None).await {
        return Err(startup.rollback("api checkpoint", error).await);
    }
    let listener = match tokio::net::TcpListener::bind(&bind_addr).await {
        Ok(listener) => listener,
        Err(error) => return Err(startup.rollback("api listener", error.into()).await),
    };
    #[cfg(feature = "webui-v2")]
    let app = desktop_web::attach(app, &gateway_state, shutdown_tx.subscribe()).await;
    let app = app
        .layer(middleware::from_fn_with_state(
            gateway_state.clone(),
            auth_middleware,
        ))
        .layer(build_api_cors_layer(&config))
        .with_state(gateway_state)
        .merge(blockcell_channels::webhook_router(channel_manager.clone()));

    // ── WebUI static file server (embedded via rust-embed) ──
    // `--no-webui` 时整块跳过：桌面端的 sidecar 不需要它，而它监听的是 config
    // 里固定的 webuiPort，两个实例同时开就会撞端口把整个网关拉进回滚。
    let webui_host = config.gateway.webui_host.clone();
    let webui_port = config.gateway.webui_port;
    let webui_bind = format!("{}:{}", webui_host, webui_port);
    let webui_app = webui::router(&config, listener.local_addr().map_or(port, |addr| addr.port()));
    #[cfg(all(test, unix))]
    if !no_webui {
        if let Err(error) =
            startup_probe::checkpoint("before_webui", listener.local_addr().ok()).await
        {
            return Err(startup.rollback("webui checkpoint", error).await);
        }
    }
    let webui_listener = if no_webui {
        None
    } else {
        match tokio::net::TcpListener::bind(&webui_bind).await {
            Ok(listener) => Some(listener),
            Err(error) => return Err(startup.rollback("webui listener", error.into()).await),
        }
    };

    if distribution == crate::Distribution::Standalone {
        if let Some(handle) = super::upgrade::spawn_auto_upgrade_if_enabled(
            config.clone(),
            paths.clone(),
            shutdown_tx.subscribe(),
        ) {
            startup.track(WorkerRole::Plain, "auto_upgrade", handle);
        }
    }

    // Both listeners are bound before either server starts, so a failed bind
    // cannot leave the API reachable from an entry that never becomes ready.
    let http_shutdown_rx = shutdown_tx.subscribe();
    let http_failure_tx = server_failure_tx.clone();
    let http_handle = tokio::spawn(async move {
        let result = axum::serve(
            listener,
            app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .with_graceful_shutdown(async move {
            let mut rx = http_shutdown_rx;
            let _ = rx.recv().await;
        })
        .await;
        let message = match result {
            Ok(()) => "HTTP server stopped unexpectedly".to_string(),
            Err(error) => format!("HTTP server failed: {error}"),
        };
        if !http_failure_tx.is_closed() {
            error!(message = %message);
            let _ = http_failure_tx.send(message);
        }
    });

    let webui_shutdown_rx = shutdown_tx.subscribe();
    let webui_failure_tx = server_failure_tx.clone();
    let webui_port = webui_listener
        .as_ref()
        .and_then(|listener| listener.local_addr().ok())
        .map_or(webui_port, |addr| addr.port());
    let webui_handle = webui_listener.map(|webui_listener| {
        tokio::spawn(async move {
            let result = axum::serve(webui_listener, webui_app)
                .with_graceful_shutdown(async move {
                    let mut rx = webui_shutdown_rx;
                    let _ = rx.recv().await;
                })
                .await;
            let message = match result {
                Ok(()) => "WebUI server stopped unexpectedly".to_string(),
                Err(error) => format!("WebUI server failed: {error}"),
            };
            if !webui_failure_tx.is_closed() {
                error!(message = %message);
                let _ = webui_failure_tx.send(message);
            }
        })
    });
    // ── Supervise the workers started above ──
    // Supervision happens after both listeners bind so that a bind failure can
    // still stop every worker instead of leaving it detached from a process that
    // never becomes ready.
    let (critical_workers, channel_workers, plain_workers) = startup.into_roles();
    let runtime_handles = supervise_workers(
        WorkerKind::Critical,
        critical_workers,
        &server_failure_tx,
        &shutdown_started,
    );
    let channel_handles = supervise_workers(
        WorkerKind::ChannelListener,
        channel_workers,
        &server_failure_tx,
        &shutdown_started,
    );
    let mut handles: Vec<(String, TrackedWorker)> =
        vec![("http_server".to_string(), TrackedWorker::from(http_handle))];
    if let Some(webui_handle) = webui_handle {
        handles.push((
            "webui_server".to_string(),
            TrackedWorker::from(webui_handle),
        ));
    }
    handles.extend(
        plain_workers
            .into_iter()
            .map(|(name, handle)| (name, TrackedWorker::from(handle))),
    );
    handles.extend(runtime_handles);
    handles.extend(channel_handles);
    drop(server_failure_tx);

    // From here the entry owns these workers until the drain finishes. Dropping
    // the set (a cancelled entry) aborts whatever is still running.
    let workers = WorkerSupervisor::new(handles);

    // ── Print beautiful startup banner ──
    print_startup_banner(
        &config,
        &channel_manager,
        &host,
        &webui_host,
        webui_port,
        &web_password,
        webui_pass_is_temp,
        is_exposed,
        &bind_addr,
        no_webui,
    );

    // ── Wait for shutdown signal or a critical server failure ──
    let result = match wait_for_gateway_shutdown(server_failure_rx).await {
        Err(error) => Err(error),
        Ok(GatewayShutdownCause::Signal) => {
            info!("Shutdown signal received, draining tasks...");
            Ok(())
        }
        Ok(GatewayShutdownCause::ServerFailure(message)) => {
            error!(message = %message, "Critical server stopped; shutting down gateway");
            Err(anyhow::anyhow!(message))
        }
    };

    shutdown_started.store(true, std::sync::atomic::Ordering::Release);
    let _ = shutdown_tx.send(());
    drop(confirm_tx);
    drop(inbound_tx);
    // Drop local services that still hold inbound_tx clones so runtime can observe
    // channel closure and exit promptly.

    let budget = std::time::Duration::from_secs(30);
    drain_gateway_workers(workers, budget).await;
    let cleanup = drain_blocking_operations(budget).await;
    info!("Gateway stopped");
    with_cleanup(result, cleanup)
}

#[cfg(test)]
mod tests {
    use super::*;
    use blockcell_agent::task_manager::TaskStatus;

    #[test]
    fn desktop_first_run_serves_settings_until_a_model_is_configured() {
        let mut config = Config::default().config_for_agent("default").unwrap();
        assert!(gateway_provider_pool(&config, false).is_err());
        assert!(gateway_provider_pool(&config, true).unwrap().is_none());

        config.agents.defaults.provider = Some("missing".into());
        assert!(gateway_provider_pool(&config, true).is_err());

        config.agents.defaults.provider = Some("ollama".into());
        config.agents.defaults.model = "local-model".into();
        let pool = gateway_provider_pool(&config, true).unwrap().unwrap();
        assert!(pool.acquire().is_some());
    }

    #[test]
    fn test_progress_throttle_cleanup_removes_terminal_or_missing_tasks() {
        let mut forwarded = HashMap::from([
            ("running-task".to_string(), 20),
            ("failed-task".to_string(), 40),
            ("missing-task".to_string(), 60),
        ]);

        retain_active_progress_throttle_entries(&mut forwarded, |task_id| match task_id {
            "running-task" => Some(TaskStatus::Running),
            "failed-task" => Some(TaskStatus::Failed),
            _ => None,
        });

        assert_eq!(forwarded.len(), 1);
        assert_eq!(forwarded.get("running-task"), Some(&20));
    }

    #[test]
    fn test_stage_progress_throttle_removes_terminal_task_before_100_percent() {
        let mut forwarded = HashMap::from([("failed-task".to_string(), 40)]);

        let should_forward = update_stage_progress_throttle(
            &mut forwarded,
            "failed-task",
            45,
            20,
            Some(&TaskStatus::Failed),
        );

        assert!(!should_forward);
        assert!(!forwarded.contains_key("failed-task"));
    }

    #[test]
    fn test_stage_progress_throttle_forwards_completed_100_percent_and_cleans() {
        let mut forwarded = HashMap::from([("done-task".to_string(), 80)]);

        let should_forward = update_stage_progress_throttle(
            &mut forwarded,
            "done-task",
            100,
            20,
            Some(&TaskStatus::Completed),
        );

        assert!(should_forward);
        assert!(!forwarded.contains_key("done-task"));
    }

    #[test]
    fn test_validate_channel_owner_bindings_requires_owner_for_enabled_channel() {
        let mut config = Config::default();
        config.channels.telegram.enabled = true;
        validate_channel_owner_bindings(&config, &[]).expect("excluded channels need no owner");
        config.channels.telegram.token = "token".to_string();

        let err = validate_channel_owner_bindings(&config, blockcell_channels::CHANNEL_NAMES)
            .expect_err("enabled external channel without owner should fail");
        assert!(
            err.to_string().contains("has no owner agent"),
            "unexpected error: {}",
            err
        );
    }

    #[test]
    fn test_validate_channel_owner_bindings_requires_existing_agent() {
        let mut config = Config::default();
        config.channels.telegram.enabled = true;
        config.channels.telegram.token = "token".to_string();
        config
            .channel_owners
            .insert("telegram".to_string(), "ghost-agent".to_string());

        let err = validate_channel_owner_bindings(&config, blockcell_channels::CHANNEL_NAMES)
            .expect_err("owner must exist in agents.list or default fallback");
        assert!(
            err.to_string().contains("does not exist in agents.list"),
            "unexpected error: {}",
            err
        );
    }

    #[test]
    fn test_validate_channel_owner_bindings_accepts_complete_account_owner_coverage() {
        let mut config = Config::default();
        config.channels.telegram.enabled = true;
        config.channels.telegram.accounts.insert(
            "bot1".to_string(),
            blockcell_core::config::TelegramAccountConfig {
                enabled: true,
                token: "tg-bot1".to_string(),
                allow_from: vec![],
                proxy: None,
            },
        );
        config.channels.telegram.accounts.insert(
            "bot2".to_string(),
            blockcell_core::config::TelegramAccountConfig {
                enabled: true,
                token: "tg-bot2".to_string(),
                allow_from: vec![],
                proxy: None,
            },
        );
        config
            .agents
            .list
            .push(blockcell_core::config::AgentProfileConfig {
                id: "ops".to_string(),
                enabled: true,
                ..Default::default()
            });
        config.channel_account_owners.insert(
            "telegram".to_string(),
            std::collections::HashMap::from([
                ("bot1".to_string(), "default".to_string()),
                ("bot2".to_string(), "ops".to_string()),
            ]),
        );

        validate_channel_owner_bindings(&config, blockcell_channels::CHANNEL_NAMES)
            .expect("complete account owner coverage should pass without channel fallback owner");
    }

    #[test]
    fn test_validate_channel_owner_bindings_requires_complete_account_owner_coverage_without_fallback(
    ) {
        let mut config = Config::default();
        config.channels.telegram.enabled = true;
        config.channels.telegram.accounts.insert(
            "bot1".to_string(),
            blockcell_core::config::TelegramAccountConfig {
                enabled: true,
                token: "tg-bot1".to_string(),
                allow_from: vec![],
                proxy: None,
            },
        );
        config.channels.telegram.accounts.insert(
            "bot2".to_string(),
            blockcell_core::config::TelegramAccountConfig {
                enabled: true,
                token: "tg-bot2".to_string(),
                allow_from: vec![],
                proxy: None,
            },
        );
        config.channel_account_owners.insert(
            "telegram".to_string(),
            std::collections::HashMap::from([("bot1".to_string(), "default".to_string())]),
        );

        let err = validate_channel_owner_bindings(&config, blockcell_channels::CHANNEL_NAMES)
            .expect_err("missing account owner coverage should fail without fallback owner");
        assert!(
            err.to_string()
                .contains("missing owner binding for enabled account 'bot2'"),
            "unexpected error: {}",
            err
        );
    }

    #[test]
    fn test_validate_channel_owner_bindings_rejects_unknown_account_owner_agent() {
        let mut config = Config::default();
        config.channels.telegram.enabled = true;
        config.channels.telegram.accounts.insert(
            "bot1".to_string(),
            blockcell_core::config::TelegramAccountConfig {
                enabled: true,
                token: "tg-bot1".to_string(),
                allow_from: vec![],
                proxy: None,
            },
        );
        config.channel_account_owners.insert(
            "telegram".to_string(),
            std::collections::HashMap::from([("bot1".to_string(), "ghost-agent".to_string())]),
        );

        let err = validate_channel_owner_bindings(&config, blockcell_channels::CHANNEL_NAMES)
            .expect_err("account owner agent must exist");
        assert!(
            err.to_string()
                .contains("account owner 'ghost-agent' does not exist"),
            "unexpected error: {}",
            err
        );
    }

    #[test]
    fn test_validate_channel_owner_bindings_accepts_valid_owner() {
        let mut config = Config::default();
        config.channels.telegram.enabled = true;
        config.channels.telegram.token = "token".to_string();
        config
            .channel_owners
            .insert("telegram".to_string(), "default".to_string());

        validate_channel_owner_bindings(&config, blockcell_channels::CHANNEL_NAMES)
            .expect("enabled channel with valid owner should pass");
    }

    #[test]
    fn test_route_agent_prefers_default_for_internal_channels() {
        let config = Config::default();
        let msg = InboundMessage::cli("hello");

        assert_eq!(
            resolve_runtime_agent_id(&config, &msg).as_deref(),
            Some("default")
        );
    }

    #[test]
    fn test_route_agent_uses_account_owner_for_external_channels() {
        let mut config = Config::default();
        config.channels.telegram.enabled = true;
        config.channels.telegram.accounts.insert(
            "bot2".to_string(),
            blockcell_core::config::TelegramAccountConfig {
                enabled: true,
                token: "tg-bot2".to_string(),
                allow_from: vec![],
                proxy: None,
            },
        );
        config
            .channel_owners
            .insert("telegram".to_string(), "default".to_string());
        config
            .agents
            .list
            .push(blockcell_core::config::AgentProfileConfig {
                id: "ops".to_string(),
                enabled: true,
                ..Default::default()
            });
        config.channel_account_owners.insert(
            "telegram".to_string(),
            std::collections::HashMap::from([("bot2".to_string(), "ops".to_string())]),
        );

        let msg = InboundMessage {
            channel: "telegram".to_string(),
            account_id: Some("bot2".to_string()),
            sender_id: "u1".to_string(),
            chat_id: "c1".to_string(),
            content: "hello".to_string(),
            media: vec![],
            metadata: serde_json::Value::Null,
            timestamp_ms: 1,
        };

        assert_eq!(
            resolve_runtime_agent_id(&config, &msg).as_deref(),
            Some("ops")
        );
    }

    #[test]
    fn test_route_agent_uses_channel_owner_for_external_channels() {
        let mut config = Config::default();
        config.channels.telegram.enabled = true;
        config.channels.telegram.token = "token".to_string();
        config
            .channel_owners
            .insert("telegram".to_string(), "ops".to_string());
        config
            .agents
            .list
            .push(blockcell_core::config::AgentProfileConfig {
                id: "ops".to_string(),
                enabled: true,
                name: None,
                intent_profile: Some("ops".to_string()),
                plugins: Default::default(),
                model: None,
                provider: None,
                model_pool: Vec::new(),
                routing_strategy: None,
                max_tokens: None,
                temperature: None,
                llm_max_retries: None,
                llm_retry_delay_ms: None,
                llm_retry_policy: None,
                max_context_tokens: None,
                evolution_model: None,
                evolution_provider: None,
                allowed_mcp_servers: None,
                allowed_mcp_tools: None,
                tool_presentation: HashMap::new(),
            });

        let msg = InboundMessage {
            channel: "telegram".to_string(),
            account_id: None,
            sender_id: "u1".to_string(),
            chat_id: "c1".to_string(),
            content: "hello".to_string(),
            media: vec![],
            metadata: serde_json::Value::Null,
            timestamp_ms: 1,
        };

        assert_eq!(
            resolve_runtime_agent_id(&config, &msg).as_deref(),
            Some("ops")
        );
    }
    #[test]
    fn test_resolve_requested_agent_defaults_to_default() {
        let config = Config::default();
        assert_eq!(
            resolve_requested_agent_id(&config, None).as_deref(),
            Ok("default")
        );
    }

    #[test]
    fn test_resolve_requested_agent_accepts_enabled_agent() {
        let mut config = Config::default();
        config
            .agents
            .list
            .push(blockcell_core::config::AgentProfileConfig {
                id: "ops".to_string(),
                enabled: true,
                ..Default::default()
            });

        assert_eq!(
            resolve_requested_agent_id(&config, Some("ops")).as_deref(),
            Ok("ops")
        );
    }

    #[test]
    fn test_resolve_requested_agent_rejects_missing_agent() {
        let config = Config::default();
        assert!(resolve_requested_agent_id(&config, Some("ghost")).is_err());
    }

    #[tokio::test]
    async fn server_failure_wakes_gateway_shutdown_waiter() {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        tx.send("http server failed: test error".to_string())
            .unwrap();

        let cause = wait_for_gateway_shutdown(rx).await.unwrap();
        assert_eq!(
            cause,
            GatewayShutdownCause::ServerFailure("http server failed: test error".to_string())
        );
    }

    #[tokio::test]
    async fn worker_supervision_distinguishes_normal_exits() {
        for (policy, name, expected) in [
            (
                WorkerKind::Critical,
                "cron:fixture",
                Some("Critical task 'cron:fixture' stopped unexpectedly"),
            ),
            (WorkerKind::ChannelListener, "telegram:fixture", None),
        ] {
            let (failure_tx, mut failures) = mpsc::unbounded_channel();
            let worker = tokio::spawn(async {});
            let worker_id = worker.id();
            let monitors = supervise_workers(
                policy,
                vec![(name.to_owned(), worker)],
                &failure_tx,
                &Arc::new(std::sync::atomic::AtomicBool::new(false)),
            );
            drop(failure_tx);
            let [(label, monitor)] = monitors.try_into().unwrap();
            assert_eq!(label, name);
            assert_ne!(monitor.join.id(), worker_id);
            monitor.join.await.unwrap();
            assert_eq!(failures.recv().await.as_deref(), expected);
            assert_eq!(failures.recv().await, None);
        }
    }

    #[tokio::test]
    async fn worker_supervision_reports_channel_panics_unless_shutting_down() {
        for shutting_down in [false, true] {
            let (failure_tx, mut failures) = mpsc::unbounded_channel();
            let worker = tokio::spawn(async { panic!("listener fixture panic") });
            let monitors = supervise_workers(
                WorkerKind::ChannelListener,
                vec![("telegram:fixture".into(), worker)],
                &failure_tx,
                &Arc::new(std::sync::atomic::AtomicBool::new(shutting_down)),
            );
            drop(failure_tx);
            let [(_, monitor)] = monitors.try_into().unwrap();
            monitor.join.await.unwrap();
            if !shutting_down {
                let message = failures.recv().await.unwrap();
                assert!(
                    message.starts_with("Critical task 'telegram:fixture' failed: "),
                    "{message}"
                );
                assert!(message.contains("listener fixture panic"), "{message}");
            }
            assert_eq!(failures.recv().await, None);
        }
    }

    #[tokio::test]
    async fn critical_worker_panic_reaches_shutdown_through_its_monitor() {
        let (failure_tx, failure_rx) = mpsc::unbounded_channel();
        let worker = tokio::spawn(async { panic!("fixture worker panic") });
        let monitors = supervise_workers(
            WorkerKind::Critical,
            vec![("runtime:fixture".into(), worker)],
            &failure_tx,
            &Arc::new(std::sync::atomic::AtomicBool::new(false)),
        );
        drop(failure_tx);
        for (_, monitor) in monitors {
            monitor.join.await.unwrap();
        }
        let cause = wait_for_gateway_shutdown(failure_rx).await.unwrap();
        let GatewayShutdownCause::ServerFailure(message) = cause else {
            panic!("worker failure was not reported")
        };
        assert!(
            message.contains("Critical task 'runtime:fixture' failed"),
            "{message}"
        );
        assert!(message.contains("fixture worker panic"), "{message}");
    }

    #[test]
    fn unexpected_critical_task_exit_is_reported() {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let shutting_down = std::sync::atomic::AtomicBool::new(false);

        report_critical_task_exit(&tx, &shutting_down, "runtime:default", None);

        assert_eq!(
            rx.try_recv().unwrap(),
            "Critical task 'runtime:default' stopped unexpectedly"
        );
    }

    #[test]
    fn critical_task_exit_during_shutdown_is_not_reported() {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let shutting_down = std::sync::atomic::AtomicBool::new(true);

        report_critical_task_exit(&tx, &shutting_down, "cron:default", None);

        assert!(rx.try_recv().is_err());
    }

    struct StartupDrop(Arc<std::sync::atomic::AtomicUsize>);

    impl Drop for StartupDrop {
        fn drop(&mut self) {
            self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }
    }

    #[test]
    fn startup_rollback_ignores_another_runtime_but_retains_its_own_work() {
        use std::time::Duration;
        let runtime = || {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap()
        };
        let producer = runtime();
        let unrelated = runtime();
        let (release, wait) = std::sync::mpsc::channel();
        producer.block_on(async {
            tokio::spawn(async move {
                drop(blockcell_core::blocking::spawn_blocking(move || {
                    wait.recv_timeout(Duration::from_secs(5)).unwrap();
                }));
            })
            .await
            .unwrap();
        });
        let rollback = || async {
            let (shutdown, _) = broadcast::channel(1);
            StartupWorkers::new(Arc::new(false.into()), shutdown)
                .rollback_with_grace("fixture", anyhow::anyhow!("startup failed"), Duration::ZERO)
                .await
        };
        let other = unrelated.block_on(rollback());
        let own = producer.block_on(rollback());
        release.send(()).unwrap();
        producer
            .block_on(drain_blocking_operations(Duration::from_secs(2)))
            .unwrap();
        assert_eq!(other.to_string(), "startup failed");
        assert!(own.to_string().contains("failed to drain"));
        assert_eq!(own.root_cause().to_string(), "startup failed");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn startup_rollback_stops_cooperative_and_stuck_workers_once() {
        let shutdown_started = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (shutdown, _) = broadcast::channel::<()>(1);
        let mut startup = StartupWorkers::new(Arc::clone(&shutdown_started), shutdown.clone());
        let drops = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let mut statuses = Vec::new();
        for cooperative in [true, false] {
            let guard = StartupDrop(Arc::clone(&drops));
            let mut stopping = shutdown.subscribe();
            let handle = tokio::spawn(async move {
                let _guard = guard;
                if cooperative {
                    let _ = stopping.recv().await;
                } else {
                    // Ignores the shutdown broadcast; the rollback grace must
                    // still reclaim it instead of leaving it running.
                    std::future::pending::<()>().await;
                }
            });
            statuses.push(handle.abort_handle());
            startup.track(WorkerRole::Critical, "runtime:fixture", handle);
        }
        let error = startup
            .rollback_with_grace(
                "agent runtime",
                anyhow::anyhow!("fixture startup failure"),
                std::time::Duration::from_millis(100),
            )
            .await;
        assert_eq!(error.to_string(), "fixture startup failure");
        assert!(statuses.iter().all(|status| status.is_finished()));
        assert_eq!(drops.load(std::sync::atomic::Ordering::SeqCst), 2);
        assert!(shutdown_started.load(std::sync::atomic::Ordering::SeqCst));
        // A rollback consumes what it tracked, so a second rollback has nothing
        // left to stop: shared resources are not torn down twice.
        assert!(startup.workers.is_empty());
    }

    #[tokio::test]
    async fn startup_rollback_without_workers_still_reports_the_step() {
        let shutdown_started = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (shutdown, mut shutdown_rx) = broadcast::channel::<()>(1);
        let mut startup = StartupWorkers::new(Arc::clone(&shutdown_started), shutdown);
        let error = startup
            .rollback("mcp manager", anyhow::anyhow!("fixture catalog failure"))
            .await;
        assert_eq!(error.to_string(), "fixture catalog failure");
        assert!(shutdown_rx.try_recv().is_ok());
        assert!(shutdown_started.load(std::sync::atomic::Ordering::SeqCst));
    }

    #[tokio::test]
    async fn startup_roles_keep_critical_channel_and_plain_workers_apart() {
        let shutdown_started = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (shutdown, _) = broadcast::channel::<()>(1);
        let mut startup = StartupWorkers::new(shutdown_started, shutdown);
        for (role, name) in [
            (WorkerRole::Critical, "runtime:default"),
            (WorkerRole::Critical, "cron:default"),
            (WorkerRole::Channel, "whatsapp:default"),
            (WorkerRole::Plain, "cleanup_loop"),
            (WorkerRole::Plain, "heartbeat"),
        ] {
            startup.track(role, name, tokio::spawn(async {}));
        }
        let (critical, channel, plain) = startup.into_roles();
        let names = |workers: &[(String, tokio::task::JoinHandle<()>)]| {
            workers
                .iter()
                .map(|(name, _)| name.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(names(&critical), ["runtime:default", "cron:default"]);
        assert_eq!(names(&channel), ["whatsapp:default"]);
        assert_eq!(names(&plain), ["cleanup_loop", "heartbeat"]);
        for (_, handle) in critical.into_iter().chain(channel).chain(plain) {
            handle.await.unwrap();
        }
    }

    /// Worker that ignores shutdown until it is aborted, plus the bookkeeping the
    /// cancellation tests assert on.
    async fn stubborn_worker(
        drops: Arc<std::sync::atomic::AtomicUsize>,
    ) -> (
        tokio::task::AbortHandle,
        tokio::sync::oneshot::Sender<()>,
        tokio::task::JoinHandle<()>,
    ) {
        let (ready, started) = tokio::sync::oneshot::channel();
        let (release, gate) = tokio::sync::oneshot::channel::<()>();
        let guard = StartupDrop(Arc::clone(&drops));
        let handle = tokio::spawn(async move {
            let _guard = guard;
            ready.send(()).unwrap();
            let _ = gate.await;
        });
        started.await.unwrap();
        (handle.abort_handle(), release, handle)
    }

    async fn wait_for_exit(status: &tokio::task::AbortHandle) {
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(2);
        while !status.is_finished() && tokio::time::Instant::now() < deadline {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        assert!(
            status.is_finished(),
            "worker still running after its cancellation was scheduled"
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn cancelled_drain_aborts_workers_that_ignore_shutdown() {
        let drops = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let mut workers = Vec::new();
        let mut statuses = Vec::new();
        let mut releases = Vec::new();
        for index in 0..3 {
            let (status, release, handle) = stubborn_worker(Arc::clone(&drops)).await;
            workers.push((format!("worker:{index}"), TrackedWorker::from(handle)));
            statuses.push(status);
            releases.push(release);
        }
        let (entered, waiting) = tokio::sync::oneshot::channel();
        let drainer = tokio::spawn(async move {
            let drain = WorkerSupervisor::new(workers).drain(std::time::Duration::from_secs(60));
            tokio::pin!(drain);
            assert!(futures::poll!(&mut drain).is_pending());
            entered.send(()).unwrap();
            drain.await;
        });
        waiting.await.unwrap();

        drainer.abort();
        assert!(drainer.await.unwrap_err().is_cancelled());

        for status in &statuses {
            wait_for_exit(status).await;
        }
        assert_eq!(drops.load(std::sync::atomic::Ordering::SeqCst), 3);
        assert!(
            releases.iter().all(|release| release.is_closed()),
            "a cancelled drain left a worker waiting on its release"
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn dropping_the_worker_set_aborts_every_unfinished_worker() {
        let drops = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let mut workers = Vec::new();
        let mut statuses = Vec::new();
        for index in 0..2 {
            let (status, _release, handle) = stubborn_worker(Arc::clone(&drops)).await;
            workers.push((format!("worker:{index}"), TrackedWorker::from(handle)));
            statuses.push(status);
        }
        let finished = tokio::spawn(async {});
        workers.push(("finished".into(), TrackedWorker::from(finished)));
        // A cancelled entry drops its worker set without draining it.
        drop(WorkerSupervisor::new(workers));

        for status in &statuses {
            wait_for_exit(status).await;
        }
        assert_eq!(drops.load(std::sync::atomic::Ordering::SeqCst), 2);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn dropped_startup_scope_aborts_workers_it_still_owns() {
        let shutdown_started = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (shutdown, _) = broadcast::channel::<()>(1);
        let drops = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let (status, _release, handle) = stubborn_worker(Arc::clone(&drops)).await;
        let mut startup = StartupWorkers::new(shutdown_started, shutdown);
        startup.track(WorkerRole::Critical, "runtime:default", handle);
        // Startup was cancelled before it could reach a rollback.
        drop(startup);

        wait_for_exit(&status).await;
        assert_eq!(drops.load(std::sync::atomic::Ordering::SeqCst), 1);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn cooperative_drain_does_not_abort_workers_that_already_exited() {
        let drops = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let (release, gate) = tokio::sync::oneshot::channel::<()>();
        let guard = StartupDrop(Arc::clone(&drops));
        let worker = tokio::spawn(async move {
            let _guard = guard;
            let _ = gate.await;
        });
        let status = worker.abort_handle();
        let drain = tokio::spawn(async move {
            WorkerSupervisor::new(vec![("cooperative".into(), TrackedWorker::from(worker))])
                .drain(std::time::Duration::from_secs(5))
                .await;
        });
        tokio::task::yield_now().await;
        release.send(()).unwrap();
        drain.await.unwrap();
        assert!(status.is_finished());
        assert_eq!(drops.load(std::sync::atomic::Ordering::SeqCst), 1);
    }
}
