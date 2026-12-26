use serde::Deserialize;
use serde_json::{json, Value};
use std::time::Duration;
use tauri::Manager;

const UNAVAILABLE: &str = "搜索服务暂不可用";
const TIMEOUT: &str = "Locknote 请求超时，请稍后重试";

fn transport_error(error: reqwest::Error) -> String {
    if error.is_timeout() {
        TIMEOUT
    } else {
        UNAVAILABLE
    }
    .into()
}

fn checked_response(value: Value) -> Result<Value, String> {
    match value.get("error") {
        Some(error) if error.as_str() == Some("搜索超时") => Err(TIMEOUT.into()),
        Some(_) => Err(UNAVAILABLE.into()),
        None => Ok(value),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    server: String,
    tool: String,
    args: Args,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Args {
    query: String,
    limit: Option<u8>,
}

#[derive(Deserialize, PartialEq, Debug)]
#[serde(rename_all = "camelCase")]
pub(super) enum Operation {
    Status,
    RequestAccess,
    Reconnect,
    OpenSettings,
    #[serde(skip)]
    Call,
}

pub(super) fn operation(body: &str) -> Result<Operation, String> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Control {
        server: String,
        op: Operation,
    }
    if let Ok(control) = serde_json::from_str::<Control>(body) {
        if control.server == "locknote" {
            return Ok(control.op);
        }
        return Err("未声明此服务".into());
    }
    arguments(body).map(|_| Operation::Call)
}

fn unavailable_state(directory: &Value, agent: &str) -> &'static str {
    let Some(servers) = directory["servers"].as_array() else {
        return "gatewayUnavailable";
    };
    let Some(service) = servers.iter().find(|entry| entry["name"] == "locknote") else {
        return "unconfigured";
    };
    if service["enabled"] == false {
        return "disabled";
    }
    if !service["url"]
        .as_str()
        .and_then(|url| reqwest::Url::parse(url).ok())
        .is_some_and(|url| {
            url.scheme() == "http"
                && url.host_str() == Some("127.0.0.1")
                && url.path() == "/mcp"
                && url.username().is_empty()
                && url.password().is_none()
                && url.query().is_none()
                && url.fragment().is_none()
        })
    {
        return "invalidEndpoint";
    }
    let Some(profile) = directory["agents"]
        .as_array()
        .and_then(|entries| entries.iter().find(|entry| entry["id"] == agent))
    else {
        return "blocked";
    };
    let has = |list: &Value, key: &str| {
        list.as_array()
            .is_some_and(|values| values.iter().any(|entry| entry == key))
    };
    if profile["blocked"] == true || has(&profile["deniedTools"], "locknote__search_notes") {
        return "blocked";
    }
    match service["state"].as_str() {
        Some("connecting") => "connecting",
        Some("off") => "disabled",
        Some("blocked") => "blocked",
        Some("connected") if !has(&service["tools"], "search_notes") => "missingTool",
        Some("connected")
            if !has(&profile["activeServers"], "locknote")
                && !has(&profile["activeTools"], "locknote__search_notes") =>
        {
            "unauthorized"
        }
        Some("connected") => "unavailable",
        _ if service["failure"] == "auth" => "invalidCredentials",
        _ if service["failure"] == "timeout" => "timeout",
        _ => "disconnected",
    }
}

fn arguments(body: &str) -> Result<Value, String> {
    if body.len() > 4096 {
        return Err("搜索参数过长".into());
    }
    let request: Request = serde_json::from_str(body).map_err(|_| "搜索参数无效")?;
    let query = request.args.query.trim();
    let limit = request.args.limit.unwrap_or(10);
    if request.server != "locknote"
        || request.tool != "search_notes"
        || query.is_empty()
        || query.chars().count() > 256
        || query.chars().any(char::is_control)
        || !(1..=10).contains(&limit)
    {
        return Err("仅允许使用有效关键词搜索本机 Locknote 笔记".into());
    }
    Ok(json!({"query":query,"limit":limit}))
}

#[derive(Clone)]
pub(super) struct Grant {
    app: tauri::AppHandle,
    agent: String,
    instance: String,
    version: String,
    epoch: u64,
    session_tools: Value,
    pub address: String,
}

pub(super) fn endpoint(
    app: &tauri::AppHandle,
    agent: &str,
) -> Result<(u16, String, String), String> {
    app.state::<crate::DesktopState>()
        .gateway
        .lock()
        .map_err(|_| UNAVAILABLE)?
        .plugin_endpoint(agent)
}

async fn post(port: u16, token: &str, body: Value) -> Result<Value, String> {
    let client = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(3))
        .timeout(Duration::from_secs(12))
        .build()
        .map_err(|_| UNAVAILABLE)?;
    let mut response = client
        .post(format!("http://127.0.0.1:{port}/v1/desktop/mcp"))
        .bearer_auth(token)
        .header("Content-Type", "application/json")
        .body(body.to_string())
        .send()
        .await
        .map_err(transport_error)?;
    if !response.status().is_success() {
        return Err(UNAVAILABLE.into());
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(transport_error)? {
        if bytes.len() + chunk.len() > 400 * 1024 {
            return Err("搜索结果超限".into());
        }
        bytes.extend_from_slice(&chunk);
    }
    let value: Value = serde_json::from_slice(&bytes).map_err(|_| UNAVAILABLE)?;
    checked_response(value)
}

pub(super) async fn directory_version(
    app: &tauri::AppHandle,
    agent: &str,
) -> Result<(String, String), String> {
    let (port, token, instance) = endpoint(app, agent)?;
    let directory = post(port, &token, json!({"action":"list","key":instance})).await?;
    Ok((
        instance,
        directory["version"].as_str().ok_or(UNAVAILABLE)?.to_owned(),
    ))
}

impl Grant {
    pub fn matches(&self, other: &Self) -> bool {
        self.agent == other.agent
            && self.instance == other.instance
            && self.epoch == other.epoch
            && self.version == other.version
            && self.address == other.address
    }

    pub async fn probe(
        app: tauri::AppHandle,
        agent: String,
        approval: Option<(String, String)>,
    ) -> Result<Self, &'static str> {
        match Self::prepare(app.clone(), agent.clone(), approval).await {
            Ok(grant) => Ok(grant),
            Err(reason) if reason == TIMEOUT => Err("timeout"),
            Err(_) => {
                let (port, token, instance) =
                    endpoint(&app, &agent).map_err(|_| "gatewayUnavailable")?;
                let directory = post(port, &token, json!({"action":"list","key":instance}))
                    .await
                    .map_err(|_| "gatewayUnavailable")?;
                Err(unavailable_state(&directory, &agent))
            }
        }
    }

    async fn prepare(
        app: tauri::AppHandle,
        agent: String,
        approval: Option<(String, String)>,
    ) -> Result<Self, String> {
        let (port, token, instance) = endpoint(&app, &agent)?;
        let session_tools = match approval {
            Some((key, version)) if key == instance => json!({"locknote__search_notes":version}),
            _ => json!({}),
        };
        let info = post(
            port,
            &token,
            json!({"action":"plugin_search_bind","agent":agent,"key":instance,"sessionTools":session_tools}),
        )
        .await?;
        Ok(Self {
            app,
            agent,
            instance,
            session_tools,
            address: info["address"].as_str().ok_or(UNAVAILABLE)?.to_owned(),
            version: info["version"].as_str().ok_or(UNAVAILABLE)?.to_owned(),
            epoch: info["epoch"].as_u64().ok_or(UNAVAILABLE)?,
        })
    }

    pub async fn call(&self, body: &str) -> Result<String, String> {
        let args = arguments(body)?;
        let (port, token, instance) = endpoint(&self.app, &self.agent)?;
        if instance != self.instance {
            return Err("网关已重启，请重新授权".into());
        }
        let result = post(
            port,
            &token,
            json!({"action":"plugin_search","agent":self.agent,"key":instance,
            "version":self.version,"epoch":self.epoch,"args":args,"sessionTools":self.session_tools}),
        )
        .await?;
        if endpoint(&self.app, &self.agent)?.2 != instance {
            return Err(UNAVAILABLE.into());
        }
        result["text"]
            .as_str()
            .filter(|text| text.len() <= 65536)
            .map(str::to_owned)
            .ok_or_else(|| UNAVAILABLE.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dependency_controls_are_scoped_and_do_not_confer_access() {
        assert_eq!(
            operation(r#"{"op":"status","server":"locknote"}"#).unwrap(),
            Operation::Status
        );
        for invalid in [
            r#"{"op":"status","server":"other"}"#,
            r#"{"op":"requestAccess","server":"locknote","agent":"other"}"#,
            r#"{"op":"call","server":"locknote"}"#,
        ] {
            assert!(operation(invalid).is_err());
        }
        let mut directory = json!({"servers":[],"agents":[{"id":"demo"}]});
        assert_eq!(unavailable_state(&directory, "demo"), "unconfigured");
        directory["servers"] = json!([{"name":"locknote","url":"http://127.0.0.1:7420/mcp","state":"idle","tools":["search_notes"]}]);
        assert_eq!(unavailable_state(&directory, "demo"), "disconnected");
        directory["servers"][0]["state"] = json!("connected");
        assert_eq!(unavailable_state(&directory, "demo"), "unauthorized");
        directory["agents"][0]["activeServers"] = json!(["locknote"]);
        assert_eq!(unavailable_state(&directory, "demo"), "unavailable");
    }

    #[test]
    fn timeout_is_actionable_without_forwarding_gateway_details() {
        assert_eq!(
            checked_response(json!({"error":"搜索超时"})).unwrap_err(),
            TIMEOUT
        );
        assert_eq!(
            checked_response(json!({"error":"private gateway detail"})).unwrap_err(),
            UNAVAILABLE
        );
        assert_eq!(
            checked_response(json!({"text":"ok"})).unwrap()["text"],
            "ok"
        );
    }

    #[test]
    fn only_fixed_readonly_calls_are_forwarded() {
        let valid = json!({"server":"locknote","tool":"search_notes","args":{"query":" hello "}});
        assert_eq!(
            arguments(&valid.to_string()).unwrap(),
            json!({"query":"hello","limit":10})
        );
        for (field, value) in [
            ("server", "other"),
            ("tool", "delete_note"),
            ("agent", "other"),
            ("key", "fake"),
        ] {
            let mut altered = valid.clone();
            altered[field] = json!(value);
            assert!(arguments(&altered.to_string()).is_err());
        }
        for args in [
            json!({"query":"x","limit":11}),
            json!({"query":"x","path":"/"}),
            json!({"query":" "}),
        ] {
            let mut altered = valid.clone();
            altered["args"] = args;
            assert!(arguments(&altered.to_string()).is_err());
        }
    }
}
