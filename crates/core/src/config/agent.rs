//! Agent 默认值与多 agent 档案配置类型。
//!
//! 包含 AgentDefaults、AgentsConfig、AgentProfileConfig、ResolvedAgentConfig。

use serde::{Deserialize, Serialize};
use std::collections::HashMap;

use super::{GhostConfig, ModelEntry, PluginSelection, RoutingStrategy};

#[test]
fn team_selection_is_closed_and_routes_are_paired() {
    let mut team = TeamConfig::default();
    assert_eq!(team.max_parallel, 3);
    assert!(team.members.iter().all(|role| !role.prompt.is_empty()));
    let restored: TeamConfig =
        serde_json::from_value(serde_json::json!({"defaultMode":"solo","strategy":"parallel"}))
            .unwrap();
    assert_eq!(restored.default_mode, "solo");
    assert!(restored.validate().is_ok());
    assert!(team.validate().is_ok());
    assert!(team
        .select(serde_json::json!({"mode":"selected","ids":["missing"]}))
        .is_err());
    assert!(team
        .select(serde_json::json!({"mode":"auto","writable":true}))
        .is_err());
    team.members[0].enabled = false;
    assert!(team
        .select(serde_json::json!({"mode":"selected","ids":[team.members[0].id]}))
        .is_err());
    team.members[0].provider = "test".into();
    assert!(team.validate().is_err());
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum VerificationMode {
    #[default]
    Auto,
    Enforce,
    Report,
    Off,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum VerificationKind {
    #[default]
    Test,
    Build,
    Lint,
    Syntax,
    Artifact,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct VerificationCommand {
    pub command: String,
    pub kind: VerificationKind,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct VerificationConfig {
    pub mode: VerificationMode,
    pub commands: Vec<VerificationCommand>,
    pub piped_output_filters: bool,
    pub ignore_extensions: Vec<String>,
}

impl Default for VerificationConfig {
    fn default() -> Self {
        Self {
            mode: VerificationMode::Auto,
            commands: Vec::new(),
            piped_output_filters: true,
            ignore_extensions: ["md", "txt", "rst", "adoc"].map(str::to_owned).to_vec(),
        }
    }
}

impl VerificationConfig {
    pub fn should_gate(&self, one_shot: bool, required: bool) -> bool {
        match self.mode {
            VerificationMode::Off => false,
            VerificationMode::Enforce => true,
            VerificationMode::Auto => one_shot || required,
            VerificationMode::Report => required,
        }
    }
}

fn is_default_routing_strategy(strategy: &RoutingStrategy) -> bool {
    matches!(strategy, RoutingStrategy::Manual)
}

/// Recovery defaults preserve existing behavior; hosts can tune policy without
/// embedding gateway/evaluation-specific exceptions in the runtime.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct LlmRetryPolicy {
    pub total_backoff_ms: u64,
    pub rate_limit_backoff_ms: u64,
    pub rate_limit_attempt_cap_ms: u64,
    pub rate_limit_max_retries: u32,
    pub retry_content_filter: bool,
    /// Optional deadline across provider fallbacks, responses and backoff.
    pub deadline_ms: Option<u64>,
}

impl Default for LlmRetryPolicy {
    fn default() -> Self {
        Self {
            total_backoff_ms: 60_000,
            rate_limit_backoff_ms: 240_000,
            rate_limit_attempt_cap_ms: 30_000,
            rate_limit_max_retries: 12,
            retry_content_filter: true,
            deadline_ms: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AgentDefaults {
    #[serde(default, skip_serializing_if = "PluginSelection::is_default")]
    pub plugins: PluginSelection,
    #[serde(default)]
    pub verification: VerificationConfig,
    #[serde(default = "default_workspace")]
    pub workspace: String,
    #[serde(default = "default_model")]
    pub model: String,
    #[serde(default = "default_max_tokens")]
    pub max_tokens: u32,
    #[serde(default = "default_temperature")]
    pub temperature: f32,
    #[serde(default = "default_max_tool_iterations")]
    pub max_tool_iterations: u32,
    #[serde(default = "default_coding_workers")]
    pub coding_workers: usize,
    #[serde(default = "default_llm_max_retries")]
    pub llm_max_retries: u32,
    #[serde(default = "default_llm_retry_delay_ms")]
    pub llm_retry_delay_ms: u64,
    #[serde(default)]
    pub llm_retry_policy: LlmRetryPolicy,
    /// 首个流式事件允许等待的秒数。
    #[serde(default = "default_stream_first_event_timeout_secs")]
    pub stream_first_event_timeout_secs: u64,
    /// 流式事件之间允许空闲的秒数。
    #[serde(default = "default_stream_idle_timeout_secs")]
    pub stream_idle_timeout_secs: u64,
    #[serde(default = "default_max_context_tokens")]
    pub max_context_tokens: u32,
    /// 显式指定 LLM provider（可选）
    /// 如果不指定，将从 model 字符串前缀推断（如 "anthropic/claude-..."）
    #[serde(default)]
    pub provider: Option<String>,
    /// 自进化专用模型（如果为 None，则使用主模型）
    /// 建议使用更便宜/更快的模型，避免与对话抢占并发
    #[serde(default)]
    pub evolution_model: Option<String>,
    /// 自进化专用 provider（可选）
    /// 如果不指定，将从 evolution_model 推断，或使用主 provider
    #[serde(default)]
    pub evolution_provider: Option<String>,
    /// 多模型高可用池（可选）。
    /// 配置后，系统将从池中按优先级+权重选取 provider，失败自动降级。
    /// 若留空，则沿用旧的单 model + provider 配置（向后兼容）。
    #[serde(default)]
    pub model_pool: Vec<ModelEntry>,
    /// ProviderPool routing strategy for this agent.
    #[serde(default, skip_serializing_if = "is_default_routing_strategy")]
    pub routing_strategy: RoutingStrategy,
    /// Allowed MCP server names visible to this agent.
    #[serde(default)]
    pub allowed_mcp_servers: Vec<String>,
    /// Allowed MCP tool names visible to this agent.
    #[serde(default)]
    pub allowed_mcp_tools: Vec<String>,
    /// 推理强度控制（DeepSeek V4 thinking mode 等）：
    /// - "off": 禁用思考 (thinking.type = disabled)
    /// - "low"/"medium"/"high": reasoning_effort = high (DeepSeek 默认)
    /// - "max": reasoning_effort = max (最深推理)
    /// - None: 不发送任何参数，由 provider 自行决定
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_effort: Option<String>,
    /// 按工具名覆盖"模型/界面看到什么"（描述、可见性、分组、排序），不影响能否执行。
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub tool_presentation: HashMap<String, ToolPresentationConfig>,
}

/// 工具对模型的可见性，与执行权限无关。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolVisibility {
    #[default]
    Visible,
    /// 初始工具列表中不展示；经渐进发现（如 MCP 搜索）或被技能显式声明后才展示。
    Discoverable,
}

/// 单个工具的展示覆盖；未设置的字段沿用工具自身声明。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolPresentationConfig {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub visibility: Option<ToolVisibility>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    /// 越小越靠前；相同时按名称。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub order: Option<i32>,
}

impl ToolPresentationConfig {
    /// 以 `other` 中已设置的字段覆盖自身。
    pub fn overlay(&self, other: &Self) -> Self {
        Self {
            description: other
                .description
                .clone()
                .or_else(|| self.description.clone()),
            visibility: other.visibility.or(self.visibility),
            group: other.group.clone().or_else(|| self.group.clone()),
            order: other.order.or(self.order),
        }
    }
}

fn default_workspace() -> String {
    "~/.blockcell/workspace".to_string()
}

fn default_model() -> String {
    // 默认走 DeepSeek 的便宜档（V4.1-Flash-1017）；更强推理可显式改成 deepseek-v4-pro
    "deepseek-flash".to_string()
}

fn default_max_tokens() -> u32 {
    8192
}

fn default_temperature() -> f32 {
    0.7
}

fn default_max_tool_iterations() -> u32 {
    256
}

fn default_coding_workers() -> usize {
    3
}

fn default_llm_max_retries() -> u32 {
    6
}

fn default_llm_retry_delay_ms() -> u64 {
    2000
}

fn default_stream_first_event_timeout_secs() -> u64 {
    60
}

fn default_stream_idle_timeout_secs() -> u64 {
    45
}

fn default_max_context_tokens() -> u32 {
    1_048_576 // 1M 上下文
}

impl AgentDefaults {
    pub fn coding_worker_count(&self) -> usize {
        self.coding_workers.clamp(1, crate::budget::MAX_ACTIVE_SUBAGENTS)
    }
}

impl Default for AgentDefaults {
    fn default() -> Self {
        Self {
            plugins: PluginSelection::default(),
            verification: VerificationConfig::default(),
            workspace: default_workspace(),
            model: default_model(),
            max_tokens: default_max_tokens(),
            temperature: default_temperature(),
            max_tool_iterations: default_max_tool_iterations(),
            coding_workers: default_coding_workers(),
            llm_max_retries: default_llm_max_retries(),
            llm_retry_delay_ms: default_llm_retry_delay_ms(),
            llm_retry_policy: LlmRetryPolicy::default(),
            stream_first_event_timeout_secs: default_stream_first_event_timeout_secs(),
            stream_idle_timeout_secs: default_stream_idle_timeout_secs(),
            max_context_tokens: default_max_context_tokens(),
            provider: None,
            evolution_model: None,
            evolution_provider: None,
            model_pool: Vec::new(),
            routing_strategy: RoutingStrategy::Manual,
            allowed_mcp_servers: Vec::new(),
            allowed_mcp_tools: Vec::new(),
            reasoning_effort: None,
            tool_presentation: HashMap::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct AgentsConfig {
    #[serde(default)]
    pub team: TeamConfig,
    #[serde(default)]
    pub defaults: AgentDefaults,
    #[serde(default)]
    pub ghost: GhostConfig,
    /// Optional multi-agent definitions.
    /// If empty, runtime falls back to a single implicit "default" agent.
    #[serde(default)]
    pub list: Vec<AgentProfileConfig>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct TeamConfig {
    pub lead_name: String,
    pub lead_prompt: String,
    pub strategy: String,
    pub default_mode: String,
    pub max_parallel: usize,
    pub members: Vec<TeamMember>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub struct TeamMember {
    pub icon: String,
    pub color: String,
    pub id: String,
    pub name: String,
    pub description: String,
    pub prompt: String,
    pub provider: String,
    pub model: String,
    pub enabled: bool,
    pub writable: bool,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct TeamRequest {
    pub mode: String,
    #[serde(default)]
    pub ids: Vec<String>,
}

impl Default for TeamConfig {
    fn default() -> Self {
        Self {
            max_parallel: 3,
            lead_name: "主智能体".into(),
            lead_prompt: String::new(),
            strategy: "balanced".into(),
            default_mode: "auto".into(),
            members: Self::builtins().to_vec(),
        }
    }
}

impl TeamConfig {
    pub fn builtins() -> &'static [TeamMember] {
        static ROLES: std::sync::OnceLock<Vec<TeamMember>> = std::sync::OnceLock::new();
        ROLES.get_or_init(|| {
            serde_json::from_str(include_str!("team_roles.json")).expect("built-in team roles")
        })
    }

    pub fn validate(&self) -> crate::Result<()> {
        if !matches!(self.strategy.as_str(), "balanced" | "parallel" | "minimal")
            || !matches!(self.default_mode.as_str(), "auto" | "solo")
            || self.lead_name.trim().is_empty()
            || self.lead_name.chars().count() > 32
            || self.lead_prompt.chars().count() > 4000
        {
            return Err(crate::Error::Validation("主智能体或协作设置无效".into()));
        }
        if !(1..=5).contains(&self.max_parallel) || self.members.len() > 32 {
            return Err(crate::Error::Validation(
                "协作并发数须为 1–5，最多 32 个角色".into(),
            ));
        }
        let mut aliases = std::collections::HashSet::new();
        aliases.insert(self.lead_name.trim().to_lowercase());
        for member in &self.members {
            let id = &member.id;
            if !(3..=50).contains(&id.len())
                || id.starts_with('-')
                || id.ends_with('-')
                || matches!(id.as_str(), "auto" | "solo" | "coder")
                || !id
                    .bytes()
                    .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
                || member.name.is_empty()
                || member
                    .name
                    .chars()
                    .any(|ch| ch.is_whitespace() || ch == '@')
                || member.name.chars().count() > 32
                || member.description.len() > 1024
                || member.prompt.len() > 16384
                || member.provider.trim().is_empty() != member.model.trim().is_empty()
                || !aliases.insert(id.to_owned())
                || (!member.name.eq_ignore_ascii_case(id)
                    && !aliases.insert(member.name.to_lowercase()))
            {
                return Err(crate::Error::Validation(format!(
                    "智能体名称或 ID 无效、重复，或模型配置不完整：{id}"
                )));
            }
        }
        Ok(())
    }

    pub fn select(&self, value: serde_json::Value) -> crate::Result<Self> {
        self.validate()?;
        let request: TeamRequest = serde_json::from_value(value)?;
        let mut team = self.clone();
        team.members.retain(|member| {
            member.enabled && (request.mode == "auto" || request.ids.contains(&member.id))
        });
        match request.mode.as_str() {
            "auto" | "solo" if request.ids.is_empty() => Ok(team),
            "selected" if !request.ids.is_empty() && team.members.len() == request.ids.len() => {
                Ok(team)
            }
            _ => Err(crate::Error::Validation(
                "协作模式无效或智能体已停用，请重新选择".into(),
            )),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AgentProfileConfig {
    #[serde(default, skip_serializing_if = "PluginSelection::is_default")]
    pub plugins: PluginSelection,
    pub id: String,
    #[serde(default = "default_agent_enabled")]
    pub enabled: bool,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub intent_profile: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub provider: Option<String>,
    #[serde(default)]
    pub model_pool: Vec<ModelEntry>,
    #[serde(default)]
    pub routing_strategy: Option<RoutingStrategy>,
    #[serde(default)]
    pub max_tokens: Option<u32>,
    #[serde(default)]
    pub temperature: Option<f32>,
    #[serde(default)]
    pub llm_max_retries: Option<u32>,
    #[serde(default)]
    pub llm_retry_delay_ms: Option<u64>,
    #[serde(default)]
    pub llm_retry_policy: Option<LlmRetryPolicy>,
    #[serde(default)]
    pub max_context_tokens: Option<u32>,
    #[serde(default)]
    pub evolution_model: Option<String>,
    #[serde(default)]
    pub evolution_provider: Option<String>,
    #[serde(default)]
    pub allowed_mcp_servers: Option<Vec<String>>,
    #[serde(default)]
    pub allowed_mcp_tools: Option<Vec<String>>,
    /// 本 agent 的工具展示覆盖，按字段叠加在 `agents.defaults.toolPresentation` 之上。
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub tool_presentation: HashMap<String, ToolPresentationConfig>,
}

fn default_agent_enabled() -> bool {
    true
}

impl Default for AgentProfileConfig {
    fn default() -> Self {
        Self {
            plugins: PluginSelection::default(),
            id: String::new(),
            enabled: true,
            name: None,
            intent_profile: None,
            model: None,
            provider: None,
            model_pool: Vec::new(),
            routing_strategy: None,
            max_tokens: None,
            temperature: None,
            llm_max_retries: None,
            llm_retry_delay_ms: None,
            llm_retry_policy: None,
            max_context_tokens: None,
            evolution_model: None,
            evolution_provider: None,
            allowed_mcp_servers: None,
            allowed_mcp_tools: None,
            tool_presentation: HashMap::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedAgentConfig {
    pub id: String,
    pub name: Option<String>,
    pub defaults: AgentDefaults,
    pub intent_profile: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verification_modes_and_defaults() {
        let mut policy: VerificationConfig = serde_json::from_str("{}").unwrap();
        assert!(!policy.should_gate(false, false));
        assert!(policy.should_gate(true, false));
        assert!(policy.should_gate(false, true));
        policy.mode = VerificationMode::Report;
        assert!(!policy.should_gate(true, false));
        assert!(policy.should_gate(false, true));
        policy.mode = VerificationMode::Enforce;
        assert!(policy.should_gate(false, false));
        policy.mode = VerificationMode::Off;
        assert!(!policy.should_gate(true, true));
        let command: VerificationCommand =
            serde_json::from_str(r#"{"command":"make e2e"}"#).unwrap();
        assert_eq!(command.kind, VerificationKind::Test);
        assert!(policy.piped_output_filters);
        assert_eq!(policy.ignore_extensions, ["md", "txt", "rst", "adoc"]);
    }

    #[test]
    fn coding_workers_default_to_three_and_respect_the_session_limit() {
        let legacy: AgentDefaults = serde_json::from_str("{}").unwrap();
        for defaults in [AgentDefaults::default(), legacy] {
            assert_eq!(defaults.coding_worker_count(), 3);
            assert_eq!(serde_json::to_value(defaults).unwrap()["codingWorkers"], 3);
        }
        for (requested, expected) in [(0, 1), (1, 1), (2, 2), (3, 3), (4, 4), (5, 4)] {
            let defaults: AgentDefaults = serde_json::from_value(serde_json::json!({
                "codingWorkers": requested
            })).unwrap();
            assert_eq!(defaults.coding_worker_count(), expected);
        }
    }

    #[test]
    fn default_tool_iteration_budget_is_256_unless_configured() {
        assert_eq!(AgentDefaults::default().max_tool_iterations, 256);
        let defaults: AgentDefaults = serde_json::from_str("{}").unwrap();
        assert_eq!(defaults.max_tool_iterations, 256);
        let custom: AgentDefaults = serde_json::from_str(r#"{"maxToolIterations":12}"#).unwrap();
        assert_eq!(custom.max_tool_iterations, 12);
    }

    #[test]
    fn stream_timeout_defaults_are_bounded_and_legacy_config_deserializes() {
        let defaults = AgentDefaults::default();
        assert_eq!(defaults.stream_first_event_timeout_secs, 60);
        assert_eq!(defaults.stream_idle_timeout_secs, 45);
        let parsed: AgentDefaults = serde_json::from_str(
            r#"{"workspace":"/tmp/ws","model":"test","maxTokens":10,"temperature":0.0,"maxToolIterations":1,"llmMaxRetries":0,"llmRetryDelayMs":0,"maxContextTokens":100}"#,
        )
        .unwrap();
        assert_eq!(parsed.stream_first_event_timeout_secs, 60);
        assert_eq!(parsed.stream_idle_timeout_secs, 45);
    }
}
