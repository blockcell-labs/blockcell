//! Physical recall reads, index synchronization and per-session isolation.
use blockcell_core::{Paths, Result};
use blockcell_runtime_api::file_memory::FileMemoryRecallItem;
use std::collections::HashSet;
use tracing::warn;

pub(crate) fn query_file_memory_recall_items_with_index_factory(
    paths: &Paths,
    factory: &blockcell_runtime_api::knowledge_index::OpenKnowledgeIndex<'_>,
    session_key: Option<&str>,
    raw_query: &str,
    limit: usize,
) -> Result<Vec<FileMemoryRecallItem>> {
    // Preserve the no-I/O path for empty queries and disabled recall.
    if limit == 0 || normalize_recall_tokens(raw_query).is_empty() {
        return Ok(Vec::new());
    }
    let index = factory(paths)?;
    query_file_memory_recall_items_with_index(paths, &index, session_key, raw_query, limit)
}

pub(crate) fn query_file_memory_recall_items_with_index(
    paths: &Paths,
    index: &blockcell_runtime_api::knowledge_index::KnowledgeIndexHandle,
    session_key: Option<&str>,
    raw_query: &str,
    limit: usize,
) -> Result<Vec<FileMemoryRecallItem>> {
    if limit == 0 {
        return Ok(Vec::new());
    }

    let query_tokens = normalize_recall_tokens(raw_query);
    if query_tokens.is_empty() {
        return Ok(Vec::new());
    }

    let mut collected =
        collect_file_memory_items(paths, index, session_key, raw_query, &query_tokens)?;
    collected.sort_by(|left, right| {
        right
            .score
            .cmp(&left.score)
            .then_with(|| left.source.cmp(right.source))
            .then_with(|| left.content.cmp(&right.content))
    });
    collected.truncate(limit);
    Ok(collected)
}

fn collect_file_memory_items(
    paths: &Paths,
    index: &blockcell_runtime_api::knowledge_index::KnowledgeIndexHandle,
    session_key: Option<&str>,
    raw_query: &str,
    query_tokens: &[String],
) -> Result<Vec<FileMemoryRecallItem>> {
    let mut seen = HashSet::new();
    let mut items = Vec::new();

    index.rebuild_from_files(paths)?;
    for (rank, entry) in index.search(raw_query, 100)?.into_iter().enumerate() {
        if !seen.insert(format!("index:{}", entry.id)) {
            continue;
        }
        let source = if entry.file == "USER.md" {
            "USER.md"
        } else {
            "MEMORY.md"
        };
        items.push(FileMemoryRecallItem {
            source,
            content: entry.content,
            score: 10_000usize.saturating_sub(rank),
        });
    }

    let mut sources = Vec::new();
    if let Some(session_key) = session_key {
        let session_root = paths
            .memory_dir()
            .join("sessions")
            .join(blockcell_core::stable_hash_session_key(session_key));
        sources.push(("session/USER.md", session_root.join("USER.md")));
        sources.push(("session/MEMORY.md", session_root.join("MEMORY.md")));
    }
    for (source, path) in sources {
        let content = match std::fs::read_to_string(&path) {
            Ok(c) => c,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => continue,
            Err(err) => {
                warn!(
                    path = %path.display(),
                    error = %err,
                    "Failed to read memory file (permission error or other I/O error)"
                );
                // Continue with other files — permission error on one file
                // should not block the other.
                continue;
            }
        };
        for chunk in memory_chunks(&content) {
            let score = recall_score(&chunk, query_tokens);
            if score == 0 {
                continue;
            }
            let key = format!("{source}:{chunk}");
            if seen.insert(key) {
                items.push(FileMemoryRecallItem {
                    source,
                    content: chunk,
                    score,
                });
            }
        }
    }
    Ok(items)
}

fn memory_chunks(content: &str) -> Vec<String> {
    let mut chunks = Vec::new();
    let mut paragraph = String::new();
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            if !paragraph.trim().is_empty() {
                chunks.push(paragraph.trim().to_string());
                paragraph.clear();
            }
            continue;
        }
        if trimmed.starts_with('-') || trimmed.starts_with('*') || trimmed.starts_with('#') {
            if !paragraph.trim().is_empty() {
                chunks.push(paragraph.trim().to_string());
                paragraph.clear();
            }
            chunks.push(trimmed.to_string());
            continue;
        }
        if !paragraph.is_empty() {
            paragraph.push(' ');
        }
        paragraph.push_str(trimmed);
    }
    if !paragraph.trim().is_empty() {
        chunks.push(paragraph.trim().to_string());
    }
    chunks
}

fn recall_score(chunk: &str, query_tokens: &[String]) -> usize {
    let lower = chunk.to_lowercase();
    query_tokens
        .iter()
        .map(|token| {
            if lower.contains(token) {
                token.len().max(1)
            } else {
                0
            }
        })
        .sum()
}

fn normalize_recall_tokens(raw_query: &str) -> Vec<String> {
    const STOP_WORDS: &[&str] = &[
        "a", "an", "and", "are", "do", "does", "how", "i", "if", "in", "is", "it", "like", "my",
        "of", "on", "or", "the", "to", "usually", "we", "what", "written", "would", "you",
    ];

    let mut tokens = Vec::new();
    let mut cjk_run = Vec::new();
    let mut latin_run = String::new();
    let flush_cjk = |run: &mut Vec<char>, output: &mut Vec<String>| {
        if run.len() == 1 {
            output.push(run[0].to_string());
        } else {
            output.extend(run.windows(2).map(|pair| pair.iter().collect::<String>()));
        }
        run.clear();
    };
    let flush_latin = |run: &mut String, output: &mut Vec<String>| {
        if run.is_empty() {
            return;
        }
        let token = std::mem::take(run).to_lowercase();
        if !STOP_WORDS.contains(&token.as_str()) {
            output.push(token);
        }
    };

    for character in raw_query.chars() {
        if is_cjk(character) {
            flush_latin(&mut latin_run, &mut tokens);
            cjk_run.push(character);
        } else {
            flush_cjk(&mut cjk_run, &mut tokens);
            if character.is_alphanumeric() {
                latin_run.push(character);
            } else {
                flush_latin(&mut latin_run, &mut tokens);
            }
        }
    }
    flush_cjk(&mut cjk_run, &mut tokens);
    flush_latin(&mut latin_run, &mut tokens);
    tokens.sort();
    tokens.dedup();
    tokens
}

fn is_cjk(character: char) -> bool {
    matches!(
        character as u32,
        0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    fn query_file_memory_recall_items(
        paths: &Paths,
        session_key: Option<&str>,
        raw_query: &str,
        limit: usize,
    ) -> Result<Vec<FileMemoryRecallItem>> {
        query_file_memory_recall_items_with_index_factory(
            paths,
            &|paths| {
                Ok(std::sync::Arc::new(crate::KnowledgeIndex::open(
                    &paths.knowledge_index_db(),
                )?))
            },
            session_key,
            raw_query,
            limit,
        )
    }
    #[test]
    fn ghost_session_recall_merges_global_but_not_other_sessions() {
        let base = std::env::temp_dir().join(format!(
            "blockcell-ghost-recall-session-test-{}",
            uuid::Uuid::new_v4()
        ));
        let paths = Paths::with_base(base);
        paths.ensure_dirs().expect("ensure dirs");
        crate::memory_file_store::MemoryFileStore::open(&paths)
            .unwrap()
            .add(
                crate::memory_file_store::MemoryFileTarget::Memory,
                "Global release checklist uses signed artifacts.",
            )
            .unwrap();
        crate::memory_file_store::MemoryFileStore::open_for_session(&paths, "cli:chat-1")
            .unwrap()
            .add(
                crate::memory_file_store::MemoryFileTarget::Memory,
                "Private narwhal deployment codename.",
            )
            .unwrap();

        let own = query_file_memory_recall_items(
            &paths,
            Some("cli:chat-1"),
            "narwhal signed artifacts",
            10,
        )
        .unwrap();
        let other = query_file_memory_recall_items(
            &paths,
            Some("cli:chat-2"),
            "narwhal signed artifacts",
            10,
        )
        .unwrap();

        assert!(own.iter().any(|item| item.content.contains("narwhal")));
        assert!(own
            .iter()
            .any(|item| item.content.contains("signed artifacts")));
        assert!(!other.iter().any(|item| item.content.contains("narwhal")));
        assert!(other
            .iter()
            .any(|item| item.content.contains("signed artifacts")));
    }

    #[test]
    fn ghost_recall_uses_knowledge_conflict_resolution() {
        let base = std::env::temp_dir().join(format!(
            "blockcell-ghost-recall-conflict-test-{}",
            uuid::Uuid::new_v4()
        ));
        let paths = Paths::with_base(base);
        paths.ensure_dirs().expect("ensure dirs");
        std::fs::write(
            paths.user_md(),
            concat!(
                "- [id:pref-old] [scope:user] [source:inferred] [updated:2026-07-01] User prefers detailed answers.\n",
                "- [id:pref-new] [scope:user] [source:user_statement] [updated:2026-08-01] [supersedes:pref-old] User prefers concise answers.\n",
                "- [id:pref-copy] [scope:user] [source:inferred] [updated:2026-07-15] User prefers concise answers.\n",
            ),
        )
        .expect("write conflicts");

        let concise = query_file_memory_recall_items(&paths, None, "concise answers", 10)
            .expect("recall concise preference");
        assert_eq!(concise.len(), 1);
        assert!(concise[0].content.contains("concise answers"));
        let detailed = query_file_memory_recall_items(&paths, None, "detailed answers", 10)
            .expect("recall superseded preference");
        assert!(detailed
            .iter()
            .all(|item| !item.content.contains("detailed answers")));
    }
}
