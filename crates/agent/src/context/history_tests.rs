use super::history::build_turn_messages;
use blockcell_core::types::ChatMessage;
use blockcell_core::types::ToolCallRequest;
use serde_json::json;
use std::collections::HashSet;

fn assemble(
    history: &[ChatMessage],
    media: &[String],
    pending: bool,
    context: &str,
) -> Vec<ChatMessage> {
    let resources = blockcell_host_services::resources::LocalHostResources::new(
        blockcell_core::Paths::with_base(std::env::temp_dir()),
        blockcell_core::Config::default(),
    );
    build_turn_messages(
        "system",
        history,
        "question",
        media,
        pending,
        Some(&resources),
        || context.to_owned(),
    )
}

fn assert_messages(
    actual: Vec<ChatMessage>,
    mut expected: Vec<ChatMessage>,
    generated_ids: &[usize],
) {
    let mut ids = HashSet::new();
    for &index in generated_ids {
        let id = actual[index].id.as_deref().unwrap();
        assert!(ids.insert(uuid::Uuid::parse_str(id).unwrap()));
        expected[index].id = Some(id.to_owned());
    }
    assert_eq!(
        serde_json::to_value(actual).unwrap(),
        serde_json::to_value(expected).unwrap()
    );
}

fn tool_request(ids: &[&str]) -> ChatMessage {
    let mut message = ChatMessage::assistant_with_reasoning("look up", Some("reasoning".into()));
    message.tool_calls = Some(
        ids.iter()
            .map(|id| ToolCallRequest {
                id: (*id).into(),
                name: "lookup".into(),
                arguments: json!({"key": id}),
                thought_signature: None,
            })
            .collect(),
    );
    message
}

#[test]
fn truncated_prefix_is_skipped_but_complete_calls_keep_their_ids_and_order() {
    let history = [
        ChatMessage::tool_result("orphan", "discard"),
        tool_request(&["partial", "missing"]),
        ChatMessage::tool_result("partial", "discard"),
        tool_request(&["first", "second"]),
        ChatMessage::tool_result("second", "two"),
        ChatMessage::tool_result("first", "one"),
        ChatMessage::user("earlier"),
    ];
    let mut expected = vec![ChatMessage::system("system")];
    expected.extend_from_slice(&history[3..]);
    expected.extend([ChatMessage::user("runtime"), ChatMessage::user("question")]);
    assert_messages(
        assemble(&history, &[], false, "runtime"),
        expected,
        &[0, 5, 6],
    );
}

#[test]
fn empty_history_and_blank_context_add_only_the_current_question() {
    assert_messages(
        assemble(&[], &[], false, " \n"),
        vec![ChatMessage::system("system"), ChatMessage::user("question")],
        &[0, 1],
    );
}

#[test]
fn pending_attachments_keep_paths_but_do_not_embed_images() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("sample.PNG");
    std::fs::write(&path, [1, 2, 3]).unwrap();
    let media = [path.display().to_string()];
    let text = format!(
        "question\n\n[附件本地路径（发回给用户时请用此路径）]\n- `{}`",
        media[0]
    );
    assert_messages(
        assemble(&[], &media, true, ""),
        vec![ChatMessage::system("system"), ChatMessage::user(&text)],
        &[0, 1],
    );

    let mut multimodal = ChatMessage::user("");
    multimodal.id = None;
    multimodal.content = json!([
        {"type":"image_url","image_url":{"url":"data:image/png;base64,AQID"}},
        {"type":"text","text":text}
    ]);
    assert_messages(
        assemble(&[], &media, false, "runtime"),
        vec![
            ChatMessage::system("system"),
            ChatMessage::user("runtime"),
            multimodal,
        ],
        &[0, 1],
    );
}

#[test]
fn preserves_long_current_user_input() {
    let marker = "UNIQUE_MIDDLE_REQUIREMENT";
    let user_content = format!("{}{}{}", "a".repeat(3000), marker, "z".repeat(3000));
    let messages = build_turn_messages("system", &[], &user_content, &[], false, None, String::new);
    assert_messages(
        messages,
        vec![
            ChatMessage::system("system"),
            ChatMessage::user(&user_content),
        ],
        &[0, 1],
    );
}
