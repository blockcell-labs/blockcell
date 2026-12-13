pub mod adapter;
pub mod audit;
pub mod capability_provider;
pub mod capability_versioning;
pub mod core_evolution;
pub mod dispatcher;
pub mod engine;
pub mod evolution;
mod file_owner_lock;
pub mod manager;
pub mod openclaw_parser;
mod progressive_index;
pub mod service;
pub mod versioning;

pub use capability_provider::{
    new_registry_handle, CapabilityExecutor, CapabilityRegistry, CapabilityRegistryHandle,
    ProcessProvider, RegistryStats, ScriptProvider,
};
pub use capability_versioning::{
    CapabilityVersion, CapabilityVersionHistory, CapabilityVersionManager, CapabilityVersionSource,
};
pub use core_evolution::{CoreEvolution, EvolutionStep};
pub use dispatcher::{SkillDispatchResult, SkillDispatcher, ToolCallRecord};
pub use engine::{EngineConfig, ExecutionResult, RhaiEngine, SkillExecutor};
pub use evolution::{
    EvolutionContext, LLMProvider, SkillEvolution, SkillLayout, SkillType, TriggerReason,
};
pub use manager::{
    discover_skills, load_skill_meta, Skill, SkillCard, SkillCommandSpec, SkillInstallSpec,
    SkillManager, SkillMeta, SkillResource, SkillSource, SkillTestFixture,
};
pub use openclaw_parser::read_skill_description;
pub use service::{
    CapabilityErrorReport, ErrorReport, EvolutionService, EvolutionServiceConfig,
    SingleEvolutionResult, SkillRecordSummary,
};
pub use versioning::{SkillVersion, VersionHistory, VersionManager, VersionSource};
pub mod agent_catalog;
