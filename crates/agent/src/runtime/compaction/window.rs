use super::{coding_workflow, estimate_messages_tokens, ChatMessage};
use std::borrow::Cow;

const MAX_EXCERPT_TOKENS: usize = 1024;

pub(super) struct CompactWindow {
    pub prefix: Vec<ChatMessage>,
    pub recent: Vec<ChatMessage>,
    pub local: bool,
}

fn complete_group(group: &[ChatMessage]) -> bool {
    let first = &group[0];
    let calls = first.tool_calls.as_deref().unwrap_or_default();
    first.role != "tool"
        && calls.len() + 1 == group.len()
        && calls.iter().all(|call| {
            group[1..]
                .iter()
                .any(|result| result.tool_call_id.as_deref() == Some(call.id.as_str()))
        })
}

fn message_tokens(message: &ChatMessage) -> usize {
    estimate_messages_tokens(std::slice::from_ref(message))
}

fn fit_text(message: &mut ChatMessage, limit: usize) -> bool {
    if message_tokens(message) <= limit {
        return true;
    }
    let Some(text) = message.content.as_str() else {
        return false;
    };
    let mut side_bytes = (text.len().saturating_sub(1) / 2).min(limit * 2);
    let mut excerpt = message.clone();
    while side_bytes >= 16 {
        let head = &text[..text.floor_char_boundary(side_bytes)];
        let tail = &text[text.ceil_char_boundary(text.len() - side_bytes)..];
        excerpt.content = format!("{head}\n[… middle omitted …]\n{tail}").into();
        let cost = message_tokens(&excerpt);
        if cost <= limit {
            *message = excerpt;
            return true;
        }
        side_bytes = side_bytes * limit / cost * 9 / 10;
    }
    false
}

fn fit_dialogue(group: &mut [ChatMessage], limit: usize) -> bool {
    if group[0].role != "user" || limit < 64 {
        return false;
    }
    match group {
        [request] => fit_text(request, limit),
        [request, reply] if reply.role == "assistant" => {
            reply.reasoning_content = None;
            let reserve = message_tokens(reply).min(limit / 2);
            fit_text(request, limit - reserve) && fit_text(reply, limit - message_tokens(request))
        }
        _ => false,
    }
}

impl CompactWindow {
    pub fn prepare(messages: &[ChatMessage], keep: usize, budget: usize) -> Self {
        let mut tail_budget = if keep == 0 { 0 } else { budget / 8 };
        let mut remaining = (budget / 4).min(24_000);
        let mut recent = Vec::new();
        let mut groups = Vec::new();
        let mut end = messages.len();
        let mut retaining = keep > 0;
        let mut pruned = false;
        let mut omitted = false;
        while end > 0 {
            let mut start = end - 1;
            while start > 0 && messages[start].role == "tool" {
                start -= 1;
            }
            if !complete_group(&messages[start..end]) {
                end = start;
                omitted = true;
                retaining = false;
                continue;
            }
            if end == start + 1
                && messages[start].role == "assistant"
                && start > 0
                && messages[start - 1].role == "user"
                && complete_group(&messages[start - 1..start])
            {
                start -= 1;
            }
            let group = &messages[start..end];
            end = start;
            if retaining {
                let limit = if recent.len() < keep {
                    tail_budget + remaining.saturating_sub(4096)
                } else {
                    tail_budget
                };
                let mut retained = Cow::Borrowed(group);
                let mut cost = estimate_messages_tokens(group);
                let pending = recent.is_empty() && group.len() == 1 && group[0].role == "user";
                if cost > limit && pending {
                    if fit_text(&mut retained.to_mut()[0], limit) {
                        cost = estimate_messages_tokens(&retained);
                        omitted = true;
                    }
                } else if recent.len() < keep && cost > limit {
                    let mut reads: Vec<_> = (1..group.len())
                        .filter(|&index| group[index].name.as_deref() == Some("read_file"))
                        .collect();
                    reads.sort_by_cached_key(|&index| {
                        std::cmp::Reverse(estimate_messages_tokens(&group[index..=index]))
                    });
                    for index in reads {
                        if coding_workflow::compact_old_read(&mut retained.to_mut()[index]) {
                            cost = estimate_messages_tokens(&retained);
                            if cost <= limit {
                                pruned = true;
                                break;
                            }
                        }
                    }
                }
                if cost <= limit {
                    remaining -= cost.saturating_sub(tail_budget);
                    tail_budget = tail_budget.saturating_sub(cost);
                    recent.extend(retained.into_owned().into_iter().rev());
                    continue;
                }
                retaining = false;
            }
            let mut projected = group.to_vec();
            for message in &mut projected {
                pruned |= coding_workflow::compact_old_read(message);
            }
            groups.push(projected);
        }
        recent.reverse();

        let mut selected = Vec::new();
        let first_user = groups.iter().rposition(|group| group[0].role == "user");
        let mut priority: Vec<_> = (0..groups.len()).collect();
        priority
            .sort_by_key(|index| (Some(*index) != first_user, groups[*index][0].role != "user"));
        for index in priority {
            let group = &mut groups[index];
            let mut cost = estimate_messages_tokens(group);
            if cost > remaining {
                omitted = true;
                if !fit_dialogue(group, remaining.min(MAX_EXCERPT_TOKENS)) {
                    continue;
                }
                cost = estimate_messages_tokens(group);
            }
            remaining -= cost;
            selected.push(index);
        }
        selected.sort_unstable_by(|left, right| right.cmp(left));
        let prefix = selected
            .into_iter()
            .flat_map(|index| std::mem::take(&mut groups[index]))
            .collect();
        Self {
            prefix,
            recent,
            local: pruned && !omitted,
        }
    }
}
