//! Builtin local-file Ghost implementation, injected into the Agent manager by the host.
use crate::file_memory_recall::query_file_memory_recall_items_with_index_factory;
use crate::memory_file_store::MemoryFileStore;
use blockcell_core::{Paths, Result};
use blockcell_runtime_api::ghost_memory::GhostMemoryProvider;
use blockcell_runtime_api::knowledge_index::KnowledgeIndexFactory;
#[cfg(test)]
use std::sync::Arc;

#[derive(Clone)]
pub struct LocalFileGhostMemoryProvider {
    paths: Paths,
    index_factory: KnowledgeIndexFactory,
}

impl std::fmt::Debug for LocalFileGhostMemoryProvider {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LocalFileGhostMemoryProvider")
            .field("paths", &self.paths)
            .finish_non_exhaustive()
    }
}

impl LocalFileGhostMemoryProvider {
    pub fn new(paths: Paths, index_factory: KnowledgeIndexFactory) -> Self {
        Self {
            paths,
            index_factory,
        }
    }
}

impl GhostMemoryProvider for LocalFileGhostMemoryProvider {
    fn name(&self) -> &'static str {
        "local_file"
    }

    fn is_builtin(&self) -> bool {
        true
    }

    fn build_system_prompt(&self) -> Result<String> {
        let snapshot = MemoryFileStore::open(&self.paths)?.load_snapshot()?;
        let mut parts = Vec::new();
        if let Some(user) = snapshot.user_block {
            parts.push(user);
        }
        if let Some(memory) = snapshot.memory_block {
            parts.push(memory);
        }
        Ok(parts.join("\n\n"))
    }

    fn on_pre_compress(&self, _messages: &[String], _session_id: &str) -> Result<String> {
        self.build_system_prompt()
    }

    fn prefetch(&self, query: &str, session_id: &str, max_items: usize) -> Result<String> {
        let items = query_file_memory_recall_items_with_index_factory(
            &self.paths,
            self.index_factory.as_ref(),
            (!session_id.is_empty()).then_some(session_id),
            query,
            max_items,
        )?;
        let lines = items
            .into_iter()
            .map(|item| format!("- [{}] {}", item.source, item.content.trim()))
            .collect::<Vec<_>>();
        Ok(lines.join("\n"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use blockcell_core::Error;
    #[test]
    fn local_file_provider_defers_failing_index_until_real_prefetch() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let paths = Paths::with_base(
            std::env::temp_dir().join(format!("ghost-lazy-{}", uuid::Uuid::new_v4())),
        );
        paths.ensure_dirs().unwrap();
        let calls = Arc::new(AtomicUsize::new(0));
        let observed = calls.clone();
        let provider = LocalFileGhostMemoryProvider::new(
            paths,
            Arc::new(move |_| {
                observed.fetch_add(1, Ordering::SeqCst);
                Err(Error::Storage("index unavailable".into()))
            }),
        );
        provider.build_system_prompt().unwrap();
        assert_eq!(provider.prefetch("", "", 4).unwrap(), "");
        assert_eq!(provider.prefetch("!!!", "", 4).unwrap(), "");
        assert_eq!(provider.prefetch("release", "", 0).unwrap(), "");
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        assert!(provider
            .prefetch("release", "", 4)
            .unwrap_err()
            .to_string()
            .contains("index unavailable"));
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn local_file_provider_builds_prompt_from_user_and_memory_files() {
        let base = std::env::temp_dir().join(format!(
            "blockcell-ghost-memory-provider-{}",
            uuid::Uuid::new_v4()
        ));
        let paths = Paths::with_base(base);
        paths.ensure_dirs().expect("ensure dirs");
        std::fs::write(paths.user_md(), "User prefers concise Chinese updates.")
            .expect("write user memory");
        std::fs::write(
            paths.memory_md(),
            "Project uses rollback-first release checks.",
        )
        .expect("write durable memory");

        let provider = LocalFileGhostMemoryProvider::new(
            paths.clone(),
            Arc::new(|paths| {
                Ok(Arc::new(crate::KnowledgeIndex::open(
                    &paths.knowledge_index_db(),
                )?))
            }),
        );
        let prompt = provider.build_system_prompt().expect("build prompt");

        assert!(prompt.contains("User prefers concise Chinese updates."));
        assert!(prompt.contains("rollback-first release checks"));
    }
}
