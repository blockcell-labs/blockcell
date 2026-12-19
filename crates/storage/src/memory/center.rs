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
