use super::*;
use axum::response::{IntoResponse, Response};
use blockcell_core::types::{ChatMessage, StreamChunk};
use std::time::Duration;

fn reply(value: Value) -> Response {
    Json(json!({"value":value})).into_response()
}

fn messages(args: &Value) -> anyhow::Result<Vec<ChatMessage>> {
    ensure!(args.to_string().len() <= 48000, "输入超过模型限额");
    if let Some(prompt) = args["prompt"].as_str() {
        ensure!(!prompt.trim().is_empty(), "请输入内容");
        return Ok(vec![ChatMessage::user(prompt)]);
    }
    let entries = args["messages"].as_array().context("缺少模型输入")?;
    ensure!((1..=32).contains(&entries.len()), "消息数量无效");
    entries
        .iter()
        .map(|message| {
            let content = message["content"].as_str().context("仅支持文本")?;
            Ok(match message["role"].as_str() {
                Some("system") => ChatMessage::system(content),
                Some("user") => ChatMessage::user(content),
                Some("assistant") => ChatMessage::assistant(content),
                _ => anyhow::bail!("仅支持文本对话，不允许工具调用"),
            })
        })
        .collect()
}

pub(super) async fn run(
    state: &GatewayState,
    manager: &McpManager,
    body: &Value,
) -> anyhow::Result<Response> {
    let agent = body["agent"].as_str().context("缺少智能体")?;
    let method = body["method"].as_str().context("缺少方法")?;
    let args = &body["args"];
    if method.starts_with("mcp.") {
        return mcp(state, manager, body, agent, method).await.map(reply);
    }
    let sender = state.chat_pools.get(agent).context("智能体不可用")?;
    let pool = sender.borrow().clone().or_else(|| {
        let config = state.load_config_or_snapshot().config_for_agent(agent)?;
        blockcell_providers::create_provider_pool(&config).ok()
    });
    if method == "llm.status" {
        return Ok(reply(json!(
            if pool.as_ref().and_then(|pool| pool.acquire()).is_some() {
                "ready"
            } else {
                "unavailable"
            }
        )));
    }
    let pool = pool.context("请先配置模型")?;
    if method == "llm.models" {
        return Ok(reply(json!(pool
            .status_summary()
            .into_iter()
            .map(|entry| entry.model)
            .collect::<std::collections::BTreeSet<_>>())));
    }
    ensure!(
        matches!(method, "llm.chat" | "llm.complete" | "llm.stream"),
        "不支持的推理方式"
    );
    let messages = messages(args)?;
    let (index, provider) = match args["model"].as_str() {
        Some(name) => pool.acquire_by_model(name),
        None => pool.acquire(),
    }
    .context("模型暂不可用")?;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(55);
    if method == "llm.stream" {
        let request = blockcell_core::token_usage::scope("plugin", None, provider.chat_stream(&messages, &[]));
        let receiver = tokio::time::timeout_at(deadline, request)
            .await
            .context("模型超时")?
            .map_err(|_| anyhow!("无法连接模型"))?;
        let stream = futures::stream::unfold(Some((receiver, 0usize)), move |state| async move {
            let (mut receiver, mut total) = state?;
            loop {
                let chunk = tokio::time::timeout_at(deadline, receiver.recv())
                    .await
                    .ok()
                    .flatten()?;
                let (event, next) = match chunk {
                    StreamChunk::TextDelta { delta } => {
                        total += delta.len();
                        if total > 128 * 1024 {
                            return None;
                        }
                        (json!({"delta":delta}), Some((receiver, total)))
                    }
                    StreamChunk::Done { response }
                        if response.tool_calls.is_empty() && total > 0 =>
                    {
                        (json!({"done":true}), None)
                    }
                    StreamChunk::Activity
                    | StreamChunk::ReasoningDelta { .. }
                    | StreamChunk::SummaryDelta { .. } => continue,
                    _ => return None,
                };
                return Some((
                    Ok::<_, std::convert::Infallible>(format!("{event}\n")),
                    next,
                ));
            }
        });
        return Ok((
            [("content-type", "application/x-ndjson")],
            axum::body::Body::from_stream(stream),
        )
            .into_response());
    }
    let request = blockcell_core::token_usage::scope("plugin", None, provider.chat(&messages, &[]));
    let result = tokio::time::timeout_at(deadline, request)
        .await
        .context("模型超时")?
        .map_err(|_| anyhow!("模型调用失败"))?;
    let text = result.content.context("模型没有返回文本")?;
    ensure!(
        result.tool_calls.is_empty() && !text.is_empty() && text.len() <= 128 * 1024,
        "模型返回无效或超限"
    );
    pool.report(index, blockcell_providers::CallResult::Success);
    Ok(reply(json!(text)))
}

fn binding(
    live: &LiveMcp,
    catalog: &Catalog,
    config: &Config,
    agent: &str,
    server: &str,
    tool: &str,
    session_tools: &Value,
) -> Option<(u64, blockcell_tools::mcp::live::ReadonlyCall)> {
    if server.eq_ignore_ascii_case("locknote")
        || !valid_mcp_server_name(server)
        || tool.contains("__")
    {
        return None;
    }
    super::plugin_binding(live, catalog, config, agent, server, tool, session_tools)
}

async fn mcp(
    state: &GatewayState,
    manager: &McpManager,
    body: &Value,
    agent: &str,
    method: &str,
) -> anyhow::Result<Value> {
    let live = manager.live.as_ref().context("需要桌面网关")?;
    let args = &body["args"];
    let server = args["server"].as_str().context("缺少服务名称")?;
    let tools = body["tools"].as_array().context("未声明工具")?;
    let session_tools = &body["sessionTools"];
    let read = || {
        let paths = state.paths.clone();
        tokio::task::spawn_blocking(move || -> anyhow::Result<_> {
            Ok((Catalog::read(&paths)?, Config::load(&paths.config_file())?))
        })
    };
    let guard = state.config_write_lock.lock().await;
    let (catalog, config) = read().await?.map_err(|_| anyhow!("无法读取服务配置"))?;
    let allowed = tools
        .iter()
        .filter_map(Value::as_str)
        .filter(|tool| {
            binding(live, &catalog, &config, agent, server, tool, session_tools).is_some()
        })
        .collect::<Vec<_>>();
    match method {
        "mcp.list" => return Ok(json!(allowed)),
        "mcp.status" => {
            return Ok(json!(if !allowed.is_empty() {
                "connected"
            } else if !catalog.resolved.servers.contains_key(server) {
                "unconfigured"
            } else if !catalog.resolved.servers[server].enabled {
                "disabled"
            } else if !live.grants(agent).is_some_and(|view| view.0)
                || config.tool_profile(Some(agent)).is_some_and(|profile| tools
                    .iter()
                    .filter_map(Value::as_str)
                    .all(|tool| profile.denies_tool(&format!("{server}__{tool}"))))
            {
                "blocked"
            } else if live.status(server).0 == "connecting" {
                "connecting"
            } else if live.status(server).0 != "connected" {
                "disconnected"
            } else {
                "unauthorized"
            }))
        }
        "mcp.call" => (),
        _ => anyhow::bail!("不支持的服务操作"),
    }
    let tool = args["tool"].as_str().context("缺少工具名称")?;
    ensure!(
        allowed.contains(&tool) && args["args"].is_object(),
        "仅允许已授权的只读工具"
    );
    let (epoch, client) = binding(live, &catalog, &config, agent, server, tool, session_tools)
        .context("授权已变化")?;
    drop(guard);
    let result = tokio::time::timeout(Duration::from_secs(15), client.invoke(args["args"].clone()))
        .await
        .context("工具调用超时")?
        .map_err(|_| anyhow!("工具调用失败"))?;
    let _guard = state.config_write_lock.lock().await;
    let (latest, policy) = read().await?.map_err(|_| anyhow!("无法复核授权"))?;
    ensure!(
        latest.version == catalog.version
            && binding(live, &latest, &policy, agent, server, tool, session_tools)
                .is_some_and(|pair| pair.0 == epoch),
        "服务授权已变化"
    );
    ensure!(result.to_string().len() <= 320 * 1024, "工具结果超限");
    Ok(result)
}

#[test]
fn plugin_inference_is_text_only() {
    assert!(messages(&json!({"messages":[{"role":"tool","content":"test"}]})).is_err());
    assert!(messages(&json!({"prompt":"a".repeat(48001)})).is_err());
    assert_eq!(messages(&json!({"prompt":"translate"})).unwrap().len(), 1);
}
