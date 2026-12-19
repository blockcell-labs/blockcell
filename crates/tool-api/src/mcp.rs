use std::{collections::HashSet, future::Future};

tokio::task_local! {
    static DISABLED: HashSet<String>;
}

pub fn scope_disabled<F: Future>(servers: Vec<String>, future: F) -> impl Future<Output = F::Output> {
    let mut disabled = DISABLED.try_with(Clone::clone).unwrap_or_default();
    disabled.extend(servers);
    DISABLED.scope(disabled, future)
}

pub fn disabled_for_turn(name: &str) -> bool {
    name.split_once("__").is_some_and(|(server, _)| {
        DISABLED.try_with(|servers| servers.contains(server)).unwrap_or(false)
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpToolTarget {
    pub server_name: String,
    pub tool_name: String,
}

impl McpToolTarget {
    pub fn parse(qualified_tool_name: &str) -> Option<Self> {
        let (server_name, tool_name) = qualified_tool_name.split_once("__")?;
        if !blockcell_core::mcp_config::valid_mcp_server_name(server_name)
            || tool_name.is_empty()
            || tool_name.contains("__")
            || tool_name
                .chars()
                .any(|ch| ch.is_whitespace() || ch.is_control())
        {
            return None;
        }
        Some(Self {
            server_name: server_name.to_string(),
            tool_name: tool_name.to_string(),
        })
    }
}

pub fn mcp_access_allows(
    allowed_servers: &[String],
    allowed_tools: &[String],
    qualified_tool_name: &str,
) -> bool {
    let Some(target) = McpToolTarget::parse(qualified_tool_name) else {
        return false;
    };

    allowed_tools.iter().any(|tool| tool == qualified_tool_name)
        || allowed_servers
            .iter()
            .any(|name| name == &target.server_name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_grants_must_also_be_qualified() {
        for invalid in [
            "local",
            "svc__",
            "svc__tool__nested",
            " svc__tool",
            "svc__tool ",
        ] {
            assert!(!mcp_access_allows(
                &["svc".into()],
                &[invalid.into()],
                invalid
            ));
        }
    }
}
