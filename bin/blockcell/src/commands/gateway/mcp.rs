use super::{secure_eq, Config, GatewayState, Json, Paths, State};
use anyhow::{anyhow, ensure, Context};
use blockcell_core::{
    config::AgentProfileConfig,
    file_store::atomic_write,
    mcp_config::{valid_mcp_server_name, McpResolvedConfig, McpRootConfig, McpServerDefinition},
};
use blockcell_tools::mcp::{client::McpClient, live::LiveMcp, manager::McpManager};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs,
    path::PathBuf,
    sync::{Arc, OnceLock},
};

static DESKTOP_KEY: OnceLock<String> = OnceLock::new();
mod plugin_sdk;

pub(super) fn is_desktop() -> bool {
    DESKTOP_KEY.get().is_some()
}

pub(super) fn authorized(body: &Value) -> bool {
    DESKTOP_KEY.get().is_some_and(|key| secure_eq(key, body["key"].as_str().unwrap_or_default()))
}

pub(super) fn start(live: &LiveMcp, paths: &Paths) {
    match Catalog::read(paths) {
        Ok(catalog) => {
            for (name, definition) in catalog.resolved.servers {
                live.replace(&name, Some(definition), false);
            }
        }
        Err(_) => tracing::warn!(
            "Desktop MCP configuration unavailable; continuing without external tools"
        ),
    }
}

pub(crate) fn init() -> anyhow::Result<()> {
    let mut line = String::new();
    std::io::stdin().read_line(&mut line)?;
    let key = uuid::Uuid::parse_str(line.trim())?;
    ensure!(
        key.get_version_num() == 4 && DESKTOP_KEY.set(key.to_string()).is_ok(),
        "无效的桌面管理会话"
    );
    Ok(())
}

struct Catalog {
    invalid: BTreeMap<String, PathBuf>,
    resolved: McpResolvedConfig,
    files: BTreeMap<String, (PathBuf, Value)>,
    root: Value,
    version: String,
}

impl Catalog {
    fn read(paths: &Paths) -> anyhow::Result<Self> {
        let directory = paths.mcp_dir();
        let root_path = paths.mcp_config_file();
        ensure!(
            !directory.is_symlink() && !root_path.is_symlink(),
            "请勿使用符号链接作为 MCP 配置"
        );
        let mut files = BTreeMap::new();
        let mut hash = Sha256::new();
        let mut invalid = BTreeMap::new();
        let mut resolved = McpResolvedConfig::default();
        let root = if root_path.try_exists()? {
            ensure!(root_path.is_file(), "mcp.json 必须为普通文件");
            let bytes = fs::read(&root_path)?;
            hash.update(&bytes);
            match serde_json::from_slice::<McpRootConfig>(&bytes) {
                Ok(parsed)
                    if parsed.servers.iter().all(|(id, def)| {
                        valid_mcp_server_name(id)
                            && def
                                .endpoint
                                .validate(
                                    &def.command,
                                    !def.args.is_empty()
                                        || !def.env.is_empty()
                                        || def.cwd.is_some(),
                                )
                                .is_ok()
                    }) =>
                {
                    resolved.defaults = parsed.defaults;
                    for (id, def) in parsed.servers {
                        resolved.servers.insert(id, def.resolve(&resolved.defaults));
                    }
                    serde_json::from_slice(&bytes)?
                }
                _ => {
                    invalid.insert("mcp.json".into(), root_path);
                    resolved.defaults.auto_start = false;
                    json!({})
                }
            }
        } else {
            json!({})
        };
        if directory.try_exists()? {
            let mut entries = fs::read_dir(&directory)?.collect::<Result<Vec<_>, _>>()?;
            entries.sort_by_key(|entry| entry.file_name());
            for entry in entries {
                let path = entry.path();
                if path.extension().and_then(|ext| ext.to_str()) != Some("json") {
                    continue;
                }
                hash.update(path.as_os_str().as_encoded_bytes());
                let label = format!("mcp.d/{}", entry.file_name().to_string_lossy());
                let bytes = match entry.file_type()?.is_file().then(|| fs::read(&path)) {
                    Some(Ok(bytes)) => bytes,
                    _ => {
                        if let Some(stem) = path.file_stem().and_then(|part| part.to_str()) {
                            resolved.servers.remove(stem);
                        }
                        invalid.insert(label, path);
                        continue;
                    }
                };
                hash.update(&bytes);
                let raw: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
                let name = raw["name"].as_str().unwrap_or_default().to_owned();
                let parsed = serde_json::from_slice::<
                    blockcell_core::mcp_config::McpFileServerConfig,
                >(&bytes);
                if !valid_mcp_server_name(&name)
                    || !parsed.is_ok_and(|def| {
                        def.endpoint
                            .validate(
                                &def.command,
                                !def.args.is_empty() || !def.env.is_empty() || def.cwd.is_some(),
                            )
                            .is_ok()
                    })
                    || files.contains_key(&name)
                {
                    invalid.insert(label, path.clone());
                    let shadow = if name.is_empty() {
                        path.file_stem()
                            .and_then(|part| part.to_str())
                            .unwrap_or_default()
                    } else {
                        &name
                    };
                    resolved.servers.remove(shadow);
                    continue;
                }
                let definition: McpServerDefinition = serde_json::from_value(raw.clone())?;
                resolved
                    .servers
                    .insert(name.clone(), definition.resolve(&resolved.defaults));
                files.insert(name, (path, raw));
            }
        }
        Ok(Self {
            invalid,
            resolved,
            files,
            root,
            version: format!("{:x}", hash.finalize()),
        })
    }

    fn check(&self, expected: &str) -> anyhow::Result<()> {
        ensure!(self.version == expected, "MCP 配置已变化，请刷新后重试");
        Ok(())
    }

    fn definition(&self, name: &str) -> anyhow::Result<Value> {
        ensure!(
            self.resolved.servers.contains_key(name),
            "服务不存在或配置有冲突"
        );
        if let Some((_, data)) = self.files.get(name) {
            Ok(data.clone())
        } else {
            let mut data = self.root["servers"][name].clone();
            ensure!(data.is_object(), "服务不存在");
            data["name"] = json!(name);
            Ok(data)
        }
    }

    fn editor(&self, name: &str) -> anyhow::Result<Value> {
        let mut data = self.definition(name)?;
        for field in ["env", "headers"] {
            if let Some(entries) = data.get_mut(field).and_then(Value::as_object_mut) {
                for value in entries.values_mut() {
                    *value = Value::Null;
                }
            }
        }
        Ok(data)
    }

    fn draft(&self, name: &str, body: &Value) -> anyhow::Result<Value> {
        let mut draft = body["definition"].clone();
        if body["editing"] == true {
            let original = self.definition(name)?;
            let changed = draft["url"] != original["url"];
            if changed && original.get("headers").is_some() {
                ensure!(
                    draft["headers"].is_object(),
                    "更改地址后请重新填写或移除请求头"
                );
            }
            for field in ["env", "headers"] {
                if let Some(entries) = draft.get_mut(field).and_then(Value::as_object_mut) {
                    for (key, value) in entries {
                        if value.is_null() {
                            ensure!(
                                field != "headers" || !changed,
                                "更改地址后请重新填写或移除请求头"
                            );
                            ensure!(original[field][key].is_string(), "请填写新变量或请求头的值");
                            *value = original[field][key].clone();
                        }
                    }
                }
            }
        }
        Ok(draft)
    }

    fn import(
        &self,
        paths: &Paths,
        entries: &Value,
    ) -> anyhow::Result<BTreeMap<String, blockcell_core::mcp_config::McpServerConfig>> {
        ensure!(self.invalid.is_empty(), "请先处理异常配置文件，再批量导入");
        let entries = entries.as_array().context("请选择要导入的服务")?;
        ensure!(
            (1..=100).contains(&entries.len()),
            "一次最多导入 100 个服务"
        );
        let mut root = self.root.clone();
        let mut saved = BTreeMap::new();
        for entry in entries {
            let name = entry["name"].as_str().context("缺少服务标识")?;
            ensure!(
                valid_mcp_server_name(name)
                    && !self.resolved.servers.contains_key(name)
                    && !saved.contains_key(name),
                "服务标识无效、重复或已存在"
            );
            let mut item = entry.clone();
            item.as_object_mut().unwrap().remove("name");
            item["enabled"] = json!(false);
            saved.insert(
                name.to_owned(),
                validate(&item)?.resolve(&self.resolved.defaults),
            );
            root["servers"][name] = item;
        }
        atomic_write(&paths.mcp_config_file(), &serde_json::to_vec_pretty(&root)?)?;
        Ok(saved)
    }

    fn write(
        &self,
        paths: &Paths,
        name: &str,
        patch: Option<Value>,
    ) -> anyhow::Result<Option<blockcell_core::mcp_config::McpServerConfig>> {
        ensure!(valid_mcp_server_name(name), "服务标识无效");
        let exists = self.resolved.servers.contains_key(name);
        ensure!(
            exists || (!self.files.contains_key(name) && self.root["servers"].get(name).is_none()),
            "服务标识存在冲突，请先处理异常文件"
        );
        let separate = self.files.get(name).map(|(path, _)| path);
        let in_root = self.root["servers"].get(name).is_some();
        let mut root = self.root.clone();
        let mut saved = None;
        if let Some(patch) = patch {
            let mut data = if exists {
                self.definition(name)?
            } else {
                json!({"name":name})
            };
            data.as_object_mut()
                .unwrap()
                .extend(patch.as_object().context("请提供配置对象")?.clone());
            ensure!(data["name"] == name, "不能更改服务标识");
            let definition = if patch == json!({"enabled":false}) && exists {
                serde_json::from_value(data.clone())?
            } else {
                validate(&data)?
            };
            saved = Some(definition.resolve(&self.resolved.defaults));
            if separate.is_some() || !exists {
                let path = separate
                    .cloned()
                    .unwrap_or_else(|| paths.mcp_dir().join(format!("{name}.json")));
                if !exists {
                    ensure!(
                        name.chars()
                            .all(|ch| ch.is_alphanumeric() || matches!(ch, '-' | '_' | '.'))
                            && !name.starts_with('.'),
                        "新标识仅支持文字、数字、点、横线和下划线"
                    );
                    ensure!(
                        !path.try_exists()? && !path.is_symlink(),
                        "文件名冲突，请更换服务标识"
                    );
                }
                atomic_write(&path, &serde_json::to_vec_pretty(&data)?)?;
                return Ok(saved);
            }
            data.as_object_mut().unwrap().remove("name");
            root["servers"][name] = data;
        } else {
            ensure!(exists, "服务不存在");
            if let Some(path) = separate {
                ensure!(!in_root, "根配置中存在同名服务，请先处理覆盖关系再删除");
                fs::remove_file(path)?;
                return Ok(None);
            }
            root["servers"]
                .as_object_mut()
                .context("找不到根配置")?
                .remove(name);
        }
        atomic_write(&paths.mcp_config_file(), &serde_json::to_vec_pretty(&root)?)?;
        Ok(saved)
    }
}

fn validate(data: &Value) -> anyhow::Result<McpServerDefinition> {
    let definition: McpServerDefinition =
        serde_json::from_value(data.clone()).context("请检查命令、参数、环境变量及超时格式")?;
    definition.endpoint.validate(
        &definition.command,
        !definition.args.is_empty() || !definition.env.is_empty() || definition.cwd.is_some(),
    )?;
    ensure!(
        !definition.args.iter().any(|arg| arg.contains('\0'))
            && !definition.env.iter().any(|(key, value)| key.is_empty()
                || key.contains(['\0', '='])
                || value.contains('\0')),
        "参数或环境变量无效"
    );
    ensure!(
        [
            definition.startup_timeout_secs,
            definition.call_timeout_secs
        ]
        .into_iter()
        .flatten()
        .all(|value| (1..=86400).contains(&value)),
        "超时必须在 1 至 86400 秒之间"
    );
    Ok(definition)
}

fn agents(config: &Config) -> Value {
    Value::Array(config.known_agent_ids().iter().filter_map(|id|{
        let defaults=config.resolve_agent_spec(id)?.defaults;
        Some(json!({"id":id,"servers":defaults.allowed_mcp_servers,"tools":defaults.allowed_mcp_tools}))
    }).collect())
}

fn set_grants<'a>(
    config: &'a mut Config,
    id: &str,
    servers: Vec<String>,
) -> anyhow::Result<&'a mut AgentProfileConfig> {
    ensure!(config.agent_exists(id), "智能体不存在");
    let profile = if let Some(index) = config
        .agents
        .list
        .iter()
        .position(|entry| entry.enabled && entry.id.trim() == id)
    {
        &mut config.agents.list[index]
    } else {
        ensure!(
            id == "default" && !config.agents.list.iter().any(|agent| agent.id.trim() == id),
            "默认智能体不可编辑"
        );
        config.agents.list.push(AgentProfileConfig {
            id: id.into(),
            ..Default::default()
        });
        config.agents.list.last_mut().unwrap()
    };
    profile.allowed_mcp_servers = Some(servers);
    Ok(profile)
}

fn set_service_grant(
    config: &mut Config,
    id: &str,
    service: &str,
    scope: &str,
    selected: Vec<String>,
    discovered: &[String],
) -> anyhow::Result<()> {
    ensure!(valid_mcp_server_name(service), "服务标识无效");
    let defaults = config
        .resolve_agent_spec(id)
        .context("智能体不存在")?
        .defaults;
    let mut servers = defaults.allowed_mcp_servers;
    let mut tools = defaults.allowed_mcp_tools;
    let prefix = format!("{service}__");
    servers.retain(|entry| entry != service);
    let previous = tools.clone();
    tools.retain(|entry| !entry.starts_with(&prefix));
    match scope {
        "all" if selected.is_empty() => servers.push(service.into()),
        "none" if selected.is_empty() => (),
        "selected" if !selected.is_empty() => {
            for method in selected {
                let key = format!("{prefix}{method}");
                ensure!(
                    discovered.contains(&method) || previous.contains(&key),
                    "工具已变化，请刷新后重试"
                );
                if !tools.contains(&key) {
                    tools.push(key);
                }
            }
        }
        _ => anyhow::bail!("请选择有效的授权范围"),
    }
    set_grants(config, id, servers)?.allowed_mcp_tools = Some(tools);
    Ok(())
}

fn scoped_grants(
    mut active: Vec<String>,
    saved: Vec<String>,
    matches: impl Fn(&str) -> bool,
) -> Vec<String> {
    active.retain(|entry| !matches(entry));
    active.extend(saved.into_iter().filter(|entry| matches(entry)));
    active
}

fn remove_grants(config: &mut Config, name: &str) {
    let prefix = format!("{name}__");
    config
        .agents
        .defaults
        .allowed_mcp_servers
        .retain(|entry| entry != name);
    config
        .agents
        .defaults
        .allowed_mcp_tools
        .retain(|entry| !entry.starts_with(&prefix));
    for profile in &mut config.agents.list {
        if let Some(servers) = &mut profile.allowed_mcp_servers {
            servers.retain(|entry| entry != name)
        }
        if let Some(tools) = &mut profile.allowed_mcp_tools {
            tools.retain(|entry| !entry.starts_with(&prefix))
        }
    }
}

fn search_args(input: &Value) -> anyhow::Result<Value> {
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Search {
        query: String,
        limit: u8,
    }
    let args: Search =
        serde_json::from_value(input.clone()).map_err(|_| anyhow!("搜索参数无效"))?;
    let query = args.query.trim();
    ensure!(
        !query.is_empty()
            && query.chars().count() <= 256
            && !query.chars().any(char::is_control)
            && (1..=10).contains(&args.limit),
        "搜索参数无效"
    );
    Ok(json!({"query":query,"limit":args.limit}))
}

fn search_text(result: Value) -> anyhow::Result<String> {
    let Value::String(text) = result else {
        return Err(anyhow!("仅支持文本搜索结果"));
    };
    ensure!(text.len() <= 65536, "搜索结果过大，请缩小范围");
    Ok(text)
}

fn plugin_binding(
    live: &LiveMcp,
    catalog: &Catalog,
    config: &Config,
    agent: &str,
    server: &str,
    method: &str,
    session_tools: &Value,
) -> Option<(u64, blockcell_tools::mcp::live::ReadonlyCall)> {
    let defaults = config.resolve_agent_spec(agent)?.defaults;
    let name = format!("{server}__{method}");
    if config.tool_profile(Some(agent)).is_some_and(|profile| profile.denies_tool(&name)) {
        return None;
    }
    let definition = catalog.resolved.servers.get(server)?;
    if session_tools.get(&name).and_then(Value::as_str) == Some(catalog.version.as_str()) {
        return live.session_readonly_binding(agent, server, method, definition);
    }
    if !blockcell_tools::mcp::manager::mcp_access_allows(
        &defaults.allowed_mcp_servers, &defaults.allowed_mcp_tools, &name,
    ) {
        return None;
    }
    live.readonly_binding(agent, server, method, definition)
}

fn search_binding(
    live: &LiveMcp,
    catalog: &Catalog,
    config: &Config,
    agent: &str,
    session_tools: &Value,
) -> anyhow::Result<(u64, blockcell_tools::mcp::live::ReadonlyCall, String)> {
    let server = catalog
        .resolved
        .servers
        .get("locknote")
        .context("请先配置 locknote 服务")?;
    let address = server
        .endpoint
        .url
        .as_deref()
        .and_then(|url| reqwest::Url::parse(url).ok())
        .context("仅支持本机 Locknote HTTP 服务")?;
    ensure!(
        address.scheme() == "http"
            && address.host_str() == Some("127.0.0.1")
            && address.path() == "/mcp"
            && address.username().is_empty()
            && address.password().is_none()
            && address.query().is_none()
            && address.fragment().is_none(),
        "仅支持本机 Locknote HTTP 服务"
    );
    let (epoch, client) = plugin_binding(live, catalog, config, agent, "locknote", "search_notes", session_tools)
        .context("Locknote 未连接、未授权或未声明只读搜索")?;
    Ok((epoch, client, address.to_string()))
}

async fn run(state: GatewayState, manager: Arc<McpManager>, body: Value) -> anyhow::Result<Value> {
    let live = manager.live.as_ref().context("当前不是桌面网关")?;
    let action = body["action"].as_str().context("缺少操作")?;
    let name = body["name"].as_str().unwrap_or_default();
    let guard = state.config_write_lock.clone().lock_owned().await;
    let paths = state.paths.clone();
    let (catalog, mut config) = tokio::task::spawn_blocking(move || -> anyhow::Result<_> {
        Ok((
            Catalog::read(&paths)?,
            Config::load(&paths.config_file()).context("无法读取智能体配置")?,
        ))
    })
    .await??;
    if matches!(action, "plugin_search_bind" | "plugin_search") {
        let agent = body["agent"].as_str().context("缺少智能体")?;
        let session_tools = &body["sessionTools"];
        let (epoch, client, address) = search_binding(live, &catalog, &config, agent, session_tools)?;
        if action == "plugin_search_bind" {
            return Ok(json!({"version":catalog.version,"epoch":epoch,"address":address}));
        }
        catalog.check(body["version"].as_str().unwrap_or_default())?;
        ensure!(
            body["epoch"].as_u64() == Some(epoch),
            "连接或权限已变化，请重新打开插件"
        );
        let args = search_args(&body["args"])?;
        drop(guard);
        let result = tokio::time::timeout(std::time::Duration::from_secs(10), client.invoke(args))
            .await
            .context("搜索超时")?
            .map_err(|_| anyhow!("搜索失败，请检查 Locknote 连接"))?;
        let _guard = state.config_write_lock.lock().await;
        let paths = state.paths.clone();
        let (latest, policy) = tokio::task::spawn_blocking(move || -> anyhow::Result<_> {
            Ok((Catalog::read(&paths)?, Config::load(&paths.config_file())?))
        })
        .await??;
        latest.check(&catalog.version)?;
        ensure!(
            search_binding(live, &latest, &policy, agent, session_tools)?.0 == epoch,
            "授权已变化，已丢弃结果"
        );
        return Ok(json!({"text":search_text(result)?}));
    }
    if action == "list" {
        let mut servers = Vec::new();
        let running = live.definitions();
        let mut pending = running.len() != catalog.resolved.servers.len();
        let mut permissions = agents(&config);
        let mut discovered = Vec::new();
        for agent in permissions.as_array_mut().unwrap() {
            let id = agent["id"].as_str().unwrap();
            let (selected, servers, tools) = live.grants(id).unwrap_or_default();
            agent["blocked"] = json!(!selected);
            agent["activeServers"] = json!(servers);
            agent["activeTools"] = json!(tools);
            pending |= agent["servers"] != agent["activeServers"]
                || agent["tools"] != agent["activeTools"];
        }
        for (id, server) in &catalog.resolved.servers {
            let (status, tools) = if running.get(id) != Some(server) {
                pending = true;
                ("pending", vec![])
            } else if !server.enabled {
                ("off", vec![])
            } else {
                live.status(id)
            };
            discovered.extend(tools.iter().map(|method| format!("{id}__{method}")));
            servers.push(json!({
                "name":id,"command":server.command,"url":server.endpoint.url,"state":status,"tools":tools,
                "enabled":server.enabled,"autoStart":server.auto_start,"failure":live.failure(id),
                "source":if catalog.files.contains_key(id){"mcp.d"}else{"mcp.json"}
            }));
        }
        for agent in permissions.as_array_mut().unwrap() {
            if let Some(profile) = config.tool_profile(agent["id"].as_str()) {
                let denied: Vec<_> = discovered
                    .iter()
                    .filter(|name| profile.denies_tool(name))
                    .collect();
                agent["deniedTools"] = json!(denied);
            }
        }
        servers.sort_by(|left, right| left["name"].as_str().cmp(&right["name"].as_str()));
        return Ok(
            json!({"servers":servers,"agents":permissions,"expected":agents(&config),"invalid":catalog.invalid.keys().collect::<Vec<_>>(),"version":catalog.version,"pending":pending,"defaults":catalog.resolved.defaults}),
        );
    }
    catalog.check(body["version"].as_str().unwrap_or_default())?;
    if action == "test" {
        drop(guard);
        ensure!(valid_mcp_server_name(name), "服务标识无效");
        ensure!(live.assembled(), "MCP 插件被禁用，无法运行测试");
        let mut draft = validate(&catalog.draft(name, &body)?)?.resolve(&catalog.resolved.defaults);
        draft.startup_timeout_secs = draft.startup_timeout_secs.clamp(1, 60);
        draft.call_timeout_secs = 30;
        let client = McpClient::connect(name, &draft).await.map_err(|error| {
            let reason = error.to_string();
            if reason.contains("HTTP 401") || reason.contains("HTTP 403") {
                anyhow!("HTTP 认证失败，请检查 Authorization 请求头及访问权限")
            } else if draft.endpoint.url.is_some() {
                anyhow!("HTTP 连接或 MCP 握手失败，请检查地址、服务状态及协议版本")
            } else if reason.contains("failed to spawn") {
                anyhow!("无法启动，请检查命令、安装位置、工作目录和执行权限")
            } else {
                anyhow!("MCP 握手或工具发现失败，请检查参数、凭据和启动超时")
            }
        })?;
        return Ok(
            json!({"tools":client.list_tools().await.into_iter().map(|tool|tool.name).collect::<Vec<_>>()}),
        );
    }
    let name = name.to_owned();
    let action = action.to_owned();
    tokio::task::spawn_blocking(move || {
        let _guard = guard;
        let live = manager.live.as_ref().context("当前不是桌面网关")?;
        let paths = &state.paths;
        match action.as_str() {
            "import" => {
                for (id, definition) in catalog.import(paths, &body["definitions"])? {
                    live.replace(&id, Some(definition), false);
                }
            }
            "read" => return catalog.editor(&name),
            "quarantine" => {
                let path = catalog
                    .invalid
                    .get(&name)
                    .context("异常文件已变化，请刷新")?;
                ensure!(
                    path.symlink_metadata()?.file_type().is_file() || path.is_symlink(),
                    "只允许隔离配置文件或符号链接"
                );
                let backup = path.with_extension(format!("json.{}.disabled", uuid::Uuid::new_v4()));
                fs::rename(path, backup)?;
            }
            "connect" => {
                let service = catalog.resolved.servers.get(&name).context("服务不存在")?;
                ensure!(service.enabled && live.assembled(), "服务或插件未启用");
                live.replace(&name, Some(service.clone()), true);
            }
            "save" => {
                ensure!(
                    catalog.resolved.servers.contains_key(&name)
                        == body["editing"].as_bool().unwrap_or(false),
                    "服务已存在或已被移除"
                );
                let saved = catalog.write(paths, &name, Some(catalog.draft(&name, &body)?))?;
                live.replace(&name, saved, false);
            }
            "toggle" => {
                ensure!(catalog.resolved.servers.contains_key(&name), "服务不存在");
                let saved = catalog.write(
                    paths,
                    &name,
                    Some(json!({"enabled":body["enabled"].as_bool().context("缺少启用状态")?})),
                )?;
                live.replace(&name, saved, false);
            }
            "grant" | "grant_service" => {
                let (_, active_servers, active_tools) = live
                    .grants(&name)
                    .filter(|(selected, _, _)| *selected)
                    .context("智能体未启用 MCP 插件")?;
                ensure!(
                    agents(&config) == body["expected"],
                    "授权已变化，请刷新后重试"
                );
                let target = if action == "grant_service" {
                    let service = body["service"].as_str().context("缺少服务名称")?;
                    ensure!(catalog.resolved.servers.contains_key(service), "服务不存在");
                    set_service_grant(
                        &mut config,
                        &name,
                        service,
                        body["scope"].as_str().context("缺少授权范围")?,
                        serde_json::from_value(body["tools"].clone())?,
                        &live.status(service).1,
                    )?;
                    Some(service)
                } else {
                    let selected: Vec<String> = serde_json::from_value(body["servers"].clone())?;
                    let existing = config
                        .resolve_agent_spec(&name)
                        .context("智能体不存在")?
                        .defaults
                        .allowed_mcp_servers;
                    ensure!(
                        selected
                            .iter()
                            .all(|id| catalog.resolved.servers.contains_key(id)
                                || existing.contains(id)),
                        "存在未知服务"
                    );
                    set_grants(&mut config, &name, selected)?;
                    None
                };
                crate::commands::host_config::save(&config, &paths.config_file())?;
                let defaults = config
                    .resolve_agent_spec(&name)
                    .context("智能体不存在")?
                    .defaults;
                let mut servers = defaults.allowed_mcp_servers;
                let mut tools = defaults.allowed_mcp_tools;
                if let Some(service) = target {
                    let prefix = format!("{service}__");
                    servers = scoped_grants(active_servers, servers, |entry| entry == service);
                    tools = scoped_grants(active_tools, tools, |entry| entry.starts_with(&prefix));
                }
                live.grant(&name, servers, tools);
            }
            "remove" => {
                ensure!(
                    agents(&config) == body["expected"],
                    "授权已变化，请刷新后重试"
                );
                ensure!(catalog.resolved.servers.contains_key(&name), "服务不存在");
                ensure!(
                    !(catalog.files.contains_key(&name)
                        && catalog.root["servers"].get(&name).is_some()),
                    "根配置中存在同名服务，请先处理覆盖关系再删除"
                );
                let before = config.clone();
                remove_grants(&mut config, &name);
                let updated = before.agents.list != config.agents.list
                    || before.agents.defaults.allowed_mcp_servers
                        != config.agents.defaults.allowed_mcp_servers
                    || before.agents.defaults.allowed_mcp_tools
                        != config.agents.defaults.allowed_mcp_tools;
                if updated {
                    crate::commands::host_config::save(&config, &paths.config_file())?;
                }
                if let Err(error) = catalog.write(paths, &name, None) {
                    if updated {
                        crate::commands::host_config::save(&before, &paths.config_file())?;
                    }
                    return Err(error);
                }
                live.replace(&name, None, false);
                live.remove_grants(&name);
            }
            _ => anyhow::bail!("不支持的 MCP 操作"),
        }
        Ok(json!({"ok":true}))
    })
    .await?
}

pub(super) async fn handle(
    State(state): State<GatewayState>,
    axum::Extension(manager): axum::Extension<Arc<McpManager>>,
    Json(body): Json<Value>,
) -> axum::response::Response {
    use axum::response::IntoResponse;
    if !authorized(&body) {
        return Json(json!({"error":"仅限本机 Desktop 主窗口管理 MCP"})).into_response();
    }
    if body["action"] == "plugin_sdk" {
        return plugin_sdk::run(&state, &manager, &body).await.unwrap_or_else(|error| Json(json!({"error":error.to_string()})).into_response());
    }
    Json(
        run(state, manager, body)
            .await
            .unwrap_or_else(|error| json!({"error":error.to_string()})),
    ).into_response()
}
