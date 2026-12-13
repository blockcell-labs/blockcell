//! Compatibility export of the skill-file mutation DTO; backends live in storage.
pub use blockcell_runtime_api::skills::SkillFileMutation;

#[cfg(test)]
pub use blockcell_storage::skill_file_store::SkillFileStore;
