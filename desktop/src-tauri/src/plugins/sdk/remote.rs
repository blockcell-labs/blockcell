use super::{field, start, system, Access, STATE};
use crate::plugins::search::endpoint;
use base64::{engine::general_purpose::STANDARD, Engine};
use reqwest::{Client, Url};
use serde_json::{json, Value};
use std::{net::IpAddr, time::Duration};
use uuid::Uuid;

fn public(address: IpAddr) -> bool {
    let IpAddr::V4(address) = address else {
        return false;
    };
    !address.is_private()
        && !address.is_loopback()
        && !address.is_link_local()
        && !address.is_documentation()
        && !matches!(
            address.octets(),
            [0 | 224..=255, ..]
                | [100, 64..=127, ..]
                | [192, 0, 0, _]
                | [192, 88, 99, _]
                | [198, 18..=19, ..]
        )
}
fn target(args: &Value) -> Result<(Url, String), String> {
    let mut url = Url::parse(field(args, "url")?).map_err(|_| "网址无效")?;
    let domain = url
        .domain()
        .filter(|name| super::domain_valid(name))
        .ok_or("需要完整公网域名")?
        .to_owned();
    if url.scheme() != "https"
        || url.port().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
    {
        return Err("仅允许标准 HTTPS 地址".into());
    }
    if let Some(query) = args["query"].as_object() {
        for (name, value) in query {
            url.query_pairs_mut().append_pair(
                name,
                &value
                    .as_str()
                    .map(str::to_owned)
                    .unwrap_or_else(|| value.to_string()),
            );
        }
    }
    Ok((url, domain))
}

fn client(timeout: u64) -> reqwest::ClientBuilder {
    Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_millis(timeout))
}

async fn bytes(mut response: reqwest::Response) -> Result<Vec<u8>, String> {
    if !response.status().is_success() {
        return Err(format!("请求失败：HTTP {}", response.status().as_u16()));
    }
    let mut output = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| "响应中断")? {
        if chunk.len() + output.len() > 400 * 1024 {
            return Err("响应超过 400 KiB".into());
        }
        output.extend_from_slice(&chunk);
    }
    Ok(output)
}

fn http(access: &Access, method: &str, args: &Value) -> Result<Value, String> {
    let (url, domain) = target(args)?;
    access.grant(&format!("http.request:{domain}"))?;
    let secret = if args["secret"] == true {
        Some(system::credential(access, &domain)?)
    } else {
        None
    };
    let timeout = args["timeoutMs"]
        .as_u64()
        .unwrap_or(12000)
        .clamp(500, 30000);
    let download = method == "http.download";
    let body = (method == "http.post").then(|| args["json"].to_string());
    start(
        access,
        async move {
            let addresses = tokio::time::timeout(
                Duration::from_secs(4),
                tokio::net::lookup_host((domain.as_str(), 443)),
            )
            .await
            .map_err(|_| "域名解析超时")?
            .map_err(|_| "域名解析失败")?
            .filter(|address| address.is_ipv4())
            .collect::<Vec<_>>();
            if addresses.is_empty() || addresses.iter().any(|address| !public(address.ip())) {
                return Err("仅允许访问公网 IPv4 地址".into());
            }
            let client = client(timeout)
                .https_only(true)
                .resolve_to_addrs(&domain, &addresses)
                .build()
                .map_err(|_| "网络不可用")?;
            let mut request = if let Some(body) = body {
                client
                    .post(url)
                    .header("Content-Type", "application/json")
                    .body(body)
            } else {
                client.get(url)
            };
            if let Some(key) = &secret {
                request = request.bearer_auth(std::str::from_utf8(key).map_err(|_| "密钥无效")?);
            }
            let output = bytes(request.send().await.map_err(|error| {
                if error.is_timeout() {
                    "网络请求超时"
                } else {
                    "网络请求失败"
                }
            })?)
            .await?;
            if secret.as_ref().is_some_and(|key| {
                key.is_empty() || output.windows(key.len()).any(|part| part == key)
            }) {
                return Err("响应包含敏感信息".into());
            }
            if download {
                return Ok(json!(STANDARD.encode(output)));
            }
            let text = String::from_utf8(output).map_err(|_| "响应不是文本")?;
            Ok(serde_json::from_str(&text).unwrap_or(Value::String(text)))
        },
        Uuid::new_v4(),
    )
}

async fn stream(mut response: reqwest::Response, id: Uuid) -> Result<Value, String> {
    let mut pending = Vec::new();
    let mut output = String::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| "模型连接中断")? {
        pending.extend_from_slice(&chunk);
        if pending.len() > 512 * 1024 {
            return Err("模型响应过大".into());
        }
        while let Some(index) = pending.iter().position(|byte| *byte == b'\n') {
            let line: Value =
                serde_json::from_slice(&pending[..index]).map_err(|_| "模型响应无效")?;
            pending.drain(..=index);
            if line["done"] == true {
                return Ok(json!(output));
            }
            let delta = field(&line, "delta")?;
            output.push_str(delta);
            if output.len() > 128 * 1024 {
                return Err("模型输出超过限额".into());
            }
            STATE
                .lock()
                .unwrap()
                .jobs
                .get_mut(&id)
                .ok_or("调用已取消")?
                .delta
                .push_str(delta);
        }
    }
    Err("模型输出未完成".into())
}

pub(super) fn handle(access: &Access, method: &str, args: &Value) -> Result<Value, String> {
    let (app, agent) = access.session.owner.as_ref().ok_or("会话已结束")?;
    let mut body = json!({"action":"plugin_sdk","agent":agent,"method":method,"args":args});
    match method {
        "http.get" | "http.post" | "http.download" => return http(access, method, args),
        "llm.complete" | "llm.chat" | "llm.stream" | "llm.status" | "llm.models" => {
            access.grant("llm.chat")?
        }
        "mcp.call" | "mcp.status" | "mcp.list" | "mcp.requestAccess" | "mcp.reconnect"
        | "mcp.openSettings" => {
            let server = field(args, "server")?;
            if server.contains(':') || server.eq_ignore_ascii_case("locknote") {
                return Err("请使用专用搜索接口".into());
            }
            let prefix = format!("mcp.call:{server}:");
            let tools = access
                .session
                .snapshot
                .manifest
                .capabilities
                .iter()
                .filter(|name| access.grant(name).is_ok())
                .filter_map(|name| name.strip_prefix(&prefix))
                .collect::<Vec<_>>();
            if tools.is_empty() {
                return match method {
                    "mcp.status" => Ok(json!("accessRequired")),
                    "mcp.list" => Ok(json!([])),
                    _ => Err("请先允许插件访问该工具".into()),
                };
            }
            if matches!(method, "mcp.call" | "mcp.requestAccess") {
                let tool = field(args, "tool")?;
                if !tools.contains(&tool) {
                    return Err("未授权此工具".into());
                }
                if method == "mcp.requestAccess" {
                    return access
                        .request_tool(&format!("{prefix}{tool}"))
                        .map(Value::Bool);
                }
            }
            if matches!(method, "mcp.reconnect" | "mcp.openSettings") {
                if access.gesture != 1 {
                    return Err("请点击按钮管理服务".into());
                }
                let kind = if method == "mcp.reconnect" {
                    "reconnect"
                } else {
                    "settings"
                };
                return Ok(json!(
                    super::broker::ask(
                        access.token,
                        access.session,
                        kind,
                        &format!("{prefix}{}", tools[0])
                    )?
                    .accepted
                ));
            }
            body["tools"] = json!(tools);
        }
        _ => return Err("未知 SDK 操作".into()),
    }
    let (port, token, instance) = endpoint(app, agent).map_err(|_| "本地网关未就绪，请稍后重试")?;
    body["key"] = json!(instance);
    if let Some(tools) = body["tools"].as_array() {
        let server = field(args, "server")?;
        let mut approvals = serde_json::Map::new();
        for tool in tools.iter().filter_map(Value::as_str) {
            let capability = format!("mcp.call:{server}:{tool}");
            if let Some(version) = access.registry.session_tool(
                &access.session.snapshot,
                access.scope,
                &capability,
                &instance,
            )? {
                approvals.insert(format!("{server}__{tool}"), json!(version));
            }
        }
        body["sessionTools"] = Value::Object(approvals);
    }
    let app = app.clone();
    let agent = agent.clone();
    let id = Uuid::new_v4();
    start(
        access,
        async move {
            let response = client(60000)
                .build()
                .map_err(|_| "网关不可用")?
                .post(format!("http://127.0.0.1:{port}/v1/desktop/mcp"))
                .bearer_auth(token)
                .header("Content-Type", "application/json")
                .body(body.to_string())
                .send()
                .await
                .map_err(|_| "网关请求失败")?;
            let result = if response
                .headers()
                .get("content-type")
                .is_some_and(|header| header == "application/x-ndjson")
            {
                stream(response, id).await?
            } else {
                let value: Value =
                    serde_json::from_slice(&bytes(response).await?).map_err(|_| "网关返回无效")?;
                if let Some(error) = value["error"].as_str() {
                    return Err(error.to_owned());
                }
                value["value"].clone()
            };
            if endpoint(&app, &agent)?.2 != instance {
                return Err("网关会话已变化".into());
            }
            Ok(result)
        },
        id,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn public_https_only() {
        for address in [
            "127.0.0.1",
            "169.254.169.254",
            "10.0.0.1",
            "172.16.0.1",
            "192.168.1.1",
            "100.64.0.1",
            "::1",
            "::ffff:127.0.0.1",
        ] {
            assert!(!public(address.parse().unwrap()));
        }
        for url in [
            "http://example.com",
            "https://127.1/",
            "https://user@example.com",
            "https://example.com:8443",
            "https://host.local",
        ] {
            assert!(target(&json!({"url":url})).is_err())
        }
        assert_eq!(
            target(&json!({"url":"https://api.example.com","query":{"city":"New York"}}))
                .unwrap()
                .0
                .as_str(),
            "https://api.example.com/?city=New+York"
        );
    }
}
