use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::fs;
use std::sync::Mutex;
use tauri::{menu::MenuItem, AppHandle, Manager, WebviewWindow, Wry};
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

#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(default)]
struct Preferences {
    shortcut: WakeKey,
    notifications: bool,
    background: bool,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            shortcut: WakeKey::default(),
            notifications: false,
            background: true,
        }
    }
}

#[derive(Deserialize)]
#[serde(tag = "key", content = "value", rename_all = "camelCase")]
pub enum Change {
    Shortcut(WakeKey),
    Notifications(bool),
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

pub fn setup(app: &AppHandle) {
    let prefs: Preferences = read(app, "desktop.json").unwrap_or_default();
    if let Err(error) = switch_key(app, WakeKey::Off, prefs.shortcut) {
        eprintln!("[blockcell] {error}");
    }
    app.manage(Mutex::new(prefs));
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

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
struct Bounds {
    x: i32,
    y: i32,
    width: u32,
    height: u32,
}

impl Bounds {
    fn fit(self, area: Self, scale: f64) -> Option<Self> {
        let right = area.x.saturating_add_unsigned(area.width);
        let bottom = area.y.saturating_add_unsigned(area.height);
        if self.width == 0
            || self.height == 0
            || self.x < area.x
            || self.x >= right
            || self.y < area.y
            || self.y >= bottom
        {
            return None;
        }
        let width = self.width.max((1024.0 * scale) as u32).min(area.width);
        let height = self.height.max((680.0 * scale) as u32).min(area.height);
        Some(Self {
            x: self.x.min(right.saturating_sub_unsigned(width)),
            y: self.y.min(bottom.saturating_sub_unsigned(height)),
            width,
            height,
        })
    }
}

pub fn remember(window: &tauri::Window) {
    if window.is_maximized().unwrap_or(true)
        || window.is_fullscreen().unwrap_or(true)
        || window.is_minimized().unwrap_or(true)
    {
        return;
    }
    if let (Ok(position), Ok(size)) = (window.outer_position(), window.inner_size()) {
        let bounds = Bounds {
            x: position.x,
            y: position.y,
            width: size.width,
            height: size.height,
        };
        if let Err(error) = save(window.app_handle(), "window.json", &bounds) {
            eprintln!("[blockcell] {error}");
        }
    }
}

pub fn restore(window: &WebviewWindow) {
    let Some(saved) = read::<Bounds>(window.app_handle(), "window.json") else {
        return;
    };
    for monitor in window.available_monitors().unwrap_or_default() {
        let work = monitor.work_area();
        let area = Bounds {
            x: work.position.x,
            y: work.position.y,
            width: work.size.width,
            height: work.size.height,
        };
        if let Some(bounds) = saved.fit(area, monitor.scale_factor()) {
            let _ = window.set_position(tauri::PhysicalPosition::new(bounds.x, bounds.y));
            let _ = window.set_size(tauri::PhysicalSize::new(bounds.width, bounds.height));
            break;
        }
    }
}
