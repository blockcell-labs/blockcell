//! Session Memory Metrics Module
//!
//! Provides metrics collection for the 7-layer memory system:
//! - Layer 1: Tool Result Storage
//! - Layer 2: Micro Compact
//! - Layer 3: Session Memory
//! - Layer 4: Full Compact
//! - Layer 5: Memory Extraction
//! - Layer 6: Auto Dream
//! - Layer 7: Forked Agent

mod routing;
mod summary;

pub use summary::{format_metrics_table, get_metrics_summary, reset_metrics, MetricsSummary};

use std::time::Instant;
use tracing::info;

/// Tracks timing for various stages of message processing.
#[derive(Debug)]
pub(crate) struct ProcessingMetrics {
    start: Instant,
    decision_duration_ms: Option<u64>,
    llm_calls: Vec<u64>,
    tool_executions: Vec<(String, u64)>,
    compression_count: u32,
    finalized: bool,
    input_tokens: u64,
    output_tokens: u64,
    cache_read_tokens: u64,
    pub routing: routing::RoutingMetrics,
}

impl ProcessingMetrics {
    pub fn new() -> Self {
        Self {
            start: Instant::now(),
            decision_duration_ms: None,
            llm_calls: Vec::new(),
            tool_executions: Vec::new(),
            compression_count: 0,
            finalized: false,
            input_tokens: 0,
            output_tokens: 0,
            cache_read_tokens: 0,
            routing: routing::RoutingMetrics::default(),
        }
    }

    /// Record first-stage interaction decision duration.
    pub fn record_decision(&mut self, duration_ms: u64) {
        self.decision_duration_ms = Some(duration_ms);
    }

    /// Record an LLM call duration.
    pub fn record_llm_call(&mut self, duration_ms: u64) {
        self.llm_calls.push(duration_ms);
    }

    /// Record token usage for one LLM call.
    ///
    /// `cache_read_tokens` is the part of the prompt served from the provider's
    /// prefix cache. Without it the raw input count overstates cost by an order
    /// of magnitude on cached workloads (实测 48 题 89% 命中), and nobody can tell
    /// whether prefix stability is working.
    ///
    /// 调用方负责用 `extract_llm_usage_tokens` / `extract_llm_cache_tokens` 归一化：
    /// provider 原始 usage 用的是 `prompt_tokens`，只有事件层才叫 `input_tokens`。
    pub fn record_llm_usage(&mut self, input: u64, output: u64, cache_read: u64) {
        self.input_tokens = self.input_tokens.saturating_add(input);
        self.output_tokens = self.output_tokens.saturating_add(output);
        self.cache_read_tokens = self.cache_read_tokens.saturating_add(cache_read);
    }

    /// Record a tool execution duration.
    pub fn record_tool_execution(&mut self, tool_name: &str, duration_ms: u64) {
        self.tool_executions
            .push((tool_name.to_string(), duration_ms));
    }

    /// Record a mid-loop compression event.
    pub fn record_compression(&mut self) {
        self.compression_count += 1;
    }

    /// Total elapsed time since processing started.
    pub fn total_elapsed_ms(&self) -> u64 {
        self.start.elapsed().as_millis() as u64
    }

    /// Log a summary of all collected metrics.
    pub fn log_summary(&mut self) {
        if self.finalized {
            return;
        }
        self.finalized = true;

        let total_ms = self.total_elapsed_ms();
        let decision_ms = self.decision_duration_ms.unwrap_or(0);
        let llm_total_ms: u64 = self.llm_calls.iter().sum();
        let tool_total_ms: u64 = self.tool_executions.iter().map(|(_, d)| d).sum();
        // 缓存命中率：cache_read 属于 input_tokens 的一部分，命中越高有效成本越低。
        let cache_hit_pct = if self.input_tokens == 0 {
            0
        } else {
            (self.cache_read_tokens as f64 * 100.0 / self.input_tokens as f64).round() as u64
        };

        info!(
            total_ms,
            decision_ms,
            llm_calls = self.llm_calls.len(),
            llm_total_ms,
            tool_calls = self.tool_executions.len(),
            tool_total_ms,
            compressions = self.compression_count,
            input_tokens = self.input_tokens,
            output_tokens = self.output_tokens,
            cache_read_tokens = self.cache_read_tokens,
            cache_hit_pct,
            routing = ?self.routing,
            "📊 Message processing metrics"
        );

        // Log slow tool executions (> 5 seconds)
        for (name, ms) in &self.tool_executions {
            if *ms > 5000 {
                info!(tool = %name, duration_ms = ms, "🐢 Slow tool execution");
            }
        }
    }
}

impl Drop for ProcessingMetrics {
    fn drop(&mut self) {
        self.log_summary();
    }
}

/// A simple RAII timer that records duration on drop.
pub(crate) struct ScopedTimer {
    start: Instant,
}

impl ScopedTimer {
    pub fn new() -> Self {
        Self {
            start: Instant::now(),
        }
    }

    /// Elapsed time in milliseconds.
    pub fn elapsed_ms(&self) -> u64 {
        self.start.elapsed().as_millis() as u64
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use blockcell_memory::{memory_event, metrics::get_memory_metrics};

    #[test]
    fn test_processing_metrics_basic() {
        let mut metrics = ProcessingMetrics::new();
        metrics.record_decision(100);
        metrics.record_llm_call(200);
        metrics.record_llm_call(150);
        metrics.record_tool_execution("web_search", 500);
        metrics.record_tool_execution("read_file", 10);
        metrics.record_compression();

        assert_eq!(metrics.decision_duration_ms, Some(100));
        assert_eq!(metrics.llm_calls.len(), 2);
        assert_eq!(metrics.tool_executions.len(), 2);
        assert_eq!(metrics.compression_count, 1);
        assert!(!metrics.finalized);
        assert!(metrics.total_elapsed_ms() < 1000);
    }

    #[test]
    fn llm_usage_accumulates_and_reports_cache_hit_rate() {
        let mut metrics = ProcessingMetrics::new();
        metrics.record_llm_usage(8_000, 500, 6_000);
        metrics.record_llm_usage(2_000, 100, 1_000);
        assert_eq!(metrics.input_tokens, 10_000);
        assert_eq!(metrics.output_tokens, 600);
        assert_eq!(metrics.cache_read_tokens, 7_000);
        // 7_000 / 10_000 → 70%
        assert_eq!(
            (metrics.cache_read_tokens as f64 * 100.0 / metrics.input_tokens as f64).round() as u64,
            70
        );
    }

    #[test]
    fn test_scoped_timer() {
        let timer = ScopedTimer::new();
        std::thread::sleep(std::time::Duration::from_millis(10));
        assert!(timer.elapsed_ms() >= 5);
    }

    // ========== memory_event! 宏测试 ==========

    #[test]
    fn test_memory_event_layer1_persisted() {
        let metrics = get_memory_metrics();
        metrics.layer1.reset();

        memory_event!(layer1, persisted, "tool-123", 1000, 100);

        assert_eq!(metrics.layer1.persisted_count(), 1);
        assert_eq!(metrics.layer1.total_original_size(), 1000);
        assert_eq!(metrics.layer1.total_preview_size(), 100);
    }

    #[test]
    fn test_memory_event_layer1_budget_exceeded() {
        let metrics = get_memory_metrics();
        metrics.layer1.reset();

        memory_event!(layer1, budget_exceeded, 150000, 100000, 5);

        assert_eq!(metrics.layer1.budget_exceeded_count(), 1);
    }

    #[test]
    fn test_memory_event_layer2_triggered() {
        let metrics = get_memory_metrics();
        metrics.layer2.reset();

        memory_event!(layer2, triggered, 30, 60);

        assert_eq!(metrics.layer2.trigger_count(), 1);
    }

    #[test]
    fn test_memory_event_layer2_cleared() {
        let metrics = get_memory_metrics();
        metrics.layer2.reset();

        memory_event!(layer2, cleared, 10, 5);

        assert_eq!(metrics.layer2.cleared_count(), 10);
        assert_eq!(metrics.layer2.kept_count(), 5);
    }

    #[test]
    fn test_memory_event_layer3_extraction_started() {
        let metrics = get_memory_metrics();
        metrics.layer3.reset();

        memory_event!(layer3, extraction_started, "session-abc", 50, 5000);

        assert_eq!(metrics.layer3.extraction_count(), 1);
        assert_eq!(metrics.layer3.total_token_estimate(), 5000);
    }

    #[test]
    fn test_memory_event_layer3_loaded() {
        let metrics = get_memory_metrics();
        metrics.layer3.reset();

        memory_event!(layer3, loaded, 1234, 50, 5);

        assert_eq!(metrics.layer3.load_count(), 1);
        assert_eq!(metrics.layer3.current_size(), 1234);
        assert_eq!(metrics.layer3.section_count(), 5); // section_count 现在由宏自动更新
    }

    #[test]
    fn test_memory_event_layer4_compact_completed() {
        let metrics = get_memory_metrics();
        metrics.layer4.reset();

        memory_event!(layer4, compact_completed, 10000, 3000, 8000, 2000);

        assert_eq!(metrics.layer4.compact_count(), 1);
        assert_eq!(metrics.layer4.total_pre_compact_tokens(), 10000);
        assert_eq!(metrics.layer4.total_post_compact_tokens(), 3000);
        assert_eq!(metrics.layer4.consecutive_failures(), 0); // 成功后重置
    }

    #[test]
    fn test_memory_event_layer4_compact_failed() {
        let metrics = get_memory_metrics();
        metrics.layer4.reset();

        memory_event!(layer4, compact_failed, "LLM timeout", 50000, 1);

        assert_eq!(metrics.layer4.compact_failed_count(), 1);
        assert_eq!(metrics.layer4.consecutive_failures(), 1);
    }

    #[test]
    fn test_memory_event_layer5_memory_written() {
        let metrics = get_memory_metrics();
        metrics.layer5.reset();

        memory_event!(layer5, memory_written, "user", "/path/to/memory.md", 500);

        assert_eq!(metrics.layer5.extraction_count(), 1);
        assert_eq!(metrics.layer5.user_memories(), 1);
        assert_eq!(metrics.layer5.total_bytes_written(), 500);
    }

    #[test]
    fn test_memory_event_layer5_injection() {
        let metrics = get_memory_metrics();
        metrics.layer5.reset();

        memory_event!(layer5, injection_completed, 5, 8, 2, 3);

        // injection_completed now only increments injection_count,
        // not the individual memory counters (to avoid inflation).
        assert_eq!(metrics.layer5.injection_count(), 1);
        assert_eq!(metrics.layer5.user_memories(), 0);
        assert_eq!(metrics.layer5.project_memories(), 0);
        assert_eq!(metrics.layer5.feedback_memories(), 0);
        assert_eq!(metrics.layer5.reference_memories(), 0);
    }

    #[test]
    fn test_memory_event_layer6_dream() {
        let metrics = get_memory_metrics();
        metrics.layer6.reset();

        memory_event!(layer6, dream_started, 10, 24);
        memory_event!(layer6, dream_finished, 5, 3, 1, 2, 10);

        assert_eq!(metrics.layer6.dream_count(), 1);
        assert_eq!(metrics.layer6.memories_created(), 5);
        assert_eq!(metrics.layer6.memories_updated(), 3);
        assert_eq!(metrics.layer6.memories_deleted(), 1);
        assert_eq!(metrics.layer6.sessions_pruned(), 2);
        assert_eq!(metrics.layer6.sessions_processed(), 10);
    }

    #[test]
    fn test_memory_event_layer7_agent() {
        let metrics = get_memory_metrics();
        metrics.layer7.reset();

        memory_event!(layer7, agent_spawned, "test-fork", 10, "parent-123");
        memory_event!(layer7, agent_completed, "test-fork", 5, 1000);

        assert_eq!(metrics.layer7.spawned_count(), 1);
        assert_eq!(metrics.layer7.completed_count(), 1);
        assert_eq!(metrics.layer7.total_turns_used(), 5);
        assert_eq!(metrics.layer7.total_tokens_used(), 1000);

        memory_event!(layer7, agent_failed, "test-fork-2", "error", 3);
        assert_eq!(metrics.layer7.failed_count(), 1);

        memory_event!(layer7, tool_denied, "exec", "security");
        assert_eq!(metrics.layer7.tool_denied_count(), 1);
    }
}
