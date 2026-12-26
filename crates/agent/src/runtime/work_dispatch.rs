use super::*;
use serde_json::{json, Value};
use std::path::Path;

pub(super) fn project_review_reads(
    messages: &mut std::borrow::Cow<'_, [ChatMessage]>,
    queue: &plan_queue::SharedPlan,
) {
    let Some(index) = messages.iter().rposition(|message| {
        message.role != "user"
            || !message
                .content
                .as_str()
                .is_some_and(|text| text.starts_with("<runtime-context>"))
    }) else {
        return;
    };
    let last = &messages[index];
    if last.role != "tool" || last.name.as_deref() == Some("update_plan") {
        return;
    }
    let Some(report) = queue.lock().unwrap().pending_review_reads() else {
        return;
    };
    let text = last.content.as_str().unwrap_or_default();
    if let Some(content) = report_content(text, report, true) {
        messages.to_mut()[index].content = content;
    }
}

pub(super) fn attach_report(message: &mut ChatMessage, report: Value) {
    let text = message.content.as_str().unwrap_or_default();
    if let Some(content) = report_content(text, report, false) {
        message.content = content;
    }
}

fn report_content(text: &str, report: Value, preserve_existing: bool) -> Option<Value> {
    let content = match serde_json::from_str::<Value>(text) {
        Ok(Value::Object(result)) if preserve_existing && result.contains_key("work_queue") => {
            return None;
        }
        Ok(Value::Object(mut result)) => {
            result.insert("work_queue".into(), report);
            Value::Object(result).to_string()
        }
        _ if preserve_existing && text.contains("\nWorkQueue: ") => return None,
        _ => format!("{text}\nWorkQueue: {report}"),
    };
    Some(Value::String(content))
}

impl coding::CodingState {
    pub(super) fn require_reads(&mut self, paths: &Value) {
        let Some(paths) = paths.as_array() else {
            return;
        };
        self.required_reads = paths
            .iter()
            .take(32)
            .filter_map(Value::as_str)
            .filter(|name| !name.is_empty() && name.len() <= 512 && !name.contains('\0'))
            .map(Path::new)
            .filter(|path| {
                path.components()
                    .all(|part| matches!(part, std::path::Component::Normal(_)))
            })
            .filter(|path| !self.read_starts.contains_key(*path))
            .map(Path::to_owned)
            .collect();
    }

    pub(super) fn read_barrier(&self) -> String {
        format!("Pending read_before_edit: {}. Inspect these files with read_file before editing. Locate and correct mistaken paths in update_plan.", json!(self.required_reads))
    }

    pub(super) fn accept_reads(&mut self, result: &Value, root: &Path) {
        let files = result["files"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_else(|| std::slice::from_ref(result));
        for file in files {
            if !file["content"].is_string()
                || file["unchanged"] == true
                || file["truncated"] == true
                || file["ok"] == false
                || (file["content"] == "" && file["total_lines"] != 0)
                || file.get("error").is_some()
            {
                continue;
            }
            if let Some(path) = file["path"].as_str() {
                if let Ok(relative) = root.join(path).strip_prefix(root) {
                    self.unread_changes.remove(relative.to_string_lossy().as_ref());
                    self.interface_review.read(relative, file);
                    self.required_reads.remove(relative);
                    let start = file["start_line"].as_u64().unwrap_or(1).max(1);
                    self.read_starts
                        .entry(relative.to_owned())
                        .or_default()
                        .insert(start);
                }
            }
        }
    }
}
