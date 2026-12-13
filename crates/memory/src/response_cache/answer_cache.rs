use super::ResponseCacheConfig;
use blockcell_core::types::ChatMessage;
use blockcell_runtime_api::ResponseCacheOps;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use tracing::debug;

/// Per-session cache for large list/table responses.
///
/// When the LLM returns a long numbered/bulleted list, storing the full text in history
/// causes exponential token growth across turns. This cache stores the content separately
/// and replaces the history entry with a compact stub. The LLM can call `session_recall`
/// to retrieve the full content when the user references a specific item.
#[derive(Clone)]
pub struct ResponseCache {
    inner: Arc<Mutex<ResponseCacheInner>>,
}

struct ResponseCacheInner {
    /// session_key → ref_id → CacheEntry
    data: HashMap<String, HashMap<String, CacheEntry>>,
    /// Configuration parameters (from Layer1Config)
    config: ResponseCacheConfig,
}

struct CacheEntry {
    content: String,
    created_at: i64,
}

impl ResponseCache {
    pub fn new() -> Self {
        Self::with_config(ResponseCacheConfig::default())
    }

    /// Create ResponseCache with configurable parameters from Layer1Config
    pub fn with_config(config: ResponseCacheConfig) -> Self {
        Self {
            inner: Arc::new(Mutex::new(ResponseCacheInner {
                data: HashMap::new(),
                config,
            })),
        }
    }

    /// 获取配置的最大工具结果字符数阈值（超过此值触发持久化）
    pub fn max_result_size_chars(&self) -> usize {
        self.get_lock().config.max_result_size_chars
    }

    /// 获取配置的预览大小（以字符为单位），用于持久化后的截断预览
    pub fn preview_size_chars(&self) -> usize {
        self.get_lock().config.preview_size_chars
    }

    /// 安全获取锁，处理锁中毒情况
    ///
    /// 如果锁中毒（持有锁的线程 panic），会恢复并返回中毒时的数据。
    /// 这是安全的，因为 ResponseCache 只是缓存，数据丢失不影响功能正确性。
    ///
    /// ## 诊断信息
    /// - 锁中毒通常是上游 panic 导致，需要检查相关日志
    /// - 建议在监控系统中跟踪锁中毒频率
    fn get_lock(&self) -> std::sync::MutexGuard<'_, ResponseCacheInner> {
        match self.inner.lock() {
            Ok(guard) => guard,
            Err(poisoned) => {
                // 锁中毒，记录警告并恢复
                // 注意：此处无法获取 session_key，因为锁已中毒
                // 建议检查上游 panic 日志以定位根因
                tracing::warn!(
                    target: super::LOG_TARGET,
                    "[response_cache] Lock poisoned (upstream thread likely panicked), recovering with potentially lost cache data. Check upstream panic logs for root cause."
                );
                // into_inner() 返回中毒时的数据，我们继续使用它
                poisoned.into_inner()
            }
        }
    }

    /// Compact long, list-shaped assistant answers **in the model-facing copy of
    /// the history only**.
    ///
    /// The persisted transcript keeps the answer verbatim (see
    /// `turn_flow::finalize`), so users and later readers see what the model
    /// actually said. Stubbing here keeps the token saving without making the
    /// saved conversation show a cache reference.
    ///
    /// A message is only stubbed when its own turn contains a real tool result,
    /// which is the same guard the previous write-time stubbing applied.
    pub fn stub_long_answers_for_model(
        cache: &Self,
        session_key: &str,
        messages: &mut [ChatMessage],
    ) {
        let mut turn_has_tool_results = false;
        for message in messages.iter_mut() {
            match message.role.as_str() {
                "user" => turn_has_tool_results = false,
                "tool" => {
                    let usable = match &message.content {
                        serde_json::Value::String(text) => {
                            !text.is_empty() && text != "[]" && !text.starts_with("{\"error\"")
                        }
                        serde_json::Value::Null => false,
                        _ => true,
                    };
                    turn_has_tool_results |= usable;
                }
                "assistant" if turn_has_tool_results => {
                    let Some(text) = message.content.as_str() else {
                        continue;
                    };
                    if text.starts_with("[已缓存") {
                        continue;
                    }
                    if let Some(stub) = cache.maybe_cache_and_stub(session_key, text, true) {
                        message.content = serde_json::Value::String(stub);
                    }
                }
                _ => {}
            }
        }
    }

    /// If `content` qualifies as a cacheable list/table, stores it and returns a compact stub.
    /// Returns `None` if the content does not meet the caching threshold.
    ///
    /// ## `has_tool_results` guard
    /// Only applies caching when the conversation contains actual tool results.
    /// Without this guard, the LLM can hallucinate a numbered list from empty tool
    /// results (e.g. `memory_query` returning `[]`) and the stub would replace the
    /// hallucinated content with an unreadable cache reference.
    pub fn maybe_cache_and_stub(
        &self,
        session_key: &str,
        content: &str,
        has_tool_results: bool,
    ) -> Option<String> {
        // Skip caching if there were no tool results in this turn —
        // the LLM may have hallucinated a list from empty/missing data.
        if !has_tool_results {
            return None;
        }

        // Acquire lock once and check cacheability inside the lock to avoid
        // TOCTOU between is_cacheable() and the cache insertion below.
        // Previously, is_cacheable() acquired its own lock, then the insertion
        // acquired a second lock — this was a double-lock pattern that could
        // observe inconsistent config between the two calls.
        let mut inner = self.get_lock();
        // 容量为 0 明确表示禁用会话响应缓存，不能生成无法保存的引用。
        if inner.config.cache_max_per_session == 0 {
            return None;
        }

        let items = Self::extract_list_items(content);
        if items.len() < 5 {
            return None;
        }

        let ref_id = Self::generate_ref_id(session_key);
        let preview = items
            .iter()
            .take(3)
            .enumerate()
            .map(|(i, item)| {
                let trimmed: String = item.chars().take(100).collect();
                format!("{}. {}", i + 1, trimmed)
            })
            .collect::<Vec<_>>()
            .join("\n");

        let stub = format!(
            "[已缓存{}条结果，ID: ref:{}]\n{}\n...（共{}条，使用 session_recall 工具获取完整内容）",
            items.len(),
            ref_id,
            preview,
            items.len()
        );

        let entry = CacheEntry {
            content: content.to_string(),
            created_at: chrono::Utc::now().timestamp(),
        };

        // Check cacheability inside the lock (min_chars from config)
        let min_chars = inner.config.cacheable_min_chars;
        if content.chars().count() <= min_chars {
            return None;
        }

        let max_per_session = inner.config.cache_max_per_session;
        let session_cache = inner.data.entry(session_key.to_string()).or_default();

        // Evict oldest entry if at capacity
        if session_cache.len() >= max_per_session {
            if let Some(oldest_key) = session_cache
                .iter()
                .min_by_key(|(_, e)| e.created_at)
                .map(|(k, _)| k.clone())
            {
                session_cache.remove(&oldest_key);
            }
        }

        session_cache.insert(ref_id.clone(), entry);
        debug!(
            target: super::LOG_TARGET,
            session_key,
            ref_id = %ref_id,
            item_count = items.len(),
            "Cached large list response"
        );

        Some(stub)
    }

    /// Retrieve cached content by ref_id (with or without "ref:" prefix).
    pub fn recall(&self, session_key: &str, ref_id: &str) -> Option<String> {
        let bare_id = ref_id.strip_prefix("ref:").unwrap_or(ref_id);
        let inner = self.get_lock();
        inner
            .data
            .get(session_key)
            .and_then(|m| m.get(bare_id))
            .map(|e| e.content.clone())
    }

    /// Remove all cache entries for a session (e.g. on session reset).
    pub fn clear_session(&self, session_key: &str) {
        let mut inner = self.get_lock();
        inner.data.remove(session_key);
    }

    // ──────────────────────────────────────────────
    // Internal helpers
    // ──────────────────────────────────────────────

    /// Extract list items from a numbered or bulleted list.
    /// Handles: `1. item`, `- item`, `* item`, `• item`
    fn extract_list_items(content: &str) -> Vec<String> {
        let mut items = Vec::new();
        for line in content.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            // Numbered: "1. " / "1) "
            if let Some(rest) = Self::strip_numbered_prefix(trimmed) {
                if !rest.is_empty() {
                    items.push(rest.to_string());
                    continue;
                }
            }
            // Bulleted: "- " / "* " / "• "
            if let Some(rest) = trimmed
                .strip_prefix("- ")
                .or_else(|| trimmed.strip_prefix("* "))
                .or_else(|| trimmed.strip_prefix("• "))
            {
                if !rest.is_empty() {
                    items.push(rest.to_string());
                }
            }
        }
        items
    }

    fn strip_numbered_prefix(s: &str) -> Option<&str> {
        let mut idx = 0;
        for c in s.chars() {
            if c.is_ascii_digit() {
                idx += c.len_utf8();
            } else {
                break;
            }
        }
        if idx == 0 {
            return None;
        }
        let rest = &s[idx..];
        // Accept ". " or ") "
        if let Some(r) = rest.strip_prefix(". ").or_else(|| rest.strip_prefix(") ")) {
            Some(r)
        } else {
            None
        }
    }

    /// Generate a short deterministic+random ref_id from session_key + timestamp.
    fn generate_ref_id(session_key: &str) -> String {
        use std::collections::hash_map::DefaultHasher;
        use std::hash::{Hash, Hasher};

        let ts = chrono::Utc::now().timestamp_nanos_opt().unwrap_or_else(|| {
            tracing::warn!(
                target: super::LOG_TARGET,
                "[response_cache] timestamp_nanos_opt returned None (timestamp out of range), using 0 as fallback ref_id"
            );
            0
        });
        let mut hasher = DefaultHasher::new();
        session_key.hash(&mut hasher);
        ts.hash(&mut hasher);
        let h = hasher.finish();
        // 16 lowercase hex chars (full u64)
        format!("{:016x}", h)
    }
}

impl Default for ResponseCache {
    fn default() -> Self {
        Self::new()
    }
}

impl ResponseCacheOps for ResponseCache {
    fn recall_json(&self, session_key: &str, ref_id: &str) -> String {
        match self.recall(session_key, ref_id) {
            Some(content) => serde_json::json!({
                "ref_id": ref_id,
                "content": content,
                "status": "found"
            })
            .to_string(),
            None => serde_json::json!({
                "ref_id": ref_id,
                "error": "未找到对应的缓存内容，可能已过期或 ID 不正确",
                "status": "not_found"
            })
            .to_string(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answer_stubs_are_turn_scoped_and_recall_the_original_list() {
        let cache = ResponseCache::with_config(ResponseCacheConfig {
            cacheable_min_chars: 0,
            ..ResponseCacheConfig::default()
        });
        let answer = "1. 苹果\n2) 梨\n- 橙子\n* 葡萄\n• 桃子";
        let mut messages = vec![
            ChatMessage::tool_result("empty", "[]"),
            ChatMessage::assistant(answer),
            ChatMessage::tool_result("found", "fruit"),
            ChatMessage::assistant(answer),
            ChatMessage::user("下一轮"),
            ChatMessage::assistant(answer),
        ];

        ResponseCache::stub_long_answers_for_model(&cache, "session-a", &mut messages);

        assert_eq!(messages[1].content.as_str(), Some(answer));
        assert_eq!(messages[5].content.as_str(), Some(answer));
        let stub = messages[3].content.as_str().unwrap().to_string();
        let (header, preview) = stub.split_once('\n').unwrap();
        let reference = header
            .strip_prefix("[已缓存5条结果，ID: ")
            .unwrap()
            .strip_suffix(']')
            .unwrap();
        assert_eq!(
            preview,
            "1. 苹果\n2. 梨\n3. 橙子\n...（共5条，使用 session_recall 工具获取完整内容）"
        );
        assert_eq!(
            cache.recall("session-a", reference).as_deref(),
            Some(answer)
        );
        assert!(cache.recall("session-b", reference).is_none());

        ResponseCache::stub_long_answers_for_model(&cache, "session-a", &mut messages);
        assert_eq!(messages[3].content.as_str(), Some(stub.as_str()));
    }

    #[test]
    fn zero_capacity_disables_response_cache() {
        let cache = ResponseCache::with_config(ResponseCacheConfig {
            cache_max_per_session: 0,
            cacheable_min_chars: 0,
            ..ResponseCacheConfig::default()
        });
        let content = (1..=6)
            .map(|index| format!("{}. 第 {} 条缓存测试内容", index, index))
            .collect::<Vec<_>>()
            .join("\n");

        let stub = cache.maybe_cache_and_stub("ws:test", &content, true);

        assert!(stub.is_none());
        assert!(!cache.get_lock().data.contains_key("ws:test"));
    }
}
