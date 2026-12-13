//! # /tools 命令
//!
//! 列出所有注册工具。

use crate::commands::slash_commands::*;
use blockcell_core::CapabilityDescriptor;

/// /tools 命令 - 列出所有注册工具
pub struct ToolsCommand;

#[async_trait::async_trait]
impl SlashCommand for ToolsCommand {
    fn name(&self) -> &str {
        "tools"
    }

    fn description(&self) -> &str {
        "List all registered tools"
    }

    async fn execute(&self, _args: &str, ctx: &CommandContext) -> CommandResult {
        let content = print_tools_status(ctx);
        CommandResult::Handled(CommandResponse::markdown(content))
    }
}

/// 打印工具状态
fn print_tools_status(ctx: &CommandContext) -> String {
    use blockcell_runtime_api::toggle_settings::ToggleSettingsOps;
    let paths = &ctx.paths;
    let disabled =
        blockcell_storage::toggle_settings::JsonToggleSettings::for_paths(paths).disabled();
    let mut content = format!("🔌 **Agent tools** ({} registered)\n\n", ctx.tools.len());
    for tool in ctx.tools.iter() {
        let icon = if disabled.tools.contains(&tool.name) {
            "⏸"
        } else {
            "✅"
        };
        content.push_str(&format!("- {icon} {} — {}\n", tool.name, tool.description));
    }

    // 动态演化工具
    let cap_file = paths
        .workspace()
        .join("evolved_tools")
        .join("evolved_tools.json");
    if cap_file.exists() {
        if let Ok(file_content) = std::fs::read_to_string(&cap_file) {
            if let Ok(caps) = serde_json::from_str::<Vec<CapabilityDescriptor>>(&file_content) {
                if !caps.is_empty() {
                    let active = caps.iter().filter(|c| c.is_available()).count();
                    content.push_str(&format!(
                        "🧬 **Dynamic evolved tools** ({}, {} available)\n",
                        caps.len(),
                        active
                    ));
                    for cap in &caps {
                        let icon = match format!("{:?}", cap.status).as_str() {
                            "Active" => "✅",
                            "Available" | "Discovered" => "🟢",
                            "Loading" | "Evolving" => "⏳",
                            _ => "❌",
                        };
                        content.push_str(&format!(
                            "- {} {} v{} — {}\n",
                            icon, cap.id, cap.version, cap.description
                        ));
                    }
                    content.push('\n');
                }
            }
        }
    }

    // Core evolution 记录
    let evo_dir = paths.workspace().join("tool_evolution_records");
    if evo_dir.exists() {
        let mut evo_count = 0;
        let mut active_count = 0;
        if let Ok(entries) = std::fs::read_dir(&evo_dir) {
            for entry in entries.flatten() {
                if entry.path().extension().is_some_and(|e| e == "json") {
                    evo_count += 1;
                    if let Ok(content) = std::fs::read_to_string(entry.path()) {
                        if content.contains("\"Active\"") {
                            active_count += 1;
                        }
                    }
                }
            }
        }
        if evo_count > 0 {
            content.push_str(&format!(
                "🧬 **Core evolution**: {} records ({} active)\n\n",
                evo_count, active_count
            ));
        }
    }

    content.push_str("💡 `/skills` view skills | `capability_evolve` tool to learn new tools\n");

    content
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn test_tools_command() {
        let cmd = ToolsCommand;
        let ctx = CommandContext::test_context();

        let result = cmd.execute("", &ctx).await;
        assert!(matches!(result, CommandResult::Handled(_)));

        if let CommandResult::Handled(response) = result {
            assert!(response.content.contains("Agent tools"));
        }
    }
}
