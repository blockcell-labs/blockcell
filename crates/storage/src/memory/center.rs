use super::*;
use crate::KnowledgeIndex;
use blockcell_core::Error;
use blockcell_core::Paths;
use serde_json::{json, Value};

impl MemoryStore {
    pub fn memory_center(
        &self,
        paths: &Paths,
        query: &str,
        offset: usize,
        limit: usize,
    ) -> Result<Value> {
        let index = KnowledgeIndex::open(&paths.knowledge_index_db())?;
        index.rebuild_from_files(paths)?;
        let (files, mut hidden) = index.center_entries()?;
        let mut stats = self.stats()?;
        let capacity = |text: String, limit: usize| {
            json!({
                "used": crate::memory_file_store::logical_size(&text), "limit": limit,
                "raw_used": text.chars().count(), "raw_limit": limit * crate::memory_file_store::RAW_LIMIT_FACTOR
            })
        };
        stats["capacity"] = json!({
            "profile": capacity(crate::legacy_memory::read_optional_text(&paths.user_md())?, crate::memory_file_store::USER_CHAR_LIMIT),
            "memory": capacity(crate::legacy_memory::read_optional_text(&paths.memory_md())?, crate::memory_file_store::MEMORY_CHAR_LIMIT)
        });
        let mut entries = Vec::new();
        let page = offset..offset.saturating_add(limit.min(200));
        let mut matched = 0;
        let mut in_page = || {
            let include = page.contains(&matched);
            matched += 1;
            include
        };
        let mut profile = 0;
        let mut long_term = 0;
        let mut short_term = 0;
        let needle = query.trim().to_lowercase();
        let matches = |text: &str| needle.is_empty() || text.to_lowercase().contains(&needle);
        for entry in files {
            let user = entry.file == "USER.md";
            if user {
                profile += 1;
            } else {
                long_term += 1;
            }
            if (matches(&entry.content) || matches(&entry.anchor)) && in_page() {
                entries.push(json!({"item": {
                    "id": format!("file:{}", entry.id), "file_id": entry.id, "file": entry.file,
                    "scope": if user { "profile" } else { "long_term" },
                    "type": if user { "preference" } else { "fact" },
                    "source": entry.source, "content": entry.content, "updated_at": entry.updated_at
                }}));
            }
        }
        let conn = self
            .inner
            .lock()
            .map_err(|error| Error::Storage(error.to_string()))?;
        let mut stmt = conn.prepare(
            "SELECT * FROM user_memory_items WHERE deleted_at IS NULL
             AND (expires_at IS NULL OR expires_at > ?1) ORDER BY importance DESC, updated_at DESC, id"
        ).map_err(|error| Error::Storage(error.to_string()))?;
        let rows = stmt
            .query_map(params![Utc::now().to_rfc3339()], Self::memory_item_from_row)
            .map_err(|error| Error::Storage(error.to_string()))?;
        for row in rows {
            let item = row.map_err(|error| Error::Storage(error.to_string()))?;
            if !hidden.insert(crate::knowledge_index::knowledge_dedup_key(&item.content)) {
                continue;
            }
            if item.scope == "long_term" {
                long_term += 1;
            } else {
                short_term += 1;
            }
            if (matches(&item.content)
                || item.title.as_deref().is_some_and(matches)
                || item.summary.as_deref().is_some_and(matches)
                || item.tags.iter().any(|tag| matches(tag)))
                && in_page()
            {
                entries.push(json!({"item": item}));
            }
        }
        stats["profile"] = json!(profile);
        stats["long_term"] = json!(long_term);
        stats["short_term"] = json!(short_term);
        stats["total_active"] = json!(profile + long_term + short_term);
        let next_offset = (limit > 0 && matched > page.end).then_some(page.end);
        Ok(json!({"entries": entries, "stats": stats, "next_offset": next_offset}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memory_center_unifies_without_recalling_hidden_or_duplicate_items() {
        let directory = tempfile::tempdir().unwrap();
        let paths = Paths::with_base(directory.path().to_owned());
        paths.ensure_dirs().unwrap();
        let store = MemoryStore::open(&paths.memory_dir().join("memory.db")).unwrap();
        std::fs::write(
            paths.user_md(),
            "- [id:one] [source:inferred] 中文回答\n- [id:old] obsolete\n- [id:gone] forgotten\n",
        )
        .unwrap();
        std::fs::write(paths.memory_md(), "- [id:new] [supersedes:old] Project Rust\n- [id:two] [source:inferred] Project   Rust\n").unwrap();
        let index = KnowledgeIndex::open(&paths.knowledge_index_db()).unwrap();
        index.record_forgotten_content("forgotten", "test").unwrap();
        for (kind, content) in [
            ("fact", "Project Rust"),
            ("note", "next step"),
            ("session_summary", "routine"),
        ] {
            store
                .upsert(UpsertParams {
                    item_type: kind.into(),
                    content: content.into(),
                    ..super::super::tests::p3_params()
                })
                .unwrap();
        }
        let all = store.memory_center(&paths, "", 0, 200).unwrap();
        assert_eq!(all["stats"]["total_active"], 3);
        assert_eq!(all["stats"]["profile"], 1);
        assert_eq!(all["stats"]["long_term"], 1);
        assert_eq!(all["stats"]["short_term"], 1);
        assert_eq!(all["stats"]["capacity"]["profile"]["limit"], 1000);
        assert_eq!(all["stats"]["capacity"]["memory"]["limit"], 3000);
        assert_eq!(all["entries"].as_array().unwrap().len(), 3);
        let first = store.memory_center(&paths, "", 0, 2).unwrap();
        assert_eq!(first["next_offset"], 2);
        let last = store.memory_center(&paths, "", 2, 2).unwrap();
        assert_eq!(last["entries"][0], all["entries"][2]);
        assert!(last["next_offset"].is_null());
        let found = store.memory_center(&paths, "中文", 0, 10).unwrap();
        assert_eq!(found["entries"].as_array().unwrap().len(), 1);
        assert_eq!(found["entries"][0]["item"]["file_id"], "one");
        assert_eq!(found["stats"], all["stats"]);
        let other = paths.for_agent("ops");
        other.ensure_dirs().unwrap();
        let isolated = MemoryStore::open(&other.memory_dir().join("memory.db")).unwrap();
        assert_eq!(
            isolated.memory_center(&other, "", 0, 10).unwrap()["stats"]["total_active"],
            0
        );
    }
}
