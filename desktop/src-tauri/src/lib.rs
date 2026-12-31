#[cfg(any(windows, target_os = "macos"))]
mod dialog;
mod gateway;
#[cfg(target_os = "macos")]
mod history_export;
pub mod launch;
mod native;
mod plugins;
#[cfg(all(target_os = "macos", feature = "market-publisher"))]
pub use plugins::run_market_publisher;
#[cfg(target_os = "macos")]
mod project;
#[cfg(windows)]
#[path = "project_windows.rs"]
mod project;
mod workspace_files;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{Emitter, Manager, RunEvent, WebviewUrl, WebviewWindowBuilder, WindowEvent};
use tauri_plugin_global_shortcut::ShortcutState;

struct DesktopState {
    gateway: Mutex<gateway::GatewayManager>,
    pending_first_show: AtomicBool,
}

#[tauri::command]
async fn ensure_gateway(
    window: tauri::WebviewWindow,
    progress: tauri::ipc::Channel<&'static str>,
) -> Result<serde_json::Value, String> {
    if window.label() != "main" {
        return Err("仅主窗口可以连接本地网关".into());
    }
    let app = window.app_handle().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<DesktopState>();
        let mut manager = state.gateway.lock().map_err(|_| "网关管理器不可用")?;
        manager.ensure(|stage| {
            let _ = progress.send(stage);
        })
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
async fn restart_gateway(window: tauri::WebviewWindow) -> Result<(), String> {
    if window.label() != "main" {
        return Err("仅主窗口可以重启本地网关".into());
    }
    let app = window.app_handle().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<DesktopState>();
        let mut manager = state.gateway.lock().map_err(|_| "网关管理器不可用")?;
        manager.restart()
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
async fn open_gateway_logs(window: tauri::WebviewWindow) -> Result<(), String> {
    if window.label() != "main" {
        return Err("仅主窗口可以打开日志目录".into());
    }
    tauri::async_runtime::spawn_blocking(|| {
        let workspace = workspace_files::local_roots()
            .and_then(|mut roots| roots.remove("default"))
            .or_else(|| dirs::home_dir().map(|home| home.join(".blockcell/workspace")))
            .ok_or("无法定位工作区")?;
        let logs = workspace.join("logs");
        if !logs.is_dir() {
            return Err("尚未生成日志目录".into());
        }
        workspace_files::show(&logs, false)
    })
    .await
    .map_err(|error| error.to_string())?
}

fn show_startup(window: &tauri::WebviewWindow) {
    let state = window.state::<DesktopState>();
    if !state.pending_first_show.swap(false, Ordering::Relaxed) {
        return;
    }
    if let Err(error) = window.show() {
        state.pending_first_show.store(true, Ordering::Relaxed);
        eprintln!("[blockcell] 启动窗口显示失败：{error}");
        return;
    }
    let _ = window.set_focus();
}

fn show_main(app: &tauri::AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let state = window.state::<DesktopState>();
        if state.pending_first_show.load(Ordering::Relaxed) {
            return;
        }
        let _ = window.show();
        let _ = window.unminimize();
        if let Err(error) = native::fit_on_wake(&window) {
            eprintln!("[blockcell] 唤醒窗口适配失败：{error}");
        }
        let _ = window.set_focus();
    }
}

fn build_tray(app: &mut tauri::App) -> tauri::Result<()> {
    let status = MenuItem::with_id(app, "activity", "正在连接网关…", false, None::<&str>)?;
    let open = MenuItem::with_id(app, "open", "打开主窗口", true, None::<&str>)?;
    let stop = MenuItem::with_id(
        app,
        "stop-tasks",
        "停止当前会话生成并取消列表中的任务",
        false,
        None::<&str>,
    )?;
    let quit = MenuItem::with_id(app, "quit", "退出 BlockCell", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&status, &open, &stop, &quit])?;

    let mut builder = TrayIconBuilder::with_id("main")
        .tooltip("BlockCell Desktop")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id().as_ref() {
            "open" => show_main(app),
            "stop-tasks" => {
                let _ = app.emit("tray://stop-loaded-tasks", ());
                show_main(app);
            }
            "quit" => app.exit(0),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                let app = tray.app_handle();
                if let Some(window) = app.get_webview_window("main") {
                    // 只有「在前台且可见」时才隐藏。窗口被别的应用挡住时点托盘，
                    // 用户的意图是把它拿到前面来，直接 hide 会显得点了没反应。
                    let visible = window.is_visible().unwrap_or(false);
                    let focused = window.is_focused().unwrap_or(false);
                    if visible && focused {
                        let _ = window.hide();
                    } else {
                        show_main(app);
                    }
                }
            }
        });

    if let Ok(icon) = tauri::image::Image::from_bytes(include_bytes!("../icons/tray.png")) {
        builder = builder.icon(icon);
    } else if let Some(icon) = app.default_window_icon().cloned() {
        builder = builder.icon(icon);
    }
    builder.build(app)?;
    app.manage(native::TrayControls {
        status,
        stop,
        approvals: Mutex::default(),
    });
    Ok(())
}

pub fn run() {
    let builder = tauri::Builder::default();
    #[cfg(windows)]
    let builder = plugins::runtime::register(builder);
    builder
        .plugin(tauri_plugin_single_instance::init(|app, _argv, _cwd| {
            // 第二次启动只聚焦已有窗口，不新开进程
            show_main(app);
        }))
        .plugin(tauri_plugin_notification::init())
        .plugin(
            tauri_plugin_global_shortcut::Builder::new()
                .with_handler(|app, _shortcut, event| {
                    if event.state() == ShortcutState::Pressed {
                        show_main(app);
                    }
                })
                .build(),
        )
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            None,
        ))
        .invoke_handler(plugins::main_only(tauri::generate_handler![
            ensure_gateway,
            restart_gateway,
            open_gateway_logs,
            #[cfg(any(windows, target_os = "macos"))]
            dialog::answer_dialog,
            #[cfg(any(windows, target_os = "macos"))]
            plugins::commands::desktop_packages,
            #[cfg(any(windows, target_os = "macos"))]
            plugins::broker::answer_plugin_mcp,
            #[cfg(any(windows, target_os = "macos"))]
            plugins::commands::cancel_plugin_open,
            #[cfg(any(windows, target_os = "macos"))]
            plugins::runtime::plugin_workspace,
            #[cfg(target_os = "macos")]
            history_export::history_export,
            #[cfg(any(windows, target_os = "macos"))]
            project::choose_project,
            #[cfg(any(windows, target_os = "macos"))]
            project::prepare_plugin_project,
            #[cfg(any(windows, target_os = "macos"))]
            project::recent_projects,
            #[cfg(any(windows, target_os = "macos"))]
            project::recent_project_action,
            #[cfg(any(windows, target_os = "macos"))]
            project::project_ticket,
            #[cfg(any(windows, target_os = "macos"))]
            project::project_action,
            workspace_files::workspace_file,
            native::desktop_settings,
            native::sync_window_theme,
            native::sync_activity
        ]))
        .manage(DesktopState {
            gateway: Mutex::default(),
            pending_first_show: AtomicBool::new(true),
        })
        .setup(|app| {
            app.state::<DesktopState>()
                .gateway
                .lock()
                .unwrap()
                .config_dir = app.path().app_config_dir().ok();
            #[cfg(target_os = "macos")]
            app.manage(history_export::Exports::default());
            #[cfg(windows)]
            plugins::syntax::initialize(app.handle());
            let theme = native::setup(app.handle());
            if let Err(error) = build_tray(app) {
                eprintln!("[blockcell] 托盘不可用，关窗将退出：{error}");
            }
            let builder =
                WebviewWindowBuilder::new(app, "main", WebviewUrl::App("index.html".into()))
                    .title("BlockCell Desktop")
                    .inner_size(native::DEFAULT_SIZE.width, native::DEFAULT_SIZE.height)
                    .prevent_overflow()
                    .disable_drag_drop_handler()
                    .background_color(theme.background())
                    .initialization_script(format!(
                        "window.__BLOCKCELL_THEME__ = {};",
                        serde_json::to_string(&theme)?
                    ))
                    .visible(false);
            #[cfg(target_os = "macos")]
            let builder = builder
                .title_bar_style(tauri::TitleBarStyle::Overlay)
                .hidden_title(true);
            #[cfg(any(windows, target_os = "macos"))]
            let builder = builder.on_page_load(|window, payload| {
                if matches!(payload.event(), tauri::webview::PageLoadEvent::Started) {
                    let _ = plugins::runtime::sync(&window, true, String::new());
                }
            });
            let window = builder.build()?;
            if let Err(error) = native::fit_startup(&window) {
                eprintln!("[blockcell] 启动窗口适配失败：{error}");
            }
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_secs(5));
                show_startup(&window);
            });
            native::watch_reminders(app.handle().clone());

            Ok(())
        })
        .on_window_event(|window, event| {
            if window.label() != "main" {
                return;
            }
            if let WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                if native::background(window.app_handle()) {
                    let _ = window.emit("plugin://leave-workspace", ());
                    let _ = window.hide();
                } else {
                    window.app_handle().exit(0);
                }
            }
        })
        .build(tauri::generate_context!())
        .expect("failed to build BlockCell Desktop")
        .run(|app, event| match event {
            RunEvent::Exit => {
                if let Some(state) = app.try_state::<DesktopState>() {
                    if let Ok(mut guard) = state.gateway.lock() {
                        guard.shutdown();
                    }
                }
                #[cfg(target_os = "macos")]
                project::shutdown();
            }
            // macOS：窗口被隐藏（⌘W / 关窗）后再点 Dock 图标，系统只会激活应用，
            // 不会自己把窗口放出来。不处理这里，用户会觉得「点了 Dock 没反应」。
            #[cfg(target_os = "macos")]
            RunEvent::Reopen {
                has_visible_windows,
                ..
            } => {
                if !has_visible_windows {
                    show_main(app);
                }
            }
            _ => {}
        });
}
