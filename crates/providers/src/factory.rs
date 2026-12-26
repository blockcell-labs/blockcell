use blockcell_core::config::{
    is_placeholder_api_key, provider_preset, ApiType, ProviderConfig, ToolCallMode,
    PROVIDER_PRESETS,
};
use blockcell_core::Config;

use crate::Provider;

mod catalog;
mod plugins;
pub use catalog::list_models;

pub(crate) fn endpoint<'a>(name: &str, config: &'a ProviderConfig) -> anyhow::Result<&'a str> {
    let base = config
        .api_base
        .as_deref()
        .map(str::trim)
        .or_else(|| {
            provider_preset(name)
                .filter(|preset| {
                    preset.api_type == config.api_type
                        || matches!(
                            (preset.api_type, config.api_type),
                            (ApiType::OpenAI, ApiType::OpenAIResponses)
                                | (ApiType::OpenAIResponses, ApiType::OpenAI)
                        )
                })
                .map(|preset| preset.api_base)
        })
        .ok_or_else(|| {
            anyhow::anyhow!("Provider '{name}' requires apiBase for the selected protocol")
        })?;
    if !reqwest::Url::parse(base).is_ok_and(|url| {
        matches!(url.scheme(), "http" | "https")
            && url.host().is_some()
            && url.query().is_none()
            && url.fragment().is_none()
    }) {
        anyhow::bail!("Provider '{name}' has an invalid apiBase");
    }
    Ok(base.trim_end_matches('/'))
}

pub fn infer_provider_from_model(model: &str) -> Option<&'static str> {
    let model = model.trim().to_ascii_lowercase();
    PROVIDER_PRESETS
        .iter()
        .flat_map(|preset| {
            preset
                .model_prefixes
                .iter()
                .map(move |prefix| (preset.name, *prefix))
        })
        .filter(|(_, prefix)| model.starts_with(prefix))
        .max_by_key(|(_, prefix)| prefix.len())
        .map(|(name, _)| name)
}

pub fn provider_has_credentials(config: &ProviderConfig) -> bool {
    if config.api_type == ApiType::Ollama || !is_placeholder_api_key(&config.api_key) {
        return true;
    }
    if !matches!(config.api_type, ApiType::OpenAI | ApiType::OpenAIResponses) {
        return false;
    }
    let Some(url) = config
        .api_base
        .as_deref()
        .and_then(|base| reqwest::Url::parse(base).ok())
    else {
        return false;
    };
    if !matches!(url.scheme(), "http" | "https") {
        return false;
    }
    let Some(host) = url.host_str() else {
        return false;
    };
    host.eq_ignore_ascii_case("localhost")
        || host
            .trim_matches(['[', ']'])
            .parse::<std::net::IpAddr>()
            .is_ok_and(|address| address.is_loopback())
}

/// 从 config 中找到第一个配置了 api_key 的 provider 名字作为 fallback
fn fallback_provider_name(config: &Config) -> Option<&str> {
    config.get_api_key().map(|(name, _)| name).or_else(|| {
        config
            .providers
            .iter()
            .filter(|(_, provider)| provider.api_type == ApiType::Ollama)
            .map(|(name, _)| name.as_str())
            .min()
    })
}

/// 统一的 provider 创建入口。
///
/// 解析优先级：
/// 1. `explicit_provider` 参数（来自 config.agents.defaults.provider 或 evolution_provider）
/// 2. model 字符串前缀推断（如 "anthropic/claude-..." → anthropic）
/// 3. config 中第一个有效 api_key 的 provider（fallback）
///
/// 对于 explicit_provider：
/// - 如果 config.providers 中找不到对应配置，返回 Err
/// - ollama 不需要 api_key，不报错
pub fn create_provider(
    config: &Config,
    model: &str,
    explicit_provider: Option<&str>,
) -> anyhow::Result<Box<dyn Provider>> {
    create_provider_with_tool_mode(config, model, explicit_provider, None, None)
}

pub fn create_provider_with_tool_mode(
    config: &Config,
    model: &str,
    explicit_provider: Option<&str>,
    tool_call_mode: Option<ToolCallMode>,
    temperature_override: Option<f32>,
) -> anyhow::Result<Box<dyn Provider>> {
    create_resolved_provider(
        config,
        model,
        explicit_provider,
        tool_call_mode,
        temperature_override,
        None,
    )
    .map(|(_, provider)| provider)
}

/// Pool callers pass their own resolved limit so duplicate entries retain their settings.
pub(crate) fn create_resolved_provider(
    config: &Config,
    model: &str,
    explicit_provider: Option<&str>,
    tool_call_mode: Option<ToolCallMode>,
    temperature_override: Option<f32>,
    max_tokens_override: Option<u32>,
) -> anyhow::Result<(String, Box<dyn Provider>)> {
    let temperature = temperature_override.unwrap_or(config.agents.defaults.temperature);
    let reasoning_effort = config.agents.defaults.reasoning_effort.as_deref();

    // 优先级1：显式指定
    // 优先级2：model 前缀推断
    // 优先级3：config fallback
    let effective_provider: &str = if let Some(ep) = explicit_provider {
        ep
    } else if let Some(inferred) = infer_provider_from_model(model) {
        inferred
    } else if let Some(fallback) = fallback_provider_name(config) {
        fallback
    } else {
        return Err(anyhow::anyhow!(
            "No LLM provider configured. Set 'provider' in config, use a recognized model prefix \
             (e.g. 'anthropic/claude-...', 'gpt-6.1-sol', 'gemini-...'), or add an API key to providers section."
        ));
    };

    // Direct/main/evolution/probe construction uses the first matching entry in
    // config order. Match the resolved provider as model names can be shared by
    // independent endpoints. Empty-provider entries use normal inference.
    let max_tokens = max_tokens_override
        .or_else(|| {
            config
                .agents
                .defaults
                .model_pool
                .iter()
                .find(|entry| {
                    entry.model == model
                        && (entry.provider == effective_provider
                            || (entry.provider.is_empty()
                                && infer_provider_from_model(model)
                                    .or_else(|| fallback_provider_name(config))
                                    == Some(effective_provider)))
                })
                .and_then(|entry| entry.max_tokens)
        })
        .unwrap_or(config.agents.defaults.max_tokens);
    if max_tokens == 0 {
        return Err(anyhow::anyhow!(
            "maxTokens must be a positive integer for model '{}' and provider '{}'",
            model,
            effective_provider
        ));
    }

    let resolved_cfg = config.providers.get(effective_provider).ok_or_else(|| {
        if explicit_provider.is_some() {
            anyhow::anyhow!("Provider '{effective_provider}' is explicitly configured but not found in providers section")
        } else {
            anyhow::anyhow!("Provider '{effective_provider}' not found in providers section")
        }
    })?;
    if !provider_has_credentials(resolved_cfg) {
        anyhow::bail!("Provider '{effective_provider}' has no API key");
    }
    let api_base = endpoint(effective_provider, resolved_cfg)?;

    // 计算代理参数：
    //   provider_proxy = providers.<name>.proxy（None=未配置，Some("")=强制直连，Some(url)=该provider专用）
    //   global_proxy   = network.proxy
    //   no_proxy       = network.no_proxy
    let provider_proxy = resolved_cfg.proxy.as_deref();
    let global_proxy = config.network.proxy.as_deref();
    let no_proxy = &config.network.no_proxy;

    let provider = plugins::create(plugins::ProviderFactoryContext {
        provider_name: effective_provider,
        resolved_cfg,
        api_base,
        model,
        max_tokens,
        temperature,
        reasoning_effort,
        provider_proxy,
        global_proxy,
        no_proxy,
        tool_call_mode,
    })?;
    let metered = crate::metered::Metered {
        inner: provider,
        agent: config.runtime_agent.as_deref().unwrap_or("default").to_owned(),
        provider: effective_provider.to_owned(),
        model: model.to_owned(),
        separate_cache: resolved_cfg.api_type == blockcell_core::config::ApiType::Anthropic,
    };
    Ok((effective_provider.to_owned(), Box::new(metered)))
}

/// 为主对话创建 provider
pub fn create_main_provider(config: &Config) -> anyhow::Result<Box<dyn Provider>> {
    let model = &config.agents.defaults.model;
    let explicit_provider = config.agents.defaults.provider.as_deref();
    create_provider_with_tool_mode(config, model, explicit_provider, None, None)
}

/// 为自进化创建独立的 provider
/// 优先级：evolutionProvider > evolution_model 前缀 > provider > model 前缀 > fallback
pub fn create_evolution_provider(config: &Config) -> anyhow::Result<Box<dyn Provider>> {
    let model = config
        .agents
        .defaults
        .evolution_model
        .as_deref()
        .unwrap_or(&config.agents.defaults.model);

    // evolution_provider 显式 > 主 provider 显式（作为 evolution fallback）
    let explicit_provider = config
        .agents
        .defaults
        .evolution_provider
        .as_deref()
        .or(config.agents.defaults.provider.as_deref());

    create_provider_with_tool_mode(config, model, explicit_provider, None, None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn protocol_controls_credentials_not_vendor_name() {
        let mut config = Config::default();
        for (name, kind, expected) in [
            ("local-model", "ollama", true),
            ("ollama", "anthropic", false),
            ("anthropic", "openai", true),
        ] {
            config.providers.insert(
                name.into(),
                serde_json::from_value(serde_json::json!({
                    "apiBase": "http://127.0.0.1:8080/v1", "apiType": kind
                }))
                .unwrap(),
            );
            assert_eq!(
                create_provider(&config, "test", Some(name)).is_ok(),
                expected,
                "{name}"
            );
        }
    }

    #[test]
    fn custom_credentials_never_use_an_unrelated_default_endpoint() {
        let mut config = Config::default();
        config.providers.insert(
            "company".into(),
            serde_json::from_value(serde_json::json!({
                "apiKey": "fixture", "apiType": "openai"
            }))
            .unwrap(),
        );
        assert!(create_provider(&config, "model", Some("company")).is_err());
    }

    #[test]
    fn unknown_protocol_is_not_an_openai_fallback() {
        assert!(
            serde_json::from_value::<blockcell_core::config::ProviderConfig>(
                serde_json::json!({"apiType":"anthropicc"})
            )
            .is_err()
        );
    }

    #[test]
    fn test_infer_provider_from_model() {
        assert_eq!(
            infer_provider_from_model("anthropic/claude-opus-5-5"),
            Some("anthropic")
        );
        assert_eq!(
            infer_provider_from_model("claude-fable-5-1"),
            Some("anthropic")
        );
        assert_eq!(
            infer_provider_from_model("gemini-3.8-flash"),
            Some("gemini")
        );
        assert_eq!(
            infer_provider_from_model("gemini/gemini-4-argon"),
            Some("gemini")
        );
        assert_eq!(infer_provider_from_model("ollama/qwen3.8"), Some("ollama"));
        assert_eq!(infer_provider_from_model("kimi-k3.1-pro"), Some("kimi"));
        assert_eq!(infer_provider_from_model("gpt-6.1-sol"), Some("openai"));
        assert_eq!(infer_provider_from_model("gpt-6-astra"), Some("openai"));
        assert_eq!(infer_provider_from_model("grok-4.7"), Some("xai"));
        assert_eq!(
            infer_provider_from_model("mistral-medium-2604"),
            Some("mistral")
        );
        assert_eq!(infer_provider_from_model("glm-5.3"), Some("zhipu"));
        assert_eq!(infer_provider_from_model("qwen3.8-max"), Some("qwen"));
        assert_eq!(
            infer_provider_from_model("MiniMax-M3.1-Flash"),
            Some("minimax")
        );
        assert_eq!(
            infer_provider_from_model("deepseek-ai/DeepSeek-V4.1-Flash"),
            Some("siliconflow")
        );
        assert_eq!(
            infer_provider_from_model("moonshotai/Kimi-K2.7-Code"),
            Some("siliconflow")
        );
        assert_eq!(
            infer_provider_from_model("deepseek-flash"),
            Some("deepseek")
        );
        assert_eq!(infer_provider_from_model("some-unknown-model"), None);
    }

    #[test]
    fn endpoints_are_derived_from_matching_presets_only() {
        for preset in PROVIDER_PRESETS {
            let config = ProviderConfig {
                api_type: preset.api_type,
                ..Default::default()
            };
            assert_eq!(
                endpoint(preset.name, &config).unwrap(),
                preset.api_base.trim_end_matches('/')
            );
        }
        assert!(endpoint("anthropic", &ProviderConfig::default()).is_err());
    }

    #[test]
    fn test_create_provider_explicit_wins() {
        let mut config = Config::default();
        // 配置 openai provider
        config.providers.get_mut("openai").unwrap().api_key = "sk-test".to_string();
        // model 是 anthropic 前缀，但显式指定 openai
        let result = create_provider(&config, "anthropic/claude-sonnet-5-5", Some("openai"));
        assert!(result.is_ok(), "显式 provider 应该覆盖 model 前缀");
    }

    #[test]
    fn test_create_provider_model_prefix() {
        let mut config = Config::default();
        config.providers.get_mut("anthropic").unwrap().api_key = "sk-ant-test".to_string();
        let result = create_provider(&config, "claude-opus-5-5", None);
        assert!(result.is_ok(), "model 前缀应该推断 anthropic");
    }

    #[test]
    fn test_create_provider_ollama_no_key_needed() {
        let config = Config::default();
        // ollama 不需要 api_key
        let result = create_provider(&config, "qwen3.8", Some("ollama"));
        assert!(result.is_ok(), "ollama 不需要 api_key");
    }

    #[test]
    fn test_create_provider_no_config_fails() {
        let mut config = Config::default();
        // 清空所有 api_key，并移除 ollama（ollama 不需要 api_key 会被作为 fallback）
        for p in config.providers.values_mut() {
            p.api_key = String::new();
        }
        config.providers.remove("ollama");
        let result = create_provider(&config, "some-unknown-model", None);
        assert!(result.is_err(), "没有任何配置时应报错");
    }

    #[test]
    fn missing_explicit_evolution_provider_identifies_configuration_error() {
        let mut config = Config::default();
        config.agents.defaults.evolution_provider = Some("missing-evolution".into());
        let error = create_evolution_provider(&config).err().unwrap();
        assert!(error
            .to_string()
            .contains("Provider 'missing-evolution' is explicitly configured but not found"));
    }

    #[test]
    fn test_create_provider_explicit_missing_fails() {
        let config = Config::default(); // anthropic key 为空
        let result = create_provider(&config, "gpt-6.1-sol", Some("anthropic"));
        assert!(result.is_err(), "显式指定但无 api_key 时应报错");
    }
}
