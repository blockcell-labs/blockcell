use std::collections::{HashMap, HashSet};
use std::fs;

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::file_store::atomic_write;
use crate::paths::Paths;

pub fn valid_mcp_server_name(name: &str) -> bool {
    !name.is_empty()
        && !matches!(name, "." | "..")
        && !name.contains("__")
        && !name.ends_with('_')
        && !name
            .chars()
            .any(|ch| ch.is_control() || ch.is_whitespace() || matches!(ch, '/' | '\\'))
}

fn unique_servers<'de, Deserializer>(
    deserializer: Deserializer,
) -> std::result::Result<HashMap<String, McpServerDefinition>, Deserializer::Error>
where
    Deserializer: serde::Deserializer<'de>,
{
    struct Servers;
    impl<'de> serde::de::Visitor<'de> for Servers {
        type Value = HashMap<String, McpServerDefinition>;

        fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            formatter.write_str("a map of unique MCP servers")
        }

        fn visit_map<Map: serde::de::MapAccess<'de>>(
            self,
            mut map: Map,
        ) -> std::result::Result<Self::Value, Map::Error> {
            let mut servers = HashMap::new();
            while let Some((name, server)) = map.next_entry::<String, McpServerDefinition>()? {
                if servers.insert(name, server).is_some() {
                    return Err(serde::de::Error::custom("duplicate MCP server name"));
                }
            }
            Ok(servers)
        }
    }
    deserializer.deserialize_map(Servers)
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct McpDefaultsConfig {
    #[serde(default = "default_startup_timeout_secs")]
    pub startup_timeout_secs: u64,
    #[serde(default = "default_call_timeout_secs")]
    pub call_timeout_secs: u64,
    #[serde(default = "default_auto_start")]
    pub auto_start: bool,
}

fn default_startup_timeout_secs() -> u64 {
    20
}

fn default_call_timeout_secs() -> u64 {
    60
}

fn default_auto_start() -> bool {
    true
}

impl Default for McpDefaultsConfig {
    fn default() -> Self {
        Self {
            startup_timeout_secs: default_startup_timeout_secs(),
            call_timeout_secs: default_call_timeout_secs(),
            auto_start: default_auto_start(),
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum McpTransport {
    Stdio,
    #[serde(alias = "http")]
    StreamableHttp,
}

#[derive(Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct McpEndpoint {
    #[serde(rename = "type", default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<McpTransport>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub headers: HashMap<String, String>,
}

impl std::fmt::Debug for McpEndpoint {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("McpEndpoint")
            .field("kind", &self.kind)
            .finish_non_exhaustive()
    }
}

impl McpEndpoint {
    pub fn validate(&self, command: &str, process_options: bool) -> Result<()> {
        let Some(address) = &self.url else {
            if self.kind == Some(McpTransport::StreamableHttp)
                || !self.headers.is_empty()
                || command.trim().is_empty()
                || command.contains(['\0', '\n', '\r'])
            {
                return Err(Error::Config(
                    "请填写 stdio 启动命令或 HTTP 服务地址".into(),
                ));
            }
            return Ok(());
        };
        if self.kind == Some(McpTransport::Stdio) || !command.is_empty() || process_options {
            return Err(Error::Config("HTTP 服务不能同时配置本地启动参数".into()));
        }
        let url =
            url::Url::parse(address).map_err(|_| Error::Config("HTTP 服务地址无效".into()))?;
        let local = match url.host() {
            Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
            Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
            Some(url::Host::Domain("localhost")) => true,
            _ => false,
        };
        if !(url.scheme() == "https" || (local && url.scheme() == "http"))
            || !url.username().is_empty()
            || url.password().is_some()
            || url.fragment().is_some()
            || url.query().is_some()
            || address.chars().any(char::is_whitespace)
        {
            return Err(Error::Config("仅本机允许 HTTP，其他地址须用 HTTPS。请用请求头传递凭据，不要包含账号、查询参数或片段".into()));
        }
        let mut keys = HashSet::new();
        for (key, value) in &self.headers {
            let key = http::HeaderName::from_bytes(key.as_bytes())
                .map_err(|_| Error::Config("请求头名称无效".into()))?;
            if matches!(
                key.as_str(),
                "host"
                    | "content-length"
                    | "connection"
                    | "transfer-encoding"
                    | "accept"
                    | "content-type"
                    | "upgrade"
                    | "te"
                    | "trailer"
                    | "origin"
                    | "proxy-authorization"
                    | "proxy-connection"
            ) || key.as_str().starts_with("mcp-")
                || !keys.insert(key)
                || value.trim().is_empty()
                || !value.is_ascii()
                || http::HeaderValue::from_str(value).is_err()
            {
                return Err(Error::Config("请求头重复、使用了保留字段或值无效".into()));
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct McpServerConfig {
    #[serde(flatten)]
    pub endpoint: McpEndpoint,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub env: HashMap<String, String>,
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default = "default_enabled")]
    pub enabled: bool,
    pub auto_start: bool,
    pub startup_timeout_secs: u64,
    pub call_timeout_secs: u64,
}

fn default_enabled() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct McpServerDefinition {
    #[serde(flatten)]
    pub endpoint: McpEndpoint,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub env: HashMap<String, String>,
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default = "default_enabled")]
    pub enabled: bool,
    #[serde(default)]
    pub auto_start: Option<bool>,
    #[serde(default)]
    pub startup_timeout_secs: Option<u64>,
    #[serde(default)]
    pub call_timeout_secs: Option<u64>,
}

impl McpServerDefinition {
    pub fn resolve(self, defaults: &McpDefaultsConfig) -> McpServerConfig {
        McpServerConfig {
            endpoint: self.endpoint,
            command: self.command,
            args: self.args,
            env: self.env,
            cwd: self.cwd,
            enabled: self.enabled,
            auto_start: self.auto_start.unwrap_or(defaults.auto_start),
            startup_timeout_secs: self
                .startup_timeout_secs
                .unwrap_or(defaults.startup_timeout_secs),
            call_timeout_secs: self.call_timeout_secs.unwrap_or(defaults.call_timeout_secs),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct McpRootConfig {
    #[serde(default)]
    pub defaults: McpDefaultsConfig,
    #[serde(default, deserialize_with = "unique_servers")]
    pub servers: HashMap<String, McpServerDefinition>,
}

impl McpRootConfig {
    pub fn load(path: &std::path::Path) -> Result<Self> {
        let content = fs::read_to_string(path).map_err(|e| {
            Error::Config(format!(
                "Cannot read MCP config file {}: {}",
                path.display(),
                e
            ))
        })?;
        serde_json::from_str(&content).map_err(|e| {
            Error::Config(format!(
                "Parse error in MCP config file {}:{}:{}",
                path.display(),
                e.line(),
                e.column()
            ))
        })
    }

    pub fn save(&self, path: &std::path::Path) -> Result<()> {
        let content = serde_json::to_string_pretty(self)?;
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        atomic_write(path, content.as_bytes())?;
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct McpFileServerConfig {
    pub name: String,
    #[serde(flatten)]
    pub endpoint: McpEndpoint,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub env: HashMap<String, String>,
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default = "default_enabled")]
    pub enabled: bool,
    #[serde(default)]
    pub auto_start: Option<bool>,
    #[serde(default)]
    pub startup_timeout_secs: Option<u64>,
    #[serde(default)]
    pub call_timeout_secs: Option<u64>,
}

impl McpFileServerConfig {
    fn into_parts(self) -> Result<(String, McpServerDefinition)> {
        let name = self.name;
        if !valid_mcp_server_name(&name) {
            return Err(Error::Config("Invalid or ambiguous MCP server name".into()));
        }
        self.endpoint.validate(
            &self.command,
            !self.args.is_empty() || !self.env.is_empty() || self.cwd.is_some(),
        )?;
        Ok((
            name,
            McpServerDefinition {
                endpoint: self.endpoint,
                command: self.command,
                args: self.args,
                env: self.env,
                cwd: self.cwd,
                enabled: self.enabled,
                auto_start: self.auto_start,
                startup_timeout_secs: self.startup_timeout_secs,
                call_timeout_secs: self.call_timeout_secs,
            },
        ))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct McpResolvedConfig {
    #[serde(default)]
    pub defaults: McpDefaultsConfig,
    #[serde(default)]
    pub servers: HashMap<String, McpServerConfig>,
}

impl McpResolvedConfig {
    pub fn load_merged(paths: &Paths) -> Result<Self> {
        let root = if paths.mcp_config_file().exists() {
            McpRootConfig::load(&paths.mcp_config_file())?
        } else {
            McpRootConfig::default()
        };

        for (name, definition) in &root.servers {
            if !valid_mcp_server_name(name) {
                return Err(Error::Config("Invalid or ambiguous MCP server name".into()));
            }
            definition.endpoint.validate(
                &definition.command,
                !definition.args.is_empty()
                    || !definition.env.is_empty()
                    || definition.cwd.is_some(),
            )?;
        }
        let defaults = root.defaults.clone();
        let mut servers: HashMap<String, McpServerConfig> = root
            .servers
            .into_iter()
            .map(|(name, def)| (name, def.resolve(&defaults)))
            .collect();

        if paths.mcp_dir().exists() {
            let mut file_names = HashSet::new();
            let mut entries = fs::read_dir(paths.mcp_dir())?
                .collect::<std::result::Result<Vec<_>, std::io::Error>>()?;
            entries.sort_by_key(|entry| entry.file_name());

            for entry in entries {
                let path = entry.path();
                if path.extension().and_then(|ext| ext.to_str()) != Some("json") {
                    continue;
                }

                let content = fs::read_to_string(&path).map_err(|e| {
                    Error::Config(format!(
                        "Cannot read MCP server file {}: {}",
                        path.display(),
                        e
                    ))
                })?;
                let file_cfg: McpFileServerConfig =
                    serde_json::from_str(&content).map_err(|e| {
                        Error::Config(format!(
                            "Parse error in MCP server file {}:{}:{}; expected a name and command or URL",
                            path.display(),
                            e.line(),
                            e.column()
                        ))
                    })?;
                let (name, def) = file_cfg.into_parts()?;
                if !file_names.insert(name.clone()) {
                    return Err(Error::Config(format!("Duplicate mcp.d server '{name}'")));
                }
                if servers.contains_key(&name) {
                    tracing::warn!(
                        server = %name,
                        file = %path.display(),
                        "mcp.d entry overrides server of the same name from mcp.json"
                    );
                }
                servers.insert(name, def.resolve(&defaults));
            }
        }

        Ok(Self { defaults, servers })
    }
}

#[cfg(test)]
mod recheck_contract_probe {
    #[test]
    fn duplicate_root_keys_are_rejected() {
        let raw = r#"{"servers":{"foo":{"command":"one"},"foo":{"command":"two"}}}"#;
        assert!(serde_json::from_str::<super::McpRootConfig>(raw).is_err());
    }

    #[test]
    fn recheck_contract_probe_root_command() {
        let root = std::env::temp_dir().join(format!("p3-mcp-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        let paths = crate::Paths::with_base(root.clone());
        std::fs::write(
            paths.mcp_config_file(),
            r#"{"servers":{"bad":{"command":"   "}}}"#,
        )
        .unwrap();
        let result = super::McpResolvedConfig::load_merged(&paths);
        std::fs::remove_dir_all(root).unwrap();
        assert!(result.is_err(), "root config accepted whitespace command");
    }
    #[test]
    fn recheck_contract_probe_fallback_json() {
        let fallback = crate::agent_result::AgentResult::serialization_fallback("test");
        assert!(
            crate::agent_result::AgentResult::from_json(&fallback).is_some(),
            "fallback cannot deserialize as AgentResult"
        );
    }
}
