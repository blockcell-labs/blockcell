//! Memory state, extraction policy, prompt budgets, and compact recovery.
//!
//! Runtime execution is supplied by the host; this domain has no Agent dependency.

pub mod ghost_memory_provider;
pub mod ghost_recall;
pub mod metrics;
mod metrics_event;

pub mod auto_memory;
pub mod compact;
pub mod memory_system;
pub mod prompt;
pub mod response_cache;
pub mod session_memory;
pub mod token;

pub use memory_system::{MemorySystem, MemorySystemConfig, MemorySystemState};

pub mod circuit_breaker;
pub mod dream;
pub mod engine;
pub mod extraction;
