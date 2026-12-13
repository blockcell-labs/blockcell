use super::*;
use crate::commands::{agent_catalog::build_host_tool_registry, plugin_plan::PluginId};
use axum::{body::Body, handler::Handler};
use blockcell_tools::mcp::manager::McpManager;

#[tokio::test]
async fn get_tools_catalog_obeys_host_selection_only() -> anyhow::Result<()> {
    let temp = tempfile::tempdir()?;
    let paths = Paths::with_base(temp.path().to_path_buf());
    let manager = Arc::new(McpManager::load(&paths).await?);
    let config = Config::default();
    let all = Selection::default();
    let without_data = Selection {
        exclude: &["tools.data"],
        ..all
    };

    for (host, defaults, local, expect_data) in [
        (without_data, all, all, false),
        (all, without_data, all, true),
        (all, all, without_data, true),
    ] {
        let host_plan = HostPluginPlan::compile(host, defaults)?;
        assert!(!host_plan
            .agent("research", local)?
            .contains(PluginId::TOOLS_DATA));
        let registry = build_host_tool_registry(&host_plan, &config, Some(&manager)).await?;

        let request = Request::get("/v1/tools").body(Body::empty())?;
        let response = get(handle_tools).call(request, Arc::new(registry)).await;
        assert_eq!(response.status(), StatusCode::OK);
        let body = axum::body::to_bytes(response.into_body(), 1024 * 1024).await?;
        let payload: serde_json::Value = serde_json::from_slice(&body)?;
        let tools = payload["tools"].as_array().expect("tools array");
        assert_eq!(payload["count"].as_u64(), Some(tools.len() as u64));
        assert!(tools.iter().any(|tool| tool["name"] == "exec"));
        assert_eq!(
            tools.iter().any(|tool| tool["name"] == "data_process"),
            expect_data
        );
    }
    Ok(())
}
