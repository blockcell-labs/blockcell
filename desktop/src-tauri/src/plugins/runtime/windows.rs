use super::{broker, Placement};
use base64::{engine::general_purpose::STANDARD, Engine};
use std::sync::Mutex;
use tauri::{
    http::{Method, Request, Response},
    webview::NewWindowResponse,
    Builder, Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder, WindowEvent, Wry,
};

struct Page {
    token: u64,
    session: String,
    challenge: String,
    document: Option<String>,
}

static PAGE: Mutex<Option<Page>> = Mutex::new(None);

fn label(token: u64) -> String {
    format!("blockcell-plugin-{token}")
}

fn response(kind: &str, body: String) -> Response<Vec<u8>> {
    Response::builder()
        .header("Content-Type", kind)
        .header("Cache-Control", "no-store")
        .header("X-Content-Type-Options", "nosniff")
        .body(body.into_bytes())
        .unwrap()
}

fn handle(caller: &str, request: Request<Vec<u8>>) -> Option<Response<Vec<u8>>> {
    let mut state = PAGE.lock().ok()?;
    let page = state.as_mut()?;
    let token = page.token;
    if caller != label(token)
        || !broker::current(token)
        || request.uri().host() != Some("localhost")
    {
        return None;
    }
    let path = request.uri().path();
    if request.method() == Method::GET && path == "/index.html" {
        return Some(response("text/html; charset=utf-8", page.document.take()?));
    }
    if request.method() != Method::POST
        || request.body().len() > 2 * 1024 * 1024
        || request
            .headers()
            .get("X-BlockCell-Session")?
            .to_str()
            .ok()?
            != page.session
    {
        return None;
    }
    let body = std::str::from_utf8(request.body()).ok()?;
    if path == "/lifecycle" {
        let code = match body.strip_prefix(&page.challenge)? {
            ":ready" => 1,
            ":failed" => 3,
            ":empty" => 5,
            ":startupError" => 6,
            _ => return None,
        };
        broker::blockcell_launch_result(token, code);
        return Some(response("application/json", "{}".into()));
    }
    let search = match path {
        "/storage" => false,
        "/search" => true,
        _ => return None,
    };
    drop(state);
    let gesture = u8::from(
        request
            .headers()
            .get("X-BlockCell-Active")
            .is_some_and(|active| active == "1"),
    );
    let reply = match broker::dispatch(token, body, search, gesture) {
        Ok(value) => serde_json::json!({"value":value}),
        Err(reason) => serde_json::json!({"error":reason}),
    };
    broker::current(token).then(|| response("application/json", reply.to_string()))
}

pub(crate) fn register(builder: Builder<Wry>) -> Builder<Wry> {
    builder.register_asynchronous_uri_scheme_protocol("bcplugin", |context, request, responder| {
        let caller = context.webview_label().to_owned();
        tauri::async_runtime::spawn_blocking(move || {
            let result = handle(&caller, request)
                .unwrap_or_else(|| Response::builder().status(403).body(Vec::new()).unwrap());
            responder.respond(result);
        });
    })
}

fn clear(token: u64) {
    if let Ok(mut state) = PAGE.lock() {
        if state.as_ref().is_some_and(|page| page.token == token) {
            state.take();
        }
    }
}

pub(super) fn destroy(window: &WebviewWindow, token: u64) -> Result<(), String> {
    clear(token);
    if let Some(plugin) = window.get_webview_window(&label(token)) {
        plugin.destroy().map_err(|_| "无法关闭插件窗口")?;
    }
    Ok(())
}

pub(super) fn place(
    window: &WebviewWindow,
    token: u64,
    placement: Placement,
) -> Result<(), String> {
    match placement {
        Placement::Close => super::close(window, token),
        Placement::Command { id } if broker::allows_command(token, &id) => {
            let plugin = window
                .get_webview_window(&label(token))
                .ok_or("插件窗口已关闭")?;
            let command = serde_json::to_string(&id).map_err(|_| "无效的插件命令")?;
            plugin
                .eval(format!("window.runCommand({command})"))
                .map_err(|_| "插件命令发送失败".into())
        }
        Placement::Detach => Ok(()),
        _ => Err("插件窗口请求无效".into()),
    }
}

pub(super) fn show(
    window: &WebviewWindow,
    token: u64,
    title: &str,
    html: String,
    dark: bool,
    viewport: Option<[u32; 2]>,
    storage: bool,
    search: bool,
    preview: bool,
) -> Result<(), String> {
    let session = uuid::Uuid::new_v4().simple().to_string();
    let challenge = uuid::Uuid::new_v4().simple().to_string();
    let nonce = html
        .split_once("nonce=\"")
        .and_then(|(_, tail)| tail.split_once('"'))
        .map(|(value, _)| value)
        .ok_or("插件页面缺少安全标识")?;
    let bridge = include_str!("bridge.js")
        .replace("__STORAGE__", &storage.to_string())
        .replace("__SEARCH__", &search.to_string());
    let inner = html
        .replacen("window.webkit.messageHandlers", &bridge, 1)
        .replace("__LIFECYCLE__", &challenge);
    let outer = include_str!("windows.html")
        .replace("__NONCE__", nonce)
        .replace("__SESSION__", &session)
        .replace("__DOCUMENT__", &STANDARD.encode(inner));
    let previous = PAGE.lock().map_err(|_| "插件窗口不可用")?.replace(Page {
        token,
        session,
        challenge,
        document: Some(outer),
    });
    if let Some(previous) = previous {
        destroy(window, previous.token)?;
    }
    let [width, height] = viewport.unwrap_or([900, 680]);
    let identity: serde_json::Value = serde_json::from_str(title).map_err(|_| "插件名称无效")?;
    let name = identity["name"].as_str().ok_or("插件名称无效")?;
    let title = if preview {
        format!("预览 · {name} — BlockCell")
    } else {
        format!("{name} — BlockCell")
    };
    let url = "bcplugin://localhost/index.html"
        .parse()
        .map_err(|_| "插件窗口地址无效")?;
    let plugin = WebviewWindowBuilder::new(
        window.app_handle(),
        label(token),
        WebviewUrl::CustomProtocol(url),
    )
    .title(title)
    .inner_size(width.clamp(480, 1280) as f64, height.clamp(360, 960) as f64)
    .prevent_overflow()
    .theme(Some(if dark {
        tauri::Theme::Dark
    } else {
        tauri::Theme::Light
    }))
    .incognito(true)
    .devtools(false)
    .on_navigation(|url| {
        matches!(
            url.as_str(),
            "http://bcplugin.localhost/index.html"
                | "bcplugin://localhost/index.html"
                | "about:srcdoc"
        )
    })
    .on_new_window(|_, _| NewWindowResponse::Deny)
    .on_download(|_, _| false)
    .build()
    .map_err(|reason| format!("无法创建插件窗口：{reason}"))?;
    plugin.on_window_event(move |event| {
        if matches!(event, WindowEvent::Destroyed) {
            clear(token);
            broker::blockcell_revoke(token);
        }
    });
    if !broker::current(token) {
        destroy(window, token)?;
    }
    Ok(())
}
