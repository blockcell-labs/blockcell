use std::sync::Arc;

use blockcell_core::{Config, Paths};
use blockcell_host_services::memory::MemoryBackendRegistry;
use blockcell_providers::create_embedder;
use blockcell_storage::memory_adapter::MemoryStoreAdapter;
use blockcell_storage::MemoryStore;
use blockcell_tools::MemoryStoreHandle;

pub fn open_memory_store(paths: &Paths, config: &Config) -> anyhow::Result<MemoryStore> {
    MemoryBackendRegistry::default().open(paths, config, create_embedder)
}

pub(super) fn open_runtime_memory_store(
    paths: &Paths,
    config: &Config,
    on_migration_warning: impl FnOnce(blockcell_core::Error),
) -> anyhow::Result<MemoryStoreHandle> {
    let store = open_memory_store(paths, config)?;
    if let Err(error) = store.migrate_from_files(&paths.memory_dir()) {
        on_migration_warning(error);
    }
    Ok(Arc::new(MemoryStoreAdapter::new(store)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runtime_migration_warning_keeps_store_usable_and_retryable() -> anyhow::Result<()> {
        let directory = tempfile::tempdir()?;
        let paths = Paths::with_base(directory.path().to_owned());
        std::fs::create_dir_all(paths.memory_dir())?;
        let note = paths.memory_dir().join("2026-07-23.md");
        std::fs::write(&note, [0xff])?;
        let mut warned = false;
        let store = open_runtime_memory_store(&paths, &Config::default(), |_| warned = true)?;
        assert!(warned);
        assert_eq!(store.stats_json()?["total_active"], 0);
        drop(store);
        std::fs::write(note, "Recovered daily note")?;
        let restored =
            open_runtime_memory_store(&paths, &Config::default(), |err| panic!("{err}"))?;
        assert_eq!(restored.stats_json()?["total_active"], 1);
        Ok(())
    }
}
