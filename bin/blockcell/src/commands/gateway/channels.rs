use super::*;
use blockcell_channels::account::known_account_ids;
use blockcell_core::config::{parse_json5_value_preserving_env, stringify_json5_pretty};

const SUPPORTED_OWNER_CHANNELS: &[&str] = blockcell_channels::CHANNEL_NAMES;

// ---------------------------------------------------------------------------
// Channels status endpoint
// ---------------------------------------------------------------------------

/// GET /v1/channels/status — connection status for all configured channels
pub(super) async fn handle_channels_status(State(state): State<GatewayState>) -> impl IntoResponse {
    let statuses = state.channel_manager.get_status();
    let channels: Vec<serde_json::Value> = statuses
        .into_iter()
        .map(|(name, active, detail)| {
            serde_json::json!({
                "name": name,
                "health": state.channel_manager.health(&name),
                "selected": state.channel_manager.is_selected(&name),
                "active": active,
                "detail": detail,
            })
        })
        .collect();
    Json(serde_json::json!({ "channels": channels }))
}

// ---------------------------------------------------------------------------
// Channels list
// ---------------------------------------------------------------------------

pub(super) async fn handle_channels_list(State(state): State<GatewayState>) -> impl IntoResponse {
    let config = state.load_config_or_snapshot();
    let raw = serde_json::json!(config.channels);
    let channels = blockcell_channels::channel_plugin_catalog()
        .map(|plugin| {
            let id = plugin.channel;
            let schema = blockcell_channels::schema::channel_schema(id);
            let channel = &raw[id];
            let accounts = channel["accounts"]
                .as_object()
                .into_iter()
                .flatten()
                .map(|(key, value)| (key.clone(), schema.account_values(value)))
                .collect::<std::collections::BTreeMap<_, _>>();
            let listeners = blockcell_channels::account::listener_labels(&config, id);
            serde_json::json!({
                "id": id,
                "pluginId": plugin.id,
                "compiled": plugin.compiled,
                "listener": plugin.listener,
                "webhook": plugin.webhook,
                "selected": state.channel_manager.is_selected(id),
                "health": state.channel_manager.health(id),
                "name": schema.name,
                "icon": id,
                "doc": format!("docs/channels/zh/{}", schema.doc),
                "configured": blockcell_channels::account::channel_configured(&config, id),
                "enabled": blockcell_channels::account::channel_enabled(&config, id),
                "ownerAgent": config.channel_owners.get(id).cloned().unwrap_or_default(),
                "accountOwners": config.channel_account_owners.get(id).cloned().unwrap_or_default(),
                "defaultAccountId": channel["defaultAccountId"].as_str().unwrap_or_default(),
                "accounts": accounts.keys().collect::<Vec<_>>(),
                "accountValues": accounts,
                "accountFields": schema.account_fields,
                "listeners": listeners,
                "listenerCount": listeners.len(),
                "fields": schema.field_values(channel),
            })
        })
        .collect::<Vec<_>>();
    Json(serde_json::json!({ "channels": channels, "agentIds": config.known_agent_ids() }))
}

/// PUT /v1/channels/:id — update channel config fields
#[derive(Deserialize)]
pub(super) struct ChannelUpdateRequest {
    fields: serde_json::Map<String, serde_json::Value>,
    enabled: Option<bool>,
}

fn apply_channel_fields(
    root: &mut serde_json::Value,
    channel_id: &str,
    fields: &serde_json::Map<String, serde_json::Value>,
    enabled: Option<bool>,
) -> anyhow::Result<()> {
    let channels = root
        .get_mut("channels")
        .and_then(|value| value.as_object_mut())
        .ok_or_else(|| anyhow::anyhow!("no channels section in config"))?;
    let channel = channels
        .entry(channel_id)
        .or_insert_with(|| serde_json::json!({}));
    let obj = channel
        .as_object_mut()
        .ok_or_else(|| anyhow::anyhow!("invalid channel config for '{}'", channel_id))?;

    use blockcell_channels::schema::{channel_schema, FieldKind};
    let plugin = blockcell_channels::channel_plugin_catalog()
        .find(|plugin| plugin.channel == channel_id)
        .ok_or_else(|| anyhow::anyhow!("Unsupported channel '{}'", channel_id))?;
    let schema = channel_schema(plugin.channel);
    for (key, value) in fields {
        let spec = schema
            .fields
            .iter()
            .find(|field| field.key == key)
            .ok_or_else(|| anyhow::anyhow!("Unsupported field '{}'", key))?;
        if value.as_str() == Some(blockcell_core::config::SECRET_MASK) {
            continue;
        }
        let coerced = match spec.kind {
            FieldKind::Optional if value.as_str() == Some("") => serde_json::Value::Null,
            FieldKind::List if value.is_string() => serde_json::json!(value
                .as_str()
                .unwrap_or_default()
                .split(',')
                .map(str::trim)
                .filter(|item| !item.is_empty())
                .collect::<Vec<_>>()),
            FieldKind::Number if value.is_string() => {
                let number = value
                    .as_str()
                    .unwrap_or_default()
                    .trim()
                    .parse::<i64>()
                    .map_err(|_| anyhow::anyhow!("Invalid number for '{}'", key))?;
                serde_json::json!(number)
            }
            _ => value.clone(),
        };
        obj.insert(key.clone(), coerced);
    }
    if let Some(enabled) = enabled {
        obj.insert("enabled".to_string(), serde_json::json!(enabled));
    }
    for key in [
        "bot_token",
        "app_token",
        "app_id",
        "app_secret",
        "app_key",
        "corp_id",
        "corp_secret",
        "agent_id",
        "bridge_url",
        "allow_from",
        "poll_interval_secs",
        "encrypt_key",
        "verification_token",
        "robot_code",
        "callback_token",
        "encoding_aes_key",
    ] {
        obj.remove(key);
    }
    Ok(())
}

pub(super) async fn handle_channel_update(
    State(state): State<GatewayState>,
    AxumPath(channel_id): AxumPath<String>,
    Json(req): Json<ChannelUpdateRequest>,
) -> impl IntoResponse {
    state
        .config_transaction(move |path| {
            let mut root = parse_json5_value_preserving_env(&std::fs::read_to_string(path)?)?;
            apply_channel_fields(&mut root, &channel_id, &req.fields, req.enabled)?;
            crate::commands::host_config::save_raw(path, &stringify_json5_pretty(&root)?)?;
            Ok(serde_json::json!({"status":"ok", "channel":channel_id}))
        })
        .await
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ChannelConfigUpdateRequest {
    fields: serde_json::Map<String, serde_json::Value>,
    enabled: Option<bool>,
    accounts: serde_json::Value,
    #[serde(default)]
    default_account_id: String,
    owner_agent: Option<String>,
    #[serde(default)]
    account_owners: HashMap<String, String>,
}

fn apply_channel_config_update(
    cfg: &mut Config,
    channel: &str,
    req: &ChannelConfigUpdateRequest,
) -> anyhow::Result<()> {
    if !SUPPORTED_OWNER_CHANNELS.contains(&channel) {
        anyhow::bail!("Unsupported channel '{}'", channel);
    }
    let mut root = serde_json::to_value(&*cfg)?;
    apply_channel_fields(&mut root, channel, &req.fields, req.enabled)?;
    let channel_value = root
        .get_mut("channels")
        .and_then(|value| value.get_mut(channel))
        .and_then(|value| value.as_object_mut())
        .ok_or_else(|| anyhow::anyhow!("invalid channel config for '{}'", channel))?;
    let previous = channel_value
        .get("accounts")
        .and_then(serde_json::Value::as_object);
    let mut accounts = serde_json::Map::new();
    for (id, patch) in req
        .accounts
        .as_object()
        .ok_or_else(|| anyhow::anyhow!("Invalid accounts"))?
    {
        let patch = patch
            .as_object()
            .ok_or_else(|| anyhow::anyhow!("Invalid account"))?;
        let original = patch
            .get("_originalId")
            .and_then(serde_json::Value::as_str)
            .unwrap_or(id);
        let mut row = previous
            .and_then(|rows| rows.get(original))
            .and_then(serde_json::Value::as_object)
            .cloned()
            .unwrap_or_default();
        for (key, value) in patch {
            if key == "_originalId" || value.as_str() == Some(blockcell_core::config::SECRET_MASK) {
                continue;
            }
            row.insert(key.clone(), value.clone());
        }
        accounts.insert(id.clone(), serde_json::Value::Object(row));
    }
    channel_value.insert("accounts".into(), serde_json::Value::Object(accounts));
    channel_value.insert(
        "defaultAccountId".to_string(),
        if req.default_account_id.trim().is_empty() {
            serde_json::Value::Null
        } else {
            serde_json::json!(req.default_account_id.trim())
        },
    );

    let mut next: Config = serde_json::from_value(root)?;
    let default_id = req.default_account_id.trim();
    let known_accounts = known_account_ids(&next, channel);
    if !default_id.is_empty() && !known_accounts.iter().any(|id| id == default_id) {
        anyhow::bail!(
            "Default account '{}' is not defined for channel '{}'",
            default_id,
            channel
        );
    }

    clear_owner_binding(&mut next, channel, None)?;
    if let Some(owner) = req
        .owner_agent
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        set_owner_binding(&mut next, channel, None, owner)?;
    }
    next.channel_account_owners.remove(channel);
    for (account_id, owner) in &req.account_owners {
        let owner = owner.trim();
        if !owner.is_empty() {
            set_owner_binding(&mut next, channel, Some(account_id), owner)?;
        }
    }
    *cfg = next;
    Ok(())
}

pub(super) async fn handle_channel_config_update(
    State(state): State<GatewayState>,
    AxumPath(channel): AxumPath<String>,
    Json(req): Json<ChannelConfigUpdateRequest>,
) -> impl IntoResponse {
    state
        .update_config(move |config| {
            apply_channel_config_update(config, &channel, &req)?;
            Ok(serde_json::json!({"status":"ok", "channel":channel}))
        })
        .await
}

fn channel_owner_bindings_payload(cfg: &Config) -> serde_json::Value {
    serde_json::json!({
        "channelOwners": &cfg.channel_owners,
        "channelAccountOwners": &cfg.channel_account_owners,
    })
}

fn set_owner_binding(
    cfg: &mut Config,
    channel: &str,
    account_id: Option<&str>,
    agent: &str,
) -> anyhow::Result<serde_json::Value> {
    if !SUPPORTED_OWNER_CHANNELS.contains(&channel) {
        anyhow::bail!("Unsupported channel '{}'", channel);
    }
    if !cfg.agent_exists(agent) {
        anyhow::bail!(
            "Agent '{}' does not exist in agents.list (or default fallback)",
            agent
        );
    }

    if let Some(account_id) = account_id.map(str::trim).filter(|value| !value.is_empty()) {
        let known_accounts = known_account_ids(cfg, channel);
        if !known_accounts.iter().any(|id| id == account_id) {
            anyhow::bail!(
                "Account '{}' is not defined under channels.{}.accounts.",
                account_id,
                channel
            );
        }
        cfg.channel_account_owners
            .entry(channel.to_string())
            .or_default()
            .insert(account_id.to_string(), agent.to_string());
        Ok(serde_json::json!({
            "status": "ok",
            "channel": channel,
            "accountId": account_id,
            "agent": agent,
        }))
    } else {
        cfg.channel_owners
            .insert(channel.to_string(), agent.to_string());
        Ok(serde_json::json!({
            "status": "ok",
            "channel": channel,
            "agent": agent,
        }))
    }
}

fn clear_owner_binding(
    cfg: &mut Config,
    channel: &str,
    account_id: Option<&str>,
) -> anyhow::Result<serde_json::Value> {
    if !SUPPORTED_OWNER_CHANNELS.contains(&channel) {
        anyhow::bail!("Unsupported channel '{}'", channel);
    }

    if let Some(account_id) = account_id.map(str::trim).filter(|value| !value.is_empty()) {
        if let Some(bindings) = cfg.channel_account_owners.get_mut(channel) {
            bindings.remove(account_id);
            if bindings.is_empty() {
                cfg.channel_account_owners.remove(channel);
            }
        }
        Ok(serde_json::json!({
            "status": "ok",
            "channel": channel,
            "accountId": account_id,
        }))
    } else {
        cfg.channel_owners.remove(channel);
        Ok(serde_json::json!({ "status": "ok", "channel": channel }))
    }
}

/// GET /v1/channel-owners — list channel -> agent owner bindings
pub(super) async fn handle_channel_owners_get(
    State(state): State<GatewayState>,
) -> impl IntoResponse {
    let cfg = state.load_config_or_snapshot();
    Json(channel_owner_bindings_payload(&cfg))
}

#[derive(Deserialize)]
pub(super) struct ChannelOwnerUpdateRequest {
    #[serde(alias = "agentId")]
    agent: String,
}

/// PUT /v1/channel-owners/:channel — set channel-level owner binding
pub(super) async fn handle_channel_owner_put(
    State(state): State<GatewayState>,
    AxumPath(channel): AxumPath<String>,
    Json(req): Json<ChannelOwnerUpdateRequest>,
) -> impl IntoResponse {
    state
        .update_config(move |config| set_owner_binding(config, &channel, None, &req.agent))
        .await
}

/// PUT /v1/channel-owners/:channel/accounts/:account_id — set account-level owner binding
pub(super) async fn handle_channel_account_owner_put(
    State(state): State<GatewayState>,
    AxumPath((channel, account_id)): AxumPath<(String, String)>,
    Json(req): Json<ChannelOwnerUpdateRequest>,
) -> impl IntoResponse {
    state
        .update_config(move |config| {
            set_owner_binding(config, &channel, Some(&account_id), &req.agent)
        })
        .await
}

/// DELETE /v1/channel-owners/:channel — clear channel-level owner binding
pub(super) async fn handle_channel_owner_delete(
    State(state): State<GatewayState>,
    AxumPath(channel): AxumPath<String>,
) -> impl IntoResponse {
    state
        .update_config(move |config| clear_owner_binding(config, &channel, None))
        .await
}

/// DELETE /v1/channel-owners/:channel/accounts/:account_id — clear account-level owner binding
pub(super) async fn handle_channel_account_owner_delete(
    State(state): State<GatewayState>,
    AxumPath((channel, account_id)): AxumPath<(String, String)>,
) -> impl IntoResponse {
    state
        .update_config(move |config| clear_owner_binding(config, &channel, Some(&account_id)))
        .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_channel_owner_bindings_payload_includes_account_overrides() {
        let mut cfg = Config::default();
        cfg.channel_owners
            .insert("telegram".to_string(), "default".to_string());
        cfg.channel_account_owners.insert(
            "telegram".to_string(),
            std::collections::HashMap::from([("bot2".to_string(), "ops".to_string())]),
        );

        let payload = channel_owner_bindings_payload(&cfg);
        assert_eq!(
            payload["channelOwners"]["telegram"],
            serde_json::json!("default")
        );
        assert_eq!(
            payload["channelAccountOwners"]["telegram"]["bot2"],
            serde_json::json!("ops")
        );
    }

    #[test]
    fn test_set_owner_binding_updates_account_override() {
        let mut cfg = Config::default();
        cfg.agents
            .list
            .push(blockcell_core::config::AgentProfileConfig {
                id: "ops".to_string(),
                enabled: true,
                ..Default::default()
            });
        cfg.channels.telegram.accounts.insert(
            "bot2".to_string(),
            blockcell_core::config::TelegramAccountConfig {
                enabled: true,
                token: "tg-bot2".to_string(),
                allow_from: vec![],
                proxy: None,
            },
        );

        let payload = set_owner_binding(&mut cfg, "telegram", Some("bot2"), "ops").unwrap();
        assert_eq!(
            cfg.resolve_channel_account_owner("telegram", "bot2"),
            Some("ops")
        );
        assert_eq!(payload["accountId"], serde_json::json!("bot2"));
        assert_eq!(payload["agent"], serde_json::json!("ops"));
    }

    #[test]
    fn test_clear_owner_binding_removes_account_override() {
        let mut cfg = Config::default();
        cfg.channel_account_owners.insert(
            "telegram".to_string(),
            std::collections::HashMap::from([("bot2".to_string(), "ops".to_string())]),
        );

        let payload = clear_owner_binding(&mut cfg, "telegram", Some("bot2")).unwrap();
        assert_eq!(cfg.resolve_channel_account_owner("telegram", "bot2"), None);
        assert_eq!(payload["accountId"], serde_json::json!("bot2"));
    }

    #[test]
    fn masked_account_rename_preserves_credentials_and_inherited_settings() {
        let mut cfg = Config::default();
        cfg.channels.weixin.token = "legacy".into();
        cfg.channels.weixin.accounts.insert(
            "old".into(),
            serde_json::from_value(serde_json::json!({
                "enabled": true, "token": "private", "allowFrom": ["alice"]
            }))
            .unwrap(),
        );
        let request = serde_json::from_value(serde_json::json!({
            "fields": {"token": blockcell_core::config::SECRET_MASK},
            "accounts": {"new": {"_originalId":"old", "token":blockcell_core::config::SECRET_MASK}},
            "defaultAccountId": "new"
        }))
        .unwrap();
        apply_channel_config_update(&mut cfg, "weixin", &request).unwrap();
        assert_eq!(cfg.channels.weixin.token, "legacy");
        assert_eq!(cfg.channels.weixin.accounts["new"].token, "private");
        assert_eq!(cfg.channels.weixin.accounts["new"].allow_from, ["alice"]);
        assert!(!cfg.channels.weixin.accounts.contains_key("old"));
    }

    #[test]
    fn schema_converts_server_port_and_keeps_special_config() {
        let mut root = serde_json::json!({"channels":{"napcat":{"groupResponseMode":"mention"}}});
        let fields = serde_json::Map::from_iter([("serverPort".into(), serde_json::json!("8081"))]);
        apply_channel_fields(&mut root, "napcat", &fields, None).unwrap();
        assert_eq!(root["channels"]["napcat"]["serverPort"], 8081);
        assert_eq!(root["channels"]["napcat"]["groupResponseMode"], "mention");
    }

    #[test]
    fn test_apply_channel_config_update_changes_all_related_settings_together() {
        let mut cfg = Config::default();
        cfg.agents
            .list
            .push(blockcell_core::config::AgentProfileConfig {
                id: "ops".to_string(),
                enabled: true,
                ..Default::default()
            });
        let request = ChannelConfigUpdateRequest {
            fields: serde_json::Map::from_iter([
                ("token".to_string(), serde_json::json!("secret")),
                ("proxy".to_string(), serde_json::json!("")),
            ]),
            enabled: Some(true),
            accounts: serde_json::json!({
                "bot2": { "enabled": true, "token": "second", "allowFrom": [], "proxy": null }
            }),
            default_account_id: "bot2".to_string(),
            owner_agent: Some("ops".to_string()),
            account_owners: std::collections::HashMap::from([(
                "bot2".to_string(),
                "ops".to_string(),
            )]),
        };

        apply_channel_config_update(&mut cfg, "telegram", &request).unwrap();

        assert!(cfg.channels.telegram.enabled);
        assert_eq!(cfg.channels.telegram.token, "secret");
        assert_eq!(
            cfg.channels.telegram.default_account_id.as_deref(),
            Some("bot2")
        );
        assert!(cfg.channels.telegram.accounts.contains_key("bot2"));
        assert_eq!(cfg.resolve_channel_owner("telegram"), Some("ops"));
        assert_eq!(
            cfg.resolve_channel_account_owner("telegram", "bot2"),
            Some("ops")
        );
    }

    #[test]
    fn test_apply_channel_config_update_rejects_unknown_default_before_mutating() {
        let mut cfg = Config::default();
        let before = serde_json::to_value(&cfg).unwrap();
        let request = ChannelConfigUpdateRequest {
            fields: serde_json::Map::new(),
            enabled: Some(true),
            accounts: serde_json::json!({}),
            default_account_id: "missing".to_string(),
            owner_agent: None,
            account_owners: std::collections::HashMap::new(),
        };

        assert!(apply_channel_config_update(&mut cfg, "telegram", &request).is_err());
        assert_eq!(serde_json::to_value(&cfg).unwrap(), before);
    }
}
