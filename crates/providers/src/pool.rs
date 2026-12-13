use std::sync::Arc;

use blockcell_core::Config;

pub use blockcell_model_api::pool::*;

/// Host-facing constructor for a pool backed by the built-in protocols.
pub fn create_provider_pool(config: &Config) -> anyhow::Result<Arc<ProviderPool>> {
    ProviderPool::from_config_with_resolved(config, crate::factory::create_resolved_provider)
}

#[cfg(test)]
mod tests {
    use super::*;
    use blockcell_core::config::{ModelEntry, ToolCallMode};

    fn protocol_pool_config() -> Config {
        let mut config = Config::default();
        config
            .providers
            .retain(|_, provider| provider.api_type == blockcell_core::config::ApiType::Ollama);
        config.network.proxy = None;
        let valid = ModelEntry {
            model: "ollama/local-model".to_string(),
            provider: "ollama".to_string(),
            weight: 2,
            priority: 3,
            input_price: None,
            output_price: None,
            temperature: Some(0.25),
            max_tokens: Some(128),
            tool_call_mode: ToolCallMode::Native,
        };
        config.agents.defaults.model_pool = vec![
            ModelEntry {
                model: "missing/model".to_string(),
                provider: "provider-that-does-not-exist".to_string(),
                ..valid.clone()
            },
            valid,
        ];
        config
    }

    #[test]
    fn unnamed_entries_report_inferred_and_fallback_names_after_skips() {
        let mut config = protocol_pool_config();
        config.agents.defaults.model_pool[1].provider.clear();
        let mut fallback = config.agents.defaults.model_pool[1].clone();
        fallback.model = "unknown-local-model".into();
        config.agents.defaults.model_pool.push(fallback);
        let mut local = config.providers["ollama"].clone();
        local.api_base = Some("http://127.0.0.1:11434".into());
        config.providers.insert("a-local".into(), local);

        let pool = create_provider_pool(&config).unwrap();
        let statuses = pool.status_summary();
        assert_eq!(statuses.len(), 2);
        for (index, expected) in ["ollama", "a-local"].into_iter().enumerate() {
            assert_eq!(statuses[index].provider, expected);
            assert_eq!(pool.served_by(index).unwrap().provider, expected);
        }
        let (index, provider) = pool.acquire().unwrap();
        assert_eq!(pool.identity_for_provider(&provider), pool.served_by(index));
    }

    #[test]
    fn legacy_single_model_uses_factory_identity() {
        let mut config = protocol_pool_config();
        config.agents.defaults.model_pool.clear();
        config.agents.defaults.model = "ollama/local-model".into();
        config.agents.defaults.provider = None;
        let pool = create_provider_pool(&config).unwrap();
        assert_eq!(pool.served_by(0).unwrap().provider, "ollama");
    }

    #[test]
    fn host_and_injected_protocol_factory_share_types_and_behavior() {
        let config = protocol_pool_config();
        // Also check the host's function-item signature against the shared API type.
        let host_factory: fn(&Config) -> anyhow::Result<Arc<blockcell_model_api::ProviderPool>> =
            crate::create_provider_pool;
        let from_free = host_factory(&config).unwrap();
        let from_injected = blockcell_model_api::ProviderPool::from_config_with_resolved(
            &config,
            crate::factory::create_resolved_provider,
        )
        .unwrap();

        for pool in [&from_free, &from_injected] {
            let context: crate::RoutingContext = blockcell_model_api::RoutingContext::default();
            let (index, provider): (usize, Arc<dyn crate::Provider>) = pool
                .acquire_with_strategy(crate::RoutingStrategy::Manual, &context)
                .unwrap();
            let shared_provider: Arc<dyn blockcell_model_api::Provider> = Arc::clone(&provider);
            assert!(Arc::ptr_eq(&provider, &shared_provider));
            assert_eq!(
                index, 0,
                "the rejected config entry must not leave an index gap"
            );
            let identity: crate::ServedBy = pool.identity_for_provider(&shared_provider).unwrap();
            assert_eq!(
                identity,
                blockcell_model_api::ServedBy {
                    model: "ollama/local-model".to_string(),
                    provider: "ollama".to_string(),
                }
            );
            let success: crate::CallResult = blockcell_model_api::CallResult::Success;
            pool.report(index, success);
            let status: Vec<crate::PoolEntryStatus> = pool.status_summary();
            assert_eq!(status.len(), 1);
            assert_eq!(status[0].index, 0);
            assert_eq!(status[0].model, identity.model);
            assert_eq!(status[0].provider, identity.provider);
            assert_eq!(status[0].weight, 2);
            assert_eq!(status[0].priority, 3);
            assert_eq!(status[0].health, "healthy");
            assert_eq!(status[0].success_count, 1);
            assert_eq!(status[0].fail_count, 0);
        }
    }

    #[test]
    fn factories_preserve_zero_usable_error() {
        let mut config = protocol_pool_config();
        config.agents.defaults.model_pool.truncate(1);
        let from_free = crate::create_provider_pool(&config);
        let from_injected = blockcell_model_api::ProviderPool::from_config_with_resolved(
            &config,
            crate::factory::create_resolved_provider,
        );
        for result in [from_free, from_injected] {
            let error = match result {
                Ok(_) => panic!("a pool without usable providers must be rejected"),
                Err(error) => error,
            };
            assert_eq!(
                error.to_string(),
                "ProviderPool: no usable entries could be built from config. \
                 Check that providers have valid api_key values."
            );
        }
    }
}
