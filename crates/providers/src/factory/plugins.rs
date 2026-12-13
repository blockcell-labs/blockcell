use blockcell_core::config::{
    provider_preset, ApiType, ProviderConfig, ReasoningStyle, ToolCallMode,
};

use crate::{AnthropicProvider, OllamaProvider, OpenAIProvider, OpenAIResponsesProvider, Provider};

pub(super) struct ProviderFactoryContext<'a> {
    pub(super) provider_name: &'a str,
    pub(super) resolved_cfg: &'a ProviderConfig,
    pub(super) api_base: &'a str,
    pub(super) model: &'a str,
    pub(super) max_tokens: u32,
    pub(super) temperature: f32,
    pub(super) reasoning_effort: Option<&'a str>,
    pub(super) provider_proxy: Option<&'a str>,
    pub(super) global_proxy: Option<&'a str>,
    pub(super) no_proxy: &'a [String],
    pub(super) tool_call_mode: Option<ToolCallMode>,
}

pub(super) fn create(context: ProviderFactoryContext<'_>) -> anyhow::Result<Box<dyn Provider>> {
    tracing::debug!(protocol = ?context.resolved_cfg.api_type, "Constructing provider adapter");
    match context.resolved_cfg.api_type {
        ApiType::OpenAI => openai(&context),
        ApiType::OpenAIResponses => responses(&context),
        ApiType::Anthropic => anthropic(&context),
        ApiType::Ollama => ollama(&context),
    }
}

fn anthropic(context: &ProviderFactoryContext<'_>) -> anyhow::Result<Box<dyn Provider>> {
    Ok(Box::new(AnthropicProvider::new_with_proxy(
        &context.resolved_cfg.api_key,
        Some(context.api_base),
        context.model,
        context.max_tokens,
        context.temperature,
        context.provider_proxy,
        context.global_proxy,
        context.no_proxy,
    )?))
}

fn ollama(context: &ProviderFactoryContext<'_>) -> anyhow::Result<Box<dyn Provider>> {
    Ok(Box::new(OllamaProvider::new_with_proxy(
        Some(context.api_base),
        context.model,
        context.max_tokens,
        context.temperature,
        context.provider_proxy,
        context.global_proxy,
        context.no_proxy,
    )?))
}

fn responses(context: &ProviderFactoryContext<'_>) -> anyhow::Result<Box<dyn Provider>> {
    Ok(Box::new(OpenAIResponsesProvider::new_with_proxy(
        &context.resolved_cfg.api_key,
        Some(context.api_base),
        context.model,
        context.max_tokens,
        context.temperature,
        context.provider_proxy,
        context.global_proxy,
        context.no_proxy,
        context.tool_call_mode.unwrap_or(ToolCallMode::Native),
    )?))
}

fn openai(context: &ProviderFactoryContext<'_>) -> anyhow::Result<Box<dyn Provider>> {
    let preset = provider_preset(context.provider_name);
    let model = preset.map_or(context.model, |preset| preset.wire_model(context.model));
    Ok(Box::new(OpenAIProvider::new_with_proxy(
        &context.resolved_cfg.api_key,
        Some(context.api_base),
        model,
        context.max_tokens,
        context.temperature,
        context.provider_proxy,
        context.global_proxy,
        context.no_proxy,
        context.tool_call_mode.unwrap_or(ToolCallMode::Native),
        context
            .resolved_cfg
            .reasoning_style
            .or_else(|| preset.map(|preset| preset.reasoning_style))
            .unwrap_or(ReasoningStyle::Disabled),
        context.reasoning_effort,
    )?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use blockcell_core::{types::ChatMessage, Config};
    use serde_json::json;

    fn response(adapter: &str) -> String {
        match adapter {
            "provider.anthropic" => json!({
                "id": "fixture", "content": [{"type": "text", "text": "ok"}],
                "stop_reason": "end_turn"
            }),
            "provider.ollama" => json!({
                "message": {"role": "assistant", "content": "ok"}, "done": true
            }),
            "provider.openai_responses" => json!({
                "output": [{"type": "message", "content": [{"type": "output_text", "text": "ok"}]}],
                "status": "completed"
            }),
            _ => json!({
                "choices": [{"message": {"role": "assistant", "content": "ok"}, "finish_reason": "stop"}]
            }),
        }.to_string()
    }

    #[tokio::test]
    async fn adapter_factories_preserve_wire_limits_temperature_and_reasoning_context() {
        for (name, api_type, adapter, limit_path, temperature_path) in [
            (
                "anthropic",
                "openai_responses",
                "provider.openai_responses",
                "/max_output_tokens",
                "/temperature",
            ),
            (
                "ollama",
                "anthropic",
                "provider.anthropic",
                "/max_tokens",
                "/temperature",
            ),
            (
                "gemini",
                "openai",
                "provider.openai",
                "/max_tokens",
                "/temperature",
            ),
            (
                "custom",
                "anthropic",
                "provider.anthropic",
                "/max_tokens",
                "/temperature",
            ),
            (
                "custom",
                "ollama",
                "provider.ollama",
                "/options/num_predict",
                "/options/temperature",
            ),
            (
                "custom",
                "openai_responses",
                "provider.openai_responses",
                "/max_output_tokens",
                "/temperature",
            ),
            (
                "deepseek",
                "openai",
                "provider.openai",
                "/max_tokens",
                "/temperature",
            ),
        ] {
            let (url, capture) = crate::test_http::serve_request(response(adapter)).await;
            let mut config = Config::default();
            config.providers.insert(
                name.into(),
                serde_json::from_value(json!({
                    "apiKey": "fixture-key", "apiBase": url, "apiType": api_type, "proxy": ""
                }))
                .unwrap(),
            );
            config.agents.defaults.max_tokens = 9999;
            config.agents.defaults.temperature = 0.9;
            config.agents.defaults.reasoning_effort = Some("max".into());
            config.agents.defaults.model_pool = serde_json::from_value(json!([
                {"model": "factory-fixture", "provider": name, "maxTokens": 7777}
            ]))
            .unwrap();
            let (resolved_name, provider) = super::super::create_resolved_provider(
                &config,
                "factory-fixture",
                Some(name),
                Some(ToolCallMode::None),
                Some(0.25),
                Some(1234),
            )
            .unwrap();
            assert_eq!(resolved_name, name);
            let tools = [json!({"type": "function", "function": {
                "name": "fixture_tool", "description": "fixture",
                "parameters": {"type": "object", "properties": {}}
            }})];
            let result = tokio::time::timeout(
                std::time::Duration::from_secs(5),
                provider.chat(&[ChatMessage::user("hello")], &tools),
            )
            .await
            .unwrap()
            .unwrap();
            assert_eq!(result.content.as_deref(), Some("ok"), "{name}/{api_type}");
            let (headers, request) = capture.await.unwrap();
            let path = match adapter {
                "provider.openai" => "/chat/completions",
                "provider.openai_responses" => "/responses",
                "provider.anthropic" => "/v1/messages",
                "provider.ollama" => "/api/chat",
                _ => unreachable!(),
            };
            assert!(headers.starts_with(&format!("POST {path} ")), "{headers}");
            assert_eq!(request.pointer(limit_path), Some(&json!(1234)), "{request}");
            assert_eq!(
                request.pointer(temperature_path),
                Some(&json!(0.25)),
                "{request}"
            );
            if matches!(adapter, "provider.openai" | "provider.openai_responses") {
                assert!(request.get("tools").is_none(), "{request}");
            }
            if name == "deepseek" {
                assert_eq!(request["reasoning_effort"], "max", "{request}");
                assert_eq!(request["thinking"]["type"], "enabled", "{request}");
            }
        }
    }

    #[tokio::test]
    async fn reasoning_style_overrides_preset_without_name_heuristics() {
        for (name, style, expected) in [
            ("deepseek", Some(ReasoningStyle::Disabled), false),
            ("custom-nvidia", None, false),
            ("custom", Some(ReasoningStyle::NvidiaNim), true),
        ] {
            let (url, capture) = crate::test_http::serve_capture(response("provider.openai")).await;
            let mut config = Config::default();
            config.agents.defaults.reasoning_effort = Some("max".into());
            config.providers.insert(
                name.into(),
                ProviderConfig {
                    api_base: Some(url),
                    proxy: Some(String::new()),
                    reasoning_style: style,
                    ..Default::default()
                },
            );
            let provider = super::super::create_provider(&config, "fixture", Some(name)).unwrap();
            provider
                .chat(&[ChatMessage::user("hello")], &[])
                .await
                .unwrap();
            let request = capture.await.unwrap();
            assert!(request.get("thinking").is_none());
            assert_eq!(
                request.pointer("/chat_template_kwargs/thinking").is_some(),
                expected
            );
        }
    }

    #[test]
    fn resolved_validation_still_precedes_adapter_construction() {
        let mut config = Config::default();
        let provider: ProviderConfig = serde_json::from_value(json!({
            "apiKey": "", "apiBase": "http://127.0.0.1:8000/v1", "apiType": "openai", "proxy": ""
        }))
        .unwrap();
        config.providers.insert("fixture".into(), provider);
        assert!(super::super::create_provider(&config, "fixture-model", Some("fixture")).is_ok());
        config.providers.get_mut("fixture").unwrap().api_base =
            Some("http://0.0.0.0:8000/v1".into());
        let result = super::super::create_provider(&config, "fixture-model", Some("fixture"));
        let error = result
            .err()
            .expect("anonymous non-loopback must still be rejected");
        assert!(error.to_string().contains("has no API key"));
        let result = super::super::create_resolved_provider(
            &config,
            "fixture-model",
            Some("fixture"),
            None,
            None,
            Some(0),
        );
        let error = result
            .err()
            .expect("a zero limit must be rejected before credentials");
        assert!(error
            .to_string()
            .contains("maxTokens must be a positive integer"));
    }
}
