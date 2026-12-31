// Windows release 构建不弹控制台窗口
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[cfg(not(windows))]
fn main() {
    blockcell_desktop_lib::run()
}

#[cfg(windows)]
fn main() -> std::process::ExitCode {
    use blockcell::{run_cli, Distribution};
    use blockcell_desktop_lib::launch::{gateway_args, route, Launch};
    use std::process::ExitCode;

    let mut args: Vec<_> = std::env::args_os().collect();
    match route(&args[1..]) {
        Ok(Launch::Desktop) => {
            if tauri::webview_version().is_err() {
                show_webview_error();
                return ExitCode::FAILURE;
            }
            blockcell_desktop_lib::run();
            ExitCode::SUCCESS
        }
        Ok(Launch::Cli) => {
            attach_parent_console();
            run_cli(Distribution::Desktop, args)
        }
        Ok(Launch::Gateway(port)) => {
            args.truncate(1);
            args.extend(gateway_args(port).into_iter().map(std::ffi::OsString::from));
            run_cli(Distribution::Desktop, args)
        }
        Err(message) => {
            eprintln!("{message}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(windows)]
fn attach_parent_console() {
    use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
    use windows_sys::Win32::System::Console::{
        AttachConsole, GetStdHandle, SetStdHandle, ATTACH_PARENT_PROCESS, STD_ERROR_HANDLE,
        STD_INPUT_HANDLE, STD_OUTPUT_HANDLE,
    };
    let handles = [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE]
        .map(|kind| (kind, unsafe { GetStdHandle(kind) }));
    let valid = |handle: *mut std::ffi::c_void| !handle.is_null() && handle != INVALID_HANDLE_VALUE;
    if handles.iter().all(|(_, handle)| valid(*handle))
        || unsafe { AttachConsole(ATTACH_PARENT_PROCESS) } == 0
    {
        return;
    }
    for (kind, handle) in handles {
        if valid(handle) {
            unsafe { SetStdHandle(kind, handle) };
        }
    }
}

#[cfg(windows)]
fn show_webview_error() {
    use windows_sys::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR, MB_OK};
    unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            windows_sys::w!("无法启动桌面界面。请安装或修复 Microsoft Edge WebView2 Runtime，或使用 BlockCell 的 MSI 安装包。\n\nBlockCell Desktop requires Microsoft Edge WebView2 Runtime. Install or repair it, or use the MSI installer."),
            windows_sys::w!("BlockCell Desktop"),
            MB_ICONERROR | MB_OK,
        );
    }
}
