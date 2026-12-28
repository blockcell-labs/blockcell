#![cfg(target_os = "macos")]

use serde_json::Value;
use tauri::image::Image;

#[test]
fn desktop_confirmations_do_not_use_system_message_boxes() {
    fn check(folder: &std::path::Path) {
        for entry in std::fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                check(&path);
            } else if path
                .extension()
                .is_some_and(|ext| ext == "rs" || ext == "m")
            {
                let source = std::fs::read_to_string(&path).unwrap();
                assert!(
                    !source.contains("MessageDialog") && !source.contains("NSAlert"),
                    "{}",
                    path.display()
                );
            }
        }
    }
    check(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("src")
            .as_path(),
    );
}

#[test]
fn macos_shell_does_not_duplicate_runtime_window_or_tray() {
    let config: Value = serde_json::from_str(include_str!("../tauri.conf.json")).unwrap();
    let app = config["app"].as_object().unwrap();
    assert!(app
        .get("windows")
        .is_none_or(|windows| windows == &serde_json::json!([])));
    assert!(!app.contains_key("trayIcon"));
    assert_eq!(app["withGlobalTauri"], false);
}

#[test]
fn macos_shell_limits_system_controls_to_native_commands() {
    let capability: Value =
        serde_json::from_str(include_str!("../capabilities/default.json")).unwrap();
    assert_eq!(capability["windows"], serde_json::json!(["main"]));
    assert!(capability.get("remote").is_none());
    let permissions = capability["permissions"].as_array().unwrap();
    for required in [
        "core:window:allow-start-dragging",
        "core:window:allow-internal-toggle-maximize",
    ] {
        assert!(
            permissions
                .iter()
                .any(|entry| entry.as_str() == Some(required)),
            "missing {required}"
        );
    }
    assert!(permissions
        .iter()
        .all(|entry| entry.as_str().unwrap().starts_with("core:")));
}

#[test]
fn macos_app_and_menu_bar_use_the_favicon_palette() {
    for (bytes, size, inset) in [
        (include_bytes!("../icons/tray.png").as_slice(), 32, 3),
        (include_bytes!("../icons/icon.png").as_slice(), 1024, 100),
    ] {
        let icon = Image::from_bytes(bytes).unwrap();
        assert_eq!((icon.width(), icon.height()), (size, size));
        let at = |column: u32, row: u32| {
            let offset = ((row * size + column) * 4) as usize;
            &icon.rgba()[offset..offset + 4]
        };
        for edge in [inset - 1, size - inset] {
            assert_eq!(at(edge, size / 2)[3], 0);
            assert_eq!(at(size / 2, edge)[3], 0);
        }
        for edge in [inset, size - inset - 1] {
            assert_eq!(at(edge, size / 2)[3], 255);
            assert_eq!(at(size / 2, edge)[3], 255);
        }
        let scale = |position: u32| inset + position * (size - 2 * inset) / 32;
        let pixel = |column, row| at(scale(column), scale(row));
        assert_eq!(pixel(0, 0)[3], 0);
        assert_eq!(pixel(16, 3), [14, 20, 30, 255]);
        assert_eq!(pixel(9, 9), [51, 65, 92, 255]);
        assert_eq!(pixel(16, 9), [249, 115, 22, 255]);
        assert_eq!(pixel(16, 16), [46, 230, 160, 255]);
        assert_eq!(pixel(23, 23), [249, 115, 22, 255]);
    }
}
