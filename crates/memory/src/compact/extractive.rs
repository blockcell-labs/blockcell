//! Deterministic history summarization, independent of runtime execution.
use blockcell_core::types::ChatMessage;

pub fn build_extractive_summary(history: &[ChatMessage]) -> String {
    let mut summary_parts: Vec<String> = Vec::new();
    let mut i = 0;
    while i < history.len() {
        let msg = &history[i];
        if msg.role == "user" {
            let user_text = match &msg.content {
                serde_json::Value::String(s) => {
                    let chars: String = s.chars().take(100).collect();
                    if s.chars().count() > 100 {
                        format!("{}...", chars)
                    } else {
                        chars
                    }
                }
                _ => "(media)".to_string(),
            };
            // Find the last assistant text reply in this round
            let mut assistant_text = String::new();
            let mut j = i + 1;
            while j < history.len() && history[j].role != "user" {
                if history[j].role == "assistant" && history[j].tool_calls.is_none() {
                    assistant_text = match &history[j].content {
                        serde_json::Value::String(s) => {
                            let chars: String = s.chars().take(150).collect();
                            if s.chars().count() > 150 {
                                format!("{}...", chars)
                            } else {
                                chars
                            }
                        }
                        _ => String::new(),
                    };
                }
                j += 1;
            }
            if !assistant_text.is_empty() {
                summary_parts.push(format!("Q: {} → A: {}", user_text, assistant_text));
            } else {
                summary_parts.push(format!("Q: {} → (tool interaction)", user_text));
            }
            i = j;
        } else {
            i += 1;
        }
    }

    // Cap total summary length
    let mut summary = summary_parts.join("\n");
    if summary.chars().count() > 800 {
        // Keep only the most recent entries
        while summary.chars().count() > 800 && summary_parts.len() > 1 {
            summary_parts.remove(0);
            summary = summary_parts.join("\n");
        }
    }
    summary
}
