use async_trait::async_trait;
use blockcell_core::Result;
use blockcell_storage::toggle_settings::JsonToggleSettings;
use serde_json::{json, Value};

use crate::{Tool, ToolContext, ToolSchema};

pub struct ToggleManageTool;

#[async_trait]
impl Tool for ToggleManageTool {
    fn schema(&self) -> ToolSchema {
        ToolSchema {
            name: "toggle_manage".to_string(),
            description: "Manage enable/disable state of skills and tools. You MUST provide `action`. action='list': no extra params, returns current toggle states. action='set': requires `category`, `name`, and `enabled`. `category` must be 'skills' or 'tools'. This tool does NOT execute the skill/tool itself.".to_string(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "action": {
                        "type": "string",
                        "enum": ["list", "set"],
                        "description": "list: show all toggle states. set: enable or disable a skill/capability."
                    },
                    "category": {
                        "type": "string",
                        "enum": ["skills", "tools"],
                        "description": "Category to operate on (required for 'set' action)."
                    },
                    "name": {
                        "type": "string",
                        "description": "Name of the skill or tool to toggle (required for 'set' action)."
                    },
                    "enabled": {
                        "type": "boolean",
                        "description": "true to enable, false to disable (required for 'set' action)."
                    }
                },
                "required": ["action"]
            }),
        }
    }

    fn prompt_rule(&self, _ctx: &crate::PromptContext) -> Option<String> {
        Some("- When user asks to 打开/开启/启用/enable or 关闭/禁用/disable a skill or tool, use `toggle_manage` tool with action='set'. Do NOT use list_skills for this.".to_string())
    }

    fn validate(&self, params: &Value) -> Result<()> {
        let action = params
            .get("action")
            .and_then(|v| v.as_str())
            .unwrap_or("list");
        let action = if action.trim().is_empty() {
            "list"
        } else {
            action
        };
        match action {
            "list" => Ok(()),
            "set" => {
                if !matches!(params["category"].as_str(), Some("skills" | "tools")) {
                    return Err(blockcell_core::Error::Config(
                        "category must be 'skills' or 'tools'".into(),
                    ));
                }
                if params.get("name").and_then(|v| v.as_str()).is_none() {
                    return Err(blockcell_core::Error::Config(
                        "'name' is required for 'set' action".into(),
                    ));
                }
                if params.get("enabled").and_then(|v| v.as_bool()).is_none() {
                    return Err(blockcell_core::Error::Config(
                        "'enabled' (boolean) is required for 'set' action".into(),
                    ));
                }
                Ok(())
            }
            _ => Err(blockcell_core::Error::Config(format!(
                "Unknown action: '{}'. Use 'list' or 'set'.",
                action
            ))),
        }
    }

    async fn execute(&self, ctx: ToolContext, params: Value) -> Result<Value> {
        let action = params
            .get("action")
            .and_then(|v| v.as_str())
            .unwrap_or("list");
        let action = if action.trim().is_empty() {
            "list"
        } else {
            action
        };
        let paths =
            blockcell_core::Paths::with_base_and_workspace(ctx.base.clone(), ctx.workspace.clone());
        let settings = JsonToggleSettings::for_paths(&paths);

        match action {
            "list" => settings.try_effective_store(),
            "set" => {
                self.validate(&params)?;
                let category = params["category"].as_str().unwrap_or_default();
                let name = params["name"].as_str().unwrap_or_default();
                let enabled = params["enabled"] == true;
                settings.set_enabled(category, name, enabled).await?;
                let status_str = if enabled { "enabled" } else { "disabled" };
                Ok(json!({
                    "status": "ok",
                    "message": format!("{} '{}' has been {}", category, name, status_str),
                    "category": category,
                    "name": name,
                    "enabled": enabled,
                }))
            }
            _ => Ok(json!({ "error": format!("Unknown action: {}", action) })),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn test_toggle_manage_schema() {
        let tool = ToggleManageTool;
        let schema = tool.schema();
        assert_eq!(schema.name, "toggle_manage");
    }

    #[test]
    fn test_toggle_manage_validate_list() {
        let tool = ToggleManageTool;
        assert!(tool.validate(&json!({"action": "list"})).is_ok());
    }

    #[test]
    fn test_toggle_manage_validate_list_default_when_missing_action() {
        let tool = ToggleManageTool;
        assert!(tool.validate(&json!({})).is_ok());
    }

    #[test]
    fn test_toggle_manage_validate_list_default_when_empty_action() {
        let tool = ToggleManageTool;
        assert!(tool.validate(&json!({"action": ""})).is_ok());
        assert!(tool.validate(&json!({"action": "   "})).is_ok());
    }

    #[test]
    fn test_toggle_manage_validate_set() {
        let tool = ToggleManageTool;
        assert!(tool
            .validate(&json!({
                "action": "set", "category": "skills", "name": "test", "enabled": false
            }))
            .is_ok());
    }

    #[test]
    fn test_toggle_manage_validate_set_missing_fields() {
        let tool = ToggleManageTool;
        assert!(tool.validate(&json!({"action": "set"})).is_err());
        assert!(tool
            .validate(&json!({"action": "set", "category": "skills"}))
            .is_err());
        assert!(tool
            .validate(&json!({"action": "set", "category": "skills", "name": "x"}))
            .is_err());
    }

    #[test]
    fn test_toggle_manage_validate_unknown_action() {
        let tool = ToggleManageTool;
        assert!(tool.validate(&json!({"action": "invalid"})).is_err());
    }

    #[test]
    fn test_load_toggles_missing_file() {
        let val = JsonToggleSettings::new("/nonexistent/toggles.json".into())
            .try_effective_store()
            .unwrap();
        assert_eq!(val, json!({"skills": {}, "tools": {}}));
    }
}
