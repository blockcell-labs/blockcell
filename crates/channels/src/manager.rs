use blockcell_channel_api::{
    ChannelContext, ChannelHealth, ChannelIdentity, ChannelSender, ChannelState, ListenerExit,
    ListenerTask,
};
use blockcell_core::{Config, Error, InboundMessage, OutboundMessage, Paths, Result};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use tokio::sync::{broadcast, mpsc};

mod factories;
pub(crate) mod plugins;
pub use plugins::{
    channel_plugin_catalog, compiled_channel_plugins, ChannelPluginInfo, CHANNEL_NAMES,
};

struct Route {
    label: String,
    config: Config,
    sender: Option<Arc<dyn ChannelSender>>,
    state: Arc<Mutex<ChannelState>>,
}

struct WorkerState(Arc<Mutex<ChannelState>>);

impl WorkerState {
    fn set(&self, state: ChannelState) {
        *self.0.lock().unwrap_or_else(|error| error.into_inner()) = state;
    }
}

impl Drop for WorkerState {
    fn drop(&mut self) {
        let mut state = self.0.lock().unwrap_or_else(|error| error.into_inner());
        if matches!(*state, ChannelState::Starting | ChannelState::Running) {
            *state = ChannelState::Failed;
        }
    }
}

pub struct ChannelManager {
    pub(crate) config: Config,
    pub(crate) paths: Paths,
    pub(crate) inbound_tx: mpsc::Sender<InboundMessage>,
    selected: HashSet<&'static str>,
    routes: HashMap<ChannelIdentity, Route>,
    prepared: bool,
    pub(crate) webhooks: std::sync::OnceLock<HashSet<&'static str>>,
}

impl ChannelManager {
    pub fn assemble(
        config: Config,
        paths: Paths,
        inbound_tx: mpsc::Sender<InboundMessage>,
        selected: &[&str],
    ) -> Self {
        let selected = compiled_channel_plugins()
            .filter(|info| selected.contains(&info.channel))
            .map(|info| info.channel)
            .collect::<HashSet<_>>();
        let mut routes = HashMap::new();
        for plugin in plugins::PLUGINS {
            let channel = plugin.info.channel;
            if !selected.contains(channel) || !(plugin.enabled)(&config) {
                continue;
            }
            for account in (plugin.accounts)(&config) {
                let identity = ChannelIdentity {
                    channel,
                    account_id: account.account_id,
                };
                routes.insert(
                    identity,
                    Route {
                        label: account.label,
                        config: account.config,
                        sender: None,
                        state: Arc::new(Mutex::new(ChannelState::Configured)),
                    },
                );
            }
        }
        Self {
            config,
            paths,
            inbound_tx,
            selected,
            routes,
            prepared: false,
            webhooks: Default::default(),
        }
    }

    pub fn is_selected(&self, channel: &str) -> bool {
        self.selected.contains(channel)
    }

    pub fn prepare_listeners(
        &mut self,
        shutdown: &broadcast::Sender<()>,
        interactive_owner: Option<&str>,
    ) -> Vec<ListenerTask> {
        if self.prepared {
            return vec![];
        }
        self.prepared = true;
        if let Some(owner) = interactive_owner {
            self.routes.retain(|identity, _| {
                self.config
                    .resolve_effective_channel_owner(
                        identity.channel,
                        identity.account_id.as_deref(),
                    )
                    .is_none_or(|bound| bound == owner)
            });
        }
        let mut tasks = Vec::new();
        let mut entries = self.routes.iter_mut().collect::<Vec<_>>();
        entries.sort_by(|left, right| left.1.label.cmp(&right.1.label));
        for (identity, route) in entries {
            let Some(factory) = plugins::find(identity.channel).and_then(|plugin| plugin.factory)
            else {
                continue;
            };
            let binding = self
                .config
                .resolve_effective_channel_owner(identity.channel, identity.account_id.as_deref());
            let owner = interactive_owner.or(binding).unwrap_or("default");
            let paths = if interactive_owner.is_some() {
                self.paths.clone()
            } else {
                self.paths.for_agent(owner)
            };
            route.config.agents.defaults.workspace =
                paths.workspace().to_string_lossy().into_owned();
            let config = route.config.clone();
            let instance = factory(ChannelContext {
                identity: identity.clone(),
                owner: owner.to_owned(),
                media_dir: paths.media_dir(),
                config,
                inbound: self.inbound_tx.clone(),
                shutdown: shutdown.subscribe(),
            });
            route.sender = instance.sender;
            let worker = WorkerState(route.state.clone());
            worker.set(ChannelState::Starting);
            tasks.push(ListenerTask {
                critical: instance.critical,
                label: route.label.clone(),
                identity: identity.clone(),
                run: Box::pin(async move {
                    worker.set(ChannelState::Running);
                    let result = instance.run.await;
                    worker.set(match &result {
                        Ok(ListenerExit::Shutdown) => ChannelState::Stopped,
                        Ok(ListenerExit::Disabled) => ChannelState::Disabled,
                        Ok(ListenerExit::NotConfigured) => ChannelState::NotConfigured,
                        Err(_) => ChannelState::Failed,
                    });
                    result
                }),
            });
        }
        tasks
    }

    fn destination(
        &self,
        msg: &OutboundMessage,
    ) -> Result<(&'static plugins::ChannelPlugin, &Route)> {
        let channel = msg.channel.as_str();
        let plugin = plugins::find(channel)
            .ok_or_else(|| Error::Channel(format!("Unknown channel '{channel}'")))?;
        if !plugin.info.compiled {
            return Err(Error::Channel(format!(
                "Channel '{channel}' is not compiled"
            )));
        }
        if !self.is_selected(channel) {
            return Err(Error::Channel(format!("Channel '{channel}' is excluded")));
        }
        if !crate::account::channel_enabled(&self.config, channel) {
            return Err(Error::Channel(format!("Channel '{channel}' is disabled")));
        }
        let account_id = (plugin.resolve)(&self.config, msg.account_id.as_deref())?;
        let identity = ChannelIdentity {
            channel: plugin.info.channel,
            account_id,
        };
        let route = self.routes.get(&identity).ok_or_else(|| {
            Error::Channel(format!(
                "No routable account for '{channel}': {} or missing default account",
                plugin.missing_config
            ))
        })?;
        Ok((plugin, route))
    }

    pub async fn dispatch_outbound_msg(&self, msg: &OutboundMessage) -> Result<()> {
        let result = self.deliver(msg).await;
        msg.acknowledge_delivery(
            result
                .as_ref()
                .map(|_| ())
                .map_err(|error| error.to_string()),
        );
        result
    }

    async fn deliver(&self, msg: &OutboundMessage) -> Result<()> {
        let (plugin, route) = self.destination(msg)?;
        if let Some(sender) = &route.sender {
            return sender.deliver(msg).await;
        }
        let media_errors = (plugin.send)(&route.config, msg).await?;
        if !media_errors.is_empty() {
            return Err(Error::Channel(format!(
                "{} attachment(s) failed; other parts may have been delivered: {}",
                media_errors.len(),
                media_errors.join("; ")
            )));
        }
        Ok(())
    }

    pub fn health(&self, channel: &str) -> ChannelHealth {
        use ChannelState::*;
        let states = self
            .routes
            .iter()
            .filter(|(id, _)| id.channel == channel)
            .map(|(_, route)| {
                *route
                    .state
                    .lock()
                    .unwrap_or_else(|error| error.into_inner())
            })
            .collect::<Vec<_>>();
        let running = states.iter().filter(|state| **state == Running).count();
        let planned = states.len();
        let state = if !plugins::find(channel).is_some_and(|plugin| plugin.info.compiled) {
            NotCompiled
        } else if !self.is_selected(channel) {
            Excluded
        } else if !crate::account::channel_enabled(&self.config, channel) {
            Disabled
        } else if planned == 0 {
            NotConfigured
        } else if running == planned {
            Running
        } else if running > 0 {
            Degraded
        } else if states.contains(&Failed) {
            Failed
        } else if states.contains(&Starting) {
            Starting
        } else if self
            .webhooks
            .get()
            .is_some_and(|active| active.contains(channel))
        {
            WebhookReady
        } else if states.iter().all(|state| *state == states[0]) {
            states[0]
        } else {
            Degraded
        };
        ChannelHealth {
            state,
            running,
            planned,
        }
    }

    pub fn get_status(&self) -> Vec<(String, bool, String)> {
        CHANNEL_NAMES
            .iter()
            .map(|&channel| {
                let health = self.health(channel);
                (
                    channel.to_owned(),
                    health.running > 0 || health.state == ChannelState::WebhookReady,
                    format!(
                        "{:?} ({}/{} running)",
                        health.state, health.running, health.planned
                    ),
                )
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use blockcell_core::config::TelegramAccountConfig;

    #[cfg(feature = "whatsapp")]
    #[tokio::test]
    async fn interactive_routes_respect_owner_and_prepare_once() {
        let mut config = Config::default();
        config.channels.whatsapp.enabled = true;
        config.channels.whatsapp.bridge_url = "ws://127.0.0.1:1".into();
        config
            .channel_owners
            .insert("whatsapp".into(), "ops".into());
        let paths = Paths::new().for_agent("ops");
        let shutdown = broadcast::channel(1).0;
        let mut manager = ChannelManager::assemble(
            config.clone(),
            paths.clone(),
            mpsc::channel(1).0,
            CHANNEL_NAMES,
        );
        let tasks = manager.prepare_listeners(&shutdown, Some("ops"));
        assert_eq!(tasks.len(), 1);
        assert!(manager.prepare_listeners(&shutdown, Some("ops")).is_empty());
        let message = OutboundMessage::new("whatsapp", "chat", "hello");
        let route = manager.destination(&message).unwrap().1;
        assert_eq!(
            route.config.agents.defaults.workspace,
            paths.workspace().to_string_lossy()
        );
        assert!(route.sender.is_some());
        drop(tasks);
        assert_eq!(manager.health("whatsapp").state, ChannelState::Failed);
        let mut other =
            ChannelManager::assemble(config, Paths::new(), mpsc::channel(1).0, CHANNEL_NAMES);
        assert!(other
            .prepare_listeners(&shutdown, Some("default"))
            .is_empty());
        assert!(other.destination(&message).is_err());
    }

    #[cfg(feature = "lark")]
    #[test]
    fn webhook_requires_enabled_selected_plugin() {
        for (enabled, selected, expected) in [
            (true, true, true),
            (true, false, false),
            (false, true, false),
        ] {
            let mut config = Config::default();
            config.channels.lark.enabled = enabled;
            config.channels.lark.app_id = "fixture".into();
            let manager = Arc::new(ChannelManager::assemble(
                config,
                Paths::new(),
                mpsc::channel(1).0,
                if selected { CHANNEL_NAMES } else { &[] },
            ));
            let _router = crate::webhook_router(manager.clone());
            assert_eq!(manager.webhooks.get().unwrap().contains("lark"), expected);
            assert_eq!(
                manager.health("lark").state == ChannelState::WebhookReady,
                expected
            );
        }
    }

    #[tokio::test]
    async fn dispatch_rejects_unavailable_destinations_without_network_io() {
        let manager =
            ChannelManager::assemble(Config::default(), Paths::new(), mpsc::channel(1).0, &[]);
        for channel in ["missing", "telegram"] {
            let msg = OutboundMessage::new(channel, "chat", "hello");
            assert!(manager.dispatch_outbound_msg(&msg).await.is_err());
        }
        let manager = ChannelManager::assemble(
            Config::default(),
            Paths::new(),
            mpsc::channel(1).0,
            CHANNEL_NAMES,
        );
        let msg = OutboundMessage::new("telegram", "chat", "hello");
        let error = manager.dispatch_outbound_msg(&msg).await.unwrap_err();
        assert!(error.to_string().contains(if cfg!(feature = "telegram") {
            "disabled"
        } else {
            "not compiled"
        }));
    }

    #[cfg(feature = "telegram")]
    #[tokio::test]
    async fn media_delivery_failure_is_reported_by_manager() {
        let mut config = Config::default();
        config.channels.telegram.enabled = true;
        config.channels.telegram.token = "fixture".into();
        let manager = ChannelManager::assemble(
            config,
            Paths::with_base(std::env::temp_dir()),
            mpsc::channel(1).0,
            CHANNEL_NAMES,
        );
        let mut msg = OutboundMessage::new("telegram", "chat", "");
        msg.media.push("/nonexistent-blockcell-r5-media.png".into());
        assert!(manager
            .dispatch_outbound_msg(&msg)
            .await
            .unwrap_err()
            .to_string()
            .contains("attachment"));
    }

    #[test]
    fn explicit_unknown_account_never_uses_base_credentials() {
        let config = Config::default();
        let plugin = plugins::find("telegram").unwrap();
        assert!((plugin.resolve)(&config, Some("missing")).is_err());
    }

    #[cfg(feature = "telegram")]
    #[test]
    fn test_config_for_outbound_telegram_account_selection() {
        let mut config = Config::default();
        config.channels.telegram.enabled = true;
        config.channels.telegram.accounts.insert(
            "default".to_string(),
            TelegramAccountConfig {
                enabled: true,
                token: "tg-default".to_string(),
                allow_from: vec!["u1".to_string()],
                proxy: None,
            },
        );
        config.channels.telegram.accounts.insert(
            "alt".to_string(),
            TelegramAccountConfig {
                enabled: true,
                token: "tg-alt".to_string(),
                allow_from: vec!["u2".to_string()],
                proxy: Some("http://proxy.local".to_string()),
            },
        );
        config.channels.telegram.default_account_id = Some("alt".to_string());
        assert_eq!(
            (plugins::find("telegram").unwrap().resolve)(&config, None)
                .unwrap()
                .as_deref(),
            Some("alt")
        );
        config.channels.telegram.default_account_id = Some("default".to_string());

        let (tx, _rx) = mpsc::channel(1);
        let manager = ChannelManager::assemble(config, Paths::new(), tx, CHANNEL_NAMES);

        let msg_default = OutboundMessage::new("telegram", "chat1", "hello");
        let send_cfg_default = manager
            .destination(&msg_default)
            .expect("default account selection should succeed")
            .1
            .config
            .clone();
        assert_eq!(send_cfg_default.channels.telegram.token, "tg-default");
        assert_eq!(send_cfg_default.channels.telegram.allow_from, vec!["u1"]);

        let mut msg_alt = OutboundMessage::new("telegram", "chat1", "hello");
        msg_alt.account_id = Some("alt".to_string());
        let send_cfg_alt = manager
            .destination(&msg_alt)
            .expect("explicit account selection should succeed")
            .1
            .config
            .clone();
        assert_eq!(send_cfg_alt.channels.telegram.token, "tg-alt");
        assert_eq!(send_cfg_alt.channels.telegram.allow_from, vec!["u2"]);
        assert_eq!(
            send_cfg_alt.channels.telegram.proxy.as_deref(),
            Some("http://proxy.local")
        );
    }

    #[test]
    fn test_get_status_uses_multi_account_listener_labels() {
        let mut config = Config::default();
        config.channels.telegram.enabled = true;
        config.channels.telegram.accounts.insert(
            "main".to_string(),
            TelegramAccountConfig {
                enabled: true,
                token: "tg-main".to_string(),
                allow_from: vec![],
                proxy: None,
            },
        );

        let (tx, _rx) = mpsc::channel(1);
        let manager = ChannelManager::assemble(config, Paths::new(), tx, CHANNEL_NAMES);
        let telegram = manager
            .get_status()
            .into_iter()
            .find(|(name, _, _)| name == "telegram")
            .expect("telegram status should exist");

        assert!(
            !telegram.1,
            "configuration alone must not indicate a running worker"
        );
        assert_eq!(
            manager.health("telegram").planned,
            usize::from(cfg!(feature = "telegram"))
        );
    }
}
