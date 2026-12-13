//! Dream background memory consolidation plugin.

mod blocking;
pub mod consolidator;
pub mod dream_service;

pub use blockcell_memory::dream::{
    DreamOutcome, DreamRequest, DreamRunError, DreamRunner, DreamRunnerHandle,
};

pub use consolidator::{
    check_gates, ConsolidatorConfig, DreamConsolidator, DreamError, DreamState, GateCheckResult,
    SESSION_GATE_THRESHOLD, TIME_GATE_THRESHOLD_HOURS,
};
pub use dream_service::{DreamService, DreamServiceConfig};
