use blockcell_dream::{check_gates, ConsolidatorConfig, DreamState, GateCheckResult};

struct Fixture(std::path::PathBuf);
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[tokio::test]
async fn legacy_dream_cursor_reopens_independently_of_ghost_review_state() {
    let fixture = Fixture(std::env::temp_dir().join(format!(
        "blockcell-dream-acceptance-{}",
        uuid::Uuid::new_v4()
    )));
    std::fs::create_dir_all(&fixture.0).unwrap();
    // Old state omits the later consolidating_started_at field.
    std::fs::write(fixture.0.join(".dream_state.json"), r#"{"last_consolidation_time":0,"last_session_count":4,"current_session_count":12,"consolidation_count":2,"is_consolidating":false}"#).unwrap();
    let ghost_marker = fixture.0.join("ghost-maintenance-fixture.json");
    let ghost_content = br#"{"reviewStatus":"pending_review","cursor":"ghost-only"}"#;
    std::fs::write(&ghost_marker, ghost_content).unwrap();
    let mut state = DreamState::load(&fixture.0).await.unwrap();
    assert_eq!(state.current_session_count, 12);
    assert_eq!(state.last_session_count, 4);
    assert_eq!(state.consolidation_count, 2);
    assert!(state.consolidating_started_at.is_none());
    assert_eq!(
        check_gates(&mut state, &fixture.0, &ConsolidatorConfig::default()).await,
        GateCheckResult::Passed
    );
    state.increment_session_count();
    state.save(&fixture.0).await.unwrap();
    let reopened = DreamState::load(&fixture.0).await.unwrap();
    assert_eq!(reopened.current_session_count, 13);
    assert_eq!(reopened.last_session_count, 4);
    assert_eq!(reopened.consolidation_count, 2);
    assert_eq!(std::fs::read(ghost_marker).unwrap(), ghost_content);
}
