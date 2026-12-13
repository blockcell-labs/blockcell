/// Record memory system events with structured logging and metrics updates.
///
/// # Usage
///
/// ```ignore
/// // Layer 1: Tool result persisted
/// memory_event!(layer1, persisted, "tool-123", 1000, 100);
///
/// // Layer 4: Compact completed
/// memory_event!(layer4, compact_completed, 85000, 15000, 12000, 3000);
///
/// // Layer 4: Compact failed
/// memory_event!(layer4, compact_failed, "LLM timeout", 50000, 1);
/// ```
#[macro_export]
macro_rules! memory_event {
    // ========== Layer 1: Tool Result Storage ==========

    (layer1, persisted, $tool_use_id:expr, $original_size:expr, $preview_size:expr) => {
        tracing::info!(
            target: "blockcell.session_metrics.layer1",
            event = "persisted",
            tool_use_id = %$tool_use_id,
            original_size = $original_size,
            preview_size = $preview_size,
            "Tool result persisted to disk"
        );
        $crate::metrics::get_memory_metrics().layer1.record_persisted(
            $original_size as u64,
            $preview_size as u64
        );
    };

    (layer1, persisted, $tool_use_id:expr, $original_size:expr, $preview_size:expr, $filepath:expr, $session_key:expr, $truncated:expr) => {
        tracing::info!(
            target: "blockcell.session_metrics.layer1",
            event = "persisted",
            tool_use_id = %$tool_use_id,
            original_size = $original_size,
            preview_size = $preview_size,
            filepath = %$filepath,
            session_key = %$session_key,
            truncated = $truncated,
            "Tool result persisted to disk"
        );
        $crate::metrics::get_memory_metrics().layer1.record_persisted_with_fields(
            $original_size as u64,
            $preview_size as u64,
            $filepath,
            $session_key,
            $truncated
        );
    };

    (layer1, budget_exceeded, $total_size:expr, $budget:expr, $candidates:expr) => {
        tracing::warn!(
            target: "blockcell.session_metrics.layer1",
            event = "budget_exceeded",
            total_size = $total_size,
            budget = $budget,
            candidates_count = $candidates,
            "Tool result budget exceeded"
        );
        $crate::metrics::get_memory_metrics().layer1.record_budget_exceeded();
    };

    // Layer 1: Config
    (layer1, config, $max_results:expr, $preview_limit:expr) => {
        $crate::metrics::get_memory_metrics().layer1.record_config(
            $max_results as u64,
            $preview_limit as u64
        );
    };

    // Layer 1: Preview generated
    (layer1, preview_generated, $tool_use_id:expr, $size:expr) => {
        tracing::debug!(
            target: "blockcell.session_metrics.layer1",
            event = "preview_generated",
            tool_use_id = %$tool_use_id,
            size = $size,
            "Preview generated for tool result"
        );
        $crate::metrics::get_memory_metrics().layer1.record_preview_generated();
    };

    // Layer 1: Replacement frozen
    (layer1, replacement_frozen, $tool_use_id:expr, $size:expr) => {
        tracing::debug!(
            target: "blockcell.session_metrics.layer1",
            event = "replacement_frozen",
            tool_use_id = %$tool_use_id,
            size = $size,
            "Replacement frozen for tool result"
        );
        $crate::metrics::get_memory_metrics().layer1.record_replacement_frozen();
    };

    // ========== Layer 2: Micro Compact ==========

    (layer2, triggered, $gap_minutes:expr, $threshold_minutes:expr) => {
        tracing::info!(
            target: "blockcell.session_metrics.layer2",
            event = "triggered",
            gap_minutes = $gap_minutes,
            threshold_minutes = $threshold_minutes,
            "Micro compact time check triggered"
        );
        $crate::metrics::get_memory_metrics().layer2.record_trigger();
    };

    (layer2, cleared, $cleared:expr, $kept:expr) => {
        tracing::info!(
            target: "blockcell.session_metrics.layer2",
            event = "cleared",
            cleared_count = $cleared,
            kept_count = $kept,
            "Micro compact content cleared"
        );
        $crate::metrics::get_memory_metrics().layer2.record_cleared($cleared as u64, $kept as u64);
    };

    // Layer 2: Config
    (layer2, config, $gap_minutes:expr, $keep_recent:expr) => {
        $crate::metrics::get_memory_metrics().layer2.record_config(
            $gap_minutes as u64,
            $keep_recent as u64
        );
    };

    // Layer 2: Evaluated
    (layer2, evaluated, $triggered:expr, $reason:expr) => {
        tracing::debug!(
            target: "blockcell.session_metrics.layer2",
            event = "evaluated",
            triggered = $triggered,
            reason = $reason,
            "Micro compact condition evaluated"
        );
        $crate::metrics::get_memory_metrics().layer2.record_evaluated($triggered);
    };

    // ========== Layer 3: Session Memory ==========

    (layer3, extraction_started, $session_id:expr, $message_count:expr, $token_estimate:expr) => {
        tracing::info!(
            target: "blockcell.session_metrics.layer3",
            event = "extraction_started",
            session_id = %$session_id,
            message_count = $message_count,
            token_estimate = $token_estimate,
            "Session memory extraction started"
        );
        $crate::metrics::get_memory_metrics().layer3.record_extraction($token_estimate as u64);
    };

    (layer3, loaded, $content_length:expr, $line_count:expr, $sections_count:expr) => {
        tracing::info!(
            target: "blockcell.session_metrics.layer3",
            event = "loaded",
            content_length = $content_length,
            line_count = $line_count,
            sections_count = $sections_count,
            "Session memory loaded"
        );
        let metrics = $crate::metrics::get_memory_metrics();
        metrics.layer3.record_load($content_length as u64);
        metrics.layer3.update_section_count($sections_count as u64);
    };

    // Layer 3: Config
    (layer3, config, $max_total:expr, $max_section:expr) => {
        $crate::metrics::get_memory_metrics().layer3.record_config(
            $max_total as u64,
            $max_section as u64
        );
    };

    // Layer 3: Extraction completed
    (layer3, extraction_completed, $success:expr, $token_cost:expr, $sections:expr) => {
        tracing::info!(
            target: "blockcell.session_metrics.layer3",
            event = "extraction_completed",
            success = $success,
            token_cost = $token_cost,
            sections = $sections,
            "Session memory extraction completed"
        );
        $crate::metrics::get_memory_metrics().layer3.record_extraction_completed(
            $success,
            $token_cost as u64,
            $sections as u64
        );
    };

    // ========== Layer 4: Full Compact ==========

    (layer4, compact_started, $pre_tokens:expr, $threshold:expr, $is_auto:expr) => {
        tracing::info!(
            target: "blockcell.session_metrics.layer4",
            event = "compact_started",
            pre_compact_tokens = $pre_tokens,
            threshold = $threshold,
            is_auto = $is_auto,
            "Compact started"
        );
    };

    (layer4, compact_completed, $pre:expr, $post:expr, $cache_read:expr, $cache_creation:expr) => {
        {
            let ratio = if $pre > 0 { 1.0 - ($post as f64 / $pre as f64) } else { 0.0 };
            let hit_rate = if $cache_read + $cache_creation > 0 {
                $cache_read as f64 / ($cache_read + $cache_creation) as f64
            } else { 0.0 };

            tracing::info!(
                target: "blockcell.session_metrics.layer4",
                event = "compact_completed",
                pre_compact_tokens = $pre,
                post_compact_tokens = $post,
                compression_ratio = format!("{:.2}%", ratio * 100.0),
                cache_read_tokens = $cache_read,
                cache_creation_tokens = $cache_creation,
                cache_hit_rate = format!("{:.2}%", hit_rate * 100.0),
                is_auto = true,
                "Compact completed successfully"
            );

            $crate::metrics::get_memory_metrics().layer4.record_compact_success(
                $pre as u64,
                $post as u64,
                $cache_read as u64,
                $cache_creation as u64
            );
        }
    };

    (layer4, compact_completed, $pre:expr, $post:expr, $cache_read:expr, $cache_creation:expr, $is_auto:expr) => {
        {
            let ratio = if $pre > 0 { 1.0 - ($post as f64 / $pre as f64) } else { 0.0 };
            let hit_rate = if $cache_read + $cache_creation > 0 {
                $cache_read as f64 / ($cache_read + $cache_creation) as f64
            } else { 0.0 };

            tracing::info!(
                target: "blockcell.session_metrics.layer4",
                event = "compact_completed",
                pre_compact_tokens = $pre,
                post_compact_tokens = $post,
                compression_ratio = format!("{:.2}%", ratio * 100.0),
                cache_read_tokens = $cache_read,
                cache_creation_tokens = $cache_creation,
                cache_hit_rate = format!("{:.2}%", hit_rate * 100.0),
                is_auto = $is_auto,
                "Compact completed successfully"
            );

            $crate::metrics::get_memory_metrics().layer4.record_compact_success_with_type(
                $pre as u64,
                $post as u64,
                $cache_read as u64,
                $cache_creation as u64,
                $is_auto
            );
        }
    };

    (layer4, compact_failed, $reason:expr, $pre_tokens:expr, $attempt:expr) => {
        tracing::warn!(
            target: "blockcell.session_metrics.layer4",
            event = "compact_failed",
            reason = $reason,
            pre_compact_tokens = $pre_tokens,
            attempt = $attempt,
            "Compact failed"
        );
        $crate::metrics::get_memory_metrics().layer4.record_compact_failure();
    };

    // Layer 4: Token usage update (实时状态)
    (layer4, token_usage, $current:expr, $budget:expr, $threshold:expr) => {
        $crate::metrics::get_memory_metrics().layer4.update_token_usage($current as u64);
    };

    // Layer 4: Config
    (layer4, config, $budget:expr, $threshold:expr, $recovery_budget:expr) => {
        $crate::metrics::get_memory_metrics().layer4.record_config(
            $budget as u64,
            $threshold as f64,
            $recovery_budget as u64
        );
    };

    // Layer 4: Retry
    // TODO: 当前未接入业务路径 — compact 重试逻辑尚未实现，此事件预留用于未来扩展
    (layer4, ptl_retry, $attempt:expr) => {
        tracing::warn!(
            target: "blockcell.session_metrics.layer4",
            event = "ptl_retry",
            attempt = $attempt,
            "Compact retry"
        );
        $crate::metrics::get_memory_metrics().layer4.record_retry();
    };

    // Layer 4: Cache break
    (layer4, cache_break) => {
        tracing::warn!(
            target: "blockcell.session_metrics.layer4",
            event = "cache_break",
            "Cache break event"
        );
        $crate::metrics::get_memory_metrics().layer4.record_cache_break();
    };

    // ========== Layer 5: Memory Extraction ==========

    (layer5, memory_written, $memory_type:expr, $filepath:expr, $content_len:expr) => {
        tracing::info!(
            target: "blockcell.session_metrics.layer5",
            event = "memory_written",
            memory_type = $memory_type,
            filepath = %$filepath,
            content_length = $content_len,
            "Memory written to file"
        );
        $crate::metrics::get_memory_metrics().layer5.record_memory_written(
            $memory_type,
            $content_len as u64
        );
    };

    (layer5, injection_completed, $user:expr, $project:expr, $feedback:expr, $reference:expr) => {
        tracing::info!(
            target: "blockcell.session_metrics.layer5",
            event = "injection_completed",
            user_memories = $user,
            project_memories = $project,
            feedback_memories = $feedback,
            reference_memories = $reference,
            "Memory injection completed"
        );
        $crate::metrics::get_memory_metrics().layer5.record_injection(
            $user as u64,
            $project as u64,
            $feedback as u64,
            $reference as u64
        );
    };

    // Layer 5: Config
    (layer5, config, $min_msg:expr, $cooldown:expr, $max_file:expr) => {
        $crate::metrics::get_memory_metrics().layer5.record_config(
            $min_msg as u64,
            $cooldown as u64,
            $max_file as u64
        );
    };

    // Layer 5: Extraction started
    (layer5, extraction_started, $memory_type:expr, $filepath:expr) => {
        tracing::debug!(
            target: "blockcell.session_metrics.layer5",
            event = "extraction_started",
            memory_type = $memory_type,
            filepath = %$filepath,
            "Memory extraction started"
        );
        $crate::metrics::get_memory_metrics().layer5.record_extraction_started();
    };

    // Layer 5: Cursor updated
    (layer5, cursor_updated, $memory_type:expr, $new_count:expr) => {
        tracing::debug!(
            target: "blockcell.session_metrics.layer5",
            event = "cursor_updated",
            memory_type = $memory_type,
            new_count = $new_count,
            "Memory cursor updated"
        );
        $crate::metrics::get_memory_metrics().layer5.record_cursor_updated();
    };

    // ========== Layer 6: Auto Dream ==========

    (layer6, dream_started, $sessions_count:expr, $hours_since_last:expr) => {
        tracing::info!(
            target: "blockcell.session_metrics.layer6",
            event = "dream_started",
            sessions_count = $sessions_count,
            hours_since_last = $hours_since_last,
            "Dream consolidation started"
        );
        $crate::metrics::get_memory_metrics().layer6.record_dream_started();
    };

    // Layer 6: dream_finished (includes sessions_processed)
    (layer6, dream_finished, $created:expr, $updated:expr, $deleted:expr, $pruned:expr, $sessions:expr) => {
        tracing::info!(
            target: "blockcell.session_metrics.layer6",
            event = "dream_finished",
            memories_created = $created,
            memories_updated = $updated,
            memories_deleted = $deleted,
            sessions_pruned = $pruned,
            sessions_processed = $sessions,
            "Dream consolidation completed"
        );
        $crate::metrics::get_memory_metrics().layer6.record_dream_finished(
            $created as u64,
            $updated as u64,
            $deleted as u64,
            $pruned as u64,
            $sessions as u64
        );
    };

    // Layer 6: Config
    (layer6, config, $interval_hours:expr) => {
        $crate::metrics::get_memory_metrics().layer6.record_config($interval_hours as u64);
    };

    // Layer 6: Gate passed
    (layer6, gate_passed, $gate_name:expr) => {
        tracing::debug!(
            target: "blockcell.session_metrics.layer6",
            event = "gate_passed",
            gate_name = $gate_name,
            "Dream gate passed"
        );
        $crate::metrics::get_memory_metrics().layer6.record_gate_passed();
    };

    // Layer 6: Phase completed
    (layer6, phase_completed, $phase_name:expr) => {
        tracing::debug!(
            target: "blockcell.session_metrics.layer6",
            event = "phase_completed",
            phase_name = $phase_name,
            "Dream phase completed"
        );
        $crate::metrics::get_memory_metrics().layer6.record_phase_completed();
    };

    // Layer 6: Dream failed
    (layer6, dream_failed, $error:expr) => {
        tracing::error!(
            target: "blockcell.session_metrics.layer6",
            event = "dream_failed",
            error = $error,
            "Dream consolidation failed"
        );
        $crate::metrics::get_memory_metrics().layer6.record_failure();
    };

    // ========== Layer 7: Forked Agent ==========

    (layer7, agent_spawned, $fork_label:expr, $max_turns:expr, $parent_id:expr) => {
        tracing::debug!(
            target: "blockcell.session_metrics.layer7",
            event = "agent_spawned",
            fork_label = $fork_label,
            max_turns = $max_turns,
            parent_agent_id = %$parent_id,
            "Forked agent spawned"
        );
        $crate::metrics::get_memory_metrics().layer7.record_spawned();
    };

    (layer7, agent_completed, $fork_label:expr, $turns:expr, $tokens:expr) => {
        tracing::info!(
            target: "blockcell.session_metrics.layer7",
            event = "agent_completed",
            fork_label = $fork_label,
            turns_used = $turns,
            total_tokens = $tokens,
            "Forked agent completed"
        );
        $crate::metrics::get_memory_metrics().layer7.record_completed(
            $turns as u64,
            $tokens as u64
        );
    };

    // Layer 7: agent_completed with duration and cache hit rate
    (layer7, agent_completed_with_duration, $fork_label:expr, $turns:expr, $tokens:expr, $duration_ms:expr, $cache_hit_rate:expr) => {
        tracing::info!(
            target: "blockcell.session_metrics.layer7",
            event = "agent_completed",
            fork_label = $fork_label,
            turns_used = $turns,
            total_tokens = $tokens,
            duration_ms = $duration_ms,
            cache_hit_rate = $cache_hit_rate,
            "Forked agent completed"
        );
        $crate::metrics::get_memory_metrics().layer7.record_completed_with_duration_and_rate(
            $turns as u64,
            $tokens as u64,
            $duration_ms as u64,
            $cache_hit_rate as f64
        );
    };

    (layer7, agent_failed, $fork_label:expr, $error:expr, $turns:expr) => {
        tracing::warn!(
            target: "blockcell.session_metrics.layer7",
            event = "agent_failed",
            fork_label = $fork_label,
            error = $error,
            turns_used = $turns,
            "Forked agent failed"
        );
        $crate::metrics::get_memory_metrics().layer7.record_failed();
    };

    (layer7, tool_denied, $tool_name:expr, $reason:expr) => {
        tracing::warn!(
            target: "blockcell.session_metrics.layer7",
            event = "tool_denied",
            tool_name = $tool_name,
            reason = $reason,
            "Tool permission denied"
        );
        $crate::metrics::get_memory_metrics().layer7.record_tool_denied();
    };

    // Layer 7: Config
    (layer7, config, $max_turns:expr) => {
        $crate::metrics::get_memory_metrics().layer7.record_config($max_turns as u64);
    };
}
