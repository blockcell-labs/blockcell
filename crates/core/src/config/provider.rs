//! Provider 与模型池相关配置类型。
//!
//! 包含 ProviderConfig、CommunityHubConfig、ToolCallMode、ModelEntry、
//! RoutingStrategy、NetworkConfig。

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum ApiType {
    #[default]
    #[serde(rename = "openai")]
    OpenAI,
    #[serde(rename = "openai_responses")]
    OpenAIResponses,
    #[serde(rename = "anthropic")]
    Anthropic,
    #[serde(rename = "ollama")]
    Ollama,
}

#[cfg(test)]
mod api_type_contract {
    use super::*;
    use serde::de::{value::Error, Deserializer, Visitor};

    struct ProtocolNames(&'static [&'static str]);

    impl<'de> Deserializer<'de> for &mut ProtocolNames {
        type Error = Error;

        fn deserialize_enum<V: Visitor<'de>>(
            self,
            _: &'static str,
            variants: &'static [&'static str],
            visitor: V,
        ) -> Result<V::Value, Error> {
            self.0 = variants;
            visitor.visit_enum(serde::de::value::StrDeserializer::<Error>::new(variants[0]))
        }

        fn deserialize_any<V: Visitor<'de>>(self, _: V) -> Result<V::Value, Error> {
            Err(serde::de::Error::custom("expected an ApiType enum"))
        }

        serde::forward_to_deserialize_any! {
            bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string
            bytes byte_buf option unit unit_struct newtype_struct seq tuple tuple_struct
            map struct identifier ignored_any
        }
    }

    #[test]
    fn webui_protocols_match_serde_names_and_default() {
        let source = include_str!("../../../../webui/src/lib/provider.ts");
        let (_, declaration) = source.split_once("export const apiTypes =").unwrap();
        let (literal, _) = declaration.split_once("as const").unwrap();
        let mut frontend: Vec<String> = json5::from_str(literal.trim()).unwrap();
        let default: ApiType = serde_json::from_value(serde_json::json!(frontend[0])).unwrap();
        assert_eq!(default, ApiType::default());

        let mut names = ProtocolNames(&[]);
        ApiType::deserialize(&mut names).unwrap();
        let mut backend = names.0.to_vec();
        frontend.sort_unstable();
        backend.sort_unstable();
        assert_eq!(frontend, backend);
        for name in frontend {
            let protocol: ApiType = serde_json::from_value(serde_json::json!(name)).unwrap();
            assert_eq!(serde_json::to_value(protocol).unwrap(), name);
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReasoningStyle {
    Disabled,
    Thinking,
    NvidiaNim,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProviderPreset {
    pub name: &'static str,
    pub api_type: ApiType,
    pub api_base: &'static str,
    pub model_prefixes: &'static [&'static str],
    pub reasoning_style: ReasoningStyle,
}

impl ProviderPreset {
    pub fn wire_model<'a>(&self, model: &'a str) -> &'a str {
        match self.name {
            "gemini" => model.strip_prefix("gemini/").unwrap_or(model),
            _ => model,
        }
    }
}

pub const OPENAI_API_BASE: &str = "https://api.openai.com/v1";
pub const ANTHROPIC_API_BASE: &str = "https://api.anthropic.com";
pub const OLLAMA_API_BASE: &str = "http://localhost:11434";

pub const PROVIDER_PRESETS: &[ProviderPreset] = &[
    ProviderPreset {
        name: "anthropic",
        api_type: ApiType::Anthropic,
        api_base: ANTHROPIC_API_BASE,
        model_prefixes: &["anthropic/", "claude-"],
        reasoning_style: ReasoningStyle::Disabled,
    },
    ProviderPreset {
        name: "openai",
        api_type: ApiType::OpenAI,
        api_base: OPENAI_API_BASE,
        model_prefixes: &["openai/", "gpt-", "o1", "o3", "o4"],
        reasoning_style: ReasoningStyle::Disabled,
    },
    ProviderPreset {
        name: "openrouter",
        api_type: ApiType::OpenAI,
        api_base: "https://openrouter.ai/api/v1",
        model_prefixes: &[],
        reasoning_style: ReasoningStyle::Thinking,
    },
    ProviderPreset {
        name: "deepseek",
        api_type: ApiType::OpenAI,
        api_base: "https://api.deepseek.com/v1",
        model_prefixes: &["deepseek"],
        reasoning_style: ReasoningStyle::Thinking,
    },
    ProviderPreset {
        name: "kimi",
        api_type: ApiType::OpenAI,
        api_base: "https://api.moonshot.cn/v1",
        model_prefixes: &["kimi", "moonshot"],
        reasoning_style: ReasoningStyle::Disabled,
    },
    ProviderPreset {
        name: "gemini",
        api_type: ApiType::OpenAI,
        api_base: "https://generativelanguage.googleapis.com/v1beta/openai",
        model_prefixes: &["gemini/", "gemini-"],
        reasoning_style: ReasoningStyle::Disabled,
    },
    ProviderPreset {
        name: "zhipu",
        api_type: ApiType::OpenAI,
        api_base: "https://open.bigmodel.cn/api/paas/v4",
        model_prefixes: &["glm-"],
        reasoning_style: ReasoningStyle::Disabled,
    },
    ProviderPreset {
        name: "glm",
        api_type: ApiType::OpenAI,
        api_base: "https://api.z.ai/api/paas/v4",
        model_prefixes: &[],
        reasoning_style: ReasoningStyle::Disabled,
    },
    ProviderPreset {
        name: "qwen",
        api_type: ApiType::OpenAI,
        api_base: "https://dashscope.aliyuncs.com/compatible-mode/v1",
        model_prefixes: &["qwen"],
        reasoning_style: ReasoningStyle::Disabled,
    },
    ProviderPreset {
        name: "xai",
        api_type: ApiType::OpenAI,
        api_base: "https://api.x.ai/v1",
        model_prefixes: &["grok-"],
        reasoning_style: ReasoningStyle::Disabled,
    },
    ProviderPreset {
        name: "mistral",
        api_type: ApiType::OpenAI,
        api_base: "https://api.mistral.ai/v1",
        model_prefixes: &["mistral"],
        reasoning_style: ReasoningStyle::Disabled,
    },
    ProviderPreset {
        name: "minimax",
        api_type: ApiType::Anthropic,
        api_base: "https://api.minimaxi.com/anthropic",
        model_prefixes: &["minimax"],
        reasoning_style: ReasoningStyle::Disabled,
    },
    ProviderPreset {
        name: "groq",
        api_type: ApiType::OpenAI,
        api_base: "https://api.groq.com/openai/v1",
        model_prefixes: &["groq/"],
        reasoning_style: ReasoningStyle::Disabled,
    },
    ProviderPreset {
        name: "siliconflow",
        api_type: ApiType::OpenAI,
        api_base: "https://api.siliconflow.cn/v1",
        model_prefixes: &["deepseek-ai/", "zai-org/", "moonshotai/", "qwen/"],
        reasoning_style: ReasoningStyle::Disabled,
    },
    ProviderPreset {
        name: "aiapi-network",
        api_type: ApiType::OpenAI,
        api_base: "https://api.aiapi.network/v1",
        model_prefixes: &[],
        reasoning_style: ReasoningStyle::Disabled,
    },
    ProviderPreset {
        name: "vllm",
        api_type: ApiType::OpenAI,
        api_base: "http://localhost:8000/v1",
        model_prefixes: &[],
        reasoning_style: ReasoningStyle::Disabled,
    },
    ProviderPreset {
        name: "ollama",
        api_type: ApiType::Ollama,
        api_base: OLLAMA_API_BASE,
        model_prefixes: &["ollama/"],
        reasoning_style: ReasoningStyle::Disabled,
    },
];

pub fn provider_preset(name: &str) -> Option<&'static ProviderPreset> {
    let name = match name {
        "moonshot" => "kimi",
        other => other,
    };
    PROVIDER_PRESETS.iter().find(|preset| preset.name == name)
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ProviderConfig {
    #[serde(default)]
    pub api_key: String,
    #[serde(default)]
    pub api_base: Option<String>,
    /// 该 provider 专用代理（可选）。优先级高于全局 network.proxy。
    /// 设置为空字符串 "" 可强制该 provider 直连（跳过全局代理）。
    /// 格式："http://host:port" 或 "socks5://host:port"
    #[serde(default)]
    pub proxy: Option<String>,
    #[serde(default)]
    pub api_type: ApiType,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_style: Option<ReasoningStyle>,
}

impl From<&ProviderPreset> for ProviderConfig {
    fn from(preset: &ProviderPreset) -> Self {
        Self {
            api_key: match preset.name {
                "vllm" => super::PLACEHOLDER_API_KEY,
                "ollama" => "ollama",
                _ => "",
            }
            .to_owned(),
            api_base: Some(preset.api_base.to_owned()),
            api_type: preset.api_type,
            ..Self::default()
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommunityHubConfig {
    #[serde(default = "default_community_hub_url")]
    pub hub_url: Option<String>,
    #[serde(default)]
    pub api_key: Option<String>,
    /// Short random identifier for this node (e.g. "54c6be7b").
    /// Auto-generated on first gateway startup and persisted to config.
    /// Used as the node display name in the community hub.
    #[serde(default)]
    pub node_alias: Option<String>,
}

fn default_community_hub_url() -> Option<String> {
    Some("https://hub-api.blockcell.dev".to_string())
}

#[cfg(test)]
mod p3_tests {
    use super::*;

    #[test]
    fn p3_missing_hub_url_uses_default_but_null_disables_it() {
        let config: CommunityHubConfig = serde_json::from_str("{}").unwrap();
        assert_eq!(config.hub_url, CommunityHubConfig::default().hub_url);
        let disabled: CommunityHubConfig = serde_json::from_str(r#"{"hubUrl":null}"#).unwrap();
        assert_eq!(disabled.hub_url, None);
    }
}

impl Default for CommunityHubConfig {
    fn default() -> Self {
        Self {
            hub_url: default_community_hub_url(),
            api_key: None,
            node_alias: None,
        }
    }
}

/// 一个可用的"模型+供应商"条目，用于 model_pool 多模型高可用配置。
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub enum ToolCallMode {
    #[default]
    Native,
    Text,
    None,
    Auto,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ModelEntry {
    /// 模型名称，例如 "deepseek-v4-pro"、"claude-sonnet-5-5"
    pub model: String,
    /// 对应 providers 表中的 key，例如 "deepseek"、"anthropic"
    pub provider: String,
    /// 负载均衡权重（正整数，越大越优先被选中），默认 1
    #[serde(default = "default_entry_weight")]
    pub weight: u32,
    /// 优先级（小数字 = 高优先级），同优先级内按 weight 加权随机，默认 1
    #[serde(default = "default_entry_priority")]
    pub priority: u32,
    /// 输入价格（USD/1M tokens），可选
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_price: Option<f64>,
    /// 输出价格（USD/1M tokens），可选
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_price: Option<f64>,
    /// 模型专用温度参数（可选）。
    /// 若未配置，则沿用全局 `agents.defaults.temperature`。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub temperature: Option<f32>,
    /// 模型专用输出 token 上限（正整数）。未配置时沿用当前 Agent 的默认值。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_tokens: Option<u32>,
    /// 工具调用模式：
    /// - native: 使用 API 原生 tools/tool_calls
    /// - text: 不发送 tools，改为文本协议 <tool_call> ... </tool_call>
    /// - none: 禁用工具
    /// - auto: 先尝试 native，失败或被中继剥离后自动退化为 text
    #[serde(default, skip_serializing_if = "is_default_tool_call_mode")]
    pub tool_call_mode: ToolCallMode,
}

fn default_entry_weight() -> u32 {
    1
}
fn default_entry_priority() -> u32 {
    1
}

fn is_default_tool_call_mode(mode: &ToolCallMode) -> bool {
    matches!(mode, ToolCallMode::Native)
}

/// Model routing strategy for selecting entries from agents.defaults.model_pool.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum RoutingStrategy {
    /// Existing behavior: priority group plus weighted random selection.
    #[default]
    Manual,
    /// Short contexts use cheaper lower-priority entries; longer contexts use normal priority.
    CostOptimized,
    /// Prefer highest-priority entries.
    QualityFirst,
    /// Prefer entries with the best observed fast-success signal, falling back to normal priority.
    LatencyFirst,
}

/// 全局网络代理配置。
/// 所有 LLM provider HTTP 请求默认走此代理，可被 providers.<name>.proxy 覆盖。
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct NetworkConfig {
    /// 全局代理地址，例如 "http://127.0.0.1:7890"
    /// 留空或不配置则直连。
    #[serde(default)]
    pub proxy: Option<String>,
    /// 不走代理的域名/IP 列表，支持前缀通配符 "*.example.com"。
    /// 常见示例：["localhost", "127.0.0.1", "::1", "*.local"]
    #[serde(default)]
    pub no_proxy: Vec<String>,
}
