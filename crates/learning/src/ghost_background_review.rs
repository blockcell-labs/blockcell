use std::sync::Arc;

use blockcell_core::types::{ChatMessage, PermissionSet, ToolCallRequest};
use blockcell_core::{AbortToken, Config, Error, Paths, Result};
use blockcell_model_api::{CallResult, ProviderPool};
use blockcell_runtime_api::ghost_ledger::{GhostLedgerOps, NewGhostReviewRun, ReviewFailureKind};
use serde::Serialize;
use tokio::sync::oneshot;
use tracing::{info, warn};

use blockcell_runtime_api::GhostMemoryLifecycleOps;
use blockcell_runtime_api::{SessionSearchOps, ToolContext};

use crate::ghost_learning::GhostEpisodeSnapshot;
use crate::review_services::ReviewServices;

const GHOST_BACKGROUND_REVIEWER: &str = "embedded_ghost_background_review_v1";
const REVIEW_TOOL_LOOP_MAX_ROUNDS: usize = 2;
const REVIEW_ALLOWED_TOOLS: &[&str] = blockcell_tool_api::runtime::BACKGROUND_REVIEW_TOOLS;
const REVIEW_LEASE_DURATION_SECS: i64 = 600;
const REVIEW_HEARTBEAT_INTERVAL_SECS: u64 = 180;

struct HeartbeatTask {
    handle: tokio::task::JoinHandle<()>,
}

impl HeartbeatTask {
    async fn stop(mut self) {
        self.handle.abort();
        let _ = (&mut self.handle).await;
    }
}

impl Drop for HeartbeatTask {
    fn drop(&mut self) {
        self.handle.abort();
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct GhostBackgroundReviewOutcome {
    pub run_id: String,
    pub status: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GhostReviewToolAction {
    pub tool: String,
    pub success: bool,
    pub result: serde_json::Value,
}

#[derive(Debug, Clone, PartialEq)]
#[doc(hidden)]
pub struct GhostReviewToolLoopOutcome {
    actions: Vec<GhostReviewToolAction>,
    stopped: bool,
    rounds_used: usize,
    stop_reason: String,
}

/// RAII guard：确保 GhostMemoryProviderManager 在 Drop 时执行 shutdown_all()，
/// 防止函数内部 ? 提前返回时跳过 shutdown 导致 provider 缓冲区/连接泄漏。
struct ShutdownGuard<'a> {
    manager: &'a Arc<blockcell_memory::ghost_memory_provider::GhostMemoryProviderManager>,
    armed: bool,
}

impl<'a> ShutdownGuard<'a> {
    fn new(
        manager: &'a Arc<blockcell_memory::ghost_memory_provider::GhostMemoryProviderManager>,
    ) -> Self {
        Self {
            manager,
            armed: true,
        }
    }

    /// 显式解除 shutdown 职责（用于需要手动控制 shutdown 时机的场景）
    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for ShutdownGuard<'_> {
    fn drop(&mut self) {
        if self.armed {
            self.manager.shutdown_all();
        }
    }
}

pub async fn run_background_review_for_episode(
    paths: &Paths,
    provider_pool: Arc<ProviderPool>,
    episode_id: &str,
    config: &Config,
    ledger: &dyn GhostLedgerOps,
    review_worker_id: Option<&str>,
    lease_abort: Option<AbortToken>,
    services: &dyn ReviewServices,
) -> Result<GhostBackgroundReviewOutcome> {
    let Some(episode) = ledger.get_episode_for_review(episode_id)? else {
        return Err(Error::NotFound(format!(
            "Ghost episode not found for background review: {}",
            episode_id
        )));
    };
    let metrics = crate::ghost_metrics::get_ghost_metrics(paths);
    metrics.record_review_started();
    let fail = |kind, error: &str, details| {
        metrics.record_review_failed();
        let run = NewGhostReviewRun {
            episode_id: episode_id.to_owned(),
            reviewer: GHOST_BACKGROUND_REVIEWER.into(),
            status: "failed".into(),
            result: serde_json::json!({"error": error, "raw": null, "details": details}),
        };
        let record = ledger
            .record_failed_review_if_owned(run, review_worker_id, kind)?
            .ok_or_else(|| Error::Storage("Lost review lease".into()))?;
        if record.dead_lettered {
            metrics.record_dead_letter();
        }
        Ok(GhostBackgroundReviewOutcome {
            run_id: record.run_id,
            status: "failed".into(),
        })
    };
    let requested_outputs = episode
        .metadata
        .get("requestedOutputs")
        .cloned()
        .unwrap_or_else(|| serde_json::json!([]));
    let snapshot: GhostEpisodeSnapshot = match serde_json::from_value(episode.metadata.clone()) {
        Ok(s) => s,
        Err(err) => {
            warn!(
                episode_id = %episode_id,
                error = %err,
                "Failed to deserialize episode metadata for background review"
            );
            return fail(
                ReviewFailureKind::Permanent,
                &format!("Metadata deserialization error: {}", err),
                None,
            );
        }
    };

    let Some((provider_idx, provider)) = provider_pool.acquire() else {
        return fail(
            ReviewFailureKind::Retryable,
            "No provider available for ghost background review",
            None,
        );
    };

    // The factory transfers an independently owned aggregate for this review.
    // Never borrow the main runtime's manager: this scope shuts its own one down.
    let manager = services.ghost_memory_provider(paths, config)?;
    if let Some(manager) = &manager {
        manager.initialize_all("ghost_background_review", "reviewer");
    }
    let ghost_memory_lifecycle: Option<Arc<dyn GhostMemoryLifecycleOps + Send + Sync>> = manager
        .as_ref()
        .map(|manager| manager.clone() as Arc<dyn GhostMemoryLifecycleOps + Send + Sync>);

    // RAII guard：无论函数如何退出（包括 ? 提前返回），都会执行 shutdown_all()
    let mut shutdown_guard = manager.as_ref().map(ShutdownGuard::new);

    let result = match blockcell_runtime_api::tool_execution::with_tool_executor(
        services.tool_executor(),
        run_restricted_review_tool_loop(
            paths,
            provider.as_ref(),
            &snapshot,
            config,
            ghost_memory_lifecycle,
            lease_abort,
            services,
        ),
    )
    .await
    {
        Ok(loop_outcome) if loop_outcome.stopped && all_tool_actions_succeeded(&loop_outcome) => {
            provider_pool.report(provider_idx, CallResult::Success);
            let learning_feedback = summarize_learning_feedback(&loop_outcome.actions);
            let run_id = ledger.insert_review_run_if_review_owned(
                NewGhostReviewRun {
                    episode_id: episode_id.to_string(),
                    reviewer: GHOST_BACKGROUND_REVIEWER.to_string(),
                    status: "completed".to_string(),
                    result: serde_json::json!({
                        "mode": "restricted_tool_loop",
                        "maxRounds": REVIEW_TOOL_LOOP_MAX_ROUNDS,
                        "roundsUsed": loop_outcome.rounds_used,
                        "classifierCallCount": usize::from(loop_outcome.rounds_used > 0),
                        "skillDeepeningCallCount": 0,
                        "providerCallCount": loop_outcome.rounds_used,
                        "requestedOutputs": requested_outputs,
                        "output": unified_output_from_actions(&loop_outcome.actions),
                        "stopReason": loop_outcome.stop_reason,
                        "actionCount": loop_outcome.actions.len(),
                        "dispatchedTargets": dispatched_targets(&loop_outcome.actions),
                        "failures": dispatch_failures(&loop_outcome.actions),
                        "learningFeedback": learning_feedback,
                        "actions": loop_outcome.actions,
                    }),
                },
                review_worker_id,
                "reviewed",
            )?;
            match run_id {
                Some(id) => Ok(GhostBackgroundReviewOutcome {
                    run_id: id,
                    status: "completed".to_string(),
                }),
                None => {
                    warn!(episode_id = %episode_id, "Lost review lease before inserting completed review_run");
                    Err(Error::Storage("Lost review lease".into()))
                }
            }
        }
        Ok(loop_outcome) => {
            provider_pool.report(provider_idx, CallResult::Success);
            let error = if loop_outcome.stopped {
                "Restricted ghost review tool loop had failed tool actions"
            } else {
                "Restricted ghost review tool loop exceeded max rounds"
            };
            fail(
                ReviewFailureKind::Retryable,
                error,
                Some(serde_json::json!({
                    "mode": "restricted_tool_loop",
                    "maxRounds": REVIEW_TOOL_LOOP_MAX_ROUNDS,
                    "roundsUsed": loop_outcome.rounds_used,
                    "classifierCallCount": usize::from(loop_outcome.rounds_used > 0),
                    "skillDeepeningCallCount": 0,
                    "providerCallCount": loop_outcome.rounds_used,
                    "requestedOutputs": requested_outputs,
                    "output": unified_output_from_actions(&loop_outcome.actions),
                    "stopReason": loop_outcome.stop_reason,
                    "actionCount": loop_outcome.actions.len(),
                    "dispatchedTargets": dispatched_targets(&loop_outcome.actions),
                    "failures": dispatch_failures(&loop_outcome.actions),
                    "actions": loop_outcome.actions,
                })),
            )
        }
        Err(err) => {
            warn!(
                episode_id = %episode_id,
                error = %err,
                "Restricted ghost review tool loop failed"
            );
            provider_pool.report(provider_idx, ProviderPool::classify_failure(&err));
            fail(ReviewFailureKind::Retryable, &err.to_string(), None)
        }
    };

    // 显式 shutdown 并解除 guard 职责，避免 Drop 中重复调用
    if let Some(manager) = &manager {
        manager.shutdown_all();
    }
    if let Some(guard) = &mut shutdown_guard {
        guard.disarm();
    }

    result
}

pub async fn run_pending_background_reviews(
    paths: &Paths,
    provider_pool: Arc<ProviderPool>,
    limit: usize,
    config: &Config,
    services: Arc<dyn ReviewServices>,
) -> Result<Vec<GhostBackgroundReviewOutcome>> {
    if limit == 0 {
        return Ok(Vec::new());
    }

    let ledger = services.ghost_ledger(paths)?;
    // 在 claim 前清理过期 lease，释放因 worker 崩溃/超时而残留的 reviewing 状态
    if let Err(e) = ledger.cleanup_expired_leases() {
        warn!(error = %e, "Failed to cleanup expired review leases before claiming");
    }
    let worker_id = format!("ghost-review-{}", uuid::Uuid::new_v4());
    let episodes =
        ledger.claim_reviewable_episodes(limit, &worker_id, REVIEW_LEASE_DURATION_SECS)?;
    let mut outcomes = Vec::with_capacity(episodes.len());
    for episode in episodes {
        // review loop 开始前 heartbeat 延长 lease
        match ledger.heartbeat_review_lease(&episode.id, &worker_id, REVIEW_LEASE_DURATION_SECS) {
            Ok(true) => {}
            Ok(false) => {
                warn!(episode_id = %episode.id, "Lost review lease before processing episode");
                continue;
            }
            Err(e) => {
                warn!(
                    episode_id = %episode.id,
                    error = %e,
                    "Failed to heartbeat review lease before processing episode"
                );
                continue;
            }
        }

        // Spawn periodic heartbeat during review execution
        let lease_abort = AbortToken::new();
        let heartbeat_abort = lease_abort.clone();
        let (stop_tx, stop_rx) = oneshot::channel::<()>();
        let hb_ledger = services.ghost_ledger(paths)?;
        let hb_episode_id = episode.id.clone();
        let hb_worker_id = worker_id.clone();
        let heartbeat_task = HeartbeatTask {
            handle: tokio::spawn(async move {
                let mut interval = tokio::time::interval(std::time::Duration::from_secs(
                    REVIEW_HEARTBEAT_INTERVAL_SECS,
                ));
                interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
                let mut consecutive_failures = 0u32;
                const MAX_CONSECUTIVE_FAILURES: u32 = 3;
                let mut stop_rx = stop_rx;

                loop {
                    tokio::select! {
                        _ = &mut stop_rx => break,
                        _ = interval.tick() => {
                            match hb_ledger.heartbeat_review_lease(&hb_episode_id, &hb_worker_id, REVIEW_LEASE_DURATION_SECS) {
                                Ok(true) => consecutive_failures = 0,
                                Ok(false) => {
                                    warn!(episode_id = %hb_episode_id, worker_id = %hb_worker_id, "Lost review lease during heartbeat");
                                    heartbeat_abort.cancel();
                                    break;
                                }
                                Err(e) => {
                                    consecutive_failures += 1;
                                    warn!(episode_id = %hb_episode_id, worker_id = %hb_worker_id, error = %e, consecutive_failures, "Failed to heartbeat review lease (will retry)");
                                    if consecutive_failures >= MAX_CONSECUTIVE_FAILURES {
                                        heartbeat_abort.cancel();
                                        break;
                                    }
                                }
                            }
                        }
                    }
                }
            }),
        };

        let review_result = run_background_review_for_episode(
            paths,
            Arc::clone(&provider_pool),
            &episode.id,
            config,
            ledger.as_ref(),
            Some(&worker_id),
            Some(lease_abort),
            services.as_ref(),
        )
        .await;

        // Stop heartbeat
        let _ = stop_tx.send(());
        heartbeat_task.stop().await;

        match review_result {
            Ok(outcome) => outcomes.push(outcome),
            Err(err) => warn!(episode_id = %episode.id, error = %err,
                "Review result was not committed; any remaining lease will expire"),
        }
    }
    Ok(outcomes)
}

pub fn spawn_pending_background_reviews(
    paths: Paths,
    provider_pool: Arc<ProviderPool>,
    limit: usize,
    config: Config,
    services: Arc<dyn ReviewServices>,
) -> tokio::task::JoinHandle<()> {
    if limit == 0 {
        return tokio::spawn(async {});
    }

    tokio::spawn(async move {
        match run_pending_background_reviews(&paths, provider_pool, limit, &config, services).await
        {
            Ok(outcomes) if !outcomes.is_empty() => {
                info!(
                    reviewed_count = outcomes.len(),
                    "Ghost pending background reviews completed"
                );
            }
            Ok(_) => {}
            Err(err) => {
                warn!(
                    error = %err,
                    "Ghost pending background reviews failed"
                );
            }
        }
    })
}

#[doc(hidden)]
pub async fn run_restricted_review_tool_loop(
    paths: &Paths,
    provider: &dyn blockcell_model_api::Provider,
    snapshot: &GhostEpisodeSnapshot,
    config: &Config,
    ghost_memory_lifecycle: Option<Arc<dyn GhostMemoryLifecycleOps + Send + Sync>>,
    lease_abort: Option<AbortToken>,
    services: &dyn ReviewServices,
) -> Result<GhostReviewToolLoopOutcome> {
    let registry = services
        .tool_runtime()
        .background_review_registry_for(services.review_parent_catalog())?;
    let allowed_tools: Vec<_> = REVIEW_ALLOWED_TOOLS
        .iter()
        .copied()
        .filter(|name| registry.get(name).is_some() && !registry.is_model_hidden(name))
        .collect();
    let tools = registry.get_filtered_schemas(&allowed_tools);
    let mut messages = build_restricted_review_messages(snapshot, &allowed_tools);
    let mut actions = Vec::new();
    let mut stopped = false;
    let mut rounds_used = 0usize;
    let mut stop_reason = "max_rounds".to_string();

    // Create stores once before the loop — avoids re-opening per tool call
    let learning = &config.agents.ghost.learning;
    let memory_file_store = services.review_memory_file_store(
        paths,
        snapshot.session_key.as_deref(),
        learning.write_enabled(),
    )?;
    let skill_file_store =
        services.skill_file_store(paths, services.skill_catalog(paths, config)?)?;
    let tool_results = services.tool_results(paths)?;

    for _round in 0..REVIEW_TOOL_LOOP_MAX_ROUNDS {
        rounds_used += 1;
        let response = if let Some(abort) = lease_abort.as_ref() {
            tokio::select! {
                _ = abort.cancelled() => {
                    return Err(Error::Storage("Lost review lease".into()));
                }
                result = provider.chat(&messages, &tools) => result?,
            }
        } else {
            provider.chat(&messages, &tools).await?
        };
        if response.tool_calls.is_empty() {
            stopped = true;
            stop_reason = "model_stopped".to_string();
            break;
        }

        let mut assistant = ChatMessage::assistant(response.content.as_deref().unwrap_or(""));
        assistant.tool_calls = Some(response.tool_calls.clone());
        messages.push(assistant);

        for call in response.tool_calls {
            if lease_abort.as_ref().is_some_and(AbortToken::is_cancelled) {
                return Err(Error::Storage("Lost review lease".into()));
            }
            if !allowed_tools.contains(&call.name.as_str()) {
                let result = serde_json::json!({
                    "error": format!("tool '{}' is not allowed in ghost review", call.name),
                });
                messages.push(tool_result_message(&call, &result));
                actions.push(GhostReviewToolAction {
                    tool: call.name,
                    success: false,
                    result,
                });
                continue;
            }
            let result = registry
                .execute(
                    &call.name,
                    review_tool_context_with_stores(
                        paths,
                        snapshot,
                        config,
                        &memory_file_store,
                        &skill_file_store,
                        ghost_memory_lifecycle.clone(),
                        &tool_results,
                    )?,
                    call.arguments.clone(),
                )
                .await;
            let (success, result_json) = match result {
                Ok(value) => (true, value),
                Err(err) => (false, serde_json::json!({"error": err.to_string()})),
            };
            messages.push(tool_result_message(&call, &result_json));
            actions.push(GhostReviewToolAction {
                tool: call.name,
                success,
                result: result_json,
            });
        }
    }

    if !stopped
        && actions.iter().any(|action| action.tool == "memory_manage")
        && actions.iter().all(|action| action.success)
    {
        stopped = true;
        stop_reason = "call_budget_completed".to_string();
    }

    Ok(GhostReviewToolLoopOutcome {
        actions,
        stopped,
        rounds_used,
        stop_reason,
    })
}

fn dispatched_targets(actions: &[GhostReviewToolAction]) -> Vec<String> {
    let mut targets = Vec::new();
    for action in actions.iter().filter(|action| action.success) {
        let target = action
            .result
            .get("target")
            .and_then(|value| value.as_str())
            .unwrap_or(action.tool.as_str())
            .to_string();
        if !targets.contains(&target) {
            targets.push(target);
        }
    }
    targets
}

fn dispatch_failures(actions: &[GhostReviewToolAction]) -> Vec<serde_json::Value> {
    actions
        .iter()
        .filter(|action| !action.success)
        .map(|action| {
            serde_json::json!({
                "tool": action.tool,
                "result": action.result,
            })
        })
        .collect()
}

fn unified_output_from_actions(actions: &[GhostReviewToolAction]) -> serde_json::Value {
    let mut durable_memory = Vec::new();
    let mut user_preferences = Vec::new();
    for action in actions
        .iter()
        .filter(|action| action.success && action.tool == "memory_manage")
    {
        let summary = summarize_learning_action(action).unwrap_or_else(|| "Memory updated".into());
        match action.result.get("target").and_then(|value| value.as_str()) {
            Some("user") => user_preferences.push(summary),
            _ => durable_memory.push(summary),
        }
    }
    serde_json::json!({
        "sessionSummary": null,
        "durableMemory": durable_memory,
        "userPreferences": user_preferences,
        "skillCandidate": null,
    })
}

fn all_tool_actions_succeeded(loop_outcome: &GhostReviewToolLoopOutcome) -> bool {
    loop_outcome.actions.iter().all(|action| action.success)
}

fn summarize_learning_feedback(actions: &[GhostReviewToolAction]) -> Vec<String> {
    let mut feedback = Vec::new();
    for action in actions.iter().filter(|action| action.success) {
        let Some(summary) = summarize_learning_action(action) else {
            continue;
        };
        if !feedback.iter().any(|existing| existing == &summary) {
            feedback.push(summary);
        }
    }
    feedback
}

fn summarize_learning_action(action: &GhostReviewToolAction) -> Option<String> {
    match action.tool.as_str() {
        "memory_manage" => match action.result.get("target").and_then(|value| value.as_str()) {
            Some("user") => Some("User profile updated".to_string()),
            Some("memory") => Some("Memory updated".to_string()),
            _ => Some("Memory updated".to_string()),
        },
        "skill_manage" => {
            // skill_manage is no longer allowed in ghost review;
            // this arm is kept for backward compat with any stale tool results
            let skill_name = action
                .result
                .get("skillName")
                .and_then(|value| value.as_str())?;
            let verb = match action.result.get("action").and_then(|value| value.as_str()) {
                Some("create") => "created",
                Some("patch") => "patched",
                Some("edit") => "edited",
                Some("delete") => "deleted",
                Some("write_file") => "file updated",
                Some("remove_file") => "file removed",
                Some("undo_latest") => "restored",
                _ => "updated",
            };
            Some(format!("Skill '{}' {}", skill_name, verb))
        }
        _ => None,
    }
}

fn build_restricted_review_messages(
    snapshot: &GhostEpisodeSnapshot,
    allowed_tools: &[&str],
) -> Vec<ChatMessage> {
    let (system, task) = if allowed_tools.contains(&"memory_manage") {
        (
            "You are a quiet Ghost learning reviewer. Learn only durable user preferences, stable project facts, and reusable non-procedural memory. Every memory_manage call must choose scope explicitly: user preferences/profile use scope=user with target=user; stable project or workspace facts use scope=workspace with target=memory; facts useful only in the current task/session use scope=session. Use only the provided tools to update final memory files directly. Do not create, edit, or request skills. If no durable memory is useful, make no tool calls.",
            "Review this learning episode and directly update durable memory when useful. Do not create or modify skills.",
        )
    } else {
        (
            "You are a quiet Ghost learning reviewer. This review is read-only. Do not create, edit, or request skills. Do not claim to have saved memory.",
            if allowed_tools.is_empty() {
                "Review this learning episode without making any tool calls."
            } else {
                "Review this learning episode using only the listed tools if needed."
            },
        )
    };
    vec![
        ChatMessage::system(system),
        ChatMessage::user(
            &serde_json::json!({
                "task": task,
                "episode": snapshot,
                "allowedTools": allowed_tools,
            })
            .to_string(),
        ),
    ]
}

fn review_tool_context_with_stores(
    paths: &Paths,
    snapshot: &GhostEpisodeSnapshot,
    config: &Config,
    memory_file_store: &blockcell_runtime_api::MemoryFileStoreHandle,
    skill_file_store: &blockcell_runtime_api::SkillFileStoreHandle,
    ghost_memory_lifecycle: Option<Arc<dyn GhostMemoryLifecycleOps + Send + Sync>>,
    tool_results: &blockcell_runtime_api::tool_results::ToolResultStoreHandle,
) -> Result<ToolContext> {
    Ok(ToolContext {
        workspace: paths.workspace(),
        sandbox_writable_roots: None,
        base: paths.base.clone(),
        builtin_skills_dir: Some(paths.builtin_skills_dir()),
        active_skill_dir: None,
        session_key: snapshot
            .session_key
            .clone()
            .unwrap_or_else(|| "ghost_background_review".to_string()),
        channel: "ghost".to_string(),
        account_id: None,
        sender_id: None,
        sender_role: None,
        chat_id: "ghost_background_review".to_string(),
        config: config.clone(),
        permissions: PermissionSet::new(),
        task_manager: None,
        memory_store: None,
        memory_file_store: Some(Arc::clone(memory_file_store)),
        ghost_memory_lifecycle,
        skill_file_store: Some(Arc::clone(skill_file_store)),
        session_search: Some(Arc::new(EpisodeSessionSearch::new(snapshot)?)),
        outbound_tx: None,
        capability_registry: None,
        core_evolution: None,
        event_emitter: None,
        channel_contacts_file: Some(paths.channel_contacts_file()),
        channel_contacts: None,
        response_cache: None,
        tool_results: Some(tool_results.clone()),
        skill_mutex: None,
        agent_type_registry: None,
        evolution_workflow_store: None,
        runtime_handle: None,
        agent_identity: None,
    })
}

fn tool_result_message(call: &ToolCallRequest, result: &serde_json::Value) -> ChatMessage {
    let mut message = ChatMessage::tool_result(&call.id, &result.to_string());
    message.name = Some(call.name.clone());
    message
}

struct EpisodeSessionSearch {
    chunks: Vec<String>,
}

impl EpisodeSessionSearch {
    fn new(snapshot: &GhostEpisodeSnapshot) -> Result<Self> {
        let value = serde_json::to_value(snapshot)?;
        let mut chunks = Vec::new();
        collect_search_chunks(&value, &mut chunks);
        Ok(Self { chunks })
    }
}

impl SessionSearchOps for EpisodeSessionSearch {
    fn search_session_json(&self, query: &str, limit: usize) -> Result<serde_json::Value> {
        let tokens = normalize_search_tokens(query);
        let mut results = self
            .chunks
            .iter()
            .filter_map(|chunk| {
                let score = search_score(chunk, &tokens);
                (score > 0).then(|| (score, chunk.clone()))
            })
            .collect::<Vec<_>>();
        results.sort_by(|left, right| right.0.cmp(&left.0).then_with(|| left.1.cmp(&right.1)));
        results.truncate(limit.clamp(1, 20));
        Ok(serde_json::json!({
            "query": query,
            "count": results.len(),
            "results": results
                .into_iter()
                .map(|(score, text)| serde_json::json!({
                    "score": score,
                    "text": truncate_chars(&text, 500),
                }))
                .collect::<Vec<_>>()
        }))
    }
}

fn collect_search_chunks(value: &serde_json::Value, chunks: &mut Vec<String>) {
    match value {
        serde_json::Value::String(text) => {
            let trimmed = text.trim();
            if !trimmed.is_empty() {
                chunks.push(trimmed.to_string());
            }
        }
        serde_json::Value::Array(items) => {
            for item in items {
                collect_search_chunks(item, chunks);
            }
        }
        serde_json::Value::Object(map) => {
            for value in map.values() {
                collect_search_chunks(value, chunks);
            }
        }
        _ => {}
    }
}

fn normalize_search_tokens(query: &str) -> Vec<String> {
    query
        .split(|ch: char| !ch.is_alphanumeric())
        .map(|token| token.trim().to_lowercase())
        .filter(|token| token.len() >= 2)
        .collect()
}

fn search_score(chunk: &str, tokens: &[String]) -> usize {
    let lower = chunk.to_lowercase();
    tokens
        .iter()
        .map(|token| {
            if lower.contains(token) {
                token.len()
            } else {
                0
            }
        })
        .sum()
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    match text.char_indices().nth(max_chars) {
        Some((idx, _)) => format!("{}...", &text[..idx]),
        None => text.to_string(),
    }
}

/// The restricted review roster, exposed for host integration assertions.
#[doc(hidden)]
pub fn review_allowed_tools() -> &'static [&'static str] {
    REVIEW_ALLOWED_TOOLS
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    struct HeartbeatDropNotice(Option<oneshot::Sender<()>>);

    impl Drop for HeartbeatDropNotice {
        fn drop(&mut self) {
            if let Some(sender) = self.0.take() {
                let _ = sender.send(());
            }
        }
    }

    async fn pending_heartbeat() -> (HeartbeatTask, oneshot::Receiver<()>) {
        let (started_tx, started_rx) = oneshot::channel();
        let (dropped_tx, dropped_rx) = oneshot::channel();
        let task = HeartbeatTask {
            handle: tokio::spawn(async move {
                let _notice = HeartbeatDropNotice(Some(dropped_tx));
                let _ = started_tx.send(());
                std::future::pending::<()>().await;
            }),
        };
        started_rx.await.expect("heartbeat started");
        (task, dropped_rx)
    }

    #[tokio::test]
    async fn heartbeat_stop_waits_for_task_destruction() {
        let (task, mut dropped_rx) = pending_heartbeat().await;
        task.stop().await;
        assert_eq!(dropped_rx.try_recv(), Ok(()));
    }

    #[tokio::test]
    async fn cancelling_review_owner_aborts_heartbeat() {
        let (task, dropped_rx) = pending_heartbeat().await;
        let (owned_tx, owned_rx) = oneshot::channel();
        let owner = tokio::spawn(async move {
            let _heartbeat = task;
            let _ = owned_tx.send(());
            std::future::pending::<()>().await;
        });
        owned_rx.await.expect("review owns heartbeat");
        owner.abort();
        assert!(owner.await.expect_err("review cancelled").is_cancelled());
        tokio::time::timeout(Duration::from_secs(2), dropped_rx)
            .await
            .expect("heartbeat must stop after owner cancellation")
            .expect("heartbeat task destroyed");
    }

    #[test]
    fn restricted_review_prompt_is_memory_only() {
        let snapshot = GhostEpisodeSnapshot {
            boundary_kind: crate::ghost_learning::GhostLearningBoundaryKind::TurnEnd,
            session_key: Some("cli:ghost-review".to_string()),
            subject_key: Some("chat:ghost-review".to_string()),
            user_intent_summary: "learn deploy preference".to_string(),
            assistant_outcome_summary: "prefer canary-first rollout".to_string(),
            tool_call_count: 0,
            memory_write_count: 0,
            correction_count: 0,
            preference_correction_count: 0,
            complexity_score: 1,
            reusable_lesson: None,
            decision: crate::ghost_learning::LearningDecision::ReviewAfterResponse,
            turn_facts: None,
        };

        let messages = build_restricted_review_messages(&snapshot, REVIEW_ALLOWED_TOOLS);
        let prompt = messages
            .iter()
            .filter_map(|message| message.content.as_str())
            .collect::<Vec<_>>()
            .join("\n");

        assert!(prompt.contains("durable memory"));
        assert!(prompt.contains("Do not create, edit, or request skills"));
        assert!(!prompt.contains("prompt-only skills"));
        assert!(!REVIEW_ALLOWED_TOOLS.contains(&"skill_manage"));
        for available in [&[][..], &["session_search"][..]] {
            let messages = build_restricted_review_messages(&snapshot, available);
            let request: serde_json::Value =
                serde_json::from_str(messages[1].content.as_str().unwrap()).unwrap();
            assert_eq!(request["allowedTools"], serde_json::json!(available));
            assert!(!messages[0]
                .content
                .as_str()
                .unwrap()
                .contains("memory_manage"));
            assert!(!request["task"]
                .as_str()
                .unwrap()
                .contains("directly update"));
        }
    }
}
