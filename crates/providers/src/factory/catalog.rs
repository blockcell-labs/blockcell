use super::{endpoint, ApiType, Config};
use serde_json::Value;
use std::{collections::BTreeSet, time::Duration};

fn catalog_url(base: &str, protocol: ApiType) -> String {
    match protocol {
        ApiType::Ollama => format!("{base}/api/tags"),
        ApiType::Anthropic if !base.ends_with("/v1") => format!("{base}/v1/models"),
        _ => format!("{base}/models"),
    }
}

fn model_ids(document: &Value, protocol: ApiType) -> anyhow::Result<BTreeSet<String>> {
    let (list, field) = match protocol {
        ApiType::Ollama => ("models", "name"),
        _ => ("data", "id"),
    };
    let entries = document[list]
        .as_array()
        .ok_or_else(|| anyhow::anyhow!("无效的模型列表"))?;
    Ok(entries
        .iter()
        .filter_map(|entry| entry[field].as_str())
        .map(str::trim)
        .filter(|id| !id.is_empty() && id.len() <= 512 && !id.chars().any(char::is_control))
        .map(str::to_owned)
        .collect())
}

pub async fn list_models(config: &Config, name: &str) -> anyhow::Result<Vec<String>> {
    let provider = config
        .providers
        .get(name)
        .ok_or_else(|| anyhow::anyhow!("未配置供应商"))?;
    let base = endpoint(name, provider)?;
    let url = reqwest::Url::parse(&catalog_url(base, provider.api_type))?;
    anyhow::ensure!(
        url.username().is_empty() && url.password().is_none(),
        "地址不能包含凭据"
    );
    let client = crate::client::http_builder(
        provider.proxy.as_deref(),
        config.network.proxy.as_deref(),
        &config.network.no_proxy,
        base,
    )
    .redirect(reqwest::redirect::Policy::none())
    .build()?;
    let mut ids = BTreeSet::new();
    let mut cursor = None::<String>;
    let mut remaining = 4 * 1024 * 1024;
    for _ in 0..20 {
        let mut request = client.get(url.clone()).timeout(Duration::from_secs(10));
        if provider.api_type == ApiType::Anthropic {
            request = request
                .header("x-api-key", &provider.api_key)
                .header("anthropic-version", "2023-06-01");
            if let Some(after) = &cursor {
                request = request.query(&[("after_id", after)]);
            }
        } else if provider.api_type != ApiType::Ollama && !provider.api_key.is_empty() {
            request = request.bearer_auth(&provider.api_key);
        }
        let mut response = request.send().await?.error_for_status()?;
        anyhow::ensure!(response.status().is_success(), "模型列表接口不支持重定向");
        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await? {
            anyhow::ensure!(chunk.len() <= remaining, "模型列表过大");
            remaining -= chunk.len();
            body.extend_from_slice(&chunk);
        }
        let document: Value = serde_json::from_slice(&body)?;
        ids.extend(model_ids(&document, provider.api_type)?);
        if provider.api_type != ApiType::Anthropic || document["has_more"] != true {
            return Ok(ids.into_iter().collect());
        }
        let next = document["last_id"]
            .as_str()
            .filter(|value| !value.is_empty() && Some(*value) != cursor.as_deref())
            .ok_or_else(|| anyhow::anyhow!("无效的分页标识"))?;
        cursor = Some(next.to_owned());
    }
    anyhow::bail!("模型列表分页超出限制")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn catalog_protocols_preserve_prefixes_and_deduplicate_model_ids() {
        for protocol in [
            ApiType::OpenAI,
            ApiType::OpenAIResponses,
            ApiType::Anthropic,
        ] {
            assert_eq!(
                catalog_url("https://example.test/gateway/v1", protocol),
                "https://example.test/gateway/v1/models"
            );
            let list = json!({"data":[{"id":"a"},{"id":"a"},{"id":""},{"id":"b"}]});
            assert_eq!(
                model_ids(&list, protocol)
                    .unwrap()
                    .into_iter()
                    .collect::<Vec<_>>(),
                ["a", "b"]
            );
        }
        assert_eq!(
            catalog_url("https://example.test", ApiType::Anthropic),
            "https://example.test/v1/models"
        );
        assert_eq!(
            catalog_url("http://localhost:11434", ApiType::Ollama),
            "http://localhost:11434/api/tags"
        );
        assert!(
            model_ids(&json!({"models":[{"name":"local:7b"}]}), ApiType::Ollama)
                .unwrap()
                .contains("local:7b")
        );
    }
}
