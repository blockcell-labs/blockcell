use super::*;
use anyhow::{anyhow, ensure, Result};
use axum::extract::ConnectInfo;
use blockcell_agent::desktop_project::WebProject;
use blockcell_core::{blocking::spawn_blocking, file_store::atomic_write};
use serde_json::{json, Value};
use std::{
    collections::HashSet,
    net::{Ipv4Addr, SocketAddr, UdpSocket},
    path::PathBuf,
    time::Instant,
};
use tokio::{net::TcpListener, task::JoinHandle};
use uuid::Uuid;

#[derive(Clone, Serialize, Deserialize)]
struct Settings {
    enabled: bool,
    lan: bool,
    port: u16,
    #[serde(skip)]
    password: Option<String>,
    automatic: bool,
    selected: HashSet<String>,
    excluded: HashSet<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            enabled: false,
            lan: true,
            port: 18791,
            password: None,
            automatic: false,
            selected: HashSet::new(),
            excluded: HashSet::new(),
        }
    }
}

impl Settings {
    fn shared(&self, id: &str) -> bool {
        if self.automatic {
            !self.excluded.contains(id)
        } else {
            self.selected.contains(id)
        }
    }

    fn validate(&self) -> Result<()> {
        ensure!(self.port >= 1024, "端口范围为 1024–65535");
        ensure!(!self.enabled || self.password.is_some(), "请先设置登录密码");
        Ok(())
    }
}

#[derive(Clone)]
pub(super) struct Sharing {
    directory: PathBuf,
    options: Arc<RwLock<Settings>>,
}

impl Sharing {
    #[cfg(unix)]
    fn trusted(&self) -> Vec<(PathBuf, WebProject)> {
        use std::os::unix::fs::MetadataExt;
        #[derive(Deserialize)]
        struct Trusted {
            root: PathBuf,
            device: u64,
            inode: u64,
            created: std::time::SystemTime,
        }
        let path = self.directory.join("trusted-projects.json");
        let records = std::fs::read(path)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Vec<Trusted>>(&bytes).ok())
            .unwrap_or_default();
        records
            .into_iter()
            .filter_map(|entry| {
                let root = entry.root;
                if root.canonicalize().ok()? != root {
                    return None;
                }
                let project = WebProject::open(&root, "default").ok()?;
                let meta = root.symlink_metadata().ok()?;
                if meta.dev() != entry.device
                    || meta.ino() != entry.inode
                    || meta.created().ok()? != entry.created
                {
                    return None;
                }
                Some((root, project))
            })
            .collect()
    }

    #[cfg(not(unix))]
    fn trusted(&self) -> Vec<(PathBuf, WebProject)> {
        Vec::new()
    }

    pub(super) fn snapshot(&self) -> Arc<web_projects::Registry> {
        let mut projects = self.trusted();
        let Ok(settings) = self.options.read() else {
            return Arc::default();
        };
        projects.retain(|(_, project)| settings.enabled && settings.shared(project.id()));
        let public = projects
            .into_iter()
            .filter_map(|(root, project)| {
                Some((root.file_name()?.to_string_lossy().into_owned(), project))
            })
            .collect();
        Arc::new(HashMap::from([("default".into(), public)]))
    }
}

#[derive(Deserialize)]
struct Login {
    password: String,
    device: Option<String>,
}

async fn login(
    State(state): State<GatewayState>,
    axum::Extension(sharing): axum::Extension<Sharing>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    Json(body): Json<Login>,
) -> Response {
    let Ok(mut limiter) = state.login_rate_limiter.try_lock() else {
        return StatusCode::TOO_MANY_REQUESTS.into_response();
    };
    if !limiter.is_allowed(peer.ip(), Instant::now()) {
        return StatusCode::TOO_MANY_REQUESTS.into_response();
    }
    let mut sessions = state.web_access.lock().await;
    let Ok(settings) = sharing.options.read() else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    if !settings.enabled
        || !settings
            .password
            .as_deref()
            .is_some_and(|password| secure_eq(&body.password, password))
    {
        limiter.record_failure(peer.ip(), Instant::now());
        return StatusCode::UNAUTHORIZED.into_response();
    }
    limiter.record_success(peer.ip());
    let token = sessions.issue(body.device.unwrap_or_default());
    (
        [(header::CACHE_CONTROL, "no-store")],
        Json(json!({"token":token})),
    )
        .into_response()
}

fn remote_router(mut state: GatewayState, sharing: Sharing) -> Router {
    state.api_token = Some(Uuid::new_v4().to_string());
    state.login_rate_limiter = Default::default();
    state.web_projects = Arc::new(web_projects::Catalog::Desktop(sharing.clone()));
    Router::new()
        .route("/v1/auth/web-login",post(login).layer(DefaultBodyLimit::max(8192)))
        .route("/v1/health", get(handle_health))
        .route("/v1/ws", get(handle_ws_upgrade))
        .route("/v1/web-access", get(web_access::list).post(web_access::revoke))
        .route("/v1/web-agents", get(web_access::agents))
        .route("/v1/tasks", get(handle_tasks))
        .route("/v1/web-runs", get(web_runs::list))
        .route("/v1/web-sessions/search",post(web_sessions::search).layer(DefaultBodyLimit::max(32768)))
        .route("/v1/web-sessions/remove",post(web_sessions::remove).layer(DefaultBodyLimit::max(4096)))
        .route("/v1/web-push",get(web_push::config).post(web_push::manage).layer(DefaultBodyLimit::max(8192)))
        .route("/v1/sessions",get(handle_sessions_list))
        .route("/v1/sessions/:id",get(handle_session_get))
        .route("/v1/sessions/:id/rename",put(handle_session_rename))
        .route("/v1/web-projects",get(web_projects::list))
        .route("/v1/web-projects/:id/workbench",get(web_workbench::handle))
        .route("/v1/pool/status",get(handle_pool_status))
        .route("/v1/files/download",get(handle_files_download))
        .route("/v1/files/upload",post(handle_files_upload).layer(DefaultBodyLimit::max(MAX_FILE_UPLOAD_BODY_BYTES)))
        .route_layer(middleware::from_fn_with_state(state.clone(),auth_middleware))
        .route("/v2",get(||async { axum::response::Redirect::permanent("/v2/") }))
        .route("/v2/",get(webui::handle_v2_static))
        .route("/v2/*path",get(webui::handle_v2_static))
        .route("/v2/env.js",get(||async { ([(header::CONTENT_TYPE,"application/javascript"),(header::CACHE_CONTROL,"no-store")],"window.BLOCKCELL_API_BASE = location.origin;") }))
        .layer(middleware::from_fn(|axum::Extension(access):axum::Extension<Sharing>,ConnectInfo(peer):ConnectInfo<SocketAddr>,req:Request<axum::body::Body>,next:Next| async move {
            if !access.options.read().is_ok_and(|settings| settings.enabled) { return StatusCode::SERVICE_UNAVAILABLE.into_response(); }
            if !matches!(peer.ip(),std::net::IpAddr::V4(ip) if ip.is_private() || ip.is_loopback()) { return StatusCode::FORBIDDEN.into_response(); }
            next.run(req).await
        }))
        .layer(axum::Extension(sharing))
        .with_state(state)
}

fn lan_address() -> Option<Ipv4Addr> {
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok()?;
    socket.connect((Ipv4Addr::new(192, 168, 0, 1), 80)).ok()?;
    match socket.local_addr().ok()?.ip() {
        std::net::IpAddr::V4(ip) if ip.is_private() => Some(ip),
        _ => None,
    }
}

struct Controller {
    sharing: Sharing,
    sessions: Arc<Mutex<web_access::Sessions>>,
    servers: Vec<JoinHandle<()>>,
    address: Option<Ipv4Addr>,
    error: String,
}

impl Controller {
    fn running(&self) -> bool {
        !self.servers.is_empty() && self.servers.iter().all(|server| !server.is_finished())
    }

    async fn stop(&mut self) {
        if let Ok(mut options) = self.sharing.options.write() {
            options.enabled = false;
        }
        for server in self.servers.drain(..) {
            server.abort();
            let _ = server.await;
        }
        *self.sessions.lock().await = Default::default();
        self.address = None;
    }

    async fn apply(
        &mut self,
        state: &GatewayState,
        settings: Settings,
        persist: bool,
    ) -> Result<()> {
        settings.validate()?;
        let previous = self.sharing.options.read().unwrap().clone();
        let start = settings.enabled && !self.running();
        let mut listeners = Vec::new();
        let mut lan = None;
        if start {
            if settings.lan {
                lan = Some(
                    lan_address()
                        .ok_or_else(|| anyhow!("找不到局域网地址，请检查网络或选择仅本机"))?,
                );
            }
            for ip in std::iter::once(Ipv4Addr::LOCALHOST).chain(lan) {
                listeners.push(TcpListener::bind((ip, settings.port)).await.map_err(|_| {
                    anyhow!("无法监听 {ip}:{}，请检查端口是否被占用", settings.port)
                })?);
            }
        }
        if !settings.enabled {
            self.stop().await;
        }
        if settings.password != previous.password {
            let password = settings.password.clone();
            let Json(saved) = state
                .update_config(move |config| {
                    config.gateway.webui_pass = password;
                    Ok(json!({"status":"ok"}))
                })
                .await;
            ensure!(
                saved["status"] == "ok",
                "无法保存登录密码，请检查 config.json5 和写入权限"
            );
        }
        if persist {
            let path = self.sharing.directory.join("web-access.json");
            let data = serde_json::to_vec(&settings)?;
            spawn_blocking(move || atomic_write(&path, &data)).await??;
        }
        if start {
            self.stop().await;
            self.sharing.options = Arc::new(RwLock::new(settings.clone()));
            self.sessions = Default::default();
            let mut remote = state.clone();
            remote.web_access = self.sessions.clone();
            let app = remote_router(remote, self.sharing.clone());
            self.address = lan;
            for listener in listeners {
                let service = app
                    .clone()
                    .into_make_service_with_connect_info::<SocketAddr>();
                self.servers.push(tokio::spawn(async move {
                    let _ = axum::serve(listener, service).await;
                }));
            }
        } else {
            let mut sessions = self.sessions.lock().await;
            if settings.password != previous.password {
                *sessions = Default::default();
            }
            *self.sharing.options.write().unwrap() = settings;
        }
        self.error.clear();
        Ok(())
    }

    async fn manage(&mut self, state: &GatewayState, body: Value) -> Result<Value> {
        let mut settings = self.sharing.options.read().unwrap().clone();
        let action = body["action"].as_str().unwrap_or_default();
        if action == "bindings" {
            let agent = body["agent"].as_str().unwrap_or_default().to_owned();
            ensure!(state.config.agent_exists(&agent), "智能体不可用");
            let sharing = self.sharing.clone();
            let path = state.paths.base.join("web_runs.sqlite");
            return spawn_blocking(move || -> Result<Value> {
                #[derive(Deserialize)]
                struct Recent { id: String, root: PathBuf }
                let recent = std::fs::read(sharing.directory.join("recent-projects.json")).ok()
                    .and_then(|bytes| serde_json::from_slice::<Vec<Recent>>(&bytes).ok()).unwrap_or_default();
                let trusted: HashSet<_> = sharing.trusted().into_iter().map(|(root,_)| root).collect();
                let mut ids = HashMap::new();
                for item in recent {
                    if trusted.contains(&item.root) {
                        if let Ok(project) = WebProject::open(&item.root,&agent) { ids.insert(item.id,project.id().to_owned()); }
                    }
                }
                let mut db = web_runs::database(&path)?;
                let tx = db.transaction()?;
                if let Some(legacy) = body["legacy"].as_object() {
                    for (chat,recent) in legacy {
                        if let Some(project) = recent.as_str().and_then(|id| ids.get(id)) {
                            tx.execute("INSERT OR IGNORE INTO web_bindings(agent,chat,project) VALUES (?1,?2,?3)",rusqlite::params![agent,chat,project])?;
                        }
                    }
                }
                tx.commit()?;
                let reverse: HashMap<_,_> = ids.into_iter().map(|(recent,id)|(id,recent)).collect();
                let mut query = db.prepare("SELECT chat,project FROM web_bindings WHERE agent=?1")?;
                let bindings = query.query_map([agent],|row| Ok((row.get::<_,String>(0)?,reverse.get(&row.get::<_,String>(1)?).cloned())))?
                    .collect::<rusqlite::Result<HashMap<_,_>>>()?;
                Ok(json!({"bindings":bindings}))
            }).await?;
        }
        if action == "reveal" {
            return Ok(
                json!({"password":settings.password.as_ref().unwrap_or(&state.web_password)}),
            );
        }
        if action == "disable" {
            settings.enabled = false;
            self.apply(state, settings.clone(), true).await?;
        }
        let sharing = self.sharing.clone();
        let projects = spawn_blocking(move || sharing.trusted()).await?;
        match action {
            "status" | "disable" => (),
            "revoke" => {
                let mut sessions = self.sessions.lock().await;
                let id = body["id"].as_str().ok_or_else(|| anyhow!("请选择设备"))?;
                if id == "all" {
                    *sessions = Default::default();
                } else {
                    sessions.revoke(id);
                }
            }
            "enable" | "password" | "projects" => {
                if action == "enable" {
                    ensure!(!self.running(), "服务已启动，请先关闭再调整监听地址");
                    settings.enabled = true;
                    if let Some(port) = body.get("port") {
                        settings.port = serde_json::from_value(port.clone())?;
                    }
                    if let Some(lan) = body.get("lan") {
                        settings.lan = serde_json::from_value(lan.clone())?;
                    }
                }
                if action == "password" || (action == "enable" && body.get("password").is_some()) {
                    let value = body["password"].as_str().unwrap_or_default().to_owned();
                    ensure!(
                        value.trim().chars().count() >= 12 && value.len() <= 256,
                        "密码至少 12 个字符，最多 256 字节"
                    );
                    ensure!(
                        !value.contains("${") && !value.chars().any(char::is_control),
                        "密码不能包含配置变量或控制字符"
                    );
                    settings.password = Some(value);
                }
                if action == "projects" || (action == "enable" && body.get("selected").is_some()) {
                    let selected: HashSet<String> =
                        serde_json::from_value(body["selected"].clone())?;
                    let known: HashSet<String> = projects
                        .iter()
                        .map(|(_, project)| project.id().to_owned())
                        .collect();
                    ensure!(
                        selected.is_subset(&known),
                        "项目信任状态已变化，请刷新后重试"
                    );
                    settings.automatic = body["automatic"].as_bool().unwrap_or(false);
                    settings.excluded.retain(|id| !known.contains(id));
                    settings
                        .excluded
                        .extend(known.difference(&selected).cloned());
                    settings.selected = selected;
                }
                self.apply(state, settings.clone(), action != "password")
                    .await?;
                let _ = state.ws_broadcast.send(web_runs::change("", "", "projects"));
            }
            _ => return Err(anyhow!("未知的远程访问操作")),
        }
        let link = self
            .address
            .and_then(|ip| web_access::qr(&format!("http://{ip}:{}/v2/", settings.port)));
        let projects:Vec<_> = projects.iter().map(|(root,project)| json!({"id":project.id(),"name":root.file_name().unwrap_or_default().to_string_lossy(),"path":root,"shared":settings.shared(project.id())})).collect();
        Ok(
            json!({"running":self.running(),"enabled":settings.enabled,"lan":settings.lan,"port":settings.port,"hours":web_access::LOGIN_HOURS,
            "configured":settings.password.is_some(),"automatic":settings.automatic,"projects":projects,"share":link,
            "sessions":self.sessions.lock().await.devices(),"warning":self.error}),
        )
    }
}

async fn manage(
    State(state): State<GatewayState>,
    axum::Extension(controller): axum::Extension<Arc<Mutex<Controller>>>,
    Json(body): Json<Value>,
) -> Response {
    if !mcp::authorized(&body) {
        return Json(json!({"error":"仅限本机 Desktop 管理远程访问"})).into_response();
    }
    let result = controller
        .lock()
        .await
        .manage(&state, body)
        .await
        .unwrap_or_else(|error| json!({"error":error.to_string()}));
    ([(header::CACHE_CONTROL, "no-store")], Json(result)).into_response()
}

pub(super) async fn attach(
    app: Router<GatewayState>,
    state: &GatewayState,
    mut shutdown: broadcast::Receiver<()>,
) -> Router<GatewayState> {
    if !mcp::is_desktop() {
        return app;
    }
    let Some(directory) = std::env::var_os("BLOCKCELL_DESKTOP_CONFIG_DIR")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
    else {
        return app;
    };
    let mut settings = std::fs::read(directory.join("web-access.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Settings>(&bytes).ok())
        .unwrap_or_default();
    settings.password = state
        .config
        .gateway
        .webui_pass
        .clone()
        .filter(|value| !value.is_empty());
    if settings.password.is_none() {
        settings.enabled = false;
    }
    let mut control = Controller {
        sharing: Sharing {
            directory,
            options: Arc::new(RwLock::new(settings.clone())),
        },
        sessions: Default::default(),
        servers: Vec::new(),
        address: None,
        error: String::new(),
    };
    if settings.enabled {
        if let Err(error) = control.apply(state, settings, false).await {
            control.error = error.to_string();
        }
    }
    let controller = Arc::new(Mutex::new(control));
    let stopping = controller.clone();
    tokio::spawn(async move {
        let _ = shutdown.recv().await;
        stopping.lock().await.stop().await;
    });
    app.route(
        "/v1/desktop/web",
        post(manage)
            .layer::<_, std::convert::Infallible>(axum::Extension(controller))
            .layer(DefaultBodyLimit::max(65536)),
    )
}
