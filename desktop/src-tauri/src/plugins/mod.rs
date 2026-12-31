use tauri::{ipc::Invoke, Runtime};

#[cfg(any(windows, target_os = "macos"))]
pub(crate) mod broker;
#[cfg(any(windows, target_os = "macos"))]
pub(crate) mod commands;
#[cfg(any(windows, target_os = "macos"))]
mod market;
#[cfg(any(windows, target_os = "macos"))]
mod online;
#[cfg(all(target_os = "macos", feature = "market-publisher"))]
pub use online::publisher::run_market_publisher;
#[cfg(any(windows, target_os = "macos"))]
pub(crate) mod package;
#[cfg(any(windows, target_os = "macos"))]
mod registry;
#[cfg(any(windows, target_os = "macos"))]
pub(crate) mod runtime;
#[cfg(any(windows, target_os = "macos"))]
mod search;
#[cfg(any(windows, target_os = "macos"))]
mod sdk;
#[cfg(any(windows, target_os = "macos"))]
mod signature;
#[cfg(any(windows, target_os = "macos"))]
pub(crate) mod syntax;

#[cfg(all(test, target_os = "macos"))]
mod package_tests;

fn allows_desktop_commands(webview: &str, window: &str) -> bool {
    webview == "main" && window == "main"
}

pub(super) fn main_only<R: Runtime>(
    handler: impl Fn(Invoke<R>) -> bool + Send + Sync + 'static,
) -> impl Fn(Invoke<R>) -> bool + Send + Sync + 'static {
    move |invoke| {
        let caller = invoke.message.webview();
        if !allows_desktop_commands(caller.label(), caller.window().label()) {
            invoke.resolver.reject("此页面无权调用桌面命令");
            return true;
        }
        handler(invoke)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_main_webview_in_the_main_window_can_invoke_desktop_commands() {
        assert!(allows_desktop_commands("main", "main"));
        assert!(!allows_desktop_commands("plugin-preview", "main"));
        assert!(!allows_desktop_commands("main", "plugin-preview"));
        assert!(!allows_desktop_commands("plugin", "plugin"));
    }
}
