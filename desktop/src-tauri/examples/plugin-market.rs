#[cfg(target_os = "macos")]
fn main() {
    if let Err(error) = blockcell_desktop_lib::run_market_publisher() {
        eprintln!("发布工具：{error}");
        std::process::exit(1);
    }
}

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("当前发布工具仅支持 macOS");
    std::process::exit(1);
}
