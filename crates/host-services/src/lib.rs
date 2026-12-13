//! Explicit default assembly for executable hosts.
//!
//! Runtime and contract crates must never depend on this crate. The host chooses
//! these implementations and retains responsibility for identity, authorization,
//! plugin selection and lifecycle ownership.

mod dream;
pub mod memory;
pub mod services;
pub mod skills;

pub use dream::dream_runner;
pub use memory::{validate_memory_backends, MemoryBackendRegistry};
pub use services::{
    audit_sink, context_builder, fork_tool_executor, local_filesystem_services, new_runtime,
    optional_ghost_memory_provider_factory, session_event_log, task_record_store,
    tool_result_store,
};
pub use skills::{
    create_evolution_deploy_callback, create_evolution_deploy_callback_with_services,
    load_skill_manager, skill_file_store, CapabilityRegistryAdapter, CoreEvolutionAdapter,
    ProviderLLMBridge, SkillEvolutionLLMBridge,
};
pub mod resources;
