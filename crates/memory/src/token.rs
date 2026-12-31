//! Token estimation utilities for context management.
//!
//! Provides accurate token counting for chat messages using tiktoken-rs.
//! Falls back to conservative estimation if tiktoken fails to initialize.
//!
//! Supported models:
//! - GPT-3.5-turbo, GPT-4 (cl100k_base encoding)
//! - DeepSeek, Claude, and other OpenAI-compatible models

use blockcell_core::types::ChatMessage;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::sync::Arc;
use std::sync::LazyLock;
use std::sync::Mutex;
#[cfg(not(feature = "compact-tokenizer"))]
use tiktoken_rs::cl100k_base;

#[cfg(feature = "compact-tokenizer")]
fn cl100k_base() -> anyhow::Result<tiktoken_rs::CoreBPE> {
    use anyhow::Context;
    use flate2::read::ZlibDecoder;
    use std::io::Read;
    use tiktoken_rs::{ENDOFPROMPT, ENDOFTEXT, FIM_MIDDLE, FIM_PREFIX, FIM_SUFFIX};

    let compressed = include_bytes!(concat!(env!("OUT_DIR"), "/cl100k.zlib"));
    let mut bytes = Vec::new();
    ZlibDecoder::new(&compressed[..]).read_to_end(&mut bytes)?;
    let mut remaining = bytes.as_slice();
    let mut encoder = HashMap::with_capacity_and_hasher(100_256, Default::default());
    for rank in 0..100_256 {
        let (&length, data) = remaining.split_first().context("Truncated cl100k rank")?;
        let (token, rest) = data
            .split_at_checked(length as usize)
            .context("Truncated cl100k token")?;
        encoder.insert(token.to_vec(), rank);
        remaining = rest;
    }
    anyhow::ensure!(
        remaining.is_empty() && encoder.len() == 100_256,
        "Invalid cl100k vocabulary"
    );
    let special = [
        (ENDOFTEXT, 100257),
        (FIM_PREFIX, 100258),
        (FIM_MIDDLE, 100259),
        (FIM_SUFFIX, 100260),
        (ENDOFPROMPT, 100276),
    ];
    tiktoken_rs::CoreBPE::new(
        encoder,
        special
            .into_iter()
            .map(|(name, rank)| (name.to_owned(), rank))
            .collect(),
        r"(?i:'s|'t|'re|'ve|'m|'ll|'d)|[^\r\n\p{L}\p{N}]?\p{L}+|\p{N}{1,3}| ?[^\s\p{L}\p{N}]+[\r\n]*|\s*[\r\n]+|\s+(?!\S)|\s+",
    )
}

/// Global tiktoken encoder using cl100k_base (GPT-3.5-turbo, GPT-4).
///
/// This is initialized once and reused across all token counting operations.
/// If initialization fails (e.g., network issues downloading vocabulary),
/// we fall back to conservative estimation.
static TIKTOKEN_ENCODER: LazyLock<Option<Arc<tiktoken_rs::CoreBPE>>> = LazyLock::new(|| {
    match cl100k_base() {
        Ok(encoder) => {
            tracing::debug!("[token] tiktoken encoder initialized successfully");
            Some(Arc::new(encoder))
        }
        Err(e) => {
            tracing::warn!(
                error = %e,
                "[token] Failed to initialize tiktoken encoder, falling back to conservative estimation"
            );
            None
        }
    }
});

/// Count tokens using tiktoken if available, otherwise fall back to conservative estimation.
///
/// This is the primary token counting function for text content.
pub fn estimate_tokens(text: &str) -> usize {
    if text.is_empty() {
        return 0;
    }

    // Try tiktoken first
    if let Some(encoder) = TIKTOKEN_ENCODER.as_ref() {
        return encoder.encode_with_special_tokens(text).len();
    }

    // Fallback: conservative estimation
    estimate_tokens_fallback(text)
}

/// Conservative token estimation fallback.
///
/// Used when tiktoken is not available. This is intentionally conservative
/// (over-estimates) to avoid context overflow.
///
/// - Chinese characters ≈ 1 token each
/// - English words ≈ 1.3 tokens each
fn estimate_tokens_fallback(text: &str) -> usize {
    let mut tokens: usize = 0;
    let mut ascii_word_chars: usize = 0;

    for ch in text.chars() {
        if ch.is_ascii() {
            if ch.is_ascii_whitespace() || ch.is_ascii_punctuation() {
                if ascii_word_chars > 0 {
                    // ~1.3 tokens per English word, round up
                    tokens += 1 + ascii_word_chars / blockcell_core::CHARS_PER_TOKEN;
                    ascii_word_chars = 0;
                }
                // whitespace/punctuation: ~0.25 tokens each, batch them
                tokens += 1;
            } else {
                ascii_word_chars += 1;
            }
        } else {
            // Flush pending ASCII word
            if ascii_word_chars > 0 {
                tokens += 1 + ascii_word_chars / blockcell_core::CHARS_PER_TOKEN;
                ascii_word_chars = 0;
            }
            // CJK and other multi-byte: ~1 token per character
            tokens += 1;
        }
    }

    // Flush trailing ASCII word
    if ascii_word_chars > 0 {
        tokens += 1 + ascii_word_chars / blockcell_core::CHARS_PER_TOKEN;
    }

    // Add per-message overhead (role markers, formatting)
    tokens + 4
}

/// Estimate tokens for reasoning content in a ChatMessage.
pub fn estimate_thinking_tokens(msg: &ChatMessage) -> usize {
    msg.reasoning_content
        .as_ref()
        .map(|r| estimate_tokens(r))
        .unwrap_or(0)
}

/// Process-wide, bounded memoization cache for per-message token counts.
///
/// Keyed by a 64-bit fingerprint of the message's token-relevant fields
/// (role + content + reasoning + tool calls). Chat messages are effectively
/// immutable once created, so a content fingerprint stays correct even if a
/// message is later mutated in place — a changed message simply produces a new
/// fingerprint and is recomputed. This turns the repeated full-history tiktoken
/// re-encoding done on every agent loop iteration into cheap fingerprint hashing
/// plus a single encode per distinct message.
static TOKEN_MEMO: LazyLock<Mutex<HashMap<u64, usize>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// Upper bound on cached entries. When exceeded the cache is cleared wholesale,
/// keeping memory bounded for long-running processes (e.g. the gateway).
const TOKEN_MEMO_CAP: usize = 16_384;

/// Compute a cheap fingerprint of the token-relevant fields of a message.
fn message_fingerprint(msg: &ChatMessage) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    msg.role.hash(&mut hasher);
    match &msg.content {
        serde_json::Value::String(s) => {
            0u8.hash(&mut hasher);
            s.hash(&mut hasher);
        }
        other => {
            1u8.hash(&mut hasher);
            other.to_string().hash(&mut hasher);
        }
    }
    if let Some(reasoning) = msg.reasoning_content.as_ref() {
        reasoning.hash(&mut hasher);
    }
    if let Some(calls) = msg.tool_calls.as_ref() {
        for call in calls {
            call.name.hash(&mut hasher);
            call.arguments.to_string().hash(&mut hasher);
        }
    }
    hasher.finish()
}

/// Uncached per-message token estimation (content + tool_calls + thinking overhead).
fn estimate_message_tokens_uncached(msg: &ChatMessage) -> usize {
    let content_tokens = match &msg.content {
        serde_json::Value::String(s) => estimate_tokens(s),
        serde_json::Value::Array(parts) => {
            parts
                .iter()
                .map(|p| {
                    if let Some(text) = p.get("text").and_then(|t| t.as_str()) {
                        estimate_tokens(text)
                    } else if p.get("image_url").is_some() {
                        // Base64 images: ~85 tokens for low-detail, ~765 for high-detail
                        // Use conservative estimate
                        200
                    } else {
                        10
                    }
                })
                .sum()
        }
        _ => 0,
    };

    let tool_call_tokens = msg.tool_calls.as_ref().map_or(0, |calls| {
        calls
            .iter()
            .map(|tc| estimate_tokens(&tc.name) + estimate_tokens(&tc.arguments.to_string()) + 10)
            .sum()
    });

    let thinking_tokens = estimate_thinking_tokens(msg);

    content_tokens + tool_call_tokens + thinking_tokens + 4 // role overhead
}

/// Estimate the total token count for a slice of chat messages.
///
/// Acquires the memoization cache once for the whole slice (rather than once per
/// message) so the common all-cached path costs a single lock plus per-message
/// fingerprint hashing — avoiding the previous O(N) tiktoken re-encode on every
/// agent loop iteration.
pub fn estimate_messages_tokens(messages: &[ChatMessage]) -> usize {
    let mut total = 0;
    count_messages(messages, |_, tokens| total += tokens);
    total
}

fn count_messages(messages: &[ChatMessage], mut add: impl FnMut(&str, usize)) {
    let mut cache = TOKEN_MEMO
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if cache.len() >= TOKEN_MEMO_CAP {
        cache.clear();
    }
    for msg in messages {
        let fingerprint = message_fingerprint(msg);
        let tokens = match cache.get(&fingerprint) {
            Some(&tokens) => tokens,
            None => {
                let tokens = estimate_message_tokens_uncached(msg);
                cache.insert(fingerprint, tokens);
                tokens
            }
        };
        add(&msg.role, tokens);
    }
}

pub fn estimate_request_context(
    messages: &[ChatMessage],
    schemas: &str,
) -> blockcell_runtime_api::session_event::RequestContextTokens {
    let mut context = blockcell_runtime_api::session_event::RequestContextTokens::default();
    count_messages(messages, |role, tokens| {
        let part = match role {
            "system" | "developer" => &mut context.system,
            "user" => &mut context.user,
            "tool" | "function" => &mut context.tool_results,
            _ => &mut context.assistant,
        };
        *part += tokens;
    });
    if !schemas.is_empty() && schemas != "[]" {
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        ("tool_schemas", schemas).hash(&mut hasher);
        let mut cache = TOKEN_MEMO.lock().unwrap_or_else(|error| error.into_inner());
        context.tools = *cache
            .entry(hasher.finish())
            .or_insert_with(|| estimate_tokens(schemas));
    }
    context
}

/// Check if tiktoken encoder is available.
///
/// Returns true if the tiktoken encoder was successfully initialized.
#[allow(dead_code)]
pub fn is_tiktoken_available() -> bool {
    TIKTOKEN_ENCODER.is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(feature = "compact-tokenizer")]
    #[test]
    fn compact_tokenizer_matches_cl100k() {
        let expected = tiktoken_rs::cl100k_base().unwrap();
        let actual = TIKTOKEN_ENCODER.as_ref().unwrap();
        let ranks: Vec<_> = (0..100_256)
            .chain([100257, 100258, 100259, 100260, 100276])
            .collect();
        assert!(actual
            ._decode_native_and_split(ranks.clone())
            .eq(expected._decode_native_and_split(ranks)));
        for text in [
            "你好，BlockCell!\r\n\t🧑‍💻 2026年12月31日",
            "  fn parse(s: &str) -> bool { s == \"it's 1234567\" }  \n\n",
            "I'M we'll they'd you're DON'T she's I've  \t",
            "<|endoftext|><|fim_prefix|>a<|fim_middle|>b<|fim_suffix|><|endofprompt|>",
        ] {
            assert_eq!(
                actual.encode_with_special_tokens(text),
                expected.encode_with_special_tokens(text)
            );
        }
    }

    #[test]
    fn test_estimate_tokens_ascii() {
        let tokens = estimate_tokens("hello world");
        // "hello world" should be 2-3 tokens with tiktoken
        assert!(tokens > 0 && tokens < 10, "Got {} tokens", tokens);
    }

    #[test]
    fn test_estimate_tokens_cjk() {
        let tokens = estimate_tokens("你好世界");
        // "你好世界" should be 4 tokens with tiktoken (each char is a token)
        assert!((4..=10).contains(&tokens), "Got {} tokens", tokens);
    }

    #[test]
    fn test_estimate_tokens_mixed() {
        let tokens = estimate_tokens("hello 你好 world 世界");
        assert!(tokens > 5 && tokens < 20, "Got {} tokens", tokens);
    }

    #[test]
    fn test_estimate_message_tokens_simple() {
        let msg = ChatMessage::user("测试消息");
        let tokens = estimate_messages_tokens(std::slice::from_ref(&msg));
        assert!(tokens > 0);
    }

    #[test]
    fn test_memoized_matches_uncached() {
        // Cached batch estimate must equal the sum of uncached per-message estimates.
        let messages = vec![
            ChatMessage::user("hello 你好 world"),
            ChatMessage::assistant("a longer assistant reply with some content"),
            ChatMessage::tool_result("call_1", "{\"result\": [1, 2, 3]}"),
        ];
        let uncached: usize = messages.iter().map(estimate_message_tokens_uncached).sum();
        let cached = estimate_messages_tokens(&messages);
        // Run twice to exercise the cache-hit path.
        let cached_again = estimate_messages_tokens(&messages);
        assert_eq!(cached, uncached);
        assert_eq!(cached_again, uncached);
    }

    #[test]
    fn test_estimate_messages_tokens_multiple() {
        let messages = vec![ChatMessage::user("hello"), ChatMessage::assistant("world")];
        let tokens = estimate_messages_tokens(&messages);
        assert!(tokens > 0);
    }

    #[test]
    fn test_fallback_estimation() {
        // Test that fallback works
        let tokens = estimate_tokens_fallback("hello world");
        assert!(tokens > 0);

        let tokens = estimate_tokens_fallback("你好世界");
        assert!(tokens > 0);
    }

    #[test]
    fn test_tiktoken_accuracy() {
        // If tiktoken is available, test accuracy
        if let Some(encoder) = TIKTOKEN_ENCODER.as_ref() {
            // Test some known cases
            let text = "The quick brown fox jumps over the lazy dog.";
            let tokens = encoder.encode_with_special_tokens(text);
            println!("'{}' -> {} tokens", text, tokens.len());

            let text_cn = "人工智能正在改变世界";
            let tokens_cn = encoder.encode_with_special_tokens(text_cn);
            println!("'{}' -> {} tokens", text_cn, tokens_cn.len());
        }
    }
}
