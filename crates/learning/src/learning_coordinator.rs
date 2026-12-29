//! Learning Coordinator — unified decision point for all learning operations
//!
//! Replaces scattered `skill_nudge_engine` + `ghost_memory_lifecycle` calls
//! in runtime.rs with a single coordinated decision flow.
//!
//! Key guarantees:
//! - Same turn never triggers two independent reviews
//! - Throttle prevents review storms (max concurrent + cooldown)
//! - Dedup prevents duplicate learning within a time window
//! - Combined review when both memory and skill nudges fire

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};

use crate::ghost_learning::{GhostLearningPolicy, LearningDecision};
use crate::learning_dedup::LearningDedup;
use crate::learning_throttle::LearningThrottle;
use crate::skill_nudge::{NudgeResult, SkillNudgeEngine};

pub trait LearningPolicy: Send + Sync {
    fn nudge_config(
        &self,
        config: &blockcell_core::config::SelfImproveNudgeConfig,
    ) -> crate::NudgeConfig {
        crate::NudgeConfig::from_config(config)
    }

    fn decide_ghost(
        &self,
        defaults: &GhostLearningPolicy,
        boundary: &crate::GhostLearningBoundary,
        turns: Option<u32>,
    ) -> LearningDecision {
        defaults.decide_with_turn_count(boundary, turns)
    }
}

pub struct DefaultLearningPolicy;

impl LearningPolicy for DefaultLearningPolicy {}

/// What kind of learning review to trigger
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LearningAction {
    /// No learning needed this turn
    Skip,
    /// Review user memory (declarative knowledge)
    MemoryReview { trigger: MemoryTrigger },
    /// Review skill library (procedural knowledge)
    SkillReview { trigger: SkillTrigger },
    /// Review both memory and skills in a single pass
    CombinedReview {
        memory_trigger: MemoryTrigger,
        skill_trigger: SkillTrigger,
    },
}

/// Why a memory review was triggered
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MemoryTrigger {
    /// Nudge threshold reached
    NudgeThreshold { count: u32 },
    /// Ghost learning boundary decision
    GhostBoundary,
    /// Pre-compress flush
    PreCompress,
    /// Session end
    SessionEnd,
    /// Session rotate
    SessionRotate,
    /// Delegation end
    DelegationEnd { success: bool },
}

/// Why a skill review was triggered
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SkillTrigger {
    /// Nudge threshold reached
    NudgeThreshold { count: u32 },
    /// Evolution trigger (skill error pattern)
    EvolutionTrigger {
        skill_name: String,
        error_count: u32,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum LearningOutputRequest {
    SessionSummary,
    DurableMemory,
    UserPreferences,
    SkillCandidate,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SkillCandidate {
    pub name: String,
    pub description: String,
    pub evidence: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct UnifiedLearningOutput {
    pub session_summary: Option<String>,
    pub durable_memory: Vec<String>,
    pub user_preferences: Vec<String>,
    pub skill_candidate: Option<SkillCandidate>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LearningBoundaryJob {
    pub session_key: String,
    pub boundary: String,
    pub reasons: Vec<String>,
    pub history_snapshot: Vec<String>,
    pub requested_outputs: Vec<LearningOutputRequest>,
}

impl LearningBoundaryJob {
    pub fn new(
        session_key: impl Into<String>,
        boundary: impl Into<String>,
        history_snapshot: Vec<String>,
        requested_output: LearningOutputRequest,
    ) -> Self {
        let boundary = boundary.into();
        Self {
            session_key: session_key.into(),
            reasons: vec![format!("{boundary}:{requested_output:?}")],
            boundary,
            history_snapshot,
            requested_outputs: vec![requested_output],
        }
    }

    fn merge(&mut self, incoming: Self) {
        for reason in incoming.reasons {
            if !self.reasons.contains(&reason) {
                self.reasons.push(reason);
            }
        }
        for output in incoming.requested_outputs {
            if !self.requested_outputs.contains(&output) {
                self.requested_outputs.push(output);
            }
        }
    }
}

/// Unified learning coordinator
///
/// Wraps SkillNudgeEngine + GhostLearningPolicy + throttle + dedup
/// into a single decision point.
struct LearningAlgorithms {
    policy: Arc<dyn LearningPolicy>,
    nudge_engine: Mutex<SkillNudgeEngine>,
    ghost_policy: Mutex<GhostLearningPolicy>,
    throttle: LearningThrottle,
    dedup: LearningDedup,
}

pub struct LearningCoordinator {
    algorithms: Option<LearningAlgorithms>,
    ghost_learning_enabled: bool,
    self_improve_review_enabled: bool,
    pending_boundary_jobs: Mutex<HashMap<(String, String), LearningBoundaryJob>>,
}

pub struct TurnReview {
    mode: ReviewMode,
    reservation: LearningReviewReservationGuard,
}

impl TurnReview {
    pub fn into_parts(self) -> (ReviewMode, LearningReviewReservationGuard) {
        (self.mode, self.reservation)
    }
}

pub struct LearningReviewReservationGuard {
    coordinator: Arc<LearningCoordinator>,
    reserved: bool,
}

impl LearningReviewReservationGuard {
    pub fn new(coordinator: Arc<LearningCoordinator>) -> Self {
        Self {
            coordinator,
            reserved: true,
        }
    }

    pub fn into_completion_guard(mut self) -> LearningReviewCompletionGuard {
        self.reserved = false;
        LearningReviewCompletionGuard {
            coordinator: Arc::clone(&self.coordinator),
        }
    }
}

impl Drop for LearningReviewReservationGuard {
    fn drop(&mut self) {
        if self.reserved {
            self.coordinator.cancel_review();
        }
    }
}

pub struct LearningReviewCompletionGuard {
    coordinator: Arc<LearningCoordinator>,
}

impl Drop for LearningReviewCompletionGuard {
    fn drop(&mut self) {
        self.coordinator.review_completed();
    }
}

impl std::fmt::Debug for LearningCoordinator {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LearningCoordinator")
            .field("ghost_learning_enabled", &self.ghost_learning_enabled)
            .field(
                "self_improve_review_enabled",
                &self.self_improve_review_enabled,
            )
            .field(
                "ghost_policy",
                &self
                    .algorithms
                    .as_ref()
                    .map(|algorithms| algorithms.ghost_policy.lock().unwrap_or_else(recover_mutex)),
            )
            .finish()
    }
}

fn recover_mutex<T>(e: std::sync::PoisonError<T>) -> T {
    tracing::warn!("LearningCoordinator Mutex poisoned, recovering");
    e.into_inner()
}

impl LearningCoordinator {
    /// Assemble learning policies using the runtime's configuration gates.
    ///
    /// Ghost capture and self-improve review are independent capabilities. When
    /// both are disabled, no algorithms are constructed. Review execution and
    /// backend access remain with the host.
    pub fn for_config(config: &blockcell_core::Config) -> Self {
        Self::with_policy(config, Arc::new(DefaultLearningPolicy))
    }

    pub fn with_policy(config: &blockcell_core::Config, policy: Arc<dyn LearningPolicy>) -> Self {
        let mut coordinator = Self::for_runtime_with(
            crate::ghost_learning::ghost_capture_enabled(config),
            config.memory.learning_system.enabled() && config.self_improve.review.enabled,
            || {
                (
                    SkillNudgeEngine::new(policy.nudge_config(&config.self_improve.nudge)),
                    GhostLearningPolicy::from_config(&config.agents.ghost.learning),
                    LearningThrottle::new(2, 300),
                    LearningDedup::new(600),
                )
            },
        );
        if let Some(algorithms) = &mut coordinator.algorithms {
            algorithms.policy = policy;
        }
        coordinator
    }

    /// Host/runtime construction seam: defer algorithm construction until the
    /// enabled capabilities have been resolved. `new` remains the explicit API.
    #[doc(hidden)]
    pub fn for_runtime_with(
        ghost_learning_enabled: bool,
        self_improve_review_enabled: bool,
        create: impl FnOnce() -> (
            SkillNudgeEngine,
            GhostLearningPolicy,
            LearningThrottle,
            LearningDedup,
        ),
    ) -> Self {
        if !ghost_learning_enabled && !self_improve_review_enabled {
            return Self::disabled();
        }
        let (nudge, policy, throttle, dedup) = create();
        Self::new(
            nudge,
            policy,
            throttle,
            dedup,
            ghost_learning_enabled,
            self_improve_review_enabled,
        )
    }

    fn disabled() -> Self {
        Self {
            algorithms: None,
            ghost_learning_enabled: false,
            self_improve_review_enabled: false,
            pending_boundary_jobs: Mutex::new(HashMap::new()),
        }
    }

    pub fn new(
        nudge_engine: SkillNudgeEngine,
        ghost_policy: GhostLearningPolicy,
        throttle: LearningThrottle,
        dedup: LearningDedup,
        ghost_learning_enabled: bool,
        self_improve_review_enabled: bool,
    ) -> Self {
        Self {
            algorithms: Some(LearningAlgorithms {
                policy: Arc::new(DefaultLearningPolicy),
                nudge_engine: Mutex::new(nudge_engine),
                ghost_policy: Mutex::new(ghost_policy),
                throttle,
                dedup,
            }),
            ghost_learning_enabled,
            self_improve_review_enabled,
            pending_boundary_jobs: Mutex::new(HashMap::new()),
        }
    }

    pub fn enqueue_boundary_job(&self, job: LearningBoundaryJob) {
        if self.algorithms.is_none() {
            return;
        }
        let key = (job.session_key.clone(), job.boundary.clone());
        let mut jobs = self
            .pending_boundary_jobs
            .lock()
            .unwrap_or_else(recover_mutex);
        match jobs.get_mut(&key) {
            Some(existing) => existing.merge(job),
            None => {
                jobs.insert(key, job);
            }
        }
    }

    pub fn take_boundary_job(
        &self,
        session_key: &str,
        boundary: &str,
    ) -> Option<LearningBoundaryJob> {
        self.algorithms.as_ref()?;
        self.pending_boundary_jobs
            .lock()
            .unwrap_or_else(recover_mutex)
            .remove(&(session_key.to_string(), boundary.to_string()))
    }

    /// Called at the start of each user turn
    ///
    /// Replaces:
    /// - `ghost_memory_lifecycle.on_turn_start()`
    /// - `skill_nudge_engine.record_user_turn()`
    pub fn on_turn_start(&self, is_real_user: bool) {
        let Some(algorithms) = self.algorithms.as_ref() else {
            return;
        };
        if is_real_user {
            algorithms
                .nudge_engine
                .lock()
                .unwrap_or_else(recover_mutex)
                .record_user_turn();
        }
    }

    /// Record a tool iteration (each LLM call + tool execution)
    ///
    /// Replaces: `skill_nudge_engine.record_iteration()`
    pub fn record_iteration(&self) {
        let Some(algorithms) = self.algorithms.as_ref() else {
            return;
        };
        algorithms
            .nudge_engine
            .lock()
            .unwrap_or_else(recover_mutex)
            .record_iteration();
    }

    /// Evaluate what learning action to take at turn end
    ///
    /// Called before the LLM loop to check memory nudge,
    /// and after each iteration to check skill nudge.
    /// Returns the combined action.
    ///
    /// Replaces:
    /// - `skill_nudge_engine.check_memory_nudge()` + `check_skill_nudge()`
    /// - `deferred_review_mode` logic
    pub fn evaluate_nudge(
        &self,
        has_memory_store: bool,
        has_skill_tool: bool,
        existing_action: Option<&LearningAction>,
    ) -> LearningAction {
        let Some(algorithms) = self.algorithms.as_ref() else {
            return LearningAction::Skip;
        };
        if !self.self_improve_review_enabled {
            return LearningAction::Skip;
        }

        if !algorithms.throttle.try_start_review() {
            return LearningAction::Skip;
        }

        // First, check thresholds WITHOUT resetting counters (read-only check)
        // This allows dedup to block the review without losing counter values
        let mut engine = algorithms.nudge_engine.lock().unwrap_or_else(recover_mutex);
        let turns_before = engine.turns_since_memory();
        let iterations_before = engine.iterations_since_skill();

        let memory_due = engine.would_memory_nudge() && has_memory_store;
        let skill_due = engine.would_skill_nudge() && has_skill_tool;

        // Dedup check — BEFORE resetting counters
        let dedup_key = if memory_due && skill_due {
            "combined_nudge".to_string()
        } else if memory_due {
            "memory_nudge".to_string()
        } else if skill_due {
            "skill_nudge".to_string()
        } else {
            algorithms.throttle.cancel_review(); // rollback — no nudge due
            return existing_action.cloned().unwrap_or(LearningAction::Skip);
        };

        if algorithms.dedup.is_duplicate(&dedup_key) {
            // Counters NOT reset — next turn will still see the same counts
            algorithms.throttle.cancel_review(); // rollback — dedup blocked
            return existing_action.cloned().unwrap_or(LearningAction::Skip);
        }

        // Now that dedup passed, actually trigger the nudge (which resets counters).
        // Only call check_*_nudge() for the nudges that are actually due,
        // to avoid resetting counters for nudges that aren't due yet.
        // Previously, both check_memory_nudge() and check_skill_nudge() were
        // called unconditionally, which could reset the skill counter even
        // when only a memory nudge was due (and vice versa).
        if memory_due {
            let _memory_nudge = engine.check_memory_nudge();
        }
        if skill_due {
            let _skill_nudge = engine.check_skill_nudge();
        }

        // Determine action — use pre-captured counts
        let new_action = if memory_due && skill_due {
            LearningAction::CombinedReview {
                memory_trigger: MemoryTrigger::NudgeThreshold {
                    count: turns_before,
                },
                skill_trigger: SkillTrigger::NudgeThreshold {
                    count: iterations_before,
                },
            }
        } else if memory_due {
            LearningAction::MemoryReview {
                trigger: MemoryTrigger::NudgeThreshold {
                    count: turns_before,
                },
            }
        } else if skill_due {
            LearningAction::SkillReview {
                trigger: SkillTrigger::NudgeThreshold {
                    count: iterations_before,
                },
            }
        } else {
            algorithms.throttle.cancel_review(); // rollback — no nudge due after actual check
            return existing_action.cloned().unwrap_or(LearningAction::Skip);
        };

        // Note: counters are already reset by check_memory_nudge()/check_skill_nudge()
        // when they trigger, so no additional reset needed here.

        // If there's an existing action, merge/upgrade — use actual counts from new_action
        match (&new_action, existing_action) {
            (
                LearningAction::SkillReview {
                    trigger: new_skill_trigger,
                },
                Some(LearningAction::MemoryReview {
                    trigger: mem_trigger,
                }),
            ) => LearningAction::CombinedReview {
                memory_trigger: mem_trigger.clone(),
                skill_trigger: new_skill_trigger.clone(),
            },
            (
                LearningAction::MemoryReview {
                    trigger: new_mem_trigger,
                },
                Some(LearningAction::SkillReview {
                    trigger: skill_trigger,
                }),
            ) => LearningAction::CombinedReview {
                memory_trigger: new_mem_trigger.clone(),
                skill_trigger: skill_trigger.clone(),
            },
            _ => new_action,
        }
    }

    pub fn begin_turn_review(self: &Arc<Self>, has_memory: bool) -> Option<TurnReview> {
        self.check_memory_nudge(has_memory)?;
        Some(TurnReview {
            mode: ReviewMode::Memory,
            reservation: LearningReviewReservationGuard::new(self.clone()),
        })
    }

    pub fn consider_skill_review(
        self: &Arc<Self>,
        has_skill: bool,
        pending: &mut Option<TurnReview>,
    ) -> bool {
        if let Some(review) = pending {
            if review.mode != ReviewMode::Memory
                || !Arc::ptr_eq(self, &review.reservation.coordinator)
                || self.check_skill_nudge(has_skill, true).is_none()
            {
                return false;
            }
            review.mode = ReviewMode::Combined;
        } else {
            if self.check_skill_nudge(has_skill, false).is_none() {
                return false;
            }
            *pending = Some(TurnReview {
                mode: ReviewMode::Skill,
                reservation: LearningReviewReservationGuard::new(self.clone()),
            });
        }
        true
    }

    /// Check memory nudge only (called before LLM loop)
    ///
    /// Returns the memory action if a memory nudge is due.
    /// This is separate from evaluate_nudge because memory nudge
    /// is checked once before the loop, while skill nudge is
    /// checked each iteration.
    pub fn check_memory_nudge(&self, has_memory_store: bool) -> Option<MemoryTrigger> {
        let Some(algorithms) = self.algorithms.as_ref() else {
            return None;
        };
        if !self.self_improve_review_enabled {
            return None;
        }

        // 先用只读判断检查阈值和资源可用性，避免阈值已到但资源不可用时消耗计数器
        {
            let engine = algorithms.nudge_engine.lock().unwrap_or_else(recover_mutex);
            if !engine.would_memory_nudge() || !has_memory_store {
                return None;
            }
        }

        // throttle 检查必须在 dedup 写入之前完成，
        // 否则 throttle 失败时 dedup 已写入，导致后续同类 nudge 被误判重复
        if !algorithms.throttle.try_start_review() {
            return None;
        }

        // dedup 只读检查：如果 key 已存在，rollback throttle 并返回
        if algorithms.dedup.contains_recent("memory_nudge") {
            algorithms.throttle.cancel_review();
            return None;
        }

        // throttle 和 dedup 都通过，确认 review 会启动，现在写入 dedup 记录
        algorithms.dedup.record("memory_nudge");

        let mut engine = algorithms.nudge_engine.lock().unwrap_or_else(recover_mutex);
        // Capture count before check resets it
        let turns_before = engine.turns_since_memory();
        let memory_nudge = engine.check_memory_nudge();

        if memory_nudge == NudgeResult::NoNudge {
            algorithms.throttle.cancel_review(); // rollback the try_start_review increment
            return None;
        }

        // Use pre-captured count (check_memory_nudge already reset the counter)
        Some(MemoryTrigger::NudgeThreshold {
            count: turns_before,
        })
    }

    /// Check skill nudge only (called each iteration)
    ///
    /// Returns the skill action if a skill nudge is due,
    /// potentially upgrading an existing memory action to combined.
    ///
    /// If `existing_memory` is true, the caller already reserved a throttle
    /// slot via `check_memory_nudge`, so we skip `try_start_review()` to
    /// avoid double-counting (which would leak the throttle counter).
    pub fn check_skill_nudge(
        &self,
        has_skill_tool: bool,
        existing_memory: bool,
    ) -> Option<SkillTrigger> {
        let Some(algorithms) = self.algorithms.as_ref() else {
            return None;
        };
        if !self.self_improve_review_enabled {
            return None;
        }

        // 先用只读判断检查阈值和资源可用性，避免阈值已到但资源不可用时消耗计数器
        {
            let engine = algorithms.nudge_engine.lock().unwrap_or_else(recover_mutex);
            if !engine.would_skill_nudge() || !has_skill_tool {
                return None;
            }
        }

        // throttle 检查必须在 dedup 写入之前完成，
        // 否则 throttle 失败时 dedup 已写入，导致后续同类 nudge 被误判重复
        // Only reserve a new throttle slot if no memory review is already pending.
        // If existing_memory is true, the caller's memory slot covers this review too.
        if !existing_memory && !algorithms.throttle.try_start_review() {
            return None;
        }

        // dedup 只读检查：如果 key 已存在，rollback throttle 并返回
        let dedup_key = if existing_memory {
            "combined_nudge"
        } else {
            "skill_nudge"
        };
        if algorithms.dedup.contains_recent(dedup_key) {
            if !existing_memory {
                algorithms.throttle.cancel_review();
            }
            return None;
        }

        // throttle 和 dedup 都通过，确认 review 会启动，现在写入 dedup 记录
        algorithms.dedup.record(dedup_key);

        let mut engine = algorithms.nudge_engine.lock().unwrap_or_else(recover_mutex);
        // Capture count before check resets it
        let iterations_before = engine.iterations_since_skill();
        let skill_nudge = engine.check_skill_nudge();

        if skill_nudge == NudgeResult::NoNudge {
            if !existing_memory {
                algorithms.throttle.cancel_review(); // rollback only if we reserved a slot
            }
            return None;
        }

        // Use pre-captured count (check_skill_nudge already reset the counter)
        Some(SkillTrigger::NudgeThreshold {
            count: iterations_before,
        })
    }

    /// Reset skill counter after a skill write tool is used
    ///
    /// Replaces: `skill_nudge_engine.reset_skill()`
    pub fn reset_skill(&self) {
        let Some(algorithms) = self.algorithms.as_ref() else {
            return;
        };
        algorithms
            .nudge_engine
            .lock()
            .unwrap_or_else(recover_mutex)
            .reset_skill();
    }

    /// Reset memory counter after a memory write tool is used
    ///
    /// Replaces: `skill_nudge_engine.reset_memory()`
    pub fn reset_memory(&self) {
        let Some(algorithms) = self.algorithms.as_ref() else {
            return;
        };
        algorithms
            .nudge_engine
            .lock()
            .unwrap_or_else(recover_mutex)
            .reset_memory();
    }

    /// Record that a review has started (for throttle tracking)
    pub fn review_started(&self) {
        let Some(algorithms) = self.algorithms.as_ref() else {
            return;
        };
        algorithms.throttle.review_started();
    }

    /// Record that a review has completed (for throttle tracking)
    pub fn review_completed(&self) {
        let Some(algorithms) = self.algorithms.as_ref() else {
            return;
        };
        algorithms.throttle.review_completed();
    }

    pub fn cancel_review(&self) {
        let Some(algorithms) = self.algorithms.as_ref() else {
            return;
        };
        algorithms.throttle.cancel_review();
    }

    #[doc(hidden)]
    pub fn allows_session_capture(session_key: &str) -> bool {
        !session_key.starts_with("subagent:")
    }

    #[doc(hidden)]
    pub fn ghost_decide_with_config(
        config: &blockcell_core::Config,
        boundary: &crate::ghost_learning::GhostLearningBoundary,
    ) -> LearningDecision {
        Self::ghost_decide_with_policy(config, boundary, &DefaultLearningPolicy)
    }

    pub fn ghost_decide_with_policy(
        config: &blockcell_core::Config,
        boundary: &crate::GhostLearningBoundary,
        strategy: &dyn LearningPolicy,
    ) -> LearningDecision {
        if !crate::ghost_learning::ghost_capture_enabled(config) {
            return LearningDecision::Ignore;
        }
        Self::decide_ghost_boundary(
            strategy,
            &GhostLearningPolicy::from_config(&config.agents.ghost.learning),
            boundary,
            None,
        )
    }

    fn decide_ghost_boundary(
        strategy: &dyn LearningPolicy,
        policy: &GhostLearningPolicy,
        boundary: &crate::ghost_learning::GhostLearningBoundary,
        turn_count: Option<u32>,
    ) -> LearningDecision {
        if boundary
            .session_key
            .as_deref()
            .is_some_and(|key| !Self::allows_session_capture(key))
        {
            return LearningDecision::Ignore;
        }
        strategy.decide_ghost(policy, boundary, turn_count)
    }

    /// Get the ghost learning policy decision for a boundary
    pub fn ghost_decide(
        &self,
        boundary: &crate::ghost_learning::GhostLearningBoundary,
    ) -> LearningDecision {
        self.ghost_decide_with_turn_count(boundary, None)
    }

    /// Get the ghost learning policy decision with turn count
    pub fn ghost_decide_with_turn_count(
        &self,
        boundary: &crate::ghost_learning::GhostLearningBoundary,
        turn_count: Option<u32>,
    ) -> LearningDecision {
        let Some(algorithms) = self.algorithms.as_ref() else {
            return LearningDecision::Ignore;
        };
        if !self.ghost_learning_enabled {
            return LearningDecision::Ignore;
        }
        let policy = algorithms
            .ghost_policy
            .lock()
            .unwrap_or_else(recover_mutex)
            .clone();
        Self::decide_ghost_boundary(algorithms.policy.as_ref(), &policy, boundary, turn_count)
    }

    /// 从配置更新 ghost 学习策略（支持热重载）
    pub fn update_ghost_policy(&self, config: &blockcell_core::config::GhostLearningConfig) {
        let Some(algorithms) = self.algorithms.as_ref() else {
            return;
        };
        let new_policy = GhostLearningPolicy::from_config(config);
        *algorithms.ghost_policy.lock().unwrap_or_else(recover_mutex) = new_policy;
    }

    /// Check if self-improve review is enabled
    pub fn is_self_improve_enabled(&self) -> bool {
        self.self_improve_review_enabled
    }

    /// Get debug status
    pub fn status(&self) -> String {
        let Some(algorithms) = self.algorithms.as_ref() else {
            return "LearningCoordinator: disabled".into();
        };
        format!(
            "LearningCoordinator: nudge={}, throttle_active={}, dedup_entries={}",
            algorithms
                .nudge_engine
                .lock()
                .unwrap_or_else(recover_mutex)
                .status(),
            algorithms.throttle.active_count(),
            algorithms.dedup.len(),
        )
    }
}

/// Convert LearningAction to the ReviewMode used by spawn_review
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReviewMode {
    Skill,
    Memory,
    Combined,
}

impl From<&LearningAction> for Option<ReviewMode> {
    fn from(action: &LearningAction) -> Self {
        match action {
            LearningAction::Skip => None,
            LearningAction::MemoryReview { .. } => Some(ReviewMode::Memory),
            LearningAction::SkillReview { .. } => Some(ReviewMode::Skill),
            LearningAction::CombinedReview { .. } => Some(ReviewMode::Combined),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::skill_nudge::NudgeConfig;

    #[test]
    fn background_switches_do_not_enable_reviews_when_only_ghost_is_requested() {
        let mut config = blockcell_core::Config::default();
        assert!(LearningCoordinator::for_config(&config)
            .algorithms
            .is_none());
        config.agents.ghost.learning.capture_enabled = Some(true);
        let coordinator = LearningCoordinator::for_config(&config);
        assert!(coordinator.ghost_learning_enabled);
        assert!(!coordinator.is_self_improve_enabled());
        config.memory.learning_system.enabled = Some(false);
        assert!(LearningCoordinator::for_config(&config)
            .algorithms
            .is_none());
        config.memory.learning_system.enabled = Some(true);
        config.agents.ghost.learning.capture_enabled = Some(false);
        let coordinator = LearningCoordinator::for_config(&config);
        assert!(!coordinator.ghost_learning_enabled);
        assert!(coordinator.is_self_improve_enabled());
    }

    #[test]
    fn config_factory_preserves_independent_runtime_gates() {
        for learning_enabled in [false, true] {
            for legacy_enabled in [false, true] {
                for capture_enabled in [None, Some(false), Some(true)] {
                    for review_enabled in [false, true] {
                        let mut config = blockcell_core::Config::default();
                        config.memory.learning_system.enabled = Some(learning_enabled);
                        config.agents.ghost.learning.enabled = legacy_enabled;
                        config.agents.ghost.learning.capture_enabled = capture_enabled;
                        config.self_improve.review.enabled = review_enabled;
                        // The review gate is independent of the nudge gate.
                        config.self_improve.nudge.enabled = false;
                        let coord = LearningCoordinator::for_config(&config);
                        let ghost_enabled =
                            learning_enabled && capture_enabled.unwrap_or(legacy_enabled);
                        assert_eq!(coord.ghost_learning_enabled, ghost_enabled);
                        let review_active = learning_enabled && review_enabled;
                        assert_eq!(coord.is_self_improve_enabled(), review_active);
                        assert_eq!(coord.algorithms.is_some(), ghost_enabled || review_active);
                        for _ in 0..20 {
                            coord.on_turn_start(true);
                            coord.record_iteration();
                        }
                        assert_eq!(coord.evaluate_nudge(true, true, None), LearningAction::Skip);
                    }
                }
            }
        }
    }

    #[test]
    fn config_factory_preserves_policy_thresholds_and_review_limits() {
        let mut config = blockcell_core::Config::default();
        config.memory.learning_system.enabled = Some(true);
        config.agents.ghost.learning.capture_enabled = Some(true);
        config.agents.ghost.learning.method_tool_threshold = 9;
        config.agents.ghost.learning.turn_review_interval = 17;
        config.self_improve.review.enabled = true;
        config.self_improve.nudge.enabled = true;
        config.self_improve.nudge.skill_soft_threshold = 7;
        config.self_improve.nudge.skill_hard_threshold = 11;
        config.self_improve.nudge.memory_soft_threshold = 4;
        config.self_improve.nudge.memory_hard_threshold = 8;
        let coord = LearningCoordinator::for_config(&config);
        let algorithms = coord.algorithms.as_ref().expect("enabled algorithms");
        assert_eq!(
            *algorithms.ghost_policy.lock().unwrap(),
            GhostLearningPolicy::from_config(&config.agents.ghost.learning)
        );
        for _ in 0..3 {
            coord.on_turn_start(true);
        }
        for _ in 0..6 {
            coord.record_iteration();
        }
        assert_eq!(coord.evaluate_nudge(true, true, None), LearningAction::Skip);
        coord.on_turn_start(true);
        coord.record_iteration();
        assert_eq!(
            coord.evaluate_nudge(true, true, None),
            LearningAction::CombinedReview {
                memory_trigger: MemoryTrigger::NudgeThreshold { count: 4 },
                skill_trigger: SkillTrigger::NudgeThreshold { count: 7 },
            }
        );
        assert!(algorithms.dedup.contains_recent("combined_nudge"));
        // The combined review holds one slot; only one additional slot remains.
        assert!(algorithms.throttle.try_start_review());
        assert!(!algorithms.throttle.try_start_review());
        algorithms.throttle.cancel_review();
        coord.review_completed();
        assert!(!algorithms.throttle.try_start_review());
    }

    #[test]
    fn disabled_runtime_coordinator_never_constructs_learning_algorithms() {
        let constructions = std::cell::Cell::new(0);
        let coord = LearningCoordinator::for_runtime_with(false, false, || {
            constructions.set(constructions.get() + 1);
            (
                SkillNudgeEngine::new(NudgeConfig::default()),
                GhostLearningPolicy::default(),
                LearningThrottle::new(2, 300),
                LearningDedup::new(600),
            )
        });
        assert_eq!(
            constructions.get(),
            0,
            "disabled runtime constructed learning algorithms"
        );
        assert!(coord.status().contains("disabled"));
        for _ in 0..20 {
            coord.on_turn_start(true);
            coord.record_iteration();
        }
        coord.reset_skill();
        coord.reset_memory();
        coord.review_started();
        coord.cancel_review();
        coord.review_completed();
        assert_eq!(coord.evaluate_nudge(true, true, None), LearningAction::Skip);
        assert!(coord.check_memory_nudge(true).is_none());
        assert!(coord.check_skill_nudge(true, false).is_none());
        assert!(!coord.is_self_improve_enabled());
        coord.update_ghost_policy(&blockcell_core::config::GhostLearningConfig::default());
        let boundary = crate::ghost_learning::GhostLearningBoundary {
            kind: crate::ghost_learning::GhostLearningBoundaryKind::SessionEnd,
            session_key: Some("cli:disabled".into()),
            subject_key: None,
            user_intent_summary: "remember this".into(),
            assistant_outcome_summary: "done".into(),
            tool_call_count: 12,
            memory_write_count: 1,
            correction_count: 1,
            preference_correction_count: 1,
            success: true,
            complexity_score: 100,
            reusable_lesson: Some("disabled must ignore".into()),
            turn_facts: None,
        };
        assert_eq!(coord.ghost_decide(&boundary), LearningDecision::Ignore);
        assert_eq!(
            coord.ghost_decide_with_turn_count(&boundary, Some(99)),
            LearningDecision::Ignore
        );
        coord.enqueue_boundary_job(LearningBoundaryJob::new(
            "cli:disabled",
            "session_end",
            vec!["user: ignored".into()],
            LearningOutputRequest::DurableMemory,
        ));
        assert!(coord
            .take_boundary_job("cli:disabled", "session_end")
            .is_none());
        assert!(
            coord.status().contains("disabled"),
            "disabled methods must not lazily construct algorithms"
        );
        assert_eq!(constructions.get(), 0);
    }

    #[test]
    fn enabled_runtime_coordinator_constructs_algorithms_once_and_keeps_behavior() {
        for (ghost, review) in [(true, false), (false, true), (true, true)] {
            let constructions = std::cell::Cell::new(0);
            let coord = LearningCoordinator::for_runtime_with(ghost, review, || {
                constructions.set(constructions.get() + 1);
                (
                    SkillNudgeEngine::new(NudgeConfig {
                        min_nudge_interval_secs: 0,
                        ..Default::default()
                    }),
                    GhostLearningPolicy::default(),
                    LearningThrottle::new(2, 0),
                    LearningDedup::new(0),
                )
            });
            assert_eq!(constructions.get(), 1);
            assert_eq!(coord.is_self_improve_enabled(), review);
            for _ in 0..3 {
                coord.on_turn_start(true);
            }
            assert_eq!(coord.check_memory_nudge(true).is_some(), review);
            assert_eq!(constructions.get(), 1);
        }
    }

    #[test]
    fn explicit_legacy_constructor_retains_state_with_both_review_flags_false() {
        let coord = LearningCoordinator::new(
            SkillNudgeEngine::new(NudgeConfig::default()),
            GhostLearningPolicy::default(),
            LearningThrottle::new(2, 300),
            LearningDedup::new(600),
            false,
            false,
        );
        assert!(!coord.status().contains("disabled"));
        coord.on_turn_start(true);
        coord.enqueue_boundary_job(LearningBoundaryJob::new(
            "cli:legacy",
            "session_end",
            vec!["user: retained".into()],
            LearningOutputRequest::DurableMemory,
        ));
        assert!(coord
            .take_boundary_job("cli:legacy", "session_end")
            .is_some());
        assert_eq!(coord.evaluate_nudge(true, true, None), LearningAction::Skip);
    }

    fn test_coordinator() -> LearningCoordinator {
        let nudge_engine = SkillNudgeEngine::new(NudgeConfig {
            min_nudge_interval_secs: 0,
            ..Default::default()
        });
        let ghost_policy = GhostLearningPolicy::default();
        let throttle = LearningThrottle::new(2, 0);
        let dedup = LearningDedup::new(0); // 0 window = no dedup for tests
        LearningCoordinator::new(nudge_engine, ghost_policy, throttle, dedup, true, true)
    }

    #[test]
    fn test_skip_when_no_nudge() {
        let coord = test_coordinator();
        let action = coord.evaluate_nudge(true, true, None);
        assert_eq!(action, LearningAction::Skip);
    }

    #[test]
    fn test_memory_nudge_after_turns() {
        let coord = test_coordinator();
        // 3 user turns = soft threshold for memory
        for _ in 0..3 {
            coord.on_turn_start(true);
        }
        let trigger = coord.check_memory_nudge(true);
        assert!(trigger.is_some());
    }

    #[test]
    fn turn_review_upgrades_once_and_releases_on_abandonment() {
        let coordinator = Arc::new(test_coordinator());
        for _ in 0..3 {
            coordinator.on_turn_start(true);
        }
        let mut review = coordinator.begin_turn_review(true);
        assert_eq!(review.as_ref().unwrap().mode, ReviewMode::Memory);
        for _ in 0..2 {
            for _ in 0..5 {
                coordinator.record_iteration();
            }
            coordinator.consider_skill_review(true, &mut review);
            assert_eq!(review.as_ref().unwrap().mode, ReviewMode::Combined);
            assert_eq!(
                coordinator
                    .algorithms
                    .as_ref()
                    .unwrap()
                    .throttle
                    .active_count(),
                1
            );
        }
        drop(review);
        assert_eq!(
            coordinator
                .algorithms
                .as_ref()
                .unwrap()
                .throttle
                .active_count(),
            0
        );
    }

    #[test]
    fn pending_review_reservation_releases_slot_when_dropped_before_spawn() {
        let coord = std::sync::Arc::new(LearningCoordinator::new(
            SkillNudgeEngine::new(NudgeConfig {
                min_nudge_interval_secs: 0,
                ..Default::default()
            }),
            GhostLearningPolicy::default(),
            LearningThrottle::new(1, 300),
            LearningDedup::new(0),
            true,
            true,
        ));
        for _ in 0..3 {
            coord.on_turn_start(true);
        }
        assert!(coord.check_memory_nudge(true).is_some());

        let reservation = LearningReviewReservationGuard::new(std::sync::Arc::clone(&coord));
        drop(reservation);

        for _ in 0..3 {
            coord.on_turn_start(true);
        }
        assert!(coord.check_memory_nudge(true).is_some());
    }

    #[test]
    fn test_skill_nudge_after_iterations() {
        let coord = test_coordinator();
        // 5 iterations = soft threshold for skill
        for _ in 0..5 {
            coord.record_iteration();
        }
        let trigger = coord.check_skill_nudge(true, false);
        assert!(trigger.is_some());
    }

    #[test]
    fn test_combined_when_both_due() {
        let coord = test_coordinator();
        // 3 user turns for memory
        for _ in 0..3 {
            coord.on_turn_start(true);
        }
        // 5 iterations for skill
        for _ in 0..5 {
            coord.record_iteration();
        }
        let action = coord.evaluate_nudge(true, true, None);
        assert!(matches!(action, LearningAction::CombinedReview { .. }));
    }

    #[test]
    fn test_skill_upgrades_memory_to_combined() {
        let coord = test_coordinator();
        // Memory nudge fires first
        for _ in 0..3 {
            coord.on_turn_start(true);
        }
        let memory_trigger = coord.check_memory_nudge(true);
        assert!(memory_trigger.is_some());

        // Then skill nudge fires
        for _ in 0..5 {
            coord.record_iteration();
        }
        let skill_trigger = coord.check_skill_nudge(true, true);
        assert!(skill_trigger.is_some());
    }

    #[test]
    fn test_reset_skill_after_write() {
        let coord = test_coordinator();
        for _ in 0..5 {
            coord.record_iteration();
        }
        coord.reset_skill();
        let trigger = coord.check_skill_nudge(true, false);
        assert!(trigger.is_none());
    }

    #[test]
    fn test_reset_memory_after_write() {
        let coord = test_coordinator();
        for _ in 0..3 {
            coord.on_turn_start(true);
        }
        coord.reset_memory();
        let trigger = coord.check_memory_nudge(true);
        assert!(trigger.is_none());
    }

    #[test]
    fn test_disabled_self_improve() {
        let nudge_engine = SkillNudgeEngine::new(NudgeConfig {
            min_nudge_interval_secs: 0,
            ..Default::default()
        });
        let ghost_policy = GhostLearningPolicy::default();
        let throttle = LearningThrottle::new(2, 0);
        let dedup = LearningDedup::new(0);
        let coord =
            LearningCoordinator::new(nudge_engine, ghost_policy, throttle, dedup, true, false);
        for _ in 0..3 {
            coord.on_turn_start(true);
        }
        let trigger = coord.check_memory_nudge(true);
        assert!(trigger.is_none());
    }

    #[test]
    fn test_review_mode_conversion() {
        assert_eq!(Option::<ReviewMode>::from(&LearningAction::Skip), None);
        assert_eq!(
            Option::<ReviewMode>::from(&LearningAction::MemoryReview {
                trigger: MemoryTrigger::NudgeThreshold { count: 3 }
            }),
            Some(ReviewMode::Memory)
        );
        assert_eq!(
            Option::<ReviewMode>::from(&LearningAction::SkillReview {
                trigger: SkillTrigger::NudgeThreshold { count: 5 }
            }),
            Some(ReviewMode::Skill)
        );
        assert_eq!(
            Option::<ReviewMode>::from(&LearningAction::CombinedReview {
                memory_trigger: MemoryTrigger::NudgeThreshold { count: 3 },
                skill_trigger: SkillTrigger::NudgeThreshold { count: 5 },
            }),
            Some(ReviewMode::Combined)
        );
    }

    #[test]
    fn coordinated_boundary_coalesces_requested_outputs_and_history() {
        let coord = test_coordinator();
        coord.enqueue_boundary_job(LearningBoundaryJob::new(
            "cli:release",
            "pre_compress",
            vec!["user: remember canary releases".to_string()],
            LearningOutputRequest::SessionSummary,
        ));
        coord.enqueue_boundary_job(LearningBoundaryJob::new(
            "cli:release",
            "pre_compress",
            vec!["new history must not replace the first snapshot".to_string()],
            LearningOutputRequest::DurableMemory,
        ));
        coord.enqueue_boundary_job(LearningBoundaryJob::new(
            "cli:release",
            "pre_compress",
            vec![],
            LearningOutputRequest::UserPreferences,
        ));
        coord.enqueue_boundary_job(LearningBoundaryJob::new(
            "cli:release",
            "pre_compress",
            vec![],
            LearningOutputRequest::SkillCandidate,
        ));

        let job = coord
            .take_boundary_job("cli:release", "pre_compress")
            .expect("coalesced boundary job");
        assert_eq!(job.history_snapshot.len(), 1);
        assert_eq!(job.requested_outputs.len(), 4);
        assert_eq!(job.reasons.len(), 4);
    }
}
