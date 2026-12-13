use crate::token::estimate_tokens;
use blockcell_core::config::MemoryRecallMode;
use blockcell_core::{Config, InboundMessage, Result};
use blockcell_runtime_api::file_memory::{FileMemoryAccessHandle, FileMemoryRecallItem};

#[doc(hidden)]
pub fn should_inject_ghost_recall(
    config: &Config,
    msg: &InboundMessage,
    mode: MemoryRecallMode,
) -> bool {
    config.agents.ghost.learning.recall_enabled()
        && config.agents.ghost.learning.recall_max_items > 0
        && config
            .memory
            .knowledge_system
            .memory_recall
            .allows(mode, &msg.channel)
}

pub fn build_ghost_recall_context_block_with_access(
    access: &FileMemoryAccessHandle,
    config: &Config,
    msg: &InboundMessage,
) -> Result<Option<String>> {
    if !should_inject_ghost_recall(config, msg, MemoryRecallMode::General) {
        return Ok(None);
    }
    let items = access.recall(
        Some(&msg.session_key()),
        &msg.content,
        config.agents.ghost.learning.recall_max_items as usize,
    )?;
    Ok(build_memory_context_block(
        &items,
        config.agents.ghost.learning.recall_token_budget as usize,
    ))
}

#[doc(hidden)]
pub fn build_memory_context_block(
    items: &[FileMemoryRecallItem],
    token_budget: usize,
) -> Option<String> {
    if items.is_empty() || token_budget == 0 {
        return None;
    }

    let header = concat!(
        "<memory-context>\n",
        "Relevant durable file memory from USER.md and MEMORY.md.\n",
        "Use only when directly relevant. Current user instructions override this context.\n",
    );
    let footer = "</memory-context>";
    let mut body = String::new();
    let base_tokens = estimate_tokens(header) + estimate_tokens(footer);
    let mut used_tokens = base_tokens;
    let mut included = 0usize;

    for item in items {
        let entry = format!(
            "- [{}] {}\n",
            item.source,
            truncate_chars(item.content.trim(), 260)
        );
        let entry_tokens = estimate_tokens(&entry);
        if included > 0 && used_tokens + entry_tokens > token_budget {
            break;
        }
        if included == 0 && used_tokens + entry_tokens > token_budget {
            return None;
        }
        body.push_str(&entry);
        used_tokens += entry_tokens;
        included += 1;
    }

    if included == 0 {
        return None;
    }

    Some(format!("{header}{body}{footer}"))
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    match text.char_indices().nth(max_chars) {
        Some((idx, _)) => format!("{}...", &text[..idx]),
        None => text.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use blockcell_core::{Config, InboundMessage, Paths};

    fn build_ghost_recall_context_block(
        paths: &Paths,
        config: &Config,
        msg: &InboundMessage,
    ) -> Result<Option<String>> {
        let access: FileMemoryAccessHandle = std::sync::Arc::new(
            blockcell_storage::file_memory_access::LocalFileMemoryAccess::new(
                paths.clone(),
                std::sync::Arc::new(|paths| {
                    Ok(std::sync::Arc::new(
                        blockcell_storage::KnowledgeIndex::open(&paths.knowledge_index_db())?,
                    ))
                }),
            ),
        );
        build_ghost_recall_context_block_with_access(&access, config, msg)
    }

    fn test_msg(content: &str) -> InboundMessage {
        InboundMessage {
            channel: "cli".to_string(),
            account_id: None,
            sender_id: "user".to_string(),
            chat_id: "chat-1".to_string(),
            content: content.to_string(),
            media: vec![],
            metadata: serde_json::Value::Null,
            timestamp_ms: chrono::Utc::now().timestamp_millis(),
        }
    }

    #[test]
    fn runtime_recall_respects_mode_and_internal_policy() {
        let mut config = Config::default();
        config.agents.ghost.learning.recall_enabled = Some(true);
        config.memory.knowledge_system.memory_recall.chat = false;
        let cli = test_msg("release");

        assert!(!should_inject_ghost_recall(
            &config,
            &cli,
            MemoryRecallMode::Chat
        ));
        assert!(should_inject_ghost_recall(
            &config,
            &cli,
            MemoryRecallMode::General
        ));

        let mut system = test_msg("release");
        system.channel = "system".to_string();
        assert!(!should_inject_ghost_recall(
            &config,
            &system,
            MemoryRecallMode::General
        ));
        config.memory.knowledge_system.memory_recall.internal = true;
        assert!(should_inject_ghost_recall(
            &config,
            &system,
            MemoryRecallMode::General
        ));
    }

    #[test]
    fn file_memory_recall_builds_memory_context_fence() {
        let base = std::env::temp_dir().join(format!(
            "blockcell-ghost-recall-test-{}",
            uuid::Uuid::new_v4()
        ));
        let paths = Paths::with_base(base);
        paths.ensure_dirs().expect("ensure dirs");
        std::fs::write(
            paths.memory_md(),
            "Deploy docs should include a rollback checklist.\n\nUnrelated note.",
        )
        .expect("write memory md");
        let mut config = Config::default();
        config.agents.ghost.learning.enabled = true;
        config.agents.ghost.learning.capture_enabled = Some(true);
        config.agents.ghost.learning.write_enabled = Some(true);
        config.agents.ghost.learning.recall_enabled = Some(true);
        config.agents.ghost.learning.recall_max_items = 2;
        config.agents.ghost.learning.recall_token_budget = 160;

        let text = build_ghost_recall_context_block(&paths, &config, &test_msg("deploy docs"))
            .expect("recall")
            .expect("context block");
        assert!(text.contains("<memory-context>"));
        assert!(text.contains("rollback checklist"));
        assert!(!text.contains("<ghost-recall>"));
    }

    #[test]
    fn file_memory_recall_skips_irrelevant_memory() {
        let base = std::env::temp_dir().join(format!(
            "blockcell-ghost-recall-test-{}",
            uuid::Uuid::new_v4()
        ));
        let paths = Paths::with_base(base);
        paths.ensure_dirs().expect("ensure dirs");
        std::fs::write(paths.memory_md(), "Only remember invoice formatting.")
            .expect("write memory md");
        let mut config = Config::default();
        config.agents.ghost.learning.enabled = true;
        config.agents.ghost.learning.capture_enabled = Some(true);
        config.agents.ghost.learning.write_enabled = Some(true);
        config.agents.ghost.learning.recall_enabled = Some(true);
        config.agents.ghost.learning.recall_max_items = 2;
        config.agents.ghost.learning.recall_token_budget = 160;

        let message = build_ghost_recall_context_block(&paths, &config, &test_msg("deploy docs"))
            .expect("recall");
        assert!(message.is_none());
    }

    #[test]
    fn chinese_ghost_recall_matches_related_canonical_memory() {
        let base = std::env::temp_dir().join(format!(
            "blockcell-ghost-recall-chinese-test-{}",
            uuid::Uuid::new_v4()
        ));
        let paths = Paths::with_base(base);
        paths.ensure_dirs().expect("ensure dirs");
        std::fs::write(paths.memory_md(), "发布前需要检查 changelog 和版本号")
            .expect("write memory md");
        let mut config = Config::default();
        config.agents.ghost.learning.recall_enabled = Some(true);

        let block = build_ghost_recall_context_block(&paths, &config, &test_msg("发版检查什么"))
            .expect("recall Chinese memory")
            .expect("Chinese context block");

        assert!(block.contains("changelog"));
    }
}
