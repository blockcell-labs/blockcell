//! Legacy Layer 5 persistence and idempotent consolidation.
use crate::memory_file_store::{MEMORY_CHAR_LIMIT, USER_CHAR_LIMIT};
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
    store.set_knowledge_index(index.clone(), "USER.md", "memory/MEMORY.md");

    let mut seen = HashSet::new();
    for (file, path, scope) in [
        ("USER.md", paths.user_md(), "user"),
        ("memory/MEMORY.md", paths.memory_md(), "workspace"),
    ] {
        for entry in index.parse_entries(file, &read_optional_text(&path)?, scope) {
            seen.insert(entry.content_hash);
        }
    }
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
        let is_user = memory_type == MemoryType::User;
        let (target, limit) = if is_user {
            (paths.user_md(), USER_CHAR_LIMIT)
        } else {
            (paths.memory_md(), MEMORY_CHAR_LIMIT)
        };
        let existing = read_optional_text(&target)?;
        let automatic_limit = limit * 9 / 10;
        let mut available =
            automatic_limit.saturating_sub(crate::memory_file_store::logical_size(&existing));
        let mut raw_available = (automatic_limit * crate::memory_file_store::RAW_LIMIT_FACTOR)
            .saturating_sub(existing.chars().count());
        let mut deferred = 0;
        let mut forgotten = 0;
        let before = result.migrated;
        for chunk in chunks {
            let normalized = normalize_content(&chunk);
            let key = crate::knowledge_index::knowledge_dedup_key(&normalized);
            if normalized.is_empty() || seen.contains(&key) {
                continue;
            }
            if index.is_forgotten_content(&normalized)? {
                forgotten += 1;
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
            let overhead = if is_user {
                2
            } else if section_entries.is_empty() {
                7 + category_heading(memory_type).chars().count()
            } else {
                1
            };
            let required = crate::memory_file_store::logical_size(&entry) + overhead;
            let raw_required = entry.chars().count() + overhead;
            if required > available || raw_required > raw_available {
                deferred += 1;
                continue;
            }
            available -= required;
            raw_available -= raw_required;
            seen.insert(key);
            if is_user {
                store.add(crate::memory_file_store::MemoryFileTarget::User, &entry)?;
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
        }
        if deferred > 0 {
            tracing::warn!(
                deferred,
                category = memory_type.name(),
                "Canonical memory full; retaining extraction file for retry"
            );
            continue;
        }
        if forgotten > 0 && result.migrated == before {
            return Err(blockcell_core::Error::Validation(
                "Extracted memory was explicitly forgotten".into(),
            ));
        }
        if std::fs::read_to_string(&legacy_path)? == content {
            blockcell_core::file_store::atomic_write(
                &legacy_path,
                memory_type.template().as_bytes(),
            )?;
        }
    }

    Ok(result)
}

pub(crate) fn read_optional_text(path: &Path) -> Result<String> {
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
        .filter(|line| {
            !line.is_empty()
                && !line.starts_with("Ghost routine.")
                && !line.starts_with("memory_maintenance(")
                && !line.starts_with("[id:")
                && !line.starts_with("[source:")
                && !line.starts_with("[scope:")
                && !(line.starts_with('{') && line.contains("\"gardened\""))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use blockcell_core::Paths;

    #[test]
    fn memory_center_full_file_keeps_pending_evidence_and_writes_what_fits() {
        let directory = tempfile::tempdir().unwrap();
        let paths = Paths::with_base(directory.path().to_owned());
        paths.ensure_dirs().unwrap();
        std::fs::write(paths.memory_md(), "a".repeat(2_620)).unwrap();
        let staging = get_memory_file_path(&paths.base, MemoryType::Project);
        std::fs::create_dir_all(staging.parent().unwrap()).unwrap();
        let evidence = format!("{}\nshort fact", "b".repeat(200));
        std::fs::write(&staging, &evidence).unwrap();
        consolidate_legacy_layer5(&paths).unwrap();
        assert_eq!(std::fs::read_to_string(&staging).unwrap(), evidence);
        assert!(std::fs::read_to_string(paths.memory_md())
            .unwrap()
            .contains("short fact"));
        assert_eq!(consolidate_legacy_layer5(&paths).unwrap().migrated, 0);
    }

    #[test]
    fn memory_center_filters_operational_noise_without_losing_short_facts() {
        let content = "- Ghost routine. Execute steps in order:\n- memory_maintenance(action=\"garden\")\n- {\"memory\":{\"gardened\":0}}\n- 用中文回答\n- Project uses Rust";
        assert_eq!(
            legacy_content_chunks(MemoryType::Project, content),
            vec!["用中文回答", "Project uses Rust"]
        );
    }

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
