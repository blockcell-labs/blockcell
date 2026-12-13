use super::*;
use crate::runtime::{should_inject_ghost_recall, AgentRuntime, InteractionMode};
use blockcell_core::config::MemoryRecallMode;
use blockcell_learning::TurnReview;

pub(in crate::runtime) struct DeferredReview {
    pending: Option<TurnReview>,
    snapshot: Vec<ChatMessage>,
}

fn review_snapshot(
    saved: Vec<ChatMessage>,
    current: &[ChatMessage],
    history: &[ChatMessage],
    response: &str,
) -> Vec<ChatMessage> {
    let mut messages = if current.len() >= saved.len() {
        current.to_vec()
    } else {
        saved
    };
    if messages.last().map(|message| message.role.as_str()) != Some("assistant") {
        messages.push(
            history
                .last()
                .filter(|message| message.role == "assistant")
                .cloned()
                .unwrap_or_else(|| ChatMessage::assistant(response)),
        );
    }
    messages
}

impl AgentRuntime {
    pub(in crate::runtime) fn begin_deferred_review(
        &self,
        current: &[ChatMessage],
    ) -> DeferredReview {
        let pending = self
            .learning_coordinator
            .begin_turn_review(self.memory_file_store.is_some());
        let snapshot = pending
            .as_ref()
            .map(|_| current.to_vec())
            .unwrap_or_default();
        DeferredReview { pending, snapshot }
    }

    pub(in crate::runtime) fn consider_skill_review(
        &self,
        review: &mut DeferredReview,
        current: &[ChatMessage],
    ) {
        let available = self.tool_registry.get("skill_manage").is_some();
        if self
            .learning_coordinator
            .consider_skill_review(available, &mut review.pending)
        {
            review.snapshot = current.to_vec();
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(in crate::runtime) fn dispatch_deferred_review(
        &mut self,
        review: DeferredReview,
        msg: &InboundMessage,
        session_key: &str,
        current: &[ChatMessage],
        history: &[ChatMessage],
        response: &str,
        tools: &[serde_json::Value],
        model: Option<String>,
    ) {
        let Some(pending) = review.pending else {
            return;
        };
        if !self.learning_coordinator.is_self_improve_enabled() {
            return;
        }
        let (mode, reservation) = pending.into_parts();
        self.spawn_review(
            mode,
            session_key,
            review_snapshot(review.snapshot, current, history, response),
            tools.to_vec(),
            model,
            Some((msg.channel.clone(), msg.chat_id.clone())),
            reservation,
        );
    }

    pub(in crate::runtime) fn recall_for_turn(
        &self,
        msg: &InboundMessage,
        session_key: &str,
        mode: InteractionMode,
    ) -> Option<String> {
        let recall_mode = match mode {
            InteractionMode::Chat => MemoryRecallMode::Chat,
            InteractionMode::General | InteractionMode::Coding => MemoryRecallMode::General,
            InteractionMode::Skill => MemoryRecallMode::Skill,
        };
        if !should_inject_ghost_recall(&self.config, msg, recall_mode) {
            return None;
        }
        let learning = &self.config.agents.ghost.learning;
        self.ghost_memory_lifecycle
            .as_ref()?
            .prefetch_all_as_context_block(
                &msg.content,
                session_key,
                learning.recall_max_items as usize,
                learning.recall_token_budget as usize,
            )
    }

    pub(in crate::runtime) fn learning_after_delivery(
        &mut self,
        msg: &InboundMessage,
        delivered: &str,
        persist_session_key: &str,
    ) {
        if self.background_tasks_enabled {
            if let Some(manager) = self.ghost_memory_lifecycle.as_ref() {
                manager.sync_all(&msg.content, delivered, persist_session_key);
                manager.queue_prefetch_all(&msg.content, persist_session_key);
            }
        }
        self.spawn_pending_ghost_background_reviews();
    }
}

#[cfg(test)]
#[path = "turn_tests.rs"]
mod tests;
