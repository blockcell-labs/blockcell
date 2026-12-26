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
