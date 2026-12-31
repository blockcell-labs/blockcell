use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::fs;
use std::sync::Mutex;
use tauri::{menu::MenuItem, AppHandle, Manager, WebviewWindow, Wry};
use tauri::{LogicalSize, PhysicalPosition, PhysicalRect, PhysicalSize};
use tauri_plugin_autostart::ManagerExt;
use tauri_plugin_global_shortcut::{Code, GlobalShortcutExt, Modifiers, Shortcut};
use tauri_plugin_notification::{NotificationExt, PermissionState};

#[cfg(test)]
mod tests;

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WakeKey {
    Off,
    #[default]
    OptionSpace,
    OptionShiftSpace,
}

impl WakeKey {
    fn shortcut(self) -> Option<Shortcut> {
        let modifiers = match self {
            Self::Off => return None,
            Self::OptionSpace => Modifiers::ALT,
            Self::OptionShiftSpace => Modifiers::ALT | Modifiers::SHIFT,
        };
        Some(Shortcut::new(Some(modifiers), Code::Space))
    }
}

#[derive(Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DesktopTheme {
    #[default]
    Dark,
    Light,
}

impl DesktopTheme {
    pub fn background(self) -> tauri::window::Color {
        match self {
            Self::Dark => tauri::window::Color(8, 11, 17, 255),
            Self::Light => tauri::window::Color(244, 241, 234, 255),
        }
    }
}

#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(default)]
struct Preferences {
    theme: DesktopTheme,
    shortcut: WakeKey,
    notifications: bool,
    #[serde(rename = "cronNotifications")]
    cron_notifications: bool,
    background: bool,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            theme: DesktopTheme::default(),
            shortcut: WakeKey::default(),
            notifications: false,
            cron_notifications: false,
            background: true,
        }
    }
}

#[derive(Deserialize)]
#[serde(tag = "key", content = "value", rename_all = "camelCase")]
pub enum Change {
    Shortcut(WakeKey),
    Notifications(bool),
    CronNotifications(bool),
    Background(bool),
    Autostart(bool),
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    #[serde(flatten)]
    prefs: Preferences,
    shortcut_active: bool,
    autostart: Option<bool>,
    tray: bool,
}

pub struct TrayControls {
    pub status: MenuItem<Wry>,
    pub stop: MenuItem<Wry>,
    pub approvals: Mutex<u32>,
}

fn read<T: DeserializeOwned>(app: &AppHandle, name: &str) -> Option<T> {
    let path = app.path().app_config_dir().ok()?.join(name);
    serde_json::from_slice(&fs::read(path).ok()?).ok()
}

fn save(app: &AppHandle, name: &str, value: &impl Serialize) -> Result<(), String> {
    let dir = app
        .path()
        .app_config_dir()
        .map_err(|error| error.to_string())?;
    let temp = dir.join(format!("{name}.tmp"));
    let bytes = serde_json::to_vec(value).map_err(|error| error.to_string())?;
    fs::create_dir_all(&dir)
        .and_then(|_| fs::write(&temp, bytes))
        .and_then(|_| fs::rename(temp, dir.join(name)))
        .map_err(|error| format!("无法保存桌面设置：{error}"))
}

fn registered(app: &AppHandle, key: WakeKey) -> bool {
    key.shortcut()
        .is_some_and(|shortcut| app.global_shortcut().is_registered(shortcut))
}

fn switch_key(app: &AppHandle, old: WakeKey, next: WakeKey) -> Result<(), String> {
    let shortcuts = app.global_shortcut();
    if let Some(key) = next.shortcut().filter(|_| !registered(app, next)) {
        shortcuts
            .register(key)
            .map_err(|_| "快捷键注册失败，可能已被占用，请选择其他组合")?;
    }
    if let Some(key) = old
        .shortcut()
        .filter(|_| old != next && registered(app, old))
    {
        if let Err(error) = shortcuts.unregister(key) {
            if let Some(new_key) = next.shortcut() {
                let _ = shortcuts.unregister(new_key);
            }
            return Err(format!("无法释放原快捷键：{error}"));
        }
    }
    Ok(())
}

pub fn setup(app: &AppHandle) -> DesktopTheme {
    let prefs: Preferences = read(app, "desktop.json").unwrap_or_default();
    if let Err(error) = switch_key(app, WakeKey::Off, prefs.shortcut) {
        eprintln!("[blockcell] {error}");
    }
    app.manage(Mutex::new(prefs));
    prefs.theme
}

pub fn background(app: &AppHandle) -> bool {
    app.try_state::<TrayControls>().is_some()
        && app
            .state::<Mutex<Preferences>>()
            .lock()
            .is_ok_and(|prefs| prefs.background)
}

fn main_app(window: &WebviewWindow) -> Result<&AppHandle, String> {
    if window.label() != "main" {
        return Err("仅主窗口可使用桌面集成".into());
    }
    Ok(window.app_handle())
}

#[tauri::command]
pub fn sync_window_theme(
    window: WebviewWindow,
    theme: DesktopTheme,
    persist: bool,
) -> Result<(), String> {
    let app = main_app(&window)?;
    let result = window.set_background_color(Some(theme.background()));
    crate::show_startup(&window);
    result.map_err(|error| error.to_string())?;
    if persist {
        let state = app.state::<Mutex<Preferences>>();
        let mut prefs = state.lock().map_err(|_| "桌面设置不可用")?;
        if prefs.theme != theme {
            let next = Preferences { theme, ..*prefs };
            save(app, "desktop.json", &next)?;
            *prefs = next;
        }
    }
    Ok(())
}

#[tauri::command]
pub fn desktop_settings(window: WebviewWindow, change: Option<Change>) -> Result<Settings, String> {
    let app = main_app(&window)?;
    let state = app.state::<Mutex<Preferences>>();
    let mut prefs = state.lock().map_err(|_| "桌面设置不可用")?;
    let tray = app.try_state::<TrayControls>().is_some();
    let launch = app.autolaunch();
    if let Some(Change::Autostart(enabled)) = change {
        (if enabled {
            launch.enable()
        } else {
            launch.disable()
        })
        .map_err(|error| format!("登录项设置失败：{error}"))?;
        if launch.is_enabled().ok() != Some(enabled) {
            return Err("登录项状态未确认，请检查系统设置".into());
        }
    } else if let Some(change) = change {
        let mut next = *prefs;
        match change {
            Change::Shortcut(key) => next.shortcut = key,
            Change::Notifications(enabled) => next.notifications = enabled,
            Change::CronNotifications(enabled) => next.cron_notifications = enabled,
            Change::Background(true) if !tray => return Err("托盘不可用，无法隐藏到后台".into()),
            Change::Background(enabled) => next.background = enabled,
            Change::Autostart(_) => unreachable!(),
        }
        let previous = if registered(app, prefs.shortcut) {
            prefs.shortcut
        } else {
            WakeKey::Off
        };
        let update_key = matches!(change, Change::Shortcut(_));
        if update_key {
            switch_key(app, previous, next.shortcut)?;
        }
        if let Err(error) = save(app, "desktop.json", &next) {
            if update_key {
                switch_key(app, next.shortcut, previous)?;
            }
            return Err(error);
        }
        *prefs = next;
    }
    Ok(Settings {
        prefs: *prefs,
        shortcut_active: registered(app, prefs.shortcut),
        autostart: launch.is_enabled().ok(),
        tray,
    })
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Activity {
    connected: bool,
    approvals: u32,
    generating: u32,
    tasks: u32,
    can_stop: bool,
}

impl Activity {
    fn should_notify(&self, previous: u32, enabled: bool, focused: bool) -> bool {
        enabled && !focused && self.connected && self.approvals > previous
    }
}

#[tauri::command]
pub fn sync_activity(window: WebviewWindow, activity: Activity) -> Result<(), String> {
    let app = main_app(&window)?;
    let Some(controls) = app.try_state::<TrayControls>() else {
        return Ok(());
    };
    let previous = std::mem::replace(
        &mut *controls.approvals.lock().map_err(|_| "托盘状态不可用")?,
        activity.approvals,
    );
    let connection = if activity.connected {
        "已连接"
    } else {
        "未连接"
    };
    let summary = format!(
        "{connection} · {} 生成 · {} 列表任务 · {} 待审批",
        activity.generating, activity.tasks, activity.approvals
    );
    let _ = controls.status.set_text(&summary);
    let _ = controls
        .stop
        .set_enabled(activity.connected && activity.can_stop);
    if let Some(tray) = app.tray_by_id("main") {
        let _ = tray.set_tooltip(Some(&summary));
        let _ = tray.set_title(Some(if activity.approvals > 0 {
            format!(" {}", activity.approvals)
        } else {
            String::new()
        }));
    }
    let enabled = app
        .state::<Mutex<Preferences>>()
        .lock()
        .is_ok_and(|prefs| prefs.notifications);
    if activity.should_notify(previous, enabled, window.is_focused().unwrap_or(true)) {
        let notification = app.notification();
        if !matches!(
            notification.permission_state(),
            Ok(PermissionState::Granted)
        ) {
            return Err("系统通知不可用，请在应用内查看审批".into());
        }
        notification
            .builder()
            .title("BlockCell · 待审批")
            .body("有新的操作需要确认，请打开桌面端查看。")
            .show()
            .map_err(|_| "系统提醒发送失败，请在应用内查看审批")?;
    }
    Ok(())
}

#[derive(Default)]
struct ReminderCursor {
    initialized: bool,
    newest: Option<String>,
    modified: Option<std::time::SystemTime>,
}

impl ReminderCursor {
    fn advance(&mut self, head: Option<(&str, bool)>) -> bool {
        let notify = self.initialized
            && head.is_some_and(|(id, unread)| unread && self.newest.as_deref() != Some(id));
        self.initialized = true;
        self.newest = head.map(|(id, _)| id.to_owned());
        notify
    }

    fn poll(&mut self, path: &std::path::Path) -> bool {
        #[derive(Deserialize)]
        struct Header {
            id: String,
            unread: bool,
        }
        #[derive(Deserialize)]
        struct Inbox {
            items: Vec<Header>,
        }
        let metadata = match fs::symlink_metadata(path) {
            Ok(metadata) if metadata.is_file() => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                self.modified = None;
                return self.advance(None);
            }
            _ => return false,
        };
        let modified = metadata.modified().ok();
        if modified.is_some() && self.modified == modified {
            return false;
        }
        let Some(inbox) = fs::File::open(path).ok().and_then(|file| {
            serde_json::from_reader::<_, Inbox>(std::io::BufReader::new(file)).ok()
        }) else {
            return false;
        };
        self.modified = modified;
        self.advance(
            inbox
                .items
                .first()
                .map(|item| (item.id.as_str(), item.unread)),
        )
    }
}

pub fn watch_reminders(app: AppHandle) {
    std::thread::spawn(move || {
        let mut cursors = std::collections::HashMap::new();
        while let Some(window) = app.get_webview_window("main") {
            std::thread::sleep(std::time::Duration::from_secs(3));
            let enabled = || {
                app.state::<Mutex<Preferences>>()
                    .lock()
                    .is_ok_and(|prefs| prefs.cron_notifications)
            };
            if !enabled() {
                cursors.clear();
                continue;
            }
            let state = app.state::<crate::DesktopState>();
            let Ok(gateway) = state.gateway.try_lock() else {
                continue;
            };
            let paths = gateway.reminder_inboxes();
            drop(gateway);
            cursors.retain(|path, _| paths.contains(path));
            let mut arrived = false;
            for path in paths {
                arrived |= cursors
                    .entry(path.clone())
                    .or_insert_with(ReminderCursor::default)
                    .poll(&path);
            }
            if arrived && !window.is_focused().unwrap_or(true) && enabled() {
                let notification = app.notification();
                if matches!(
                    notification.permission_state(),
                    Ok(PermissionState::Granted)
                ) {
                    if notification
                        .builder()
                        .title("BlockCell · 定时提醒")
                        .body("有新的定时提醒，请打开桌面端的提醒收件箱查看。")
                        .show()
                        .is_err()
                    {
                        eprintln!("[blockcell] 定时提醒系统通知发送失败");
                    }
                }
            }
        }
    });
}

pub const DEFAULT_SIZE: LogicalSize<f64> = LogicalSize::new(1440., 900.);
const MIN_SIZE: LogicalSize<f64> = LogicalSize::new(1024., 680.);
const EDGE_MARGIN: f64 = 24.;

struct StartupLayout {
    position: PhysicalPosition<i32>,
    size: LogicalSize<f64>,
    minimum: LogicalSize<f64>,
    maximized: bool,
}

fn startup_layout(
    area: &PhysicalRect<i32, u32>,
    scale: f64,
    frame: LogicalSize<f64>,
) -> Option<StartupLayout> {
    if !scale.is_finite() || scale <= 0. || area.size.width == 0 || area.size.height == 0 {
        return None;
    }
    let work = area.size.to_logical::<f64>(scale);
    let fit = |available: f64, decoration: f64, preferred: f64| {
        (available - decoration - 2. * EDGE_MARGIN)
            .floor()
            .clamp(1., preferred)
    };
    let size = LogicalSize::new(
        fit(work.width, frame.width, DEFAULT_SIZE.width),
        fit(work.height, frame.height, DEFAULT_SIZE.height),
    );
    let minimum = LogicalSize::new(
        size.width.min(MIN_SIZE.width),
        size.height.min(MIN_SIZE.height),
    );
    let outer = LogicalSize::new(size.width + frame.width, size.height + frame.height)
        .to_physical::<u32>(scale);
    let position = PhysicalPosition::new(
        area.position
            .x
            .saturating_add_unsigned(area.size.width.saturating_sub(outer.width) / 2),
        area.position
            .y
            .saturating_add_unsigned(area.size.height.saturating_sub(outer.height) / 2),
    );
    Some(StartupLayout {
        position,
        size,
        minimum,
        maximized: minimum != MIN_SIZE,
    })
}

fn startup_monitor(window: &WebviewWindow) -> Option<tauri::Monitor> {
    let primary = window.primary_monitor().ok().flatten();
    window
        .cursor_position()
        .ok()
        .and_then(|cursor| {
            #[cfg(target_os = "macos")]
            let cursor = cursor.to_logical::<f64>(primary.as_ref()?.scale_factor());
            window.monitor_from_point(cursor.x, cursor.y).ok().flatten()
        })
        .or_else(|| window.current_monitor().ok().flatten())
        .or(primary)
}

pub fn fit_startup(window: &WebviewWindow) -> tauri::Result<()> {
    let Some(monitor) = startup_monitor(window) else {
        return window.center();
    };
    fit_monitor(window, &monitor)
}

#[derive(Debug, PartialEq)]
enum WakeAdjustment {
    Move(PhysicalPosition<i32>),
    Refit,
}

fn wake_adjustment(
    area: &PhysicalRect<i32, u32>,
    position: PhysicalPosition<i32>,
    size: PhysicalSize<u32>,
) -> Option<WakeAdjustment> {
    if area.size.width == 0 || area.size.height == 0 {
        return None;
    }
    if size.width > area.size.width || size.height > area.size.height {
        return Some(WakeAdjustment::Refit);
    }
    let origin = area.position;
    let right = origin
        .x
        .saturating_add_unsigned(area.size.width - size.width);
    let bottom = origin
        .y
        .saturating_add_unsigned(area.size.height - size.height);
    let clamped = PhysicalPosition::new(
        position.x.clamp(origin.x, right),
        position.y.clamp(origin.y, bottom),
    );
    (clamped != position).then_some(WakeAdjustment::Move(clamped))
}

pub fn fit_on_wake(window: &WebviewWindow) -> tauri::Result<()> {
    if window.is_fullscreen()? || window.is_maximized()? {
        return Ok(());
    }
    let Some(monitor) = window
        .current_monitor()
        .ok()
        .flatten()
        .or_else(|| startup_monitor(window))
    else {
        return Ok(());
    };
    let position = window.outer_position()?;
    let size = window.outer_size()?;
    #[cfg(target_os = "macos")]
    let (position, size) = {
        let scale = window.scale_factor()?;
        let target = monitor.scale_factor();
        (
            position.to_logical::<f64>(scale).to_physical(target),
            size.to_logical::<f64>(scale).to_physical(target),
        )
    };
    match wake_adjustment(monitor.work_area(), position, size) {
        Some(WakeAdjustment::Move(target)) => move_window(window, target, monitor.scale_factor()),
        Some(WakeAdjustment::Refit) => fit_monitor(window, &monitor),
        None => Ok(()),
    }
}

fn move_window(
    window: &WebviewWindow,
    position: PhysicalPosition<i32>,
    _scale: f64,
) -> tauri::Result<()> {
    #[cfg(target_os = "macos")]
    let position = position.to_logical::<f64>(_scale);
    window.set_position(position)
}

fn fit_monitor(window: &WebviewWindow, monitor: &tauri::Monitor) -> tauri::Result<()> {
    let scale = monitor.scale_factor();
    let frame = match (
        window.outer_size(),
        window.inner_size(),
        window.scale_factor(),
    ) {
        (Ok(outer), Ok(inner), Ok(current_scale)) => PhysicalSize::new(
            outer.width.saturating_sub(inner.width),
            outer.height.saturating_sub(inner.height),
        )
        .to_logical(current_scale),
        _ => LogicalSize::new(16., 40.),
    };
    let Some(layout) = startup_layout(monitor.work_area(), scale, frame) else {
        return window.center();
    };
    window.set_min_size(Some(layout.minimum))?;
    window.set_size(layout.size)?;
    move_window(window, layout.position, scale)?;
    if layout.maximized {
        window.maximize()?;
    }
    Ok(())
}
