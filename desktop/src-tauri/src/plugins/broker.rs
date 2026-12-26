use super::{
    registry::{Registry, RuntimeSnapshot},
    runtime::Launch,
};
use sha2::{Digest, Sha256};
use std::{
    ffi::{c_char, CStr, CString},
    path::PathBuf,
    sync::{mpsc, Arc, Mutex},
};
use tauri::{Emitter, Manager};
use uuid::Uuid;

#[derive(Clone)]
pub(super) struct Session {
    pub ticket: Uuid,
    pub snapshot: Arc<RuntimeSnapshot>,
    pub owner: Option<(tauri::AppHandle, String)>,
    pub search: Option<super::search::Grant>,
    pub root: PathBuf,
    pub scope: Option<String>,
}

impl Session {
    pub fn check_scope(&self, scope: &str) -> Result<(), String> {
        if self.snapshot.temporary && scope == "preview-local" {
            return Ok(());
        }
        if let Some((app, agent)) = &self.owner {
            if workspace_scope(app, agent)? != scope {
                return Err("工作区已变化，请重新打开插件".into());
            }
        }
        Ok(())
    }
}

pub(super) fn workspace_scope(app: &tauri::AppHandle, agent: &str) -> Result<String, String> {
    let workspace = app
        .state::<crate::DesktopState>()
        .gateway
        .lock()
        .map_err(|_| "网关不可用")?
        .plugin_workspace(agent)?;
    let mut hash = Sha256::new();
    hash.update(agent.as_bytes());
    hash.update([0]);
    hash.update(workspace.as_os_str().as_encoded_bytes());
    Ok(format!("{:x}", hash.finalize()))
}

#[derive(Clone)]
pub(super) enum Target {
    Installed(Session),
    Trial(Session, Arc<Mutex<Registry>>, Option<String>),
    Preview(super::runtime::Preview),
}

impl Target {
    fn installed(&self) -> Option<&Session> {
        match self {
            Self::Installed(session) => Some(session),
            Self::Trial(..) | Self::Preview(_) => None,
        }
    }
}

impl From<Session> for Target {
    fn from(session: Session) -> Self {
        Self::Installed(session)
    }
}

#[derive(Default)]
struct Broker {
    opening: Option<Uuid>,
    prompt: Option<(Uuid, mpsc::Sender<Decision>)>,
    cancel_search: Option<Box<dyn FnOnce() + Send>>,
    pending: Option<mpsc::Sender<Launch>>,
    agent: Option<String>,
    active: Option<Target>,
    generation: u64,
}

impl Broker {
    fn reserve(&mut self, agent: &str, ticket: Uuid) -> Result<(), String> {
        if self.agent.as_deref() != Some(agent) {
            return Err("安全模式已开启或工作区已变化".into());
        }
        if self.pending.is_some() || self.opening.is_some() {
            return Err("已有插件正在启动".into());
        }
        self.opening = Some(ticket);
        Ok(())
    }

    fn finish_open(&mut self) {
        self.opening = None;
    }

    fn cancel_open(&mut self, ticket: Uuid) -> Option<u64> {
        if self.opening != Some(ticket) {
            return None;
        }
        self.finish_open();
        self.pending.as_ref()?;
        self.revoke();
        Some(self.generation)
    }

    fn revoke(&mut self) {
        super::sdk::revoke();
        self.prompt = None;
        if let Some(cancel) = self.cancel_search.take() {
            cancel();
        }
        self.pending = None;
        self.active = None;
    }

    fn revoke_if_current(&mut self, token: u64) {
        if self.generation == token {
            self.revoke();
        }
    }

    fn sync(&mut self, agent: Option<String>) -> Option<u64> {
        if self.agent == agent && agent.is_some() {
            return None;
        }
        self.agent = agent;
        self.finish_open();
        self.revoke();
        (self.generation != 0).then_some(self.generation)
    }

    fn start(&mut self, agent: &str, target: Target) -> Result<u64, String> {
        if self.agent.as_deref() != Some(agent) {
            return Err("安全模式已开启或工作区已变化".into());
        }
        if !self
            .active
            .as_ref()
            .and_then(Target::installed)
            .zip(target.installed())
            .is_some_and(|(old, session)| {
                old.ticket == session.ticket
                    && old.search.is_none()
                    && session.search.is_none()
                    && old.snapshot == session.snapshot
                    && old.scope == session.scope
                    && old.root == session.root
            })
        {
            self.generation += 1;
            self.revoke();
            self.active = Some(target);
        }
        Ok(self.generation)
    }

    fn current(&self, token: u64) -> Option<&Target> {
        self.active.as_ref().filter(|_| token == self.generation)
    }

    fn workspace(&self, ticket: Uuid) -> Option<u64> {
        let session = self.active.as_ref()?.installed()?;
        (session.ticket == ticket).then_some(self.generation)
    }
}

static HOST: Mutex<Broker> = Mutex::new(Broker {
    opening: None,
    prompt: None,
    cancel_search: None,
    pending: None,
    agent: None,
    active: None,
    generation: 0,
});

pub(super) struct Opening(Uuid);

impl Opening {
    pub fn reserve(agent: &str, ticket: Uuid) -> Result<Self, String> {
        HOST.lock()
            .map_err(|_| "插件状态不可用")?
            .reserve(agent, ticket)?;
        Ok(Self(ticket))
    }

    pub fn current(&self) -> bool {
        HOST.lock().is_ok_and(|host| host.opening == Some(self.0))
    }

    pub fn ticket(&self) -> Uuid {
        self.0
    }
}

impl Drop for Opening {
    fn drop(&mut self) {
        if let Ok(mut host) = HOST.lock() {
            if host.opening == Some(self.0) {
                host.finish_open();
            }
        }
    }
}

pub(super) fn cancel_open(ticket: Uuid) -> Result<Option<u64>, String> {
    Ok(HOST
        .lock()
        .map_err(|_| "插件状态不可用")?
        .cancel_open(ticket))
}

pub(super) fn sync(agent: Option<String>) -> Result<Option<u64>, String> {
    Ok(HOST.lock().map_err(|_| "插件状态不可用")?.sync(agent))
}

pub(super) fn active_agent(agent: &str) -> bool {
    HOST.lock()
        .is_ok_and(|host| host.agent.as_deref() == Some(agent))
}

pub(super) fn begin(
    agent: &str,
    session: impl Into<Target>,
) -> Result<(u64, mpsc::Receiver<Launch>), String> {
    let mut host = HOST.lock().map_err(|_| "插件状态不可用")?;
    if host.pending.is_some() {
        return Err("插件正在启动".into());
    }
    let target = session.into();
    if target.installed().map(|session| session.ticket) != host.opening {
        return Err("插件启动已取消".into());
    }
    let token = host.start(agent, target)?;
    let (sender, receiver) = mpsc::channel();
    host.pending = Some(sender);
    Ok((token, receiver))
}

#[no_mangle]
pub extern "C" fn blockcell_launch_result(token: u64, code: u8) {
    let outcome = match code {
        1 => Launch::Ready,
        2 => Launch::Unavailable,
        3 => Launch::Failed,
        4 => Launch::TimedOut,
        5 => Launch::Empty,
        6 => Launch::StartupError,
        _ => return,
    };
    if let Ok(mut host) = HOST.lock() {
        if host.current(token).is_some() {
            if let Some(sender) = host.pending.take() {
                let _ = sender.send(outcome);
            }
        }
    }
}

pub(super) fn current(token: u64) -> bool {
    HOST.lock().is_ok_and(|host| host.current(token).is_some())
}

pub(super) fn workspace(ticket: Uuid) -> Option<u64> {
    HOST.lock().ok()?.workspace(ticket)
}

pub(super) fn allows_command(token: u64, id: &str) -> bool {
    HOST.lock().is_ok_and(|host| {
        host.pending.is_none()
            && host
                .current(token)
                .and_then(Target::installed)
                .is_some_and(|session| {
                    session
                        .snapshot
                        .manifest
                        .commands
                        .iter()
                        .any(|command| command.id == id)
                })
    })
}

#[no_mangle]
pub extern "C" fn blockcell_plugin_current(token: u64) -> bool {
    current(token)
}

pub(super) fn active_revision() -> Option<(u64, String, bool)> {
    let host = HOST.lock().ok()?;
    match host.active.as_ref()? {
        Target::Installed(session) => {
            Some((host.generation, session.snapshot.revision.clone(), false))
        }
        Target::Trial(_, _, Some(revision)) => Some((host.generation, revision.clone(), true)),
        _ => None,
    }
}

#[no_mangle]
pub extern "C" fn blockcell_revoke(token: u64) {
    if let Ok(mut host) = HOST.lock() {
        host.revoke_if_current(token);
    }
}

#[no_mangle]
pub extern "C" fn blockcell_plugin_exited(token: u64) {
    let session = {
        let Ok(mut host) = HOST.lock() else { return };
        let Some(session) = host.current(token).and_then(Target::installed).cloned() else {
            return;
        };
        host.revoke();
        session
    };
    tauri::async_runtime::spawn_blocking(move || {
        let result = Registry::open(&session.root).and_then(|mut registry| {
            registry.record_exit(&session.snapshot.revision, &session.snapshot.epoch)
        });
        if let Some((app, _)) = session.owner {
            let _ = app.emit(
                "plugin://runtime-exit",
                (session.ticket.to_string(), result.ok()),
            );
        }
    });
}

#[tauri::command]
pub(crate) fn answer_plugin_mcp(
    id: String,
    accepted: bool,
    secret: Option<String>,
) -> Result<(), String> {
    let mut host = HOST.lock().map_err(|_| "插件状态不可用")?;
    if !host
        .prompt
        .as_ref()
        .is_some_and(|(key, _)| key.to_string() == id)
    {
        return Err("插件请求已失效".into());
    }
    let (_, reply) = host.prompt.take().unwrap();
    reply
        .send(Decision { accepted, secret })
        .map_err(|_| "插件请求已结束".into())
}

pub(super) struct Decision {
    pub accepted: bool,
    pub secret: Option<String>,
}

fn prompt(token: u64, session: &Session, kind: &str, address: &str) -> Result<bool, String> {
    ask(token, session, kind, address).map(|answer| answer.accepted)
}

pub(super) fn ask(
    token: u64,
    session: &Session,
    kind: &str,
    address: &str,
) -> Result<Decision, String> {
    let (app, agent) = session.owner.as_ref().ok_or("插件会话已结束")?;
    let id = Uuid::new_v4();
    let (sender, receiver) = mpsc::channel();
    {
        let mut host = HOST.lock().map_err(|_| "插件状态不可用")?;
        host.current(token).ok_or("插件会话已结束")?;
        if host.prompt.is_some() || host.pending.is_some() {
            return Err("请在插件加载后再操作".into());
        }
        host.prompt = Some((id, sender));
    }
    let payload = serde_json::json!({"id":id.to_string(),"kind":kind,"agent":agent,"address":address,
        "plugin":session.snapshot.manifest.name,"pluginId":session.snapshot.manifest.id,"temporary":session.snapshot.temporary});
    let result = app
        .emit_to("main", "plugin://mcp-request", payload)
        .map_err(|_| "无法打开授权窗口".to_owned())
        .and_then(|_| {
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.show();
                let _ = window.set_focus();
            }
            receiver
                .recv_timeout(std::time::Duration::from_secs(180))
                .map_err(|_| "插件请求已取消".to_owned())
        });
    let _ = app.emit_to("main", "plugin://mcp-finished", id.to_string());
    let mut host = HOST.lock().map_err(|_| "插件状态不可用")?;
    if host.prompt.as_ref().is_some_and(|(key, _)| *key == id) {
        host.prompt = None;
    }
    host.current(token).ok_or("插件会话已结束")?;
    result
}

fn set_grant(token: u64, grant: Option<super::search::Grant>) -> Result<(), String> {
    let mut host = HOST.lock().map_err(|_| "插件状态不可用")?;
    host.current(token).ok_or("插件会话已结束")?;
    let Some(Target::Installed(session) | Target::Trial(session, ..)) = host.active.as_mut() else {
        return Err("插件会话已结束".into());
    };
    session.search = grant;
    Ok(())
}

fn dispatch_search(
    token: u64,
    session: &Session,
    registry: &Registry,
    request: &str,
    scope: &str,
    gesture: u8,
) -> Result<String, String> {
    use super::search::{Grant, Operation};
    registry.check_snapshot(&session.snapshot)?;
    if !session.snapshot.manifest.note_search() || !current(token) {
        return Err("笔记搜索未授权".into());
    }
    let op = super::search::operation(request)?;
    const CAPABILITY: &str = "mcp.call:locknote:search_notes";
    if matches!(
        op,
        Operation::RequestAccess | Operation::OpenSettings | Operation::Reconnect
    ) && gesture != 1
    {
        return Err("请点击按钮管理笔记服务".into());
    }
    if !super::sdk::permission(
        token,
        session,
        registry,
        scope,
        CAPABILITY,
        op == Operation::RequestAccess,
        gesture,
    )? {
        return if op == Operation::Call {
            Err("未授权笔记搜索".into())
        } else {
            Ok("accessRequired".into())
        };
    }
    let (app, agent) = session.owner.as_ref().ok_or("插件会话已结束")?;
    let access = super::sdk::Access {
        token,
        session,
        registry,
        scope,
        gesture,
    };
    let probe = || {
        let approval = super::search::endpoint(app, agent)
            .ok()
            .and_then(|(_, _, instance)| {
                registry
                    .session_tool(&session.snapshot, scope, CAPABILITY, &instance)
                    .ok()
                    .flatten()
                    .map(|version| (instance, version))
            });
        tauri::async_runtime::block_on(Grant::probe(app.clone(), agent.clone(), approval))
    };
    if op == Operation::OpenSettings || op == Operation::Reconnect {
        let kind = if op == Operation::OpenSettings {
            "settings"
        } else {
            "reconnect"
        };
        prompt(token, session, kind, CAPABILITY)?;
    }
    let mut binding = probe();
    if op == Operation::RequestAccess
        && matches!(binding, Err("unauthorized"))
        && access.request_tool(CAPABILITY)?
    {
        binding = probe();
    }
    session.check_scope(scope)?;
    registry.check_snapshot(&session.snapshot)?;
    let grant = match binding {
        Ok(grant) => grant,
        Err(state) => {
            set_grant(token, None)?;
            return if op == Operation::Call {
                Err(state.into())
            } else {
                Ok(state.into())
            };
        }
    };
    if !session
        .search
        .as_ref()
        .is_some_and(|previous| previous.matches(&grant))
    {
        set_grant(token, Some(grant.clone()))?;
    }
    if op != Operation::Call {
        return Ok("connected".into());
    }
    let task = {
        let mut host = HOST.lock().map_err(|_| "插件状态不可用")?;
        host.current(token).ok_or("插件会话已结束")?;
        if host.cancel_search.is_some() {
            return Err("已有搜索正在进行".into());
        }
        let body = request.to_owned();
        let task = tauri::async_runtime::spawn(async move { grant.call(&body).await });
        let abort = task.inner().abort_handle();
        host.cancel_search = Some(Box::new(move || abort.abort()));
        task
    };
    let result = tauri::async_runtime::block_on(task);
    {
        let mut host = HOST.lock().map_err(|_| "插件状态不可用")?;
        host.current(token).ok_or("插件会话已结束")?;
        host.cancel_search = None;
    }
    session.check_scope(scope)?;
    registry.check_snapshot(&session.snapshot)?;
    result.map_err(|_| "搜索已取消")?
}

pub(super) fn dispatch(
    token: u64,
    request: &str,
    search: bool,
    gesture: u8,
) -> Result<Option<String>, String> {
    let target = HOST
        .lock()
        .map_err(|_| "插件状态不可用")?
        .current(token)
        .cloned()
        .ok_or("插件会话已结束")?;
    let persistent;
    let temporary;
    let (session, registry) = match &target {
        Target::Installed(session) => {
            persistent = Registry::connect_runtime(&session.root)?;
            (session, &persistent)
        }
        Target::Trial(session, data, _) => {
            temporary = data.lock().map_err(|_| "预览数据不可用")?;
            (session, &*temporary)
        }
        Target::Preview(_) => return Err("试用不支持真实服务".into()),
    };
    if !session.snapshot.manifest.sdk_bridge() {
        return Err("未授权插件接口".into());
    }
    let workspace = if let Some(scope) = &session.scope {
        scope.clone()
    } else {
        let (app, agent) = session.owner.as_ref().ok_or("插件会话已结束")?;
        let workspace = workspace_scope(app, agent)?;
        let mut host = HOST.lock().map_err(|_| "插件状态不可用")?;
        host.current(token).ok_or("插件会话已结束")?;
        let Some(Target::Installed(active)) = host.active.as_mut() else {
            return Err("插件会话已结束".into());
        };
        if active.scope.get_or_insert_with(|| workspace.clone()) != &workspace {
            return Err("工作区已变化，请重新打开插件".into());
        }
        workspace
    };
    let scope = workspace.as_str();
    if search {
        session.check_scope(scope)?;
        return dispatch_search(token, session, registry, request, scope, gesture).map(Some);
    }
    if let Ok(body) = serde_json::from_str::<serde_json::Value>(request) {
        if body["op"] == "sdk" {
            return super::sdk::dispatch(token, session, registry, scope, &body, gesture)
                .map(|value| Some(value.to_string()));
        }
    }
    registry.storage_with_commit(&session.snapshot, scope, request, |tx| {
        session.check_scope(scope)?;
        let host = HOST.lock().map_err(|_| "插件状态不可用")?;
        host.current(token).ok_or("插件会话已结束")?;
        tx.commit().map_err(|_| "无法保存插件数据".into())
    })
}

#[no_mangle]
pub unsafe extern "C" fn blockcell_plugin_request(
    token: u64,
    body: *const c_char,
    search: bool,
    gesture: u8,
) -> *mut c_char {
    if body.is_null() {
        return std::ptr::null_mut();
    }
    let result = unsafe { CStr::from_ptr(body) }
        .to_str()
        .map_err(|_| "请求编码无效".to_owned())
        .and_then(|request| dispatch(token, request, search, gesture));
    if !current(token) {
        return std::ptr::null_mut();
    }
    let json = match result {
        Ok(value) => serde_json::json!({"value":value}),
        Err(error) => serde_json::json!({"error":error}),
    };
    CString::new(json.to_string()).map_or(std::ptr::null_mut(), CString::into_raw)
}

#[no_mangle]
pub unsafe extern "C" fn blockcell_plugin_request_free(reply: *mut c_char) {
    if !reply.is_null() {
        drop(unsafe { CString::from_raw(reply) });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_never_reuses_live_authority_or_previous_preview() {
        let mut host = Broker::default();
        let preview = Target::Preview(super::super::runtime::Preview::Board);
        assert!(host.start("alpha", preview.clone()).is_err());
        host.sync(Some("alpha".into()));
        let live = Session {
            ticket: Uuid::new_v4(),
            snapshot: RuntimeSnapshot::fixture(),
            owner: None,
            search: None,
            root: PathBuf::new(),
            scope: Some("real".into()),
        };
        let old = host.start("alpha", live.into()).unwrap();
        let token = host.start("alpha", preview.clone()).unwrap();
        assert!(host.current(old).is_none());
        assert!(host.current(token).unwrap().installed().is_none());
        let fresh = host.start("alpha", preview).unwrap();
        assert_ne!(token, fresh);
        host.sync(None);
        assert!(host.current(fresh).is_none());
    }

    #[test]
    fn delayed_close_after_switch_cannot_revoke_a_new_window() {
        let mut host = Broker::default();
        let preview = Target::Preview(super::super::runtime::Preview::Board);
        assert_eq!(host.sync(Some("alpha".into())), None);
        let first = host.start("alpha", preview.clone()).unwrap();
        assert_eq!(host.sync(Some("alpha".into())), None);
        assert_eq!(host.sync(Some("beta".into())), Some(first));
        let second = host.start("beta", preview).unwrap();
        host.revoke_if_current(first);
        assert!(host.current(second).is_some());
        assert_eq!(host.sync(None), Some(second));
        assert!(host.current(second).is_none());
    }

    #[test]
    fn cancelled_open_is_scoped_to_the_pending_ticket() {
        let mut host = Broker::default();
        host.sync(Some("alpha".into()));
        let target = Target::Preview(super::super::runtime::Preview::Board);
        let token = host.start("alpha", target).unwrap();
        let first = Uuid::new_v4();
        let second = Uuid::new_v4();
        host.reserve("alpha", first).unwrap();
        assert!(host.reserve("alpha", second).is_err());
        assert_eq!(host.cancel_open(first), None);
        assert!(host.current(token).is_some());
        host.reserve("alpha", second).unwrap();
        let (sender, receiver) = mpsc::channel();
        host.pending = Some(sender);
        assert_eq!(host.cancel_open(first), None);
        assert!(host.pending.is_some());
        assert_eq!(host.cancel_open(second), Some(token));
        assert!(host.current(token).is_none());
        assert!(receiver.try_recv().is_err());
        host.reserve("alpha", first).unwrap();
        host.sync(None);
        host.sync(Some("alpha".into()));
        assert!(host.opening.is_none());
    }

    #[test]
    fn stale_window_cannot_reuse_grant_after_pause_or_workspace_switch() {
        let mut host = Broker::default();
        let session = Target::Installed(Session {
            ticket: Uuid::new_v4(),
            snapshot: RuntimeSnapshot::fixture(),
            owner: None,
            search: None,
            root: PathBuf::new(),
            scope: Some("alpha".into()),
        });
        assert!(host.start("alpha", session.clone()).is_err());
        host.sync(Some("alpha".into()));
        let token = host.start("alpha", session.clone()).unwrap();
        assert_eq!(host.start("alpha", session.clone()).unwrap(), token);
        let ticket = session.installed().unwrap().ticket;
        assert_eq!(host.workspace(ticket), Some(token));
        assert_eq!(host.workspace(Uuid::new_v4()), None);
        let (sender, cancelled) = mpsc::channel();
        host.cancel_search = Some(Box::new(move || sender.send(()).unwrap()));
        assert!(host.current(token + 1).is_none());
        host.sync(None);
        assert_eq!(host.workspace(ticket), None);
        assert!(cancelled.try_recv().is_ok());
        assert!(host.current(token).is_none());
        host.sync(Some("alpha".into()));
        let reopened = host.start("alpha", session.clone()).unwrap();
        assert_ne!(token, reopened);
        host.sync(Some("beta".into()));
        assert!(host.current(reopened).is_none());
        assert!(host.start("alpha", session).is_err());
    }
}
