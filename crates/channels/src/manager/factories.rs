#[cfg(any(feature = "napcat", feature = "whatsapp"))]
use blockcell_channel_api::{ChannelContext, ChannelInstance};
#[cfg(any(feature = "napcat", feature = "whatsapp"))]
use std::sync::Arc;

macro_rules! listener {
    ($name:ident, $feature:literal, $adapter:ident $(, $media:ident)?) => {
        #[cfg(feature = $feature)]
        pub(super) fn $name(ctx: blockcell_channel_api::ChannelContext) -> blockcell_channel_api::ChannelInstance {
            let channel = std::sync::Arc::new(crate::$name::$adapter::new(ctx.config, ctx.inbound $(, ctx.$media)?));
            let mut observed = ctx.shutdown.resubscribe();
            blockcell_channel_api::ChannelInstance {
                critical: false,
                sender: None,
                run: Box::pin(async move {
                    channel.run_loop(ctx.shutdown).await;
                    if matches!(observed.try_recv(), Err(tokio::sync::broadcast::error::TryRecvError::Empty)) {
                        return Err(blockcell_core::Error::Channel(format!("{} listener exited before shutdown", stringify!($name))));
                    }
                    Ok(blockcell_channel_api::ListenerExit::Shutdown)
                }),
            }
        }
    };
}

listener!(telegram, "telegram", TelegramChannel, media_dir);
listener!(feishu, "feishu", FeishuChannel, media_dir);
listener!(slack, "slack", SlackChannel, media_dir);
listener!(discord, "discord", DiscordChannel, media_dir);
listener!(dingtalk, "dingtalk", DingTalkChannel, media_dir);
listener!(wecom, "wecom", WeComChannel, media_dir);
listener!(qq, "qq", QQChannel);
listener!(weixin, "weixin", WeixinChannel);

#[cfg(feature = "napcat")]
pub(super) fn napcat(ctx: ChannelContext) -> ChannelInstance {
    let channel = Arc::new(crate::napcat::NapCatChannel::new(ctx.config, ctx.inbound));
    ChannelInstance {
        critical: true,
        sender: None,
        run: Box::pin(channel.run_loop(ctx.shutdown)),
    }
}

#[cfg(feature = "whatsapp")]
#[async_trait::async_trait]
impl blockcell_channel_api::ChannelSender for crate::whatsapp::WhatsAppChannel {
    async fn deliver(
        &self,
        message: &blockcell_core::OutboundMessage,
    ) -> blockcell_core::Result<()> {
        self.send(&message.chat_id, &message.content).await
    }
}

#[cfg(feature = "whatsapp")]
pub(super) fn whatsapp(ctx: ChannelContext) -> ChannelInstance {
    let channel = Arc::new(crate::whatsapp::WhatsAppChannel::new(
        ctx.config,
        ctx.inbound,
        ctx.media_dir,
    ));
    ChannelInstance {
        critical: true,
        sender: Some(channel.clone()),
        run: Box::pin(channel.run_loop(ctx.shutdown)),
    }
}
