use super::{broker, package::Manifest};
use base64::{engine::general_purpose::STANDARD, Engine};
use std::collections::BTreeMap;
#[cfg(target_os = "macos")]
use std::ffi::CString;
#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub(crate) use windows::register;

pub(super) const DEMO_ID: &str = "local.demo.stock-board";
pub(super) const SEARCH_ID: &str = "local.demo.locknote-search";

#[derive(Clone, PartialEq, Debug)]
pub(super) enum Preview {
    Board,
    Search,
}

#[derive(Clone, Copy, PartialEq, Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum Launch {
    Ready,
    Cancelled,
    Unavailable,
    Failed,
    TimedOut,
    Empty,
    StartupError,
}

pub(super) fn sample(private: bool, search: bool) -> (&'static str, &'static [u8], &'static [u8]) {
    if search {
        (
            include_str!("../../../examples/plugins/locknote-search/manifest.json"),
            include_bytes!("../../../examples/plugins/locknote-search/main.js"),
            include_bytes!("../../../examples/plugins/locknote-search/styles.css"),
        )
    } else if private {
        (
            include_str!("../../../examples/plugins/stock-board-private/manifest.json"),
            include_bytes!("../../../examples/plugins/stock-board-private/main.js"),
            include_bytes!("../../../examples/plugins/stock-board-private/styles.css"),
        )
    } else {
        (
            include_str!("../../../examples/plugins/stock-board/manifest.json"),
            include_bytes!("../../../examples/plugins/stock-board/main.js"),
            include_bytes!("../../../examples/plugins/stock-board/styles.css"),
        )
    }
}

pub(super) fn source_for(manifest: &Manifest) -> Option<(&'static [u8], &'static [u8])> {
    [
        sample(false, false),
        sample(true, false),
        sample(false, true),
    ]
    .into_iter()
    .find_map(|(source, script, style)| {
        let mut expected = serde_json::from_str::<Manifest>(source).ok()?;
        expected.show_in_sidebar = manifest.show_in_sidebar;
        (manifest == &expected).then_some((script, style))
    })
}

pub(super) fn reviewed(manifest: &Manifest, files: &BTreeMap<String, Vec<u8>>) -> bool {
    if manifest.id == SEARCH_ID && matches!(manifest.version.as_str(), "1.0.0" | "1.1.0") {
        use sha2::{Digest, Sha256};
        let mut current = manifest.clone();
        current.version = "1.2.0".into();
        let matches = |name: &str, digest: &str| {
            files
                .get(name)
                .is_some_and(|bytes| format!("{:x}", Sha256::digest(bytes)) == digest)
        };
        if manifest.version == "1.1.0" {
            return files.len() == 3
                && source_for(&current).is_some()
                && matches(
                    "main.js",
                    "5db8233f92e2eee6373e25ec1154f3a322bcd18f6a25ec75275fd34288d4bd79",
                )
                && matches(
                    "styles.css",
                    "48df0894c7112d5fe4a35c45d45776c18dac2577562cd6e08a4c1174cb98e925",
                );
        }
        return files.len() == 3
            && source_for(&current).is_some()
            && matches(
                "main.js",
                "8cb8e1917133828d011a0fb4af15ff18e65d15ac2a6d8c7f967e89e09ead973a",
            )
            && matches(
                "styles.css",
                "12bb94cd62afa4c46b20f700c6ee22a4db55f00075394cb305a3a9f89881383b",
            );
    }
    let Some((script, style)) = source_for(manifest) else {
        return false;
    };
    files.len() == 3
        && files.get("main.js").map(Vec::as_slice) == Some(script)
        && files.get("styles.css").map(Vec::as_slice) == Some(style)
}

#[cfg(target_os = "macos")]
extern "C" {
    fn blockcell_plugin_command(
        token: u64,
        id: *const std::ffi::c_char,
        context: *mut std::ffi::c_void,
        complete: extern "C" fn(*mut std::ffi::c_void, bool),
    );
    fn blockcell_plugin_show(
        html: *const std::ffi::c_char,
        title: *const std::ffi::c_char,
        token: u64,
        private: bool,
        search: bool,
        preview: bool,
        temporary: bool,
        dark: bool,
        width: u32,
        height: u32,
    );
    fn blockcell_plugin_close(token: u64);
    fn blockcell_plugin_layout(
        token: u64,
        parent: *mut std::ffi::c_void,
        sequence: u64,
        left: f64,
        top: f64,
        width: f64,
        height: f64,
    ) -> bool;
}

#[derive(serde::Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub(crate) enum Placement {
    Command {
        id: String,
    },
    #[cfg(target_os = "macos")]
    Frame {
        sequence: u64,
        rect: [f64; 4],
    },
    Detach,
    Close,
}

#[cfg(target_os = "macos")]
extern "C" fn command_result(context: *mut std::ffi::c_void, success: bool) {
    let sender = unsafe { Box::from_raw(context.cast::<std::sync::mpsc::Sender<bool>>()) };
    let _ = sender.send(success);
}

#[cfg(target_os = "macos")]
async fn run_command(window: &tauri::WebviewWindow, token: u64, id: String) -> Result<(), String> {
    if !broker::allows_command(token, &id) {
        return Err("插件未声明此命令或会话已结束".into());
    }
    let id = CString::new(id).map_err(|_| "无效的插件命令")?;
    let (sender, receiver) = std::sync::mpsc::channel::<bool>();
    window
        .run_on_main_thread(move || unsafe {
            blockcell_plugin_command(
                token,
                id.as_ptr(),
                Box::into_raw(Box::new(sender)).cast(),
                command_result,
            );
        })
        .map_err(|_| "无法访问插件工作区")?;
    super::commands::blocking(move || {
        match receiver.recv_timeout(std::time::Duration::from_secs(6)) {
            Ok(true) => Ok(()),
            _ => Err("插件命令未完成，请检查插件状态后重试".into()),
        }
    })
    .await
}

#[tauri::command]
pub(crate) async fn plugin_workspace(
    window: tauri::WebviewWindow,
    ticket: String,
    placement: Placement,
) -> Result<(), String> {
    let ticket = uuid::Uuid::parse_str(&ticket).map_err(|_| "无效的插件会话")?;
    let Some(token) = broker::workspace(ticket) else {
        return if matches!(placement, Placement::Close) {
            Ok(())
        } else {
            Err("插件会话已结束".into())
        };
    };
    #[cfg(windows)]
    return windows::place(&window, token, placement);
    #[cfg(target_os = "macos")]
    place(&window, token, placement).await
}

#[cfg(target_os = "macos")]
async fn place(
    window: &tauri::WebviewWindow,
    token: u64,
    placement: Placement,
) -> Result<(), String> {
    let (sequence, [left, top, width, height]) = match placement {
        Placement::Command { id } => return run_command(window, token, id).await,
        Placement::Close => return close(window, token),
        Placement::Detach => (u64::MAX, [0.0; 4]),
        Placement::Frame { sequence, rect } if sequence > 0 && sequence < u64::MAX => {
            (sequence, rect)
        }
        _ => return Err("插件布局请求无效".into()),
    };
    let (sender, receiver) = std::sync::mpsc::channel();
    window
        .with_webview(move |webview| {
            let parent = if sequence == u64::MAX {
                std::ptr::null_mut()
            } else {
                webview.inner()
            };
            let ok = unsafe {
                blockcell_plugin_layout(token, parent, sequence, left, top, width, height)
            };
            let _ = sender.send(ok);
        })
        .map_err(|_| "无法访问主窗口")?;
    super::commands::blocking(move || {
        match receiver.recv_timeout(std::time::Duration::from_secs(3)) {
            Ok(true) => Ok(()),
            _ => Err("无法显示插件，请重新打开".into()),
        }
    })
    .await
}

pub(crate) fn sync(
    window: &tauri::WebviewWindow,
    paused: bool,
    agent: String,
) -> Result<(), String> {
    if let Some(token) = broker::sync((!paused).then_some(agent))? {
        close(window, token)?;
    }
    Ok(())
}

pub(super) fn close(window: &tauri::WebviewWindow, token: u64) -> Result<(), String> {
    broker::blockcell_revoke(token);
    #[cfg(windows)]
    return windows::destroy(window, token);
    #[cfg(target_os = "macos")]
    window
        .run_on_main_thread(move || unsafe { blockcell_plugin_close(token) })
        .map_err(|_| "无法关闭插件窗口".into())
}

pub(super) async fn open(
    window: &tauri::WebviewWindow,
    agent: &str,
    target: broker::Target,
    manifest: &Manifest,
    dark: bool,
    viewport: Option<[u32; 2]>,
) -> Result<Launch, String> {
    let html = match &target {
        broker::Target::Installed(session) => {
            if session.scope.is_some() || session.search.is_some() {
                return Err("插件权限与当前运行清单不一致".into());
            }
            let session = session.clone();
            let expected = manifest.clone();
            super::commands::blocking(move || {
                let registry = super::registry::Registry::connect_runtime(&session.root)?;
                let package =
                    registry.authorized_package(&expected.id, &session.snapshot.revision)?;
                registry.check_snapshot(&session.snapshot)?;
                if package.manifest != expected || session.snapshot.manifest != expected {
                    return Err("授权已变化，请重新打开插件".into());
                }
                let (script, style) = package.resources()?;
                document(&expected, &script, &style, "")
            })
            .await?
        }
        broker::Target::Trial(..) => return Err("请从项目快照打开预览".into()),
        broker::Target::Preview(kind) => {
            let (script, style) = source_for(manifest).ok_or("插件没有已验证的运行资源")?;
            document(
                manifest,
                script,
                style,
                if *kind == Preview::Board {
                    "board"
                } else {
                    "search"
                },
            )?
        }
    };
    launch(
        window,
        agent,
        target,
        &manifest.window_identity(),
        html,
        dark,
        viewport,
    )
    .await
}

pub(super) fn project_document(
    manifest: &Manifest,
    script: &[u8],
    style: &[u8],
) -> Result<String, String> {
    document(manifest, script, style, "project")
}

fn document(
    manifest: &Manifest,
    script: &[u8],
    style: &[u8],
    preview: &str,
) -> Result<String, String> {
    Ok(include_str!("runtime.html")
        .replace(
            "__UI_COMPONENTS__",
            include_str!("../../../plugin-sdk/ui/components.js"),
        )
        .replace(
            "__UI_STYLES__",
            include_str!("../../../plugin-sdk/ui/components.css"),
        )
        .replace(
            "__UI_ICONS__",
            include_str!("../../../plugin-sdk/icons.json"),
        )
        .replace(
            "__COMMAND_SDK__",
            concat!(include_str!("commands.js"), "\n", include_str!("sdk.js")),
        )
        .replace(
            "__COMMAND_IDS__",
            &serde_json::to_string(
                &manifest
                    .commands
                    .iter()
                    .map(|command| &command.id)
                    .collect::<Vec<_>>(),
            )
            .map_err(|_| "无法加载插件命令")?,
        )
        .replace("__PREVIEW_SDK__", include_str!("preview.js"))
        .replace("__PREVIEW__", preview)
        .replace("__MODULE__", &STANDARD.encode(script))
        .replace("__STYLE__", &STANDARD.encode(style))
        .replace("__NONCE__", &uuid::Uuid::new_v4().simple().to_string())
        .replace("__VIEW_ID__", manifest.workspace_view()?)
        .replace(
            "__SDK_CAPS__",
            &serde_json::to_string(&manifest.capabilities).map_err(|_| "权限无效")?,
        ))
}

pub(super) async fn launch(
    window: &tauri::WebviewWindow,
    agent: &str,
    target: broker::Target,
    title: &str,
    html: String,
    dark: bool,
    viewport: Option<[u32; 2]>,
) -> Result<Launch, String> {
    let (private, search, preview) = match &target {
        broker::Target::Installed(session) | broker::Target::Trial(session, ..) => (
            session.snapshot.manifest.sdk_bridge(),
            session.snapshot.manifest.note_search(),
            session.snapshot.temporary,
        ),
        broker::Target::Preview(_) => (false, false, true),
    };
    #[cfg(windows)]
    let (token, outcome) = {
        let (token, outcome) = broker::begin(agent, target)?;
        if let Err(reason) = windows::show(
            window, token, title, html, dark, viewport, private, search, preview,
        ) {
            close(window, token)?;
            return Err(reason);
        }
        (token, outcome)
    };
    #[cfg(target_os = "macos")]
    let (token, outcome) = {
        let title = CString::new(title).map_err(|_| "插件名称无效")?;
        let html = CString::new(html).map_err(|_| "插件页面无效")?;
        let temporary = matches!(target, broker::Target::Trial(..));
        let [width, height] = viewport.unwrap_or_default();
        let (token, outcome) = broker::begin(agent, target)?;
        if window
            .run_on_main_thread(move || {
                if broker::current(token) {
                    unsafe {
                        blockcell_plugin_show(
                            html.as_ptr(),
                            title.as_ptr(),
                            token,
                            private,
                            search,
                            preview,
                            temporary,
                            dark,
                            width,
                            height,
                        )
                    };
                }
            })
            .is_err()
        {
            broker::blockcell_revoke(token);
            return Err("无法打开插件窗口".into());
        }
        (token, outcome)
    };
    let result = tauri::async_runtime::spawn_blocking(move || {
        outcome.recv_timeout(std::time::Duration::from_secs(7))
    })
    .await;
    match result {
        Ok(Ok(status)) => {
            #[cfg(windows)]
            if status != Launch::Ready {
                close(window, token)?;
            }
            Ok(status)
        }
        Ok(Err(std::sync::mpsc::RecvTimeoutError::Disconnected)) => Ok(Launch::Cancelled),
        Ok(Err(std::sync::mpsc::RecvTimeoutError::Timeout)) | Err(_) => {
            close(window, token)?;
            Ok(Launch::Unavailable)
        }
    }
}
