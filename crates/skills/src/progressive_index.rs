//! Physical progressive-index discovery and selected-entry asset loading.
use blockcell_runtime_api::skills::SkillIndexEntry;
use chrono::{DateTime, Utc};
use std::path::PathBuf;

pub(crate) fn scan(roots: &[PathBuf]) -> blockcell_core::Result<Vec<SkillIndexEntry>> {
    Ok(crate::discover_skills(roots)?
        .into_iter()
        .map(|resource| {
            let category = resource.category().to_owned();
            let tools = resource.meta.effective_tools();
            let updated_at = resource.meta.updated_at.or_else(|| {
                ["SKILL.md", "meta.yaml", "meta.json"]
                    .iter()
                    .find_map(|name| {
                        let modified = resource.path.join(name).metadata().ok()?.modified().ok()?;
                        Some(DateTime::<Utc>::from(modified).to_rfc3339())
                    })
            });
            SkillIndexEntry {
                name: resource.name,
                category,
                description: resource.meta.description,
                tools,
                always: resource.meta.always,
                path: resource.path,
                version: resource.meta.version.unwrap_or_else(|| "1.0.0".into()),
                updated_at,
            }
        })
        .collect())
}

pub(crate) fn read_selected(entry: &SkillIndexEntry) -> Option<String> {
    // 按优先级尝试读取 skill 文件；meta-only skill 至少应能加载元信息。
    for file_name in &[
        "SKILL.md",
        "SKILL.rhai",
        "SKILL.py",
        "meta.yaml",
        "meta.json",
    ] {
        let file_path = entry.path.join(file_name);
        if !entry.path.is_symlink() && !file_path.is_symlink() && file_path.is_file() {
            let content = match std::fs::read_to_string(&file_path) {
                Ok(c) => c,
                Err(e) => {
                    tracing::warn!(
                        skill_name = %entry.name,
                        path = %file_path.display(),
                        error = %e,
                        "[SkillIndex] Failed to read skill file"
                    );
                    continue;
                }
            };

            tracing::debug!(
                skill_name = %entry.name,
                file = file_name,
                content_len = content.len(),
                "[SkillIndex] Loaded skill content"
            );

            return Some(content);
        }
    }

    tracing::warn!(
        skill_name = %entry.name,
        path = %entry.path.display(),
        "[SkillIndex] No readable skill file found"
    );
    None
}

#[cfg(test)]
mod tests {
    use blockcell_runtime_api::skills::SkillCatalogHandle;

    #[test]
    fn catalog_scan_preserves_later_root_override_and_selected_asset_identity() {
        let temp = tempfile::tempdir().unwrap();
        let first = temp.path().join("first/group/demo");
        let second = temp.path().join("second/group/demo");
        std::fs::create_dir_all(&first).unwrap();
        std::fs::create_dir_all(&second).unwrap();
        std::fs::write(first.join("SKILL.md"), "# First selected content").unwrap();
        std::fs::write(second.join("SKILL.md"), "# Second selected content").unwrap();
        let catalog: SkillCatalogHandle = crate::SkillManager::new().into();
        let roots = [temp.path().join("first"), temp.path().join("second")];
        let entries = catalog.scan_index(&roots).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].category, "group");
        assert_eq!(entries[0].path, second);
        assert_eq!(
            catalog.read_indexed_skill(&entries[0]).unwrap().as_deref(),
            Some("# Second selected content")
        );
        std::fs::rename(&entries[0].path, temp.path().join("retired")).unwrap();
        // The identically named first-root skill must not become a fallback.
        assert!(catalog.read_indexed_skill(&entries[0]).unwrap().is_none());
        assert!(first.join("SKILL.md").is_file());
    }

    #[test]
    fn catalog_scan_keeps_metadata_priority_and_asset_priority() {
        let temp = tempfile::tempdir().unwrap();
        let directory = temp.path().join("demo");
        std::fs::create_dir(&directory).unwrap();
        std::fs::write(
            directory.join("meta.yaml"),
            "description: yaml wins\ncapabilities: [read_file]\n",
        )
        .unwrap();
        std::fs::write(
            directory.join("meta.json"),
            r#"{"description":"json loses","version":"2.0.0"}"#,
        )
        .unwrap();
        std::fs::write(directory.join("SKILL.md"), "# Document wins over script").unwrap();
        std::fs::write(
            directory.join("SKILL.rhai"),
            "script must not override document",
        )
        .unwrap();
        let catalog: SkillCatalogHandle = crate::SkillManager::new().into();
        let entries = catalog.scan_index(&[temp.path().to_path_buf()]).unwrap();
        assert_eq!(entries[0].description, "yaml wins");
        assert_eq!(entries[0].tools, vec!["read_file"]);
        assert_eq!(entries[0].version, "2.0.0");
        assert_eq!(
            catalog.read_indexed_skill(&entries[0]).unwrap().as_deref(),
            Some("# Document wins over script")
        );
    }
}
