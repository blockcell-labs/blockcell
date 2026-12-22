use super::{
    broker::{self, Session},
    registry::Registry,
};
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    sync::{LazyLock, Mutex},
    time::{Duration, Instant},
};
use uuid::Uuid;

mod data;
mod remote;
mod system;

fn domain_valid(host: &str) -> bool {
    host.len() <= 253
        && host.contains('.')
        && host.rsplit('.').next().is_some_and(|suffix| {
            suffix.len() >= 2
                && suffix.bytes().all(|byte| byte.is_ascii_lowercase())
                && !matches!(
                    suffix,
                    "local" | "internal" | "localhost" | "lan" | "home" | "arpa"
                )
        })
        && host.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
        })
}

pub(super) fn valid_capability(name: &str) -> bool {
    let identifier = |value: &str| {
        !value.is_empty()
            && value.len() <= 80
            && !value.contains("__")
            && !value.ends_with('_')
            && value
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.'))
    };
    match name {
        "ui.workspace"
        | "storage.private"
        | "fs.private"
        | "db.sqlite"
        | "llm.chat"
        | "dialog.file"
        | "dialog.confirm"
        | "clipboard.read"
        | "clipboard.write"
        | "mcp.call:locknote:search_notes" => true,
        _ => {
            name.strip_prefix("http.request:").is_some_and(domain_valid)
                || name
                    .strip_prefix("mcp.call:")
                    .and_then(|value| value.split_once(':'))
                    .is_some_and(|(server, tool)| {
                        !server.eq_ignore_ascii_case("locknote")
                            && identifier(server)
                            && identifier(tool)
                    })
        }
    }
}

fn field<'a>(args: &'a Value, key: &str) -> Result<&'a str, String> {
    args[key].as_str().ok_or_else(|| "插件请求参数无效".into())
}

pub(super) struct Access<'a> {
    pub gesture: u8,
    pub token: u64,
    pub session: &'a Session,
    pub registry: &'a Registry,
    pub scope: &'a str,
}
impl Access<'_> {
    pub fn request_tool(&self, capability: &str) -> Result<bool, String> {
        self.check()?;
        self.grant(capability)?;
        if self.gesture != 1 || !capability.starts_with("mcp.call:") {
            return Err("请点击按钮申请工具访问权限".into());
        }
        if !self.session.snapshot.temporary {
            return Ok(broker::ask(self.token, self.session, "permissions", capability)?.accepted);
        }
        let (app, agent) = self.session.owner.as_ref().ok_or("会话已结束")?;
        let (instance, version) =
            tauri::async_runtime::block_on(super::search::directory_version(app, agent))?;
        if !broker::ask(self.token, self.session, "sessionTool", capability)?.accepted {
            return Ok(false);
        }
        self.check()?;
        self.registry.allow_session_tool(
            &self.session.snapshot,
            self.scope,
            capability,
            &instance,
            &version,
        )?;
        Ok(true)
    }

    fn check(&self) -> Result<(), String> {
        if !broker::current(self.token) {
            return Err("工作区已变化".into());
        }
        self.session.check_scope(self.scope)?;
        self.registry.check_snapshot(&self.session.snapshot)
    }
    fn require(&self, capability: &str) -> Result<(), String> {
        if !self
            .session
            .snapshot
            .manifest
            .capabilities
            .iter()
            .any(|entry| entry == capability)
        {
            return Err("未声明所需权限".into());
        }
        Ok(())
    }
    fn grant(&self, capability: &str) -> Result<(), String> {
        self.require(capability)?;
        if !self
            .registry
            .granted(&self.session.snapshot.revision, self.scope, capability)?
        {
            return Err("未授权，请点击允许访问或在插件详情中开启权限".into());
        }
        Ok(())
    }
}

pub(super) fn permission(
    token: u64,
    session: &Session,
    registry: &Registry,
    scope: &str,
    capability: &str,
    request: bool,
    gesture: u8,
) -> Result<bool, String> {
    let snapshot = &session.snapshot;
    if !snapshot
        .manifest
        .external()
        .any(|entry| entry == capability)
    {
        return Err("未声明所需权限".into());
    }
    let allowed = registry.granted(&snapshot.revision, scope, capability)?;
    if allowed || !request {
        return Ok(allowed);
    }
    if snapshot.temporary && scope == "preview-local" {
        return Err("工作区尚未就绪，请稍后重新预览".into());
    }
    if gesture != 1 {
        return Err("请点击按钮申请授权".into());
    }
    if !broker::ask(token, session, "sdk", capability)?.accepted {
        return Ok(false);
    }
    let access = Access {
        token,
        session,
        registry,
        scope,
        gesture,
    };
    access.check()?;
    if snapshot.temporary {
        registry.grant_preview(snapshot, scope, &[capability.to_owned()])?;
        return Ok(true);
    }
    registry.change_grants(
        &snapshot.manifest.id,
        &snapshot.revision,
        scope,
        &[capability.to_owned()],
        true,
        Some(&snapshot.epoch),
    )?;
    if let Some((app, agent)) = &session.owner {
        use tauri::Emitter;
        let _ = app.emit_to("main", "plugin://permissions-changed", agent);
    }
    Ok(true)
}

#[derive(Default)]
struct State {
    jobs: HashMap<Uuid, Job>,
    calls: Vec<Instant>,
}
struct Job {
    token: u64,
    task: tokio::task::AbortHandle,
    result: Option<Result<Value, String>>,
    delta: String,
}
impl Drop for Job {
    fn drop(&mut self) {
        self.task.abort();
    }
}
static STATE: LazyLock<Mutex<State>> = LazyLock::new(Default::default);
pub(super) fn revoke() {
    *STATE.lock().unwrap() = State::default();
}

fn start(
    access: &Access,
    work: impl std::future::Future<Output = Result<Value, String>> + Send + 'static,
    id: Uuid,
) -> Result<Value, String> {
    access.check()?;
    let mut state = STATE.lock().unwrap();
    state
        .calls
        .retain(|instant| instant.elapsed() < Duration::from_secs(60));
    if state.jobs.len() >= 6 || state.calls.len() >= 60 {
        return Err("插件调用过于频繁，请稍后重试".into());
    }
    state.calls.push(Instant::now());
    let task = tauri::async_runtime::spawn(async move {
        let result = tokio::time::timeout(Duration::from_secs(65), work)
            .await
            .unwrap_or_else(|_| Err("请求超时".into()));
        if let Some(job) = STATE.lock().unwrap().jobs.get_mut(&id) {
            job.result = Some(result);
        }
    });
    state.jobs.insert(
        id,
        Job {
            token: access.token,
            task: task.inner().abort_handle(),
            result: None,
            delta: String::new(),
        },
    );
    drop(state);
    if !broker::current(access.token) {
        STATE.lock().unwrap().jobs.remove(&id);
        return Err("插件会话已结束".into());
    }
    Ok(json!({"job":id}))
}

pub(super) fn dispatch(
    token: u64,
    session: &Session,
    registry: &Registry,
    scope: &str,
    body: &Value,
    gesture: u8,
) -> Result<Value, String> {
    let access = Access {
        gesture,
        token,
        session,
        registry,
        scope,
    };
    access.check()?;
    let method = field(body, "method")?;
    let args = &body["args"];
    let result = match method {
        "permissions.has" | "permissions.request" => json!(permission(
            token,
            session,
            registry,
            scope,
            field(args, "capability")?,
            method == "permissions.request",
            gesture
        )?),
        "job.poll" | "job.cancel" => {
            let id = Uuid::parse_str(field(args, "job")?).map_err(|_| "无效任务")?;
            let mut state = STATE.lock().unwrap();
            let job = state
                .jobs
                .get_mut(&id)
                .filter(|job| job.token == token)
                .ok_or("任务已结束")?;
            if method == "job.cancel" {
                state.jobs.remove(&id);
                Value::Null
            } else if !job.delta.is_empty() {
                json!({"delta":std::mem::take(&mut job.delta)})
            } else if let Some(value) = job.result.take() {
                state.jobs.remove(&id);
                json!({"done":true,"value":value?})
            } else {
                json!({"done":false})
            }
        }
        name if name.starts_with("fs.") || name.starts_with("db.") => {
            data::handle(&access, name, args)?
        }
        name if name.starts_with("dialog.")
            || name.starts_with("clipboard.")
            || name.starts_with("secrets.") =>
        {
            system::handle(&access, name, args)?
        }
        _ => remote::handle(&access, method, args)?,
    };
    access.check()?;
    Ok(result)
}
