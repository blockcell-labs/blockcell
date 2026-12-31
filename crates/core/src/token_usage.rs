use serde_json::Value;
use std::sync::OnceLock;

#[derive(Debug, Default)]
pub struct Tokens {
    pub input: Option<u64>,
    pub output: Option<u64>,
    pub cache_read: Option<u64>,
    pub cache_write: Option<u64>,
    pub total: Option<u64>,
}

impl Tokens {
    pub fn parse(usage: &Value, separate_cache: bool) -> Self {
        let read = |keys: &[&str]| {
            keys.iter().find_map(|key| {
                let value = usage.pointer(key)?;
                value
                    .as_u64()
                    .or_else(|| value.as_str()?.trim().parse().ok())
                    .filter(|number| *number <= i64::MAX as u64)
            })
        };
        let mut input = read(&[
            "/input_tokens",
            "/prompt_tokens",
            "/inputTokens",
            "/promptTokens",
            "/promptTokenCount",
        ]);
        let output = read(&[
            "/output_tokens",
            "/completion_tokens",
            "/outputTokens",
            "/completionTokens",
            "/candidatesTokenCount",
        ]);
        let cache_read = read(&[
            "/cache_read_input_tokens",
            "/prompt_tokens_details/cached_tokens",
            "/input_tokens_details/cached_tokens",
            "/prompt_cache_hit_tokens",
            "/cachedContentTokenCount",
        ]);
        let cache_write = read(&["/cache_creation_input_tokens"]);
        if separate_cache {
            input = input
                .and_then(|count| count.checked_add(cache_read.unwrap_or_default()))
                .and_then(|count| count.checked_add(cache_write.unwrap_or_default()));
        }
        let total = read(&["/total_tokens", "/totalTokens", "/totalTokenCount"])
            .or_else(|| input?.checked_add(output?));
        Self {
            input,
            output,
            cache_read,
            cache_write,
            total,
        }
    }
}

pub struct Record {
    pub agent: String,
    pub model: String,
    pub provider: String,
    pub source: &'static str,
    pub turn: String,
    pub session: Option<String>,
    pub at: i64,
    pub tokens: Tokens,
}

pub fn web_session(key: &str) -> Option<String> {
    key.starts_with("ws:")
        .then(|| crate::session_id_from_file_stem(&crate::session_file_stem(key)))
}

tokio::task_local! { static TURN: (&'static str, String, Option<String>); }

pub async fn scope<T>(
    source: &'static str,
    session: Option<String>,
    future: impl std::future::Future<Output = T>,
) -> T {
    TURN.scope((source, uuid::Uuid::new_v4().to_string(), session), future)
        .await
}

type Sink = Box<dyn Fn(Record) + Send + Sync>;
static SINK: OnceLock<Sink> = OnceLock::new();

pub fn install(sink: impl Fn(Record) + Send + Sync + 'static) {
    let _ = SINK.set(Box::new(sink));
}

impl Record {
    pub fn begin(agent: &str, provider: &str, model: &str) -> Self {
        let (source, turn, session) = TURN
            .try_with(Clone::clone)
            .unwrap_or_else(|_| ("background", uuid::Uuid::new_v4().to_string(), None));
        Self {
            agent: agent.to_owned(),
            provider: provider.to_owned(),
            model: model.to_owned(),
            source,
            turn,
            session,
            at: 0,
            tokens: Tokens::default(),
        }
    }

    pub fn finish(mut self, usage: &Value, separate_cache: bool) {
        if let Some(sink) = SINK.get() {
            self.at = chrono::Utc::now().timestamp_millis();
            self.tokens = Tokens::parse(usage, separate_cache);
            sink(self);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn caches_are_included_once() {
        let open = Tokens::parse(
            &json!({"prompt_tokens":100,"completion_tokens":20,"prompt_tokens_details":{"cached_tokens":40}}),
            false,
        );
        assert_eq!((open.total, open.cache_read), (Some(120), Some(40)));
        let anthropic = Tokens::parse(
            &json!({"prompt_tokens":50,"completion_tokens":20,"cache_read_input_tokens":40,"cache_creation_input_tokens":10}),
            true,
        );
        assert_eq!((anthropic.input, anthropic.total), (Some(100), Some(120)));
    }

    #[test]
    fn missing_is_not_zero() {
        assert_eq!(
            Tokens::parse(&json!({"input_tokens":null}), false).total,
            None
        );
        assert_eq!(
            Tokens::parse(&json!({"total_tokens":0}), false).total,
            Some(0)
        );
        assert_eq!(
            Tokens::parse(
                &json!({"input_tokens":"12","output_tokens":4,"total_tokens":18}),
                false
            )
            .total,
            Some(18)
        );
    }
}
