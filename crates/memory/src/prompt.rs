use crate::token::estimate_tokens;
use blockcell_core::config::PromptBudgetConfig;

#[derive(Debug, Clone, Default)]
pub struct PromptSections {
    pub rules: String,
    pub user_profile: String,
    pub retrieved: String,
    pub active_skill: String,
    pub session_recovery: String,
}

pub struct PromptBudgetAllocator {
    config: PromptBudgetConfig,
}

impl PromptBudgetAllocator {
    pub fn new(config: PromptBudgetConfig) -> Self {
        Self { config }
    }

    pub fn assemble(&self, sections: PromptSections) -> String {
        let mut output = String::new();
        let mut remaining = self.config.total;
        for (header, content, section_budget) in [("## Rules", sections.rules, self.config.rules)] {
            if content.trim().is_empty() || remaining == 0 || section_budget == 0 {
                continue;
            }
            let rendered = format!("{header}\n{}\n\n", content.trim());
            let allocated = section_budget.min(remaining);
            let truncated = truncate_to_token_budget(&rendered, allocated);
            let used = estimate_tokens(&truncated);
            if truncated.trim().is_empty() || used == 0 {
                continue;
            }
            output.push_str(&truncated);
            if !truncated.ends_with('\n') {
                output.push('\n');
            }
            remaining = remaining.saturating_sub(used);
        }

        if remaining > 0
            && (!sections.user_profile.trim().is_empty() || !sections.retrieved.trim().is_empty())
        {
            let header = concat!(
                "<retrieved-context>\n",
                "Relevant context from configured knowledge sources.\n",
                "Use only when directly relevant. Current user instructions override this context.\n"
            );
            let footer = "</retrieved-context>\n\n";
            let base_tokens = estimate_tokens(header) + estimate_tokens(footer);
            if base_tokens < remaining {
                let mut block = String::from(header);
                let mut block_remaining = remaining - base_tokens;
                for (content, configured_budget) in [
                    (sections.user_profile, self.config.user_profile),
                    (sections.retrieved, self.config.retrieved),
                ] {
                    if content.trim().is_empty() || block_remaining == 0 {
                        continue;
                    }
                    let budget = configured_budget.min(block_remaining);
                    let truncated = truncate_to_token_budget(content.trim(), budget);
                    let used = estimate_tokens(&truncated);
                    if used > 0 {
                        block.push_str(&truncated);
                        block.push('\n');
                        block_remaining = block_remaining.saturating_sub(used);
                    }
                }
                block.push_str(footer);
                let used = estimate_tokens(&block);
                if used <= remaining {
                    output.push_str(&block);
                    remaining -= used;
                }
            }
        }

        for (header, content, section_budget) in [
            (
                "## Active Skill",
                sections.active_skill,
                self.config.active_skill,
            ),
            (
                "## Session Recovery",
                sections.session_recovery,
                self.config.session_recovery,
            ),
        ] {
            if content.trim().is_empty() || remaining == 0 || section_budget == 0 {
                continue;
            }
            let rendered = format!("{header}\n{}\n\n", content.trim());
            let allocated = section_budget.min(remaining);
            let truncated = truncate_to_token_budget(&rendered, allocated);
            let used = estimate_tokens(&truncated);
            if truncated.trim().is_empty() || used == 0 {
                continue;
            }
            output.push_str(&truncated);
            if !truncated.ends_with('\n') {
                output.push('\n');
            }
            remaining = remaining.saturating_sub(used);
        }
        if estimate_tokens(&output) > self.config.total {
            truncate_to_token_budget(&output, self.config.total)
        } else {
            output
        }
    }
}

pub fn truncate_to_token_budget(text: &str, budget: usize) -> String {
    if budget == 0 || text.is_empty() {
        return String::new();
    }
    if estimate_tokens(text) <= budget {
        return text.to_string();
    }
    let boundaries = text
        .char_indices()
        .map(|(index, _)| index)
        .chain(std::iter::once(text.len()))
        .collect::<Vec<_>>();
    let mut low = 0usize;
    let mut high = boundaries.len().saturating_sub(1);
    while low < high {
        let mid = (low + high).div_ceil(2);
        if estimate_tokens(&text[..boundaries[mid]]) <= budget {
            low = mid;
        } else {
            high = mid - 1;
        }
    }
    text[..boundaries[low]].to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::token::estimate_tokens;

    #[test]
    fn prompt_allocator_never_exceeds_total_budget() {
        let config = blockcell_core::config::PromptBudgetConfig {
            total: 8_000,
            rules: 2_000,
            user_profile: 800,
            retrieved: 3_000,
            active_skill: 4_000,
            session_recovery: 2_000,
        };
        let oversized = "规则和上下文。".repeat(8_000);
        let sections = PromptSections {
            rules: oversized.clone(),
            user_profile: oversized.clone(),
            retrieved: oversized.clone(),
            active_skill: oversized.clone(),
            session_recovery: oversized,
        };

        let prompt = PromptBudgetAllocator::new(config).assemble(sections);

        assert!(estimate_tokens(&prompt) <= 8_000);
    }
}
