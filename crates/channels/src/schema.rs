use serde::Serialize;
use serde_json::{json, Value};

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum FieldKind {
    Text,
    Optional,
    Number,
    List,
}

#[derive(Clone, Copy, Serialize)]
pub struct ChannelField {
    pub key: &'static str,
    pub label: &'static str,
    pub kind: FieldKind,
    pub secret: bool,
}

impl ChannelField {
    fn display_value(&self, raw: &Value) -> String {
        let value = &raw[self.key];
        match value {
            Value::String(text)
                if !text.is_empty()
                    && (self.secret
                        || (matches!(self.key, "proxy" | "bridgeUrl" | "wsUrl")
                            && text.contains(['@', '?', '#']))) =>
            {
                blockcell_core::config::SECRET_MASK.to_owned()
            }
            Value::String(text) => text.clone(),
            Value::Number(number) => number.to_string(),
            Value::Array(items) => items
                .iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join(","),
            _ => String::new(),
        }
    }
}

pub struct ChannelSchema {
    pub name: &'static str,
    pub doc: &'static str,
    pub fields: Vec<ChannelField>,
    pub account_fields: Vec<ChannelField>,
}

impl ChannelSchema {
    pub fn field_values(&self, raw: &Value) -> Value {
        Value::Array(
            self.fields
                .iter()
                .map(|field| {
                    let mut item = json!(field);
                    item["value"] = json!(field.display_value(raw));
                    item
                })
                .collect(),
        )
    }

    pub fn account_values(&self, raw: &Value) -> Value {
        let mut values = json!({"enabled": raw["enabled"].as_bool().unwrap_or(false)});
        for field in &self.account_fields {
            values[field.key] = json!(field.display_value(raw));
        }
        values
    }
}

fn field(key: &'static str, label: &'static str, kind: FieldKind) -> ChannelField {
    ChannelField {
        key,
        label,
        kind,
        secret: false,
    }
}

fn text(key: &'static str, label: &'static str) -> ChannelField {
    field(key, label, FieldKind::Text)
}

fn secret(key: &'static str, label: &'static str) -> ChannelField {
    ChannelField {
        secret: true,
        ..text(key, label)
    }
}

pub fn channel_schema(channel: &'static str) -> ChannelSchema {
    use FieldKind::{List, Number, Optional};
    let proxy = field("proxy", "Proxy (可选)", Optional);
    let channels = field("channels", "Channel IDs (逗号分隔)", List);
    let interval = field("pollIntervalSecs", "轮询间隔 (秒)", Number);
    let app_id = text("appId", "App ID");
    let app_secret = secret("appSecret", "App Secret");
    let bot_token = secret("botToken", "Bot Token");
    let (name, doc, fields) = match channel {
        "telegram" => (
            "Telegram",
            "01_telegram.md",
            vec![secret("token", "Bot Token"), proxy],
        ),
        "discord" => ("Discord", "02_discord.md", vec![bot_token, channels]),
        "slack" => (
            "Slack",
            "03_slack.md",
            vec![
                bot_token,
                secret("appToken", "App Token"),
                channels,
                interval,
            ],
        ),
        "feishu" | "lark" => {
            let (name, doc) = if channel == "feishu" {
                ("飞书", "04_feishu.md")
            } else {
                ("Lark (飞书国际版)", "08_lark.md")
            };
            (
                name,
                doc,
                vec![
                    app_id,
                    app_secret,
                    secret("encryptKey", "Encrypt Key"),
                    secret("verificationToken", "Verification Token"),
                ],
            )
        }
        "dingtalk" => (
            "钉钉",
            "05_dingtalk.md",
            vec![
                text("appKey", "App Key"),
                app_secret,
                text("robotCode", "Robot Code"),
            ],
        ),
        "wecom" => (
            "企业微信",
            "06_wecom.md",
            vec![
                text("mode", "Mode"),
                text("corpId", "Corp ID"),
                secret("corpSecret", "Corp Secret"),
                field("agentId", "Agent ID", Number),
                text("botId", "Bot ID"),
                secret("botSecret", "Bot Secret"),
                secret("callbackToken", "Callback Token"),
                secret("encodingAesKey", "EncodingAESKey"),
                interval,
                text("wsUrl", "WebSocket URL"),
                field("pingIntervalSecs", "Ping interval (s)", Number),
            ],
        ),
        "whatsapp" => (
            "WhatsApp",
            "07_whatsapp.md",
            vec![text("bridgeUrl", "Bridge URL")],
        ),
        "qq" => (
            "QQ频道",
            "09_qq.md",
            vec![
                app_id,
                app_secret,
                text("environment", "Environment (production/sandbox)"),
                text("mode", "Mode"),
            ],
        ),
        "napcat" => (
            "NapCatQQ",
            "10_napcatqq.md",
            vec![
                text("mode", "连接模式 (client/server)"),
                text("wsUrl", "WebSocket URL (client模式)"),
                secret("accessToken", "Access Token"),
                text("serverHost", "Server Host"),
                field("serverPort", "服务端口 (server模式)", Number),
                text("serverPath", "Server Path"),
            ],
        ),
        "weixin" => (
            "微信",
            "11_weixin.md",
            vec![secret("token", "Token"), proxy],
        ),
        _ => (channel, "", Vec::new()),
    };
    let mut account_fields = fields.clone();
    account_fields.push(field("allowFrom", "allowFrom", List));
    if channel == "napcat" {
        account_fields.push(field("allowGroups", "allowGroups", List));
        account_fields.push(field("blockFrom", "blockFrom", List));
    }
    ChannelSchema {
        name,
        doc,
        fields,
        account_fields,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_has_editable_schemas_even_when_not_compiled() {
        let config = blockcell_core::Config::default();
        let channels = serde_json::to_value(config.channels).unwrap();
        for plugin in crate::channel_plugin_catalog() {
            let schema = channel_schema(plugin.channel);
            assert!(!schema.fields.is_empty(), "{}", plugin.id);
            assert!(!schema.doc.is_empty());
            for field in &schema.fields {
                assert!(
                    channels[plugin.channel].get(field.key).is_some(),
                    "{}:{}",
                    plugin.id,
                    field.key
                );
            }
        }
    }

    #[test]
    fn projection_masks_credentials_and_excludes_unlisted_fields() {
        let schema = channel_schema("wecom");
        let raw = serde_json::json!({"botSecret":"private", "corpSecret":"", "extra":"private"});
        let values = schema.account_values(&raw);
        assert_eq!(values["botSecret"], blockcell_core::config::SECRET_MASK);
        assert_eq!(values["corpSecret"], "");
        assert!(!values.to_string().contains("private"));
        assert!(!schema.field_values(&raw).to_string().contains("private"));
    }
}
