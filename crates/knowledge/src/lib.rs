use blockcell_core::{Error, Paths, Result};
use blockcell_memory::prompt::truncate_to_token_budget;
use blockcell_runtime_api::{
    file_memory::{FileMemoryAccessOps, MemoryFileTarget},
    knowledge_graph::KnowledgeGraphHandle,
    knowledge_index::OpenKnowledgeIndex,
    MemoryStoreHandle,
};
use serde_json::json;
use std::{
    cell::OnceCell,
    collections::{HashMap, HashSet},
    sync::Arc,
};

#[cfg(test)]
mod tests;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RetrievalSource {
    UserProfile,
    CanonicalKnowledge,
    Session,
    ShortTerm,
    SkillIndex,
    KnowledgeGraph,
    Custom(&'static str),
}

impl RetrievalSource {
    pub fn label(self) -> &'static str {
        match self {
            Self::UserProfile => "user-profile",
            Self::CanonicalKnowledge => "knowledge",
            Self::Session => "session",
            Self::ShortTerm => "short-term",
            Self::SkillIndex => "skill-index",
            Self::KnowledgeGraph => "knowledge-graph",
            Self::Custom(id) => id,
        }
    }

    fn priority(self) -> u8 {
        match self {
            Self::UserProfile => 6,
            Self::CanonicalKnowledge => 5,
            Self::Session => 4,
            Self::ShortTerm => 3,
            Self::SkillIndex => 2,
            Self::KnowledgeGraph | Self::Custom(_) => 1,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RetrievedItem {
    pub source: RetrievalSource,
    pub content: String,
}

impl RetrievedItem {
    pub fn new(source: RetrievalSource, content: impl Into<String>) -> Self {
        Self {
            source,
            content: content.into(),
        }
    }
}

#[derive(Clone, Default)]
pub struct RetrievalOrchestrator {
    sources: Vec<Arc<dyn KnowledgeSource>>,
}

impl RetrievalOrchestrator {
    pub fn includes(&self, id: &str) -> bool {
        self.sources.iter().any(|source| source.id() == id)
    }

    pub fn is_empty(&self) -> bool {
        self.sources.is_empty()
    }

    pub fn deduplicate(mut items: Vec<RetrievedItem>) -> Vec<RetrievedItem> {
        items.sort_by_key(|item| std::cmp::Reverse(item.source.priority()));
        let mut seen = HashSet::new();
        items.retain_mut(|item| {
            item.content = item
                .content
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ");
            !item.content.is_empty() && seen.insert(item.content.to_lowercase())
        });
        items
    }

    pub fn render(items: &[RetrievedItem]) -> String {
        Self::render_with_item_cap(items, usize::MAX)
    }

    pub fn render_with_item_cap(items: &[RetrievedItem], item_token_cap: usize) -> String {
        items
            .iter()
            .map(|item| {
                let content = truncate_to_token_budget(&item.content, item_token_cap);
                format!("- [{}] {}", item.source.label(), content.trim())
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    pub fn retrieve(&self, request: KnowledgeRequest<'_>) -> Vec<RetrievedItem> {
        if request.query.trim().is_empty() || request.limit == 0 {
            return vec![];
        }
        let mut items = Vec::new();
        for source in &self.sources {
            match source.search(&request) {
                Ok(rows) => items.extend(
                    rows.into_iter()
                        .take(request.limit.saturating_mul(4))
                        .map(|row| RetrievedItem::new(source.kind(), row)),
                ),
                Err(_) => tracing::warn!(source = source.id(), "Knowledge source unavailable"),
            }
        }
        let mut items = Self::deduplicate(items);
        items.truncate(request.limit);
        items
    }
}

fn relevant_text_chunks(content: &str, query: &str) -> Vec<String> {
    let tokens = query
        .split(|character: char| character.is_whitespace() || character.is_ascii_punctuation())
        .map(str::trim)
        .filter(|token| !token.is_empty())
        .map(str::to_lowercase)
        .collect::<Vec<_>>();
    if tokens.is_empty() {
        return Vec::new();
    }
    content
        .split("\n\n")
        .map(str::trim)
        .filter(|chunk| !chunk.is_empty())
        .filter(|chunk| {
            let lower = chunk.to_lowercase();
            tokens.iter().any(|token| lower.contains(token))
        })
        .map(ToOwned::to_owned)
        .collect()
}

mod sources;
pub use sources::*;
