use super::*;

#[test]
fn cron_notifications_are_opt_in_and_skip_backlog_and_read_updates() {
    assert!(!Preferences::default().cron_notifications);
    let mut cursor = ReminderCursor::default();
    assert!(!cursor.advance(Some(("old", true))));
    assert!(!cursor.advance(Some(("old", false))));
    assert!(cursor.advance(Some(("new", true))));
    assert!(!cursor.advance(Some(("new", true))));
    assert!(!cursor.advance(Some(("read", false))));
    let mut empty = ReminderCursor::default();
    assert!(!empty.advance(None));
    assert!(empty.advance(Some(("first", true))));
}

#[test]
fn cron_cursor_reads_only_new_unread_headers_and_survives_bad_data() {
    let path = std::env::temp_dir().join(format!("cron-notice-{}.json", uuid::Uuid::new_v4()));
    let mut cursor = ReminderCursor::default();
    assert!(!cursor.poll(&path));
    fs::write(&path, b"invalid").unwrap();
    assert!(!cursor.poll(&path));
    fs::write(
        &path,
        br#"{"items":[{"id":"new","unread":true,"message":"private"}]}"#,
    )
    .unwrap();
    assert!(cursor.poll(&path));
    assert!(!cursor.poll(&path));
    fs::remove_file(path).unwrap();
    assert!(matches!(
        serde_json::from_str::<Change>(r#"{"key":"cronNotifications","value":true}"#),
        Ok(Change::CronNotifications(true))
    ));
    let legacy: Preferences = serde_json::from_str(r#"{"notifications":true}"#).unwrap();
    assert!(legacy.notifications && !legacy.cron_notifications);
}

#[test]
fn desktop_theme_survives_restart_without_resetting_other_preferences() {
    let prefs: Preferences =
        serde_json::from_str(r#"{"theme":"light","notifications":true}"#).unwrap();
    assert_eq!(
        prefs.theme.background(),
        tauri::window::Color(244, 241, 234, 255)
    );
    let saved = serde_json::to_value(prefs).unwrap();
    assert_eq!(saved["theme"], "light");
    assert_eq!(saved["notifications"], true);
    let legacy: Preferences = serde_json::from_str(r#"{"background":false}"#).unwrap();
    assert_eq!(
        legacy.theme.background(),
        tauri::window::Color(8, 11, 17, 255)
    );
    assert_eq!(serde_json::to_value(legacy).unwrap()["theme"], "dark");
    assert!(!legacy.background);
}

#[test]
fn defaults_are_silent_and_shortcuts_are_restricted() {
    let settings = Preferences::default();
    assert!(!settings.notifications);
    assert!(settings.background);
    assert_eq!(settings.shortcut, WakeKey::OptionSpace);
    assert!(serde_json::from_str::<Change>(r#"{"key":"shortcut","value":"Cmd+Q"}"#).is_err());
}

#[test]
fn notifications_require_a_new_background_approval() {
    let mut activity = Activity::default();
    activity.connected = true;
    activity.approvals = 1;
    assert!(!activity.should_notify(0, false, false));
    assert!(!activity.should_notify(0, true, true));
    assert!(activity.should_notify(0, true, false));
    assert!(!activity.should_notify(1, true, false));
    activity.connected = false;
    assert!(!activity.should_notify(0, true, false));
}

#[test]
fn wake_preserves_visible_windows_and_clamps_disconnected_displays() {
    let area = PhysicalRect {
        position: PhysicalPosition::new(-2560, 48),
        size: PhysicalSize::new(2560, 1500),
    };
    let adjustment = |left, top| {
        wake_adjustment(
            &area,
            PhysicalPosition::new(left, top),
            PhysicalSize::new(2100, 1280),
        )
    };
    assert_eq!(adjustment(-2450, 150), None);
    assert_eq!(adjustment(-2100, 268), None);
    assert_eq!(
        adjustment(1600, 120),
        Some(WakeAdjustment::Move(PhysicalPosition::new(-2100, 120)))
    );
    assert_eq!(
        adjustment(-2800, -40),
        Some(WakeAdjustment::Move(PhysicalPosition::new(-2560, 48)))
    );
}

#[test]
fn wake_refits_only_when_the_outer_window_no_longer_fits() {
    let mut area = PhysicalRect {
        position: PhysicalPosition::new(0, 20),
        size: PhysicalSize::new(1024, 600),
    };
    for dimensions in [(1440, 900), (1025, 600), (1024, 601)] {
        assert_eq!(
            wake_adjustment(&area, area.position, dimensions.into()),
            Some(WakeAdjustment::Refit)
        );
    }
    area.size.height = 0;
    assert_eq!(
        wake_adjustment(&area, area.position, (1440, 900).into()),
        None
    );
}

#[test]
fn large_work_area_centers_default_window_including_frame() {
    let area = PhysicalRect {
        position: PhysicalPosition::new(40, 30),
        size: PhysicalSize::new(1920, 1040),
    };
    let layout = startup_layout(&area, 1.0, LogicalSize::new(16., 40.)).unwrap();
    assert_eq!(layout.size, LogicalSize::new(1440., 900.));
    assert_eq!(layout.position, PhysicalPosition::new(272, 80));
    assert!(!layout.maximized);
}

#[test]
fn retina_laptop_respects_negative_origin_and_margins() {
    let area = PhysicalRect {
        position: PhysicalPosition::new(-2560, 48),
        size: PhysicalSize::new(2560, 1500),
    };
    let layout = startup_layout(&area, 2.0, LogicalSize::default()).unwrap();
    assert_eq!(layout.size, LogicalSize::new(1232., 702.));
    assert_eq!(layout.position, PhysicalPosition::new(-2512, 96));
    assert!(!layout.maximized);
}

#[test]
fn maximize_only_when_normal_minimum_no_longer_fits() {
    let mut area = PhysicalRect {
        position: PhysicalPosition::default(),
        size: PhysicalSize::new(1340, 950),
    };
    let frame = LogicalSize::new(0., 32.);
    let layout = startup_layout(&area, 1.25, frame).unwrap();
    assert_eq!(layout.size, LogicalSize::new(1024., 680.));
    assert!(!layout.maximized);
    for size in [(1339, 950), (1340, 949), (1000, 750)] {
        area.size = size.into();
        let layout = startup_layout(&area, 1.25, frame).unwrap();
        assert!(layout.maximized);
        assert!(layout.minimum.width <= layout.size.width);
        assert!(layout.minimum.height <= layout.size.height);
    }
    area.size.width = 0;
    assert!(startup_layout(&area, 1.0, frame).is_none());
}
