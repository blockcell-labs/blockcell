use blockcell_core::{Config, Error, OutboundMessage, Result};
use std::future::Future;
use std::pin::Pin;
#[cfg(any(
    feature = "telegram",
    feature = "feishu",
    feature = "slack",
    feature = "discord",
    feature = "dingtalk",
    feature = "wecom",
    feature = "lark",
    feature = "qq",
    feature = "napcat",
))]
use tracing::error;

use crate::account::ListenerConfig;
use blockcell_channel_api::ChannelFactory;
pub use blockcell_channel_api::ChannelPluginInfo;

type SendFuture<'a> = Pin<Box<dyn Future<Output = Result<Vec<String>>> + Send + 'a>>;

pub(crate) struct ChannelPlugin {
    pub info: ChannelPluginInfo,
    pub accounts: fn(&Config) -> Vec<ListenerConfig>,
    known_ids: fn(&Config) -> Vec<String>,
    pub enabled: fn(&Config) -> bool,
    configured: fn(&Config) -> bool,
    pub resolve: fn(&Config, Option<&str>) -> Result<Option<String>>,
    pub factory: Option<ChannelFactory>,
    pub webhook: Option<crate::webhooks::WebhookFactory>,
    pub send: for<'a> fn(&'a Config, &'a OutboundMessage) -> SendFuture<'a>,
    pub missing_config: &'static str,
}

macro_rules! present {
    (None) => {
        false
    };
    (Some) => {
        true
    };
}

macro_rules! channel_plugins {
    ($( $name:ident, $feature:literal, $accounts:ident, $send:ident, $factory:ident $(($build:path))?, $webhook:ident $(($bind:path))?, $missing:literal; )*) => {
        pub const CHANNEL_NAMES: &[&str] = &[$(stringify!($name)),*];
        pub(crate) const PLUGINS: &[ChannelPlugin] = &[$(ChannelPlugin {
            info: ChannelPluginInfo {
                id: concat!("channel.", stringify!($name)), channel: stringify!($name), compiled: cfg!(feature = $feature),
                listener: present!($factory),
                webhook: present!($webhook),
            },
            accounts: |config| {
                let mut scoped = Config::default();
                scoped.channels.$name = config.channels.$name.clone();
                crate::account::$accounts(&scoped)
            },
            known_ids: |config| {
                let mut ids = config.channels.$name.accounts.keys().cloned().collect::<Vec<_>>();
                ids.sort();
                ids
            },
            enabled: |config| config.channels.$name.enabled,
            configured: |config| {
                let mut scoped = Config::default();
                scoped.channels.$name = config.channels.$name.clone();
                scoped.channels.$name.enabled = true;
                !crate::account::$accounts(&scoped).is_empty()
            },
            resolve: |config, requested| {
                let cfg = &config.channels.$name;
                let selected = requested.or_else(|| cfg.default_account_id.as_deref().filter(|id| !id.trim().is_empty()))
                    .or_else(|| cfg.accounts.contains_key("default").then_some("default"));
                if let Some(id) = selected {
                    let account = cfg.accounts.get(id).ok_or_else(|| Error::Channel(format!("Unknown account_id '{}' for channel '{}'", id, stringify!($name))))?;
                    if !account.enabled { return Err(Error::Channel(format!("Selected {} account is disabled", stringify!($name)))); }
                }
                Ok(selected.map(str::to_owned))
            },
            #[cfg(feature = $feature)] factory: $factory $(($build))?,
            #[cfg(not(feature = $feature))] factory: None,
            #[cfg(feature = $feature)] webhook: $webhook $(($bind))?,
            #[cfg(not(feature = $feature))] webhook: None,
            send: $send,
            missing_config: $missing,
        }),*];
    };
}

channel_plugins! {
    telegram, "telegram", telegram_listener_configs, send_telegram, Some(super::factories::telegram), None, "token not set";
    whatsapp, "whatsapp", whatsapp_listener_configs, send_whatsapp, Some(super::factories::whatsapp), None, "bridge_url not set";
    feishu, "feishu", feishu_scoped_configs, send_feishu, Some(super::factories::feishu), None, "app_id not set";
    slack, "slack", slack_listener_configs, send_slack, Some(super::factories::slack), None, "bot_token not set";
    discord, "discord", discord_listener_configs, send_discord, Some(super::factories::discord), None, "bot_token not set";
    dingtalk, "dingtalk", dingtalk_listener_configs, send_dingtalk, Some(super::factories::dingtalk), None, "app_key not set";
    wecom, "wecom", wecom_listener_configs, send_wecom, Some(super::factories::wecom), Some(crate::webhooks::wecom), "corp_id not set";
    lark, "lark", lark_scoped_configs, send_lark, None, Some(crate::webhooks::lark), "app_id not set";
    qq, "qq", qq_listener_configs, send_qq, Some(super::factories::qq), Some(crate::webhooks::qq), "app_id not set";
    napcat, "napcat", napcat_listener_configs, send_napcat, Some(super::factories::napcat), None, "ws_url not set";
    weixin, "weixin", weixin_listener_configs, send_weixin, Some(super::factories::weixin), None, "token not set";
}

pub(crate) fn find(channel: &str) -> Option<&'static ChannelPlugin> {
    PLUGINS.iter().find(|plugin| plugin.info.channel == channel)
}

pub(crate) fn accounts(config: &Config, channel: &str) -> Vec<ListenerConfig> {
    find(channel)
        .map(|plugin| (plugin.accounts)(config))
        .unwrap_or_default()
}

pub(crate) fn known_ids(config: &Config, channel: &str) -> Vec<String> {
    find(channel)
        .map(|plugin| (plugin.known_ids)(config))
        .unwrap_or_default()
}

pub(crate) fn configured(config: &Config, channel: &str) -> bool {
    find(channel).is_some_and(|plugin| (plugin.configured)(config))
}

pub fn channel_plugin_catalog() -> impl Iterator<Item = ChannelPluginInfo> {
    PLUGINS.iter().map(|plugin| plugin.info)
}

pub fn compiled_channel_plugins() -> impl Iterator<Item = ChannelPluginInfo> {
    channel_plugin_catalog().filter(|plugin| plugin.compiled)
}

fn send_telegram<'a>(_send_config: &'a Config, _msg: &'a OutboundMessage) -> SendFuture<'a> {
    Box::pin(async move {
        let mut _media_errors: Vec<String> = Vec::new();
        #[cfg(feature = "telegram")]
        {
            if !_msg.media.is_empty() {
                for file_path in &_msg.media {
                    if let Err(e) =
                        crate::telegram::send_media_message(_send_config, &_msg.chat_id, file_path)
                            .await
                    {
                        error!(error = %e, file = %file_path, "Telegram: failed to send media");
                        _media_errors.push(format!("{}: {}", file_path, e));
                    }
                }
            }
            if !_msg.content.is_empty() {
                let reply_to = _msg
                    .metadata
                    .get("reply_to_message_id")
                    .and_then(|v| v.as_i64());
                crate::telegram::send_message_reply(
                    _send_config,
                    &_msg.chat_id,
                    &_msg.content,
                    reply_to,
                )
                .await?;
            }
        }
        Ok(_media_errors)
    })
}

fn send_whatsapp<'a>(_send_config: &'a Config, _msg: &'a OutboundMessage) -> SendFuture<'a> {
    Box::pin(async move {
        let mut _media_errors: Vec<String> = Vec::new();
        #[cfg(feature = "whatsapp")]
        {
            crate::whatsapp::send_message(_send_config, &_msg.chat_id, &_msg.content).await?;
        }
        Ok(_media_errors)
    })
}

fn send_feishu<'a>(_send_config: &'a Config, _msg: &'a OutboundMessage) -> SendFuture<'a> {
    Box::pin(async move {
        let mut _media_errors: Vec<String> = Vec::new();
        #[cfg(feature = "feishu")]
        {
            if !_msg.media.is_empty() {
                for file_path in &_msg.media {
                    if let Err(e) =
                        crate::feishu::send_media_message(_send_config, &_msg.chat_id, file_path)
                            .await
                    {
                        error!(error = %e, file = %file_path, "Feishu: failed to send media");
                        _media_errors.push(format!("{}: {}", file_path, e));
                    }
                }
            }
            if !_msg.content.is_empty() {
                let reply_to = _msg
                    .metadata
                    .get("reply_to_message_id")
                    .and_then(|v| v.as_str());
                if let Some(parent_id) = reply_to {
                    crate::feishu::send_reply_message(_send_config, parent_id, &_msg.content)
                        .await?;
                } else {
                    crate::feishu::send_message(_send_config, &_msg.chat_id, &_msg.content).await?;
                }
            }
        }
        Ok(_media_errors)
    })
}

fn send_slack<'a>(_send_config: &'a Config, _msg: &'a OutboundMessage) -> SendFuture<'a> {
    Box::pin(async move {
        let mut _media_errors: Vec<String> = Vec::new();
        #[cfg(feature = "slack")]
        {
            if !_msg.media.is_empty() {
                for file_path in &_msg.media {
                    if let Err(e) =
                        crate::slack::send_media_message(_send_config, &_msg.chat_id, file_path)
                            .await
                    {
                        error!(error = %e, file = %file_path, "Slack: failed to send media");
                        _media_errors.push(format!("{}: {}", file_path, e));
                    }
                }
            }
            if !_msg.content.is_empty() {
                let thread_ts = _msg.metadata.get("thread_ts").and_then(|v| v.as_str());
                crate::slack::send_message_threaded(
                    _send_config,
                    &_msg.chat_id,
                    &_msg.content,
                    thread_ts,
                )
                .await?;
            }
        }
        Ok(_media_errors)
    })
}

fn send_discord<'a>(_send_config: &'a Config, _msg: &'a OutboundMessage) -> SendFuture<'a> {
    Box::pin(async move {
        let mut _media_errors: Vec<String> = Vec::new();
        #[cfg(feature = "discord")]
        {
            if !_msg.media.is_empty() {
                for file_path in &_msg.media {
                    if let Err(e) =
                        crate::discord::send_media_message(_send_config, &_msg.chat_id, file_path)
                            .await
                    {
                        error!(error = %e, file = %file_path, "Discord: failed to send media");
                        _media_errors.push(format!("{}: {}", file_path, e));
                    }
                }
            }
            if !_msg.content.is_empty() {
                let reply_to = _msg
                    .metadata
                    .get("reply_to_message_id")
                    .and_then(|v| v.as_str());
                crate::discord::send_message_reply(
                    _send_config,
                    &_msg.chat_id,
                    &_msg.content,
                    reply_to,
                )
                .await?;
            }
        }
        Ok(_media_errors)
    })
}

fn send_dingtalk<'a>(_send_config: &'a Config, _msg: &'a OutboundMessage) -> SendFuture<'a> {
    Box::pin(async move {
        let mut _media_errors: Vec<String> = Vec::new();
        #[cfg(feature = "dingtalk")]
        {
            if !_msg.media.is_empty() {
                for file_path in &_msg.media {
                    if let Err(e) =
                        crate::dingtalk::send_media_message(_send_config, &_msg.chat_id, file_path)
                            .await
                    {
                        error!(error = %e, file = %file_path, "DingTalk: failed to send media");
                        _media_errors.push(format!("{}: {}", file_path, e));
                    }
                }
            }
            if !_msg.content.is_empty() {
                crate::dingtalk::send_message(_send_config, &_msg.chat_id, &_msg.content).await?;
            }
        }
        Ok(_media_errors)
    })
}

fn send_wecom<'a>(_send_config: &'a Config, _msg: &'a OutboundMessage) -> SendFuture<'a> {
    Box::pin(async move {
        let mut _media_errors: Vec<String> = Vec::new();
        #[cfg(feature = "wecom")]
        {
            if !_msg.media.is_empty() {
                for file_path in &_msg.media {
                    if let Err(e) =
                        crate::wecom::send_media_message(_send_config, &_msg.chat_id, file_path, "")
                            .await
                    {
                        error!(error = %e, file = %file_path, "WeCom: failed to send media");
                        _media_errors.push(format!("{}: {}", file_path, e));
                    }
                }
            }
            // Media uses aibot_send_msg, so text needs its own reply.
            // Send it even when an attachment failed.
            if !_msg.content.is_empty() {
                crate::wecom::send_message(_send_config, &_msg.chat_id, &_msg.content).await?;
            }
        }
        Ok(_media_errors)
    })
}

fn send_lark<'a>(_send_config: &'a Config, _msg: &'a OutboundMessage) -> SendFuture<'a> {
    Box::pin(async move {
        let mut _media_errors: Vec<String> = Vec::new();
        #[cfg(feature = "lark")]
        {
            if !_msg.media.is_empty() {
                for file_path in &_msg.media {
                    if let Err(e) =
                        crate::lark::send_media_message(_send_config, &_msg.chat_id, file_path)
                            .await
                    {
                        error!(error = %e, file = %file_path, "Lark: failed to send media");
                        _media_errors.push(format!("{}: {}", file_path, e));
                    }
                }
            }
            if !_msg.content.is_empty() {
                let reply_to = _msg
                    .metadata
                    .get("reply_to_message_id")
                    .and_then(|v| v.as_str());
                if let Some(parent_id) = reply_to {
                    crate::lark::send_reply_message(_send_config, parent_id, &_msg.content).await?;
                } else {
                    crate::lark::send_message(_send_config, &_msg.chat_id, &_msg.content).await?;
                }
            }
        }
        Ok(_media_errors)
    })
}

fn send_qq<'a>(_send_config: &'a Config, _msg: &'a OutboundMessage) -> SendFuture<'a> {
    Box::pin(async move {
        let mut _media_errors: Vec<String> = Vec::new();
        #[cfg(feature = "qq")]
        {
            if !_msg.media.is_empty() {
                for file_path in &_msg.media {
                    if let Err(e) =
                        crate::qq::send_media_message(_send_config, &_msg.chat_id, file_path).await
                    {
                        error!(error = %e, file = %file_path, "QQ: failed to send media");
                        _media_errors.push(format!("{}: {}", file_path, e));
                    }
                }
            }
            if !_msg.content.is_empty() {
                crate::qq::send_message(_send_config, &_msg.chat_id, &_msg.content).await?;
            }
        }
        Ok(_media_errors)
    })
}

fn send_napcat<'a>(_send_config: &'a Config, _msg: &'a OutboundMessage) -> SendFuture<'a> {
    Box::pin(async move {
        let mut _media_errors: Vec<String> = Vec::new();
        #[cfg(feature = "napcat")]
        {
            if !_msg.media.is_empty() {
                for file_path in &_msg.media {
                    if let Err(e) = crate::napcat::send_media_message(
                        _send_config,
                        &_msg.chat_id,
                        "",
                        std::slice::from_ref(file_path),
                    )
                    .await
                    {
                        error!(error = %e, file = %file_path, "NapCatQQ: failed to send media");
                        _media_errors.push(format!("{}: {}", file_path, e));
                    }
                }
            }
            if !_msg.content.is_empty() {
                crate::napcat::send_message(_send_config, &_msg.chat_id, &_msg.content).await?;
            }
        }
        Ok(_media_errors)
    })
}

fn send_weixin<'a>(_send_config: &'a Config, _msg: &'a OutboundMessage) -> SendFuture<'a> {
    Box::pin(async move {
        let mut _media_errors: Vec<String> = Vec::new();
        #[cfg(feature = "weixin")]
        {
            if !_msg.content.is_empty() {
                let context_token = _msg
                    .metadata
                    .get("context_token")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                crate::weixin::send_message_with_context(
                    _send_config,
                    &_msg.chat_id,
                    &_msg.content,
                    context_token,
                )
                .await?;
            }
        }
        Ok(_media_errors)
    })
}

#[cfg(test)]
mod tests;
