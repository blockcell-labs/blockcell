use std::collections::HashMap;
use std::sync::Arc;

use tokio::sync::Mutex;
use tracing::{info, warn};

use blockcell_core::mcp_config::McpResolvedConfig;
use blockcell_core::{Error, Paths, Result};

use crate::mcp::client::McpClient;
use crate::mcp::provider::McpToolWrapper;
use crate::mcp::search::McpSearchTool;
use crate::ToolRegistry;

use crate::mcp::search::MCP_SEARCH_TOOL_NAME;
use blockcell_core::mcp_config::McpServerConfig;
pub use blockcell_tool_api::mcp::{mcp_access_allows, McpToolTarget};
use std::time::Instant;

#[derive(Default)]
struct ConnectionState {
    current: Option<Arc<McpClient>>,
    failure: Option<(Instant, bool, String)>,
}

pub(super) struct ServerHandle {
    name: String,
    config: McpServerConfig,
    state: Mutex<ConnectionState>,
}

impl ServerHandle {
    pub(super) async fn connect(&self) -> Result<Arc<McpClient>> {
        let requested = Instant::now();
        let mut state = self.state.lock().await;
        if let Some(client) = &state.current {
            if client.is_connected() {
                return Ok(client.clone());
            }
        }
        if let Some((finished, invalid, message)) = &state.failure {
            if requested <= *finished {
                return Err(if *invalid {
                    Error::Config(message.clone())
                } else {
                    Error::Tool(message.clone())
                });
            }
        }
        state.current = None;
        info!(server = %self.name, "Starting MCP server");
        let config = &self.config;
        let result = McpClient::connect(&self.name, config).await;
        match result {
            Ok(client) => {
                let client = Arc::new(client);
                state.current = Some(client.clone());
                state.failure = None;
                Ok(client)
            }
            Err(error) => {
                state.failure = Some((
                    Instant::now(),
                    matches!(error, Error::Config(_)),
                    error.to_string(),
                ));
                Err(error)
            }
        }
    }
}

pub struct McpManager {
    pub live: Option<super::live::LiveMcp>,
    resolved: McpResolvedConfig,
    assembled: bool,
    clients: Mutex<HashMap<String, Arc<ServerHandle>>>,
}

impl McpManager {
    pub fn desktop() -> Self {
        Self {
            live: Some(Default::default()),
            resolved: Default::default(),
            assembled: false,
            clients: Mutex::default(),
        }
    }
    pub const PROGRESSIVE_DISCOVERY_THRESHOLD: usize = 20;

    pub async fn load(paths: &Paths) -> Result<Self> {
        Self::load_with_start(paths, true).await
    }

    /// Keep the configured server directory even when MCP was not assembled.
    /// The immutable gate applies to both auto-start and later client requests.
    pub async fn load_with_start(paths: &Paths, assembled: bool) -> Result<Self> {
        let manager = Self::load_for_agent(paths, assembled)?;
        if assembled {
            manager.start_auto_start_servers().await;
        }
        Ok(manager)
    }

    pub fn load_for_agent(paths: &Paths, assembled: bool) -> Result<Self> {
        Ok(Self {
            live: None,
            resolved: McpResolvedConfig::load_merged(paths)?,
            assembled,
            clients: Mutex::new(HashMap::new()),
        })
    }

    pub fn resolved_config(&self) -> &McpResolvedConfig {
        &self.resolved
    }

    pub async fn connection_status(&self, name: &str) -> (&'static str, Vec<String>) {
        if !self.assembled {
            return ("blocked", Vec::new());
        }
        let handle = self.clients.lock().await.get(name).cloned();
        let Some(handle) = handle else {
            return ("idle", Vec::new());
        };
        let Ok(state) = handle.state.try_lock() else {
            return ("connecting", Vec::new());
        };
        let Some(client) = state.current.clone() else {
            return (
                if state.failure.is_some() {
                    "error"
                } else {
                    "idle"
                },
                Vec::new(),
            );
        };
        drop(state);
        if !client.is_connected() {
            return ("error", Vec::new());
        }
        (
            "connected",
            client
                .list_tools()
                .await
                .into_iter()
                .map(|tool| tool.name)
                .collect(),
        )
    }

    pub fn enabled_server_names(&self) -> Vec<String> {
        if !self.assembled {
            return Vec::new();
        }
        let mut names: Vec<_> = self
            .resolved
            .servers
            .iter()
            .filter_map(|(name, cfg)| cfg.enabled.then_some(name.clone()))
            .collect();
        names.sort();
        names
    }

    async fn start_auto_start_servers(&self) {
        for server_name in self.enabled_server_names() {
            let Some(server_cfg) = self.resolved.servers.get(&server_name) else {
                continue;
            };
            if !server_cfg.auto_start {
                continue;
            }
            if self.client_for(&server_name).await.is_err() {
                warn!(server = %server_name, "Failed to auto-start MCP server");
            }
        }
    }

    pub async fn client_for(&self, server_name: &str) -> Result<Arc<McpClient>> {
        self.handle_for(server_name).await?.connect().await
    }

    async fn handle_for(&self, server_name: &str) -> Result<Arc<ServerHandle>> {
        if !self.assembled {
            return Err(Error::Config(format!(
                "MCP server '{server_name}' is disabled by plugin selection"
            )));
        }
        let config = self
            .resolved
            .servers
            .get(server_name)
            .ok_or_else(|| Error::NotFound(format!("MCP server '{server_name}' not found")))?;
        if !config.enabled {
            return Err(Error::Config(format!(
                "MCP server '{server_name}' is disabled"
            )));
        }
        let mut clients = self.clients.lock().await;
        Ok(clients
            .entry(server_name.to_owned())
            .or_insert_with(|| {
                Arc::new(ServerHandle {
                    name: server_name.to_owned(),
                    config: config.clone(),
                    state: Mutex::default(),
                })
            })
            .clone())
    }

    pub async fn extend_registry_all(&self, registry: &mut ToolRegistry) -> Result<()> {
        let allowed_servers = self.enabled_server_names();
        self.extend_registry_for_rules(registry, &allowed_servers, &[])
            .await
    }

    pub async fn extend_registry_for_rules(
        &self,
        registry: &mut ToolRegistry,
        allowed_servers: &[String],
        allowed_tools: &[String],
    ) -> Result<()> {
        if !self.assembled {
            return Ok(());
        }
        let mut allowed_mcp_tools = Vec::new();

        let granted: std::collections::HashSet<_> = allowed_servers
            .iter()
            .cloned()
            .chain(
                allowed_tools
                    .iter()
                    .filter_map(|name| McpToolTarget::parse(name))
                    .map(|target| target.server_name),
            )
            .collect();
        for server_name in self.enabled_server_names() {
            if !granted.contains(&server_name) {
                continue;
            }
            let handle = self.handle_for(&server_name).await?;
            let client = match handle.connect().await {
                Ok(client) => client,
                Err(error @ Error::Config(_)) => return Err(error),
                Err(_) => {
                    warn!(server = %server_name, "Skipping unavailable MCP server");
                    continue;
                }
            };
            for tool in client.list_tools().await {
                let qualified = format!("{}__{}", server_name, tool.name);
                if !mcp_access_allows(allowed_servers, allowed_tools, &qualified) {
                    continue;
                }
                if registry.get(&qualified).is_some() {
                    return Err(Error::Config(format!("MCP tool conflict: {qualified}")));
                }
                allowed_mcp_tools.push((server_name.clone(), tool, handle.clone()));
            }
        }

        let progressive = allowed_mcp_tools.len() > Self::PROGRESSIVE_DISCOVERY_THRESHOLD;
        if progressive {
            if registry.get(MCP_SEARCH_TOOL_NAME).is_some() {
                return Err(Error::Config(format!(
                    "MCP tool conflict: {MCP_SEARCH_TOOL_NAME}"
                )));
            }
            let search_index = allowed_mcp_tools
                .iter()
                .map(|(server, tool, _)| (server.clone(), tool.clone()))
                .collect();
            registry.register(Arc::new(McpSearchTool::new(search_index)));
        }
        for (server, tool, handle) in allowed_mcp_tools {
            registry.register_mcp(
                Arc::new(McpToolWrapper::managed(&server, tool, handle)),
                progressive,
            );
        }

        Ok(())
    }
}

#[cfg(test)]
mod configured_tests;

#[cfg(test)]
mod tests {
    use crate::mcp::client::McpTool;
    use crate::mcp::search::McpSearchTool;
    use serde_json::json;

    fn mcp_tool(name: &str, description: &str) -> McpTool {
        McpTool {
            annotations: json!({}),
            name: name.to_string(),
            description: Some(description.to_string()),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "q": { "type": "string" }
                },
                "required": ["q"]
            }),
        }
    }

    #[tokio::test]
    async fn mcp_search_tool_returns_ranked_full_tool_definitions() {
        let search = McpSearchTool::new(vec![
            (
                "postgres".to_string(),
                mcp_tool("query", "Run SQL database queries"),
            ),
            (
                "github".to_string(),
                mcp_tool("create_issue", "Create GitHub issues"),
            ),
        ]);

        let result = search.search_value("database query", 5);

        let tools = result["tools"]
            .as_array()
            .expect("tools should be an array");
        assert_eq!(tools[0]["name"], "postgres__query");
        assert_eq!(tools[0]["server"], "postgres");
        assert_eq!(tools[0]["schema"]["function"]["name"], "postgres__query");
        assert_eq!(
            tools[0]["schema"]["function"]["parameters"]["required"][0],
            "q"
        );
    }
}
