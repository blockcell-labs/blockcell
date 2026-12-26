mod capabilities;
mod metered;
pub mod client;
pub mod embeddings;
pub mod factory;
#[cfg(test)]
mod gemini_compat_tests;
pub mod pool;
pub mod prompt_utils;
pub mod protocols;
mod security;
mod stream_task;
mod utf8_stream;

pub use blockcell_model_api::Provider;

pub use blockcell_core::config::RoutingStrategy;
pub use embeddings::{create_embedder, OpenAICompatibleEmbedder};
pub use factory::{
    create_evolution_provider, create_main_provider, create_provider, infer_provider_from_model,
    provider_has_credentials,
};
pub use pool::{
    create_provider_pool, CallResult, PoolEntryStatus, ProviderPool, ProviderPoolEntry,
    RoutingContext, ServedBy,
};
pub use protocols::{
    anthropic::AnthropicProvider,
    ollama::OllamaProvider,
    openai::{chat::OpenAIProvider, responses::OpenAIResponsesProvider},
};

#[cfg(test)]
mod anthropic_usage_tests;
#[cfg(test)]
mod model_tokens_tests;
#[cfg(test)]
mod test_http;
