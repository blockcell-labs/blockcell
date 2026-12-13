use super::*;

#[test]
fn review_preserves_pre_compaction_trace_and_final_answer() {
    let trace = vec![
        ChatMessage::user("question"),
        ChatMessage::user("tool trace"),
    ];
    let current = vec![ChatMessage::user("summary")];
    let history = vec![ChatMessage::assistant("actual answer")];
    let snapshot = review_snapshot(trace, &current, &history, "fallback");
    assert_eq!(snapshot.len(), 3);
    assert_eq!(chat_message_text(&snapshot[1]), "tool trace");
    assert_eq!(chat_message_text(&snapshot[2]), "actual answer");
}

#[test]
fn review_prefers_current_on_tie_and_never_duplicates_assistant() {
    let current = vec![ChatMessage::assistant("latest")];
    let snapshot = review_snapshot(vec![ChatMessage::user("old")], &current, &[], "fallback");
    assert_eq!(snapshot.len(), 1);
    assert_eq!(chat_message_text(&snapshot[0]), "latest");
    let fallback = review_snapshot(vec![], &[], &[], "fallback");
    assert_eq!(chat_message_text(&fallback[0]), "fallback");
}
