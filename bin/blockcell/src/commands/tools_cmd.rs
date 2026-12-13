use std::{collections::BTreeMap, path::Path, sync::Arc};

use blockcell_core::{Config, Paths};
use blockcell_runtime_api::tool_execution::{dispatch_prepared_tool, PreparedToolCall};
use blockcell_storage::toggle_settings::JsonToggleSettings;
use blockcell_tools::tool_guard::{NestedToolAdmission, NestedToolGuard};
use blockcell_tools::{mcp::manager::McpManager, ToolCapabilityOrigin, ToolRegistry};
use serde_json::Value;

use super::{agent_catalog::load_host_tools, plugin_plan::HostPluginPlan};

#[cfg(test)]
mod tests;

fn schema_function(schema: &Value) -> &Value {
    schema.get("function").unwrap_or(schema)
}

/// List all registered tools.
pub async fn list(category: Option<String>) -> anyhow::Result<()> {
    let tools = HostTools::load(&Paths::new(), &HostPluginPlan::all_compiled()?).await?;
    println!("{}", tools.list(category.as_deref()));
    Ok(())
}

/// Show detailed info for a specific tool.
pub async fn info(tool_name: &str) -> anyhow::Result<()> {
    let tools = HostTools::load(&Paths::new(), &HostPluginPlan::all_compiled()?).await?;
    println!("{}", tools.info(tool_name)?);
    Ok(())
}

/// Test a tool by calling it directly with JSON params.
pub async fn test(tool_name: &str, params_json: &str) -> anyhow::Result<()> {
    let paths = Paths::new_configured();
    let tools = HostTools::load(&paths, &HostPluginPlan::all_compiled()?).await?;
    tools.test_tool(&paths, tool_name, params_json).await
}

/// Toggle a tool on/off.
pub async fn toggle(tool_name: &str, enable: bool) -> anyhow::Result<()> {
    let paths = Paths::new_configured();
    let tools = HostTools::load(&paths, &HostPluginPlan::all_compiled()?).await?;
    tools.toggle(&paths.toggles_file(), tool_name, enable)
}

struct HostTools {
    registry: ToolRegistry,
    _mcp_manager: Arc<McpManager>,
}

impl HostTools {
    async fn load(paths: &Paths, plan: &HostPluginPlan) -> anyhow::Result<Self> {
        let config = Config::load_or_default(paths)?;
        let plan = plan.restricted_by_config(&config)?;
        let (manager, registry) = load_host_tools(paths, &plan, &config).await?;
        Ok(Self {
            registry,
            _mcp_manager: manager,
        })
    }

    fn list(&self, category: Option<&str>) -> String {
        let schemas = self.registry.get_tool_schemas();

        let mut lines = vec![
            String::new(),
            format!("🔧 Registered tools ({} total)", schemas.len()),
            String::new(),
        ];

        // Group by category based on tool name patterns
        let mut categorized: BTreeMap<&str, Vec<&Value>> = BTreeMap::new();

        for schema in &schemas {
            let func = schema_function(schema);
            let name = func["name"].as_str().unwrap_or("");
            let cat = categorize_tool(name);
            categorized.entry(cat).or_default().push(schema);
        }

        for (cat, tools) in &categorized {
            if let Some(f) = category {
                if !cat.to_lowercase().contains(&f.to_lowercase()) {
                    continue;
                }
            }

            lines.push(format!("  📂 {} ({})", cat, tools.len()));
            for tool in tools {
                let func = schema_function(tool);
                let name = func["name"].as_str().unwrap_or("");
                let desc = func["description"].as_str().unwrap_or("");
                let short_desc: String = desc.chars().take(60).collect();
                let ellipsis = if desc.chars().count() > 60 { "..." } else { "" };
                lines.push(format!("     {:<22} {}{}", name, short_desc, ellipsis));
            }
            lines.push(String::new());
        }

        lines.join("\n")
    }

    fn info(&self, tool_name: &str) -> anyhow::Result<String> {
        let schemas = self.registry.get_tool_schemas();
        let func = schemas
            .iter()
            .map(schema_function)
            .find(|func| func["name"].as_str() == Some(tool_name))
            .ok_or_else(|| {
                anyhow::anyhow!(
                    "Tool '{}' not found.\n\nUse `blockcell tools list` to see all available tools.",
                    tool_name
                )
            })?;
        let mut lines = vec![
            String::new(),
            format!("🔧 {}", tool_name),
            String::new(),
            format!(
                "  Description: {}",
                func["description"].as_str().unwrap_or("")
            ),
            String::new(),
        ];
        if let Some(params) = func.get("parameters") {
            lines.push("  Parameters:".into());
            let params_obj: &Value = params;
            if let Some(props) = params_obj.get("properties") {
                if let Some(obj) = props.as_object() {
                    let required: Vec<&str> = params_obj
                        .get("required")
                        .and_then(|r: &Value| r.as_array())
                        .map(|arr| arr.iter().filter_map(|v| v.as_str()).collect::<Vec<&str>>())
                        .unwrap_or_default();

                    for (key, val) in obj {
                        let typ = val.get("type").and_then(|t| t.as_str()).unwrap_or("any");
                        let desc = val
                            .get("description")
                            .and_then(|d| d.as_str())
                            .unwrap_or("");
                        let req = if required.contains(&key.as_str()) {
                            " (required)"
                        } else {
                            ""
                        };

                        // Show enum values if present
                        let enum_str = if let Some(enums) = val.get("enum") {
                            if let Some(arr) = enums.as_array() {
                                let vals: Vec<&str> =
                                    arr.iter().filter_map(|v| v.as_str()).collect();
                                format!(" [{}]", vals.join("|"))
                            } else {
                                String::new()
                            }
                        } else {
                            String::new()
                        };

                        lines.push(format!("    {:<20} {:<8}{}{}", key, typ, req, enum_str));
                        if !desc.is_empty() {
                            // Wrap long descriptions
                            let short: String = desc.chars().take(80).collect();
                            lines.push(format!("      {}", short));
                            if desc.chars().count() > 80 {
                                let rest: String = desc.chars().skip(80).take(80).collect();
                                lines.push(format!("      {}", rest));
                            }
                        }
                    }
                }
            }
        }
        lines.push(String::new());
        Ok(lines.join("\n"))
    }

    async fn test_tool(
        &self,
        paths: &Paths,
        tool_name: &str,
        params_json: &str,
    ) -> anyhow::Result<()> {
        if self.registry.get(tool_name).is_none() {
            anyhow::bail!("Tool '{tool_name}' not found");
        }
        let call = prepare_cli_tool(&self.registry, paths, tool_name, params_json, || {
            build_cli_tool_context(paths)
        })?;
        println!("⏳ Executing {} ...", tool_name);
        let value = dispatch_prepared_tool(call)
            .await
            .map_err(|error| anyhow::anyhow!("Execution failed: {error}"))?;
        println!("✅ Result:");
        println!("{}", serde_json::to_string_pretty(&value)?);
        Ok(())
    }

    fn toggle(&self, toggles_path: &Path, tool_name: &str, enable: bool) -> anyhow::Result<()> {
        if self.registry.get(tool_name).is_none() {
            eprintln!(
                "⚠ Tool '{}' not found in registry, but toggle state will be recorded.",
                tool_name
            );
        }

        JsonToggleSettings::new(toggles_path.to_owned()).write_tool_enabled(tool_name, enable)?;

        println!(
            "✓ Tool '{}' {}",
            tool_name,
            if enable { "enabled" } else { "disabled" }
        );

        Ok(())
    }
}

fn cli_path_admission(registry: &ToolRegistry, name: &str) -> Option<NestedToolAdmission> {
    match registry.capability_grants().get(name) {
        Some(ToolCapabilityOrigin::McpAllowlist) => {}
        None if matches!(
            name,
            "alert_rule"
                | "toggle_manage"
                | "tool_search"
                | blockcell_tool_api::MCP_SEARCH_TOOL_NAME
        ) && !registry.is_excluded_builtin(name) => {}
        _ => return None,
    }
    let admitted = name.to_owned();
    Some(Arc::new(move |requested, _| {
        if requested != admitted {
            return Err(blockcell_core::Error::PermissionDenied(format!(
                "CLI path admission for '{admitted}' does not cover '{requested}'"
            )));
        }
        Ok(())
    }))
}

pub(super) fn prepare_cli_tool(
    registry: &ToolRegistry,
    paths: &Paths,
    name: &str,
    params_json: &str,
    context: impl FnOnce() -> anyhow::Result<blockcell_tools::ToolContext>,
) -> anyhow::Result<PreparedToolCall> {
    JsonToggleSettings::for_paths(paths).check_tool_enabled(name)?;
    let params: Value = serde_json::from_str(params_json)
        .map_err(|error| anyhow::anyhow!("Failed to parse JSON params: {error}"))?;
    let call = registry
        .prepare_execution(name, context()?, params)
        .map_err(|error| match error {
            blockcell_core::Error::Validation(_) => {
                anyhow::anyhow!("Parameter validation failed: {error}")
            }
            other => anyhow::Error::from(other),
        })?;
    if registry.requires_confirmation(name, call.arguments()) {
        anyhow::bail!("Tool '{name}' requires interactive confirmation");
    }
    NestedToolGuard::with_admission(call.context(), cli_path_admission(registry, name))
        .admit(name, call.arguments())?;
    Ok(call)
}

pub(crate) fn build_cli_tool_context(
    paths: &Paths,
) -> anyhow::Result<blockcell_tools::ToolContext> {
    cli_tool_context(paths, Config::load_or_default(paths)?, "cli:test".into())
}

pub(super) fn cli_tool_context(
    paths: &Paths,
    config: Config,
    session_key: String,
) -> anyhow::Result<blockcell_tools::ToolContext> {
    paths.ensure_dirs()?;
    let memory_file_store = Arc::new(blockcell_storage::memory_file_store::MemoryFileStore::open(
        paths,
    )?);
    let skill_file_store = Arc::new(blockcell_host_services::skills::skill_file_store(paths)?);

    Ok(blockcell_tools::ToolContext {
        workspace: paths.workspace(),
        sandbox_writable_roots: None,
        base: paths.base.clone(),
        builtin_skills_dir: Some(paths.builtin_skills_dir()),
        active_skill_dir: None,
        config,
        session_key,
        channel: "cli".to_string(),
        account_id: None,
        sender_id: None, // CLI tool execution has no sender
        sender_role: None,
        chat_id: String::new(),
        permissions: blockcell_core::types::PermissionSet::new(),
        outbound_tx: None,
        task_manager: None,
        memory_store: None,
        memory_file_store: Some(memory_file_store),
        ghost_memory_lifecycle: None,
        skill_file_store: Some(skill_file_store),
        session_search: None,
        capability_registry: None,
        core_evolution: None,
        event_emitter: None,
        channel_contacts_file: Some(paths.channel_contacts_file()),
        channel_contacts: None,
        response_cache: None,
        tool_results: Some(blockcell_host_services::tool_result_store(paths)),
        runtime_handle: None,
        agent_identity: None,
        skill_mutex: None,
        agent_type_registry: None,
        evolution_workflow_store: None,
    })
}

#[cfg(test)]
mod admission_tests {
    use super::*;
    use blockcell_core::types::PermissionSet;
    use blockcell_tools::{Tool, ToolContext, ToolSchema};
    use serde_json::json;

    struct Restricted;

    #[async_trait::async_trait]
    impl Tool for Restricted {
        fn schema(&self) -> ToolSchema {
            ToolSchema {
                name: "probe__restricted".into(),
                description: "Restricted fixture".into(),
                parameters: json!({"type":"object"}),
            }
        }

        fn validate(&self, _params: &Value) -> blockcell_core::Result<()> {
            Ok(())
        }

        fn required_permissions(&self, params: &Value) -> PermissionSet {
            if params["confirm"] == true || params["public"] == true {
                PermissionSet::new()
            } else {
                PermissionSet::new().with_permission("fixture:restricted")
            }
        }

        fn requires_confirmation(&self, params: &Value) -> bool {
            params["confirm"] == true
        }

        async fn execute(
            &self,
            _ctx: ToolContext,
            _params: Value,
        ) -> blockcell_core::Result<Value> {
            panic!("restricted tool was dispatched")
        }
    }

    #[tokio::test]
    async fn host_registration_does_not_grant_permissions_or_confirmation() -> anyhow::Result<()> {
        let temp = tempfile::tempdir()?;
        let paths = Paths::with_base(temp.path().to_owned());
        let mut registry = ToolRegistry::new();
        registry.register_host_granted(Arc::new(Restricted));
        for (params, expected) in [
            ("{}", "Permission denied"),
            (r#"{"confirm":true}"#, "requires interactive confirmation"),
        ] {
            let result = prepare_cli_tool(&registry, &paths, "probe__restricted", params, || {
                build_cli_tool_context(&paths)
            });
            match result {
                Ok(_) => panic!("restricted call admitted"),
                Err(error) => assert!(error.to_string().contains(expected), "{error}"),
            }
        }
        Ok(())
    }

    #[tokio::test]
    async fn cli_path_exception_requires_current_mcp_origin_and_exact_name() -> anyhow::Result<()> {
        let temp = tempfile::tempdir()?;
        let paths = Paths::with_base(temp.path().to_owned());
        let mut registry = ToolRegistry::new();
        let name = "probe__restricted";
        let prepare = |registry: &ToolRegistry| {
            prepare_cli_tool(registry, &paths, name, r#"{"public":true}"#, || {
                build_cli_tool_context(&paths)
            })
        };
        registry.register_host_granted(Arc::new(Restricted));
        assert!(prepare(&registry).is_err());
        registry.register_mcp(Arc::new(Restricted), true);
        prepare(&registry)?;
        let admission = cli_path_admission(&registry, name).unwrap();
        assert!(admission("write_file", &json!({})).is_err());
        assert!(cli_path_admission(&registry, "data_process").is_none());
        registry.register(Arc::new(Restricted));
        assert!(prepare(&registry).is_err());
        Ok(())
    }

    #[tokio::test]
    async fn host_test_rechecks_toggles_before_dispatch() -> anyhow::Result<()> {
        let temp = tempfile::tempdir()?;
        let paths = Paths::with_base(temp.path().to_owned());
        let plan = HostPluginPlan::from_config(&Config::default())?;
        let tools = HostTools::load(&paths, &plan).await?;
        let params =
            json!({"action":"write_csv", "path":"blocked.csv", "data":[{"id":1}]}).to_string();
        tools.toggle(&paths.toggles_file(), "data_process", false)?;
        let error = tools
            .test_tool(&paths, "data_process", &params)
            .await
            .unwrap_err();
        assert!(error.to_string().contains("disabled via toggles"));
        std::fs::write(paths.toggles_file(), "{broken")?;
        let error = tools
            .test_tool(&paths, "data_process", &params)
            .await
            .unwrap_err();
        assert!(error.to_string().contains("Failed to parse JSON store"));
        assert!(!paths.workspace().join("blocked.csv").try_exists()?);
        Ok(())
    }
}

fn categorize_tool(name: &str) -> &'static str {
    match name {
        "read_file" | "write_file" | "edit_file" | "list_dir" | "file_ops" => "Filesystem",
        "exec" => "Execution",
        "web_search" | "web_fetch" | "browse" | "http_request" => "Web/Browser",
        "app_control" => "GUI Automation",
        "message" | "spawn" | "list_tasks" | "email" => "Communication",
        "cron" => "Scheduling",
        "memory_query" | "memory_upsert" | "memory_forget" => "Memory",
        "list_skills" | "toggle_manage" => "Skill Management",
        "system_info" | "capability_evolve" => "System/Evolution",
        "camera_capture" | "ocr" | "image_understand" | "tts" | "audio_transcribe" => "Media",
        "chart_generate" | "office_write" | "data_process" => "Data/Documents",
        "video_process" => "Video",
        "alert_rule" | "stream_subscribe" => "Finance/Trading",
        "encrypt" | "network_monitor" => "Security/Network",
        "knowledge_graph" => "Knowledge Graph",
        _ => "Other",
    }
}
