use super::*;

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
fn restore_clamps_to_work_area_and_rejects_disconnected_monitor() {
    let area = Bounds {
        x: -2560,
        y: 48,
        width: 2560,
        height: 1500,
    };
    let saved = Bounds {
        x: -1400,
        y: 300,
        width: 3000,
        height: 1800,
    };
    assert_eq!(saved.fit(area, 2.0), Some(area));
    assert_eq!(Bounds { x: 800, ..saved }.fit(area, 2.0), None);
    assert_eq!(Bounds { width: 0, ..saved }.fit(area, 2.0), None);
}
