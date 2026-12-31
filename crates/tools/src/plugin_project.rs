use crate::{Tool, ToolContext, ToolSchema};
use async_trait::async_trait;
use blockcell_core::{Error, Result};
use regex::Regex;
use serde_json::{json, Value};
use std::{collections::HashSet, sync::LazyLock};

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
        .ok_or_else(|| Error::Validation("reference 的 template 必须是内置模板名".into()))
}

static CAPABILITY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"^(?:ui\.workspace|storage\.private|fs\.private|db\.sqlite|llm\.chat|dialog\.(?:file|confirm)|clipboard\.(?:read|write)|",
        r"http\.request:(?:[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?\.)+[a-z]{2,63}|mcp\.call:[a-zA-Z0-9_.-]+:[a-zA-Z0-9_.-]+)$"
    ))
    .expect("valid SDK capability pattern")
});

fn valid_text(value: &str, limit: usize) -> bool {
    static CONTROL: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"[\p{Cc}\p{Cf}]").expect("valid control pattern"));
    !value.trim().is_empty() && value.encode_utf16().count() <= limit && !CONTROL.is_match(value)
}

fn validate_spec(spec: &Value, index: usize) -> Result<()> {
    let fields = spec
        .as_object()
        .ok_or_else(|| Error::Validation(format!("plugins[{index}] 必须是插件方案对象")))?;
    if let Some(key) = fields.keys().find(|key| {
        !matches!(
            key.as_str(),
            "name" | "description" | "features" | "acceptance" | "capabilities"
        )
    }) {
        let field = if key.len() <= 40
            && key
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
        {
            key.as_str()
        } else {
            "<unknown>"
        };
        return Err(Error::Validation(format!("请移除多余字段 plugins[{index}].{field}，仅保留 name、description、features、acceptance、capabilities")));
    }
    if !spec["description"]
        .as_str()
        .is_some_and(|text| valid_text(text, 240))
    {
        return Err(Error::Validation(format!(
            "plugins[{index}].description 需为 1–240 字符的非空单行文本，不含控制或格式字符"
        )));
    }
    for (field, min, max) in [
        ("features", 1, 12),
        ("acceptance", 1, 8),
        ("capabilities", 0, 16),
    ] {
        let items = spec[field]
            .as_array()
            .filter(|items| (min..=max).contains(&items.len()))
            .ok_or_else(|| {
                Error::Validation(format!(
                    "plugins[{index}].{field} 需为 {min}–{max} 项的字符串数组"
                ))
            })?;
        for (item_index, item) in items.iter().enumerate() {
            let text = item.as_str().filter(|text| valid_text(text, 240)).ok_or_else(|| {
                Error::Validation(format!("plugins[{index}].{field}[{item_index}] 需为 1–240 字符的非空单行文本，不含控制或格式字符"))
            })?;
            if field == "capabilities" && !CAPABILITY.is_match(text) {
                return Err(Error::Validation(format!("plugins[{index}].capabilities[{item_index}] 不是有效 SDK 能力。HTTP 使用 http.request:精确小写域名，不含协议、路径或通配符；可用 action=capabilities 查询")));
            }
        }
    }
    Ok(())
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
    fn structured_creation_describes_installable_plugins_without_granting_access() {
        let weather = json!({"name":"城市天气看板","description":"查看多个城市的天气",
            "features":["城市收藏","七日预报"],"acceptance":["切换城市后曲线更新"],
            "capabilities":["ui.workspace","http.request:api.open-meteo.com"]});
        let request = json!({"action":"create","plugins":[weather]});
        assert!(PluginProjectTool.validate(&request).is_ok());
        let mut second = weather.clone();
        second["name"] = json!("翻译");
        assert!(PluginProjectTool
            .validate(&json!({"action":"create","plugins":[weather,second]}))
            .is_ok());
        for invalid in [
            json!({"action":"create","plugins":[]}),
            json!({"action":"create","plugins":[weather,weather]}),
            json!({"action":"create","plugins":[weather],"names":["其他插件"]}),
            json!({"action":"open","plugins":[weather]}),
            json!({"action":"create","plugins":[{"name":"缺少验收标准"}]}),
        ] {
            assert!(PluginProjectTool.validate(&invalid).is_err());
        }
        for (field, value) in [
            ("path", json!("../outside")),
            ("acceptance", json!([])),
            ("features", json!(["x".repeat(241)])),
            ("capabilities", json!(["http.request:*"])),
            ("capabilities", json!(["shell"])),
        ] {
            let mut invalid = request.clone();
            invalid["plugins"][0][field] = value;
            assert!(PluginProjectTool.validate(&invalid).is_err());
        }
    }

    #[test]
    fn weather_proposal_accepts_only_matching_redundant_names() {
        let weather = json!({
            "name":"城市天气看板", "description":"使用 Open-Meteo 展示真实天气",
            "features":["城市搜索", "多个关注城市", "七天预报", "折线图", "刷新", "深色模式"],
            "acceptance":["可按国家区分城市", "重启保留关注", "显示气温、湿度和风速", "显示高低温", "刷新失败提示", "跟随主题"],
            "capabilities":["ui.workspace", "storage.private", "http.request:geocoding-api.open-meteo.com", "http.request:api.open-meteo.com"]
        });
        let mut request = json!({"action":"create", "names":["城市天气看板"], "plugins":[weather], "template":"weather"});
        PluginProjectTool.validate(&request).unwrap();
        let mut second = weather.clone();
        second["name"] = json!("另一插件");
        request["plugins"] = json!([weather, second]);
        request["names"] = json!(["城市天气看板", "另一插件"]);
        PluginProjectTool.validate(&request).unwrap();
        let schema = PluginProjectTool.schema().parameters;
        assert_eq!(schema["required"], json!(["action"]));
        let fields = &schema["properties"];
        assert_eq!(fields["names"]["maxItems"], fields["plugins"]["maxItems"]);
        for names in [
            json!(["另一插件", "城市天气看板"]),
            json!(["城市天气看板"]),
            json!(null),
        ] {
            request["names"] = names;
            let error = PluginProjectTool
                .validate(&request)
                .unwrap_err()
                .to_string();
            assert!(
                error.contains("names") && error.contains("plugins"),
                "{error}"
            );
        }
    }

    #[test]
    fn invalid_proposal_identifies_the_field_for_correction() {
        let weather = json!({"name":"天气","description":"查看天气","features":["预报"],
            "acceptance":["展示七日天气"],"capabilities":["ui.workspace"]});
        for (field, value, path) in [
            ("name", json!("../weather"), "plugins[0].name"),
            ("features", json!(["预报", ""]), "plugins[0].features[1]"),
            ("acceptance", json!([]), "plugins[0].acceptance"),
            ("description", json!("\u{200b}"), "plugins[0].description"),
            (
                "capabilities",
                json!(["ui.workspace", "http.request:*"]),
                "plugins[0].capabilities[1]",
            ),
            ("path", json!("../outside"), "plugins[0].path"),
        ] {
            let mut request = json!({"action":"create", "plugins":[weather]});
            request["plugins"][0][field] = value;
            let error = PluginProjectTool
                .validate(&request)
                .unwrap_err()
                .to_string();
            assert!(error.contains(path), "{error}");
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
        let text = json!({"type":"string","minLength":1,"maxLength":240});
        let name = json!({"type":"string","minLength":1,"maxLength":40});
        ToolSchema {
            name: "plugin_project".into(),
            description: "仅用于可安装到 BlockCell Desktop 的本地工具或插件，不用于咨询、仅规划、普通网页或其他平台扩展。创建或修订提案只传 action=create 和 plugins，用用户语言列出完整方案。默认一个产品，多页面、城市、数据源均为功能；仅明确要求独立安装时分项。修改已安装插件用 open 和准确的 names；有歧义先询问。create/open 必须单独调用，等待用户点卡片确认，绝不先写文件或生成替代页面。list 展示本机列表；capabilities 查询 SDK；已绑定插件项目只可用 reference 读取模板。".into(),
            parameters: json!({"type":"object","properties":{
                "action":{"type":"string","enum":["capabilities","reference","list","create","open"],"description":"create → plugins；open → names；reference → template；list、capabilities 不加其他字段。省略无关字段。"},
                "template":{"type":"string","description":"仅 reference：内置模板名。创建提案时省略。","enum":TEMPLATES.iter().map(|item| item.name).collect::<Vec<_>>()},
                "names":{"type":"array","description":"open：仅一个已安装插件的准确名称。create 时省略；若必须提供，须与 plugins 中的 name 逐项完全一致。","maxItems":8,"minItems":1,"items":name},
                "plugins":{"type":"array","description":"仅 create：每个独立安装的插件一个对象，名称唯一。文本使用非空单行。","minItems":1,"maxItems":8,"items":{"type":"object","properties":{
                    "name":name,"description":text,
                    "features":{"type":"array","minItems":1,"maxItems":12,"items":text},
                    "acceptance":{"type":"array","description":"可观察的验收结果","minItems":1,"maxItems":8,"items":text},
                    "capabilities":{"type":"array","description":"最小建议权限，不代表授权。ui.workspace、storage.private、fs.private、db.sqlite、llm.chat、dialog.file、dialog.confirm、clipboard.read、clipboard.write、http.request:精确小写域名、mcp.call:服务:工具；未知时用 []","maxItems":16,"items":text}
                },"required":["name","description","features","acceptance","capabilities"],"additionalProperties":false}}
            },"required":["action"],"additionalProperties":false}),
        }
    }

    fn validate(&self, params: &Value) -> Result<()> {
        let action = params["action"].as_str().unwrap_or_default();
        let structured = params.get("plugins").is_some();
        if structured && action != "create" {
            return Err(Error::Validation(
                "plugins 仅用于 action=create；打开已安装插件请用 action=open 和 names".into(),
            ));
        }
        let targets = match action {
            "reference" => return reference(params).map(|_| ()),
            "capabilities" | "list" => return Ok(()),
            "open" => params["names"]
                .as_array()
                .filter(|names| names.len() == 1)
                .ok_or_else(|| {
                    Error::Validation("open 的 names 必须是包含一个已安装插件名称的数组".into())
                })?,
            "create" => params[if structured { "plugins" } else { "names" }]
                .as_array()
                .filter(|items| (1..=8).contains(&items.len()))
                .ok_or_else(|| {
                    Error::Validation(
                        "create 的 plugins 必须是包含 1–8 个完整插件方案的数组".into(),
                    )
                })?,
            _ => {
                return Err(Error::Validation(
                    "action 必须是 create、open、reference、list 或 capabilities".into(),
                ))
            }
        };
        let mut unique = HashSet::new();
        for (index, target) in targets.iter().enumerate() {
            let (field, value) = if structured {
                validate_spec(target, index)?;
                (format!("plugins[{index}].name"), &target["name"])
            } else {
                (format!("names[{index}]"), target)
            };
            let name = value.as_str().unwrap_or_default();
            if !valid_text(name, 40) || name.contains(['/', '\\', ':', '|']) {
                return Err(Error::Validation(format!(
                    "{field} 必须是 1–40 字符的非空名称，不含 / \\ : |、控制或格式字符"
                )));
            }
            if !unique.insert(name.split_whitespace().collect::<String>().to_lowercase()) {
                return Err(Error::Validation(format!(
                    "{field} 与前面的插件重名，请合并同一插件的功能，或为独立插件分别命名"
                )));
            }
        }
        if let (true, Some(names)) = (structured, params.get("names")) {
            let expected = targets.iter().map(|spec| &spec["name"]);
            if !names
                .as_array()
                .is_some_and(|items| items.iter().eq(expected))
            {
                return Err(Error::Validation("names 与 plugins 中的名称、数量或顺序不一致。核对用户需求后只提交 action=create 和完整 plugins，省略 names 和 template".into()));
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
        let mut result = json!({"proposal":params["action"],"status":"awaiting_desktop_confirmation","next":"Stop here. No files have been created. Ask the user to review the plugin card in Desktop. The installed list is shown locally, not returned to the model."});
        if let Some(plugins) = params.get("plugins") {
            result["plugins"] = plugins.clone();
        } else if let Some(names) = params.get("names") {
            result["names"] = names.clone();
        }
        Ok(result)
    }
}
