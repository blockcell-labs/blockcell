use blockcell_core::types::ChatMessage;
use std::collections::HashSet;

pub(super) fn build_turn_messages(
    system_prompt: &str,
    history: &[ChatMessage],
    user_content: &str,
    media: &[String],
    pending_intent: bool,
    resources: Option<&dyn blockcell_runtime_api::host_resources::HostResourcesOps>,
    runtime_context: impl FnOnce() -> String,
) -> Vec<ChatMessage> {
    let mut messages = vec![ChatMessage::system(system_prompt)];
    let user = current_user_message(user_content, media, pending_intent, resources);
    for row in retained_history(history) {
        let mut row = row.clone();
        if row.role == "assistant"
            && row
                .id
                .as_deref()
                .is_some_and(|id| id.ends_with(":incomplete"))
        {
            let text = row.content.as_str().unwrap_or_default();
            row.content =
                format!("{text}\n[Reply interrupted; completion was not confirmed.]").into();
        }
        messages.push(row);
    }
    let context = runtime_context();
    if !context.trim().is_empty() {
        messages.push(ChatMessage::user(&context));
    }
    messages.push(user);
    messages
}

fn retained_history(mut history: &[ChatMessage]) -> &[ChatMessage] {
    while let Some((first, rest)) = history.split_first() {
        match first.role.as_str() {
            "tool" => history = rest,
            "assistant" => {
                let Some(calls) = first
                    .tool_calls
                    .as_deref()
                    .filter(|calls| !calls.is_empty())
                else {
                    break;
                };
                let response_ids: HashSet<_> = rest
                    .iter()
                    .take_while(|message| message.role == "tool")
                    .filter_map(|message| message.tool_call_id.as_deref())
                    .collect();
                if calls
                    .iter()
                    .all(|call| response_ids.contains(call.id.as_str()))
                {
                    break;
                }
                history = rest;
            }
            _ => break,
        }
    }
    history
}

fn current_user_message(
    text: &str,
    media: &[String],
    pending_intent: bool,
    resources: Option<&dyn blockcell_runtime_api::host_resources::HostResourcesOps>,
) -> ChatMessage {
    if media.is_empty() {
        return ChatMessage::user(text);
    }
    let paths = media
        .iter()
        .filter(|path| !path.is_empty())
        .map(|path| format!("- `{path}`"))
        .collect::<Vec<_>>()
        .join("\n");
    let text_with_paths = if paths.is_empty() {
        text.to_owned()
    } else {
        format!("{text}\n\n[附件本地路径（发回给用户时请用此路径）]\n{paths}")
    };
    if pending_intent {
        ChatMessage::user(&text_with_paths)
    } else {
        build_multimodal_message(&text_with_paths, media, resources)
    }
}

fn build_multimodal_message(
    text: &str,
    media: &[String],
    resources: Option<&dyn blockcell_runtime_api::host_resources::HostResourcesOps>,
) -> ChatMessage {
    let mut content_parts = Vec::new();

    // Add media (images as base64)
    for media_path in media {
        if let Some(image_content) = encode_image_to_base64(media_path, resources) {
            content_parts.push(serde_json::json!({
                "type": "image_url",
                "image_url": {
                    "url": image_content
                }
            }));
        }
    }

    // Add text
    if !text.is_empty() {
        content_parts.push(serde_json::json!({
            "type": "text",
            "text": text
        }));
    }

    ChatMessage {
        id: None,
        role: "user".to_string(),
        content: serde_json::Value::Array(content_parts),
        reasoning_content: None,
        tool_calls: None,
        tool_call_id: None,
        name: None,
    }
}

fn encode_image_to_base64(
    path: &str,
    resources: Option<&dyn blockcell_runtime_api::host_resources::HostResourcesOps>,
) -> Option<String> {
    use base64::Engine;
    use std::path::Path;

    let path = Path::new(path);

    // Check if it's an image file
    let ext = path.extension()?.to_str()?.to_lowercase();
    let mime_type = match ext.as_str() {
        "jpg" | "jpeg" => "image/jpeg",
        "png" => "image/png",
        "gif" => "image/gif",
        "webp" => "image/webp",
        _ => return None, // Not an image
    };

    // Read and encode
    let bytes = resources?.media_bytes(path).ok()?;
    let base64_str = base64::engine::general_purpose::STANDARD.encode(&bytes);
    Some(format!("data:{};base64,{}", mime_type, base64_str))
}
