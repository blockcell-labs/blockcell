//! Legacy Layer 5 persistence and idempotent consolidation.
use blockcell_core::{Paths, Result};
pub use blockcell_runtime_api::file_memory::{
    get_memory_file_path, Layer5ConsolidationResult, MemoryType,
};
use std::collections::HashSet;
use std::path::Path;
#[cfg(test)]
use std::sync::Arc;

pub async fn ensure_memory_dir(config_dir: &Path) -> std::io::Result<()> {
    let memory_dir = config_dir.join("memory");
    tokio::fs::create_dir_all(&memory_dir).await
}

/// Merge legacy Layer 5 files into the two canonical durable-memory files.
///
/// The operation is intentionally idempotent: normalized content already present
/// in canonical files is skipped, and migrated legacy files are reset to their
/// compatibility templates so durable facts no longer have two writable sources.
#[cfg(test)]
pub fn consolidate_legacy_layer5(paths: &Paths) -> Result<Layer5ConsolidationResult> {
    consolidate_legacy_layer5_with_index(
        paths,
        Arc::new(crate::KnowledgeIndex::open(&paths.knowledge_index_db())?),
    )
}

pub fn consolidate_legacy_layer5_with_index(
    paths: &Paths,
    index: blockcell_runtime_api::knowledge_index::KnowledgeIndexHandle,
) -> Result<Layer5ConsolidationResult> {
    index.rebuild_from_files(paths)?;
    let mut store = crate::memory_file_store::MemoryFileStore::open(paths)?;
    store.set_knowledge_index(index, "USER.md", "memory/MEMORY.md");

    let mut canonical_text = format!(
        "{}\n{}",
        read_optional_text(&paths.user_md())?,
        read_optional_text(&paths.memory_md())?
    );
    let mut seen = HashSet::new();
    let mut result = Layer5ConsolidationResult::default();

    for memory_type in MemoryType::all() {
        let legacy_path = get_memory_file_path(&paths.base, memory_type);
        let content = match std::fs::read_to_string(&legacy_path) {
            Ok(content) => content,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error.into()),
        };
        let chunks = legacy_content_chunks(memory_type, &content);
        if chunks.is_empty() {
            continue;
        }
        result.legacy_files += 1;
        tracing::warn!(
            path = %legacy_path.display(),
            canonical = memory_type.canonical_filename(),
            "Legacy Layer 5 memory detected; consolidating into canonical memory"
        );

        let mut section_entries = Vec::new();
        for chunk in chunks {
            let normalized = normalize_content(&chunk);
            if normalized.is_empty()
                || !seen.insert(normalized.clone())
                || normalize_content(&canonical_text).contains(&normalized)
            {
                continue;
            }
            let hash = blockcell_core::stable_hash_session_key(&normalized);
            let scope = if memory_type == MemoryType::User {
                "user"
            } else {
                "workspace"
            };
            let updated = chrono::Utc::now().format("%Y-%m-%d");
            let entry = format!(
                "- [id:layer5-{hash}] [scope:{scope}] [source:inferred] [updated:{updated}] {chunk} <!-- migrated-from:memory/{} -->",
                memory_type.filename()
            );
            if memory_type == MemoryType::User {
                store.add(crate::memory_file_store::MemoryFileTarget::User, &entry)?;
                canonical_text.push_str(&format!("\n{entry}\n"));
            } else {
                section_entries.push(entry);
            }
            result.migrated += 1;
        }
        if !section_entries.is_empty() {
            let block = format!(
                "## {}\n\n{}",
                category_heading(memory_type),
                section_entries.join("\n")
            );
            store.add(crate::memory_file_store::MemoryFileTarget::Memory, &block)?;
            canonical_text.push_str(&format!("\n{block}\n"));
        }
        blockcell_core::file_store::atomic_write(&legacy_path, memory_type.template().as_bytes())?;
    }

    Ok(result)
}

fn read_optional_text(path: &Path) -> Result<String> {
    match std::fs::read_to_string(path) {
        Ok(content) => Ok(content),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        Err(error) => Err(error.into()),
    }
}

fn category_heading(memory_type: MemoryType) -> &'static str {
    match memory_type {
        MemoryType::User => "User",
        MemoryType::Project => "Project",
        MemoryType::Feedback => "Feedback",
        MemoryType::Reference => "Reference",
    }
}

fn normalize_content(content: &str) -> String {
    content.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn legacy_content_chunks(memory_type: MemoryType, content: &str) -> Vec<String> {
    if content.trim().is_empty() || content.trim() == memory_type.template().trim() {
        return Vec::new();
    }
    let template_lines = memory_type
        .template()
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect::<HashSet<_>>();
    content
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .filter(|line| !template_lines.contains(line))
        .filter(|line| !line.starts_with('#'))
        .filter(|line| *line != "---")
        .map(|line| {
            line.trim_start_matches('-')
                .trim_start_matches('*')
                .trim()
                .to_string()
        })
        .filter(|line| !line.is_empty())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use blockcell_core::Paths;

    #[test]
    fn grouped_legacy_migration_respects_selected_index_tombstones() {
        let paths = Paths::with_base(std::env::temp_dir().join(uuid::Uuid::new_v4().to_string()));
        paths.ensure_dirs().unwrap();
        let legacy = get_memory_file_path(&paths.base, MemoryType::Project);
        std::fs::create_dir_all(legacy.parent().unwrap()).unwrap();
        std::fs::write(&legacy, "Forgotten project detail.\n").unwrap();
        let index = Arc::new(crate::KnowledgeIndex::open(&paths.base.join("selected.db")).unwrap());
        index
            .record_forgotten_content("Forgotten project detail.", "test")
            .unwrap();
        assert!(consolidate_legacy_layer5_with_index(&paths, index).is_err());
        assert_eq!(
            std::fs::read_to_string(legacy).unwrap(),
            "Forgotten project detail.\n"
        );
        assert!(!paths.knowledge_index_db().exists());
    }

    #[test]
    fn test_memory_type_all() {
        let types = MemoryType::all();
        assert_eq!(types.len(), 4);
    }

    #[test]
    fn test_memory_type_names() {
        assert_eq!(MemoryType::User.name(), "user");
        assert_eq!(MemoryType::Project.name(), "project");
        assert_eq!(MemoryType::Feedback.name(), "feedback");
        assert_eq!(MemoryType::Reference.name(), "reference");
    }

    #[test]
    fn test_get_memory_file_path() {
        let config_dir = Path::new("/config");
        let path = get_memory_file_path(config_dir, MemoryType::User);
        // Check path components instead of string representation (platform-independent)
        assert!(path.ends_with("user.md"));
        assert!(path.to_str().unwrap().contains("memory"));
    }

    #[test]
    fn test_memory_type_templates() {
        for mt in MemoryType::all() {
            let template = mt.template();
            assert!(template.contains("---")); // YAML frontmatter
            assert!(template.contains("# ")); // Markdown header
        }
    }

    #[tokio::test]
    async fn ensure_memory_dir_does_not_create_legacy_layer5_templates() {
        let config_dir = std::env::temp_dir().join(format!(
            "blockcell-layer5-dir-only-{}",
            uuid::Uuid::new_v4()
        ));

        ensure_memory_dir(&config_dir)
            .await
            .expect("ensure memory directory");

        assert!(config_dir.join("memory").is_dir());
        for memory_type in MemoryType::all() {
            assert!(
                !get_memory_file_path(&config_dir, memory_type).exists(),
                "legacy {} template should not be created",
                memory_type.filename()
            );
        }
    }

    #[tokio::test]
    async fn layer5_legacy_files_consolidate_once_and_canonical_content_is_stable() {
        let paths = Paths::with_base(std::env::temp_dir().join(format!(
            "blockcell-layer5-consolidation-{}",
            uuid::Uuid::new_v4()
        )));
        paths.ensure_dirs().expect("ensure paths");
        let legacy_dir = paths.base.join("memory");
        std::fs::create_dir_all(&legacy_dir).expect("create legacy memory dir");
        std::fs::write(paths.user_md(), "Existing canonical preference.\n").expect("seed USER.md");
        std::fs::write(
            paths.memory_md(),
            "## Feedback\n\nExisting canonical feedback.\n",
        )
        .expect("seed MEMORY.md");
        std::fs::write(
            legacy_dir.join("user.md"),
            "Existing canonical preference.\nLegacy user preference.\n",
        )
        .expect("write legacy user");
        std::fs::write(
            legacy_dir.join("project.md"),
            "Project uses canary deploys.\n",
        )
        .expect("write legacy project");
        std::fs::write(
            legacy_dir.join("feedback.md"),
            "Always report verification results.\n",
        )
        .expect("write legacy feedback");
        std::fs::write(
            legacy_dir.join("reference.md"),
            "Runbook is docs/runbook.md.\n",
        )
        .expect("write legacy reference");

        let first = consolidate_legacy_layer5(&paths).expect("first consolidation");
        assert_eq!(
            std::fs::read_to_string(legacy_dir.join("project.md"))
                .expect("read retired legacy project"),
            MemoryType::Project.template()
        );
        let second = consolidate_legacy_layer5(&paths).expect("second consolidation");

        assert_eq!(first.migrated, 4);
        assert_eq!(second.migrated, 0);
        let user = std::fs::read_to_string(paths.user_md()).expect("read USER.md");
        assert_eq!(user.matches("Existing canonical preference.").count(), 1);
        assert_eq!(user.matches("Legacy user preference.").count(), 1);
        let memory = std::fs::read_to_string(paths.memory_md()).expect("read MEMORY.md");
        assert!(memory.contains("## Project"));
        assert!(memory.contains("## Feedback"));
        assert!(memory.contains("## Reference"));
        assert_eq!(memory.matches("Project uses canary deploys.").count(), 1);
        assert_eq!(
            memory
                .matches("Always report verification results.")
                .count(),
            1
        );
        assert_eq!(memory.matches("Runbook is docs/runbook.md.").count(), 1);

        std::fs::write(
            legacy_dir.join("project.md"),
            "Legacy file changed after consolidation.\n",
        )
        .expect("change legacy file");
        let injected = format!(
            "{}\n{}",
            std::fs::read_to_string(paths.user_md()).unwrap(),
            std::fs::read_to_string(paths.memory_md()).unwrap()
        );
        assert!(injected.contains("Legacy user preference."));
        assert!(injected.contains("Project uses canary deploys."));
        assert!(!injected.contains("Legacy file changed after consolidation."));
        assert!(injected.contains("Always report verification results."));
    }
}
