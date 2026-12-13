//! Learning decisions and coordination, independent of host execution and storage.
//!
//! Hosts share a single coordinator for nudges, boundary jobs and review leases.
//! Execution, persistence and model calls remain the responsibility of the host.

pub mod ghost_learning;
pub mod ghost_metrics;
pub mod learning_coordinator;
pub mod learning_dedup;
pub mod learning_throttle;
pub mod skill_nudge;

pub use ghost_learning::{
    estimate_turn_complexity_score, GhostEpisodeSnapshot, GhostLearningBoundary,
    GhostLearningBoundaryKind, GhostLearningPolicy, LearningDecision,
};
pub use ghost_metrics::{
    get_ghost_metrics, ghost_metrics_summary, record_fork_alignment_miss_from_fork,
    record_fork_prompt_cache_usage_from_fork, reset_ghost_metrics_for_paths,
    ForkPromptCacheUsageSnapshot, GhostMetrics, GhostMetricsSnapshot,
};
pub use learning_coordinator::{
    DefaultLearningPolicy, LearningAction, LearningBoundaryJob, LearningCoordinator,
    LearningOutputRequest, LearningPolicy, LearningReviewCompletionGuard,
    LearningReviewReservationGuard, MemoryTrigger, ReviewMode, SkillCandidate, SkillTrigger,
    TurnReview, UnifiedLearningOutput,
};
pub use learning_dedup::LearningDedup;
pub use learning_throttle::LearningThrottle;
pub use skill_nudge::{NudgeConfig, NudgeResult, SkillNudgeEngine};

pub mod ghost_background_review;
pub mod review_services;
