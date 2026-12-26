use crate::{Tool, ToolContext, ToolSchema};
use async_trait::async_trait;
use blockcell_core::{Error, Result};
use serde_json::{json, Value};

pub(crate) struct PluginProjectTool;

struct Template {
    name: &'static str,
    manifest: &'static str,
    script: &'static str,
    style: &'static str,
}

macro_rules! template {
    ($name:literal) => {
        Template {
            name: $name,
            manifest: include_str!(concat!(
                "../../../desktop/examples/templates/",
                $name,
                "/manifest.json"
            )),
            script: include_str!(concat!(
                "../../../desktop/examples/templates/",
                $name,
                "/main.js"
            )),
            style: include_str!(concat!(
                "../../../desktop/examples/templates/",
                $name,
                "/styles.css"
            )),
        }
    };
}

const TEMPLATES: &[Template] = &[
    template!("weather"),
    template!("stocks"),
    template!("notes"),
    template!("translate"),
    template!("ledger"),
    template!("tools"),
];

fn reference(params: &Value) -> Result<&'static Template> {
    TEMPLATES
        .iter()
        .find(|item| params["template"] == item.name)
        .ok_or_else(|| Error::Validation("请选择内置插件模板".into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn references_are_fixed_read_only_examples() {
        for name in ["weather", "stocks", "notes", "translate", "ledger", "tools"] {
            assert!(PluginProjectTool
                .validate(&json!({"action":"reference","template":name}))
                .is_ok());
        }
        for name in ["../weather", "", "unknown"] {
            assert!(PluginProjectTool
                .validate(&json!({"action":"reference","template":name}))
                .is_err());
        }
    }

    #[test]
    fn plugin_project_accepts_only_named_proposals() {
        for invalid in [
            json!({"action":"create","names":[]}),
            json!({"action":"open","names":["../secret"]}),
            json!({"action":"install"}),
            json!({"action":"create","names":["天气","天气"]}),
        ] {
            assert!(PluginProjectTool.validate(&invalid).is_err());
        }
        assert!(PluginProjectTool
            .validate(&json!({"action":"create","names":["天气","翻译"]}))
            .is_ok());
        assert!(PluginProjectTool
            .validate(&json!({"action":"capabilities"}))
            .is_ok());
        assert!(PluginProjectTool
            .validate(&json!({"action":"list"}))
            .is_ok());
    }
}

#[async_trait]
impl Tool for PluginProjectTool {
    fn coding_exposure(&self) -> crate::base_packs::CodingExposure {
        crate::base_packs::CodingExposure::primary()
    }

    fn schema(&self) -> ToolSchema {
        ToolSchema {
            name: "plugin_project".into(),
            description: "BlockCell Desktop 插件开发: capabilities queries SDK; reference reads one bundled template without confirmation. list/create/open propose Desktop actions. Bound plugin projects may only use reference. Never writes files or grants access.".into(),
            parameters: json!({"type":"object","properties":{
                "action":{"type":"string","enum":["capabilities","reference","list","create","open"]},
                "template":{"type":"string","enum":TEMPLATES.iter().map(|item| item.name).collect::<Vec<_>>()},
                "names":{"type":"array","maxItems":8,"items":{"type":"string","maxLength":40}}
            },"required":["action"],"additionalProperties":false}),
        }
    }

    fn validate(&self, params: &Value) -> Result<()> {
        let invalid =
            || Error::Validation("请提供 1–8 个独立插件名称，修改时只指定一个已安装插件".into());
        let action = params["action"].as_str().ok_or_else(invalid)?;
        if action == "reference" {
            return reference(params).map(|_| ());
        }
        if matches!(action, "capabilities" | "list") {
            return Ok(());
        }
        let names = params["names"].as_array().ok_or_else(invalid)?;
        if !matches!(action, "create" | "open")
            || !(1..=8).contains(&names.len())
            || (action == "open" && names.len() != 1)
        {
            return Err(invalid());
        }
        let mut unique = std::collections::HashSet::new();
        for value in names {
            let name = value.as_str().ok_or_else(invalid)?;
            if name.trim().is_empty()
                || name.chars().count() > 40
                || name.contains(['/', '\\', ':', '|'])
                || name.chars().any(char::is_control)
                || !unique.insert(name.trim().to_lowercase())
            {
                return Err(invalid());
            }
        }
        Ok(())
    }

    async fn execute(&self, ctx: ToolContext, params: Value) -> Result<Value> {
        self.validate(&params)?;
        if ctx.channel != "ws" {
            return Err(Error::Tool("请在 Desktop 对话中使用插件项目".into()));
        }
        if params["action"] == "reference" {
            let item = reference(&params)?;
            return Ok(json!({"template":item.name,"manifest.json":item.manifest,
                "main.js":item.script,"styles.css":item.style}));
        }
        if params["action"] == "capabilities" {
            return Ok(serde_json::from_str(include_str!(
                "../../../desktop/plugin-sdk/capabilities.json"
            ))
            .expect("valid desktop SDK catalog"));
        }
        Ok(
            json!({"proposal":params["action"],"names":params["names"],"status":"awaiting_desktop_confirmation","next":"Stop here. No files have been created. Ask the user to review the plugin card in Desktop. The installed list is shown locally, not returned to the model."}),
        )
    }
}
