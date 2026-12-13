use blockcell_core::config::ReasoningStyle;
use serde_json::{json, Value};

pub(crate) fn apply_reasoning_effort(
    body: &mut Value,
    effort: Option<&str>,
    style: ReasoningStyle,
) {
    let Some(effort) = effort else { return };
    let level = match effort.trim().to_ascii_lowercase().as_str() {
        "off" | "disabled" | "none" | "false" => None,
        "low" | "minimal" | "medium" | "mid" | "high" | "" => Some("high"),
        "xhigh" | "max" | "highest" => Some("max"),
        _ => return,
    };
    match style {
        ReasoningStyle::Disabled => {}
        ReasoningStyle::Thinking => {
            body["thinking"] =
                json!({"type": if level.is_some() { "enabled" } else { "disabled" }});
            if let Some(level) = level {
                body["reasoning_effort"] = json!(level);
            }
        }
        ReasoningStyle::NvidiaNim => {
            body["chat_template_kwargs"] = json!({"thinking": level.is_some()});
            if let Some(level) = level {
                body["chat_template_kwargs"]["reasoning_effort"] = json!(level);
            }
        }
    }
}
