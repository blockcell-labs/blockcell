use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{anyhow, Context};
use blockcell_core::{Config, Error, Result};
use blockcell_storage::vector::Embedder;
use reqwest::blocking::Client;
use serde::Deserialize;
use serde_json::json;

use crate::client::build_blocking_http_client;
use crate::security::{
    consume_blocking_error_body, http_status_error, read_blocking_response_limited, request_error,
    MAX_PROVIDER_RESPONSE_BYTES,
};
use blockcell_core::config::ApiType;

pub struct OpenAICompatibleEmbedder {
    agent: String,
    provider: String,
    client: Client,
    api_key: String,
    api_base: String,
    model: String,
    dimensions: AtomicUsize,
}

impl OpenAICompatibleEmbedder {
    #[allow(clippy::too_many_arguments)]
    pub fn new_with_proxy(
        api_key: &str,
        api_base: Option<&str>,
        model: &str,
        provider_proxy: Option<&str>,
        global_proxy: Option<&str>,
        no_proxy: &[String],
    ) -> Result<Self> {
        let resolved_base = api_base
            .unwrap_or(blockcell_core::config::OPENAI_API_BASE)
            .trim_end_matches('/')
            .to_string();
        let client = build_blocking_http_client(
            provider_proxy,
            global_proxy,
            no_proxy,
            &resolved_base,
            Duration::from_secs(120),
        )?;

        Ok(Self {
            agent: "default".into(),
            provider: "openai".into(),
            client,
            api_key: api_key.to_string(),
            api_base: resolved_base,
            model: model.to_string(),
            dimensions: AtomicUsize::new(0),
        })
    }

    fn embed(&self, text: &str) -> Result<Vec<f32>> {
        let response = self
            .client
            .post(format!("{}/embeddings", self.api_base))
            .bearer_auth(&self.api_key)
            .json(&json!({
                "model": self.model,
                "input": text,
            }))
            .send()
            .map_err(|error| request_error("Embedding request failed", error))?;

        let status = response.status();
        if !status.is_success() {
            let body_len = consume_blocking_error_body(response);
            return Err(http_status_error("Embedding", status, body_len));
        }
        let body = read_blocking_response_limited(response, MAX_PROVIDER_RESPONSE_BYTES)?;

        let payload: EmbeddingResponse = serde_json::from_slice(&body)
            .map_err(|error| Error::Provider(format!("Embedding decode failed: {}", error)))?;
        let mut record = blockcell_core::token_usage::Record::begin(&self.agent, &self.provider, &self.model);
        record.source = "embedding";
        record.finish(&payload.usage, false);
        let vector = payload
            .data
            .into_iter()
            .next()
            .map(|item| item.embedding)
            .ok_or_else(|| Error::Provider("Embedding response returned no vectors".to_string()))?;
        self.dimensions.store(vector.len(), Ordering::SeqCst);
        Ok(vector)
    }
}

impl Embedder for OpenAICompatibleEmbedder {
    fn model_id(&self) -> &str {
        &self.model
    }

    fn dimensions(&self) -> usize {
        self.dimensions.load(Ordering::SeqCst)
    }

    fn embed_query(&self, text: &str) -> Result<Vec<f32>> {
        self.embed(text)
    }

    fn embed_document(&self, text: &str) -> Result<Vec<f32>> {
        self.embed(text)
    }
}

pub fn create_embedder(config: &Config) -> anyhow::Result<Option<Arc<dyn Embedder>>> {
    let vector_cfg = &config.memory.vector;
    if !vector_cfg.enabled {
        return Ok(None);
    }

    let provider_name = vector_cfg.provider.trim();
    let model = vector_cfg.model.trim();
    if provider_name.is_empty() || model.is_empty() {
        return Err(anyhow!(
            "memory.vector is enabled but provider/model are not fully configured"
        ));
    }

    let provider_cfg = config
        .providers
        .get(provider_name)
        .with_context(|| format!("Provider '{}' not found for memory.vector", provider_name))?;

    if matches!(provider_cfg.api_type, ApiType::Anthropic | ApiType::Ollama) {
        return Err(anyhow!(
            "memory.vector provider '{}' is not OpenAI-compatible",
            provider_name
        ));
    }

    if blockcell_core::config::is_placeholder_api_key(&provider_cfg.api_key) {
        return Err(anyhow!(
            "Provider '{}' has no API key for memory.vector embeddings",
            provider_name
        ));
    }

    let api_base = crate::factory::endpoint(provider_name, provider_cfg)?;
    let mut embedder = OpenAICompatibleEmbedder::new_with_proxy(
        &provider_cfg.api_key,
        Some(api_base),
        model,
        provider_cfg.proxy.as_deref(),
        config.network.proxy.as_deref(),
        &config.network.no_proxy,
    )
    .with_context(|| format!("Failed to create embedder for provider '{}'", provider_name))?;

    embedder.agent = config.runtime_agent.as_deref().unwrap_or("default").to_owned();
    embedder.provider = provider_name.to_owned();
    Ok(Some(Arc::new(embedder)))
}

#[derive(Debug, Deserialize)]
struct EmbeddingResponse {
    #[serde(default)]
    usage: serde_json::Value,
    data: Vec<EmbeddingData>,
}

#[derive(Debug, Deserialize)]
struct EmbeddingData {
    embedding: Vec<f32>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_create_embedder_returns_none_when_disabled() {
        let config = Config::default();
        assert!(create_embedder(&config).unwrap().is_none());
    }

    #[test]
    fn embeddings_require_openai_protocol_and_a_resolved_endpoint() {
        let mut config = Config::default();
        config.memory.vector.enabled = true;
        config.memory.vector.provider = "custom".into();
        config.memory.vector.model = "embedding".into();
        for api_type in [
            ApiType::Anthropic,
            ApiType::Ollama,
            ApiType::OpenAI,
            ApiType::OpenAIResponses,
        ] {
            config.providers.insert(
                "custom".into(),
                blockcell_core::config::ProviderConfig {
                    api_type,
                    api_key: "fixture".into(),
                    ..Default::default()
                },
            );
            assert!(create_embedder(&config).is_err());
            config.providers.get_mut("custom").unwrap().api_base =
                Some("http://localhost:8000/v1".into());
            assert_eq!(
                create_embedder(&config).is_ok(),
                matches!(api_type, ApiType::OpenAI | ApiType::OpenAIResponses)
            );
        }
    }

    #[test]
    fn test_create_embedder_validates_provider_configuration() {
        let mut config = Config::default();
        config.memory.vector.enabled = true;
        config.memory.vector.provider = "openai".to_string();
        config.memory.vector.model = "text-embedding-3-small".to_string();
        config.providers.get_mut("openai").unwrap().api_key = "sk-test".to_string();

        let embedder = create_embedder(&config).unwrap();
        assert!(embedder.is_some());
        assert_eq!(embedder.unwrap().model_id(), "text-embedding-3-small");
    }
}
