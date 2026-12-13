//! 工具与安全相关配置类型。
//!
//! 包含 WebSearchConfig、ExecConfig、WebToolsConfig、ToolsConfig、
//! PathAccessConfig、SecurityConfig。

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WebSearchConfig {
    /// Brave Search API key (optional, for brave_search)
    #[serde(default)]
    pub api_key: String,
    /// Baidu AI Search API key (optional, for baidu_search)
    /// Get from https://qianfan.baidubce.com — set env BAIDU_API_KEY or this field
    #[serde(default)]
    pub baidu_api_key: String,
    #[serde(default = "default_max_results")]
    pub max_results: u32,
}

impl Default for WebSearchConfig {
    fn default() -> Self {
        Self {
            api_key: String::new(),
            baidu_api_key: String::new(),
            max_results: default_max_results(),
        }
    }
}

fn default_max_results() -> u32 {
    5
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SandboxPolicy {
    ReadOnly,
    WorkspaceWrite,
    FullAccess,
}

impl SandboxPolicy {
    pub fn exceeds(self, configured: Self) -> bool {
        matches!(
            (configured, self),
            (Self::ReadOnly, Self::WorkspaceWrite | Self::FullAccess)
                | (Self::WorkspaceWrite, Self::FullAccess)
        )
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::ReadOnly => "read-only",
            Self::WorkspaceWrite => "workspace-write",
            Self::FullAccess => "full-access",
        }
    }

    pub fn parse(value: Option<&str>) -> crate::Result<Self> {
        match value.unwrap_or("workspace-write") {
            "read-only" => Ok(Self::ReadOnly),
            "workspace-write" => Ok(Self::WorkspaceWrite),
            "full-access" => Ok(Self::FullAccess),
            other => Err(crate::Error::Validation(format!(
                "Invalid sandbox_policy '{other}'; expected read-only, workspace-write, or full-access"
            ))),
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ApprovalPolicy {
    #[default]
    Ask,
    WorkspaceAuto,
}

impl ApprovalPolicy {
    pub fn parse(value: Option<&str>) -> crate::Result<Self> {
        match value.unwrap_or("ask") {
            "ask" => Ok(Self::Ask),
            "workspace-auto" => Ok(Self::WorkspaceAuto),
            other => Err(crate::Error::Validation(format!(
                "Invalid approval_policy '{other}'; expected ask or workspace-auto"
            ))),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExecConfig {
    #[serde(default = "default_exec_timeout")]
    pub timeout: u32,
    #[serde(default = "crate::default_true")]
    pub restrict_to_workspace: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sandbox_policy: Option<String>,
    /// Explicit user opt-in; tool/path policy and dangerous-command checks still apply.
    #[serde(default)]
    pub allow_unsandboxed_shell: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approval_policy: Option<String>,
}

impl ExecConfig {
    pub fn shell_override(&self) -> Option<&str> {
        self.sandbox_policy
            .as_deref()
            .or_else(|| self.allow_unsandboxed_shell.then_some("full-access"))
    }

    pub fn shell_policy(&self) -> crate::Result<SandboxPolicy> {
        SandboxPolicy::parse(self.shell_override())
    }

    pub fn exec_policy(&self) -> crate::Result<SandboxPolicy> {
        if self.sandbox_policy.is_none() && !self.restrict_to_workspace {
            return Ok(SandboxPolicy::FullAccess);
        }
        self.shell_policy()
    }
}

impl Default for ExecConfig {
    fn default() -> Self {
        Self {
            timeout: default_exec_timeout(),
            restrict_to_workspace: true,
            sandbox_policy: None,
            allow_unsandboxed_shell: false,
            approval_policy: None,
        }
    }
}

fn default_exec_timeout() -> u32 {
    60
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct WebToolsConfig {
    #[serde(default)]
    pub search: WebSearchConfig,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolsConfig {
    #[serde(default)]
    pub web: WebToolsConfig,
    #[serde(default)]
    pub exec: ExecConfig,
    /// Tick interval in seconds for the agent runtime loop (alert checks, cron, evolution).
    /// Lower values enable faster alert response. Default: 30. Min: 10. Max: 300.
    #[serde(default = "default_tick_interval")]
    pub tick_interval_secs: u32,
}

impl Default for ToolsConfig {
    fn default() -> Self {
        Self {
            web: WebToolsConfig::default(),
            exec: ExecConfig::default(),
            tick_interval_secs: default_tick_interval(),
        }
    }
}

fn default_tick_interval() -> u32 {
    30
}

#[cfg(test)]
mod tests {
    use super::{ApprovalPolicy, ExecConfig};

    #[test]
    fn approval_policy_parses_supported_values() {
        assert_eq!(ApprovalPolicy::parse(None).unwrap(), ApprovalPolicy::Ask);
        assert_eq!(
            ApprovalPolicy::parse(Some("ask")).unwrap(),
            ApprovalPolicy::Ask
        );
        assert_eq!(
            ApprovalPolicy::parse(Some("workspace-auto")).unwrap(),
            ApprovalPolicy::WorkspaceAuto
        );
        assert!(ApprovalPolicy::parse(Some("bogus")).is_err());
    }

    #[test]
    fn exec_config_deserializes_camel_case_approval_policy() {
        let config: ExecConfig =
            serde_json::from_str(r#"{"approvalPolicy":"workspace-auto"}"#).unwrap();
        assert_eq!(config.approval_policy.as_deref(), Some("workspace-auto"));
    }
}

/// Configuration for the path-access policy system.
/// Points to the separate `path_access.json5` rules file.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PathAccessConfig {
    /// Whether the path-access policy system is active.
    #[serde(default = "super::default_true")]
    pub enabled: bool,

    /// Path to the rules file. Supports `~/` expansion.
    #[serde(default = "default_path_access_policy_file")]
    pub policy_file: String,

    /// Behavior when the policy file is missing or unparseable.
    /// One of: `"fallback_to_safe_default"` | `"fail_closed"` | `"disabled"`
    #[serde(default = "default_missing_file_policy")]
    pub missing_file_policy: String,

    /// Reserved for future hot-reload support.
    #[serde(default)]
    pub reload_on_change: bool,
}

fn default_path_access_policy_file() -> String {
    "~/.blockcell/path_access.json5".to_string()
}

fn default_missing_file_policy() -> String {
    "fallback_to_safe_default".to_string()
}

impl Default for PathAccessConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            policy_file: default_path_access_policy_file(),
            missing_file_policy: default_missing_file_policy(),
            reload_on_change: false,
        }
    }
}

/// Top-level security settings for the agent runtime.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct SecurityConfig {
    /// Explicit destination for unscoped background notifications. Without
    /// this setting only a local CLI session can establish the destination.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub main_session_key: Option<String>,
    /// Path-access policy rules.
    #[serde(default)]
    pub path_access: PathAccessConfig,
}
