fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        println!("cargo:rerun-if-changed=src/plugins/window.m");
        println!("cargo:rerun-if-changed=src/plugins/syntax.m");
        cc::Build::new()
            .file("src/plugins/window.m")
            .file("src/plugins/syntax.m")
            .flag("-fobjc-arc")
            .flag("-fblocks")
            .compile("plugin_window");
        println!("cargo:rustc-link-lib=framework=WebKit");
        println!("cargo:rustc-link-lib=framework=JavaScriptCore");
        println!("cargo:rustc-link-lib=framework=AppKit");
    }
    tauri_build::build()
}
