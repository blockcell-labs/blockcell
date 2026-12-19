use std::sync::Arc;

use serde_json::Value;

use crate::mcp::client::{McpClient, McpTool};
use crate::mcp::manager::ServerHandle;
use crate::{Tool, ToolContext, ToolSchema};
use blockcell_core::{Error, Result};

enum Connection {
    Live(std::sync::Weak<McpClient>, std::sync::Weak<()>),
    Direct(Arc<McpClient>),
    Managed(Arc<ServerHandle>),
}

/// A single MCP tool exposed as a local `Tool` implementation.
/// The qualified tool name uses `<server>__<tool>` format.
pub struct McpToolWrapper {
    /// Qualified name.
    schema_name: String,
    /// Description.
    schema_desc: String,
    /// Original (unqualified) tool name used when calling the MCP server.
    mcp_tool_name: String,
    input_schema: Value,
    client: Connection,
}

impl McpToolWrapper {
    pub(super) fn live(
        server: &str,
        tool: McpTool,
        client: &Arc<McpClient>,
        permit: &Arc<()>,
    ) -> Self {
        Self::with_connection(
            server,
            tool,
            Connection::Live(Arc::downgrade(client), Arc::downgrade(permit)),
        )
    }
    pub fn new(server_name: &str, tool: McpTool, client: Arc<McpClient>) -> Self {
        Self::with_connection(server_name, tool, Connection::Direct(client))
    }

    pub(super) fn managed(server_name: &str, tool: McpTool, handle: Arc<ServerHandle>) -> Self {
        Self::with_connection(server_name, tool, Connection::Managed(handle))
    }

    fn with_connection(server_name: &str, tool: McpTool, client: Connection) -> Self {
        let qualified = format!("{}__{}", server_name, tool.name);
        let desc = tool.description.unwrap_or_default();
        Self {
            schema_name: qualified,
            schema_desc: desc,
            mcp_tool_name: tool.name,
            input_schema: tool.input_schema,
            client,
        }
    }
}

#[async_trait::async_trait]
impl Tool for McpToolWrapper {
    fn schema(&self) -> ToolSchema {
        ToolSchema {
            name: self.schema_name.clone(),
            description: self.schema_desc.clone(),
            parameters: self.input_schema.clone(),
        }
    }

    fn validate(&self, params: &Value) -> Result<()> {
        let args = params
            .as_object()
            .ok_or_else(|| Error::Validation("MCP arguments must be an object".into()))?;
        if let Some(required) = self.input_schema["required"].as_array() {
            for key in required {
                if !key.as_str().is_some_and(|name| args.contains_key(name)) {
                    return Err(Error::Validation("Missing required MCP argument".into()));
                }
            }
        }
        for (key, value) in args {
            let property = self.input_schema["properties"].get(key);
            if property.is_none()
                && self.input_schema["additionalProperties"] == false
                && self.input_schema.get("patternProperties").is_none()
            {
                return Err(Error::Validation("Unexpected MCP argument".into()));
            }
            let kind = property.and_then(|schema| schema["type"].as_str());
            let valid = match kind {
                Some("number") => value.is_number(),
                Some("integer") => value.as_f64().is_some_and(|number| number.fract() == 0.0),
                Some("string") => value.is_string(),
                Some("boolean") => value.is_boolean(),
                Some("object") => value.is_object(),
                Some("array") => value.is_array(),
                Some("null") => value.is_null(),
                _ => true,
            };
            if !valid {
                return Err(Error::Validation("Invalid MCP argument type".into()));
            }
        }
        Ok(())
    }

    async fn execute(&self, _ctx: ToolContext, params: Value) -> Result<Value> {
        self.invoke(params).await
    }
}

impl McpToolWrapper {
    pub(super) async fn invoke(&self, params: Value) -> Result<Value> {
        if blockcell_tool_api::mcp::disabled_for_turn(&self.schema_name) {
            return Err(Error::Tool("MCP service disabled for this turn".into()));
        }
        self.validate(&params)?;
        let client = match &self.client {
            Connection::Live(client, permit) => {
                if permit.upgrade().is_none() {
                    return Err(Error::Tool("MCP authorization expired".into()));
                }
                client
                    .upgrade()
                    .ok_or_else(|| Error::Tool("MCP service stopped".into()))?
            }
            Connection::Direct(client) => client.clone(),
            Connection::Managed(handle) => handle.connect().await?,
        };
        if !client.has_schema(&self.mcp_tool_name, &self.input_schema) {
            return Err(Error::Tool("MCP tool changed; refresh the registry".into()));
        }
        client.call_tool(&self.mcp_tool_name, params).await
    }
}

/// Holds a running MCP server client and all the tool wrappers it exposes.
pub struct McpToolProvider {
    pub server_name: String,
    pub client: Arc<McpClient>,
}

impl McpToolProvider {
    pub fn new(server_name: String, client: McpClient) -> Self {
        Self {
            server_name,
            client: Arc::new(client),
        }
    }

    pub fn from_shared(server_name: String, client: Arc<McpClient>) -> Self {
        Self {
            server_name,
            client,
        }
    }

    /// Return all tools from this provider as `Arc<dyn Tool>` instances.
    pub async fn tools(&self) -> Vec<Arc<dyn Tool>> {
        let mcp_tools = self.client.list_tools().await;
        mcp_tools
            .into_iter()
            .map(|t| -> Arc<dyn Tool> {
                let wrapper: Arc<dyn Tool> = Arc::new(McpToolWrapper::new(
                    &self.server_name,
                    t,
                    self.client.clone(),
                ));
                wrapper
            })
            .collect()
    }
}
