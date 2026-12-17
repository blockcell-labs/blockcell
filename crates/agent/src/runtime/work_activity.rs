use super::{broadcast, InboundMessage, ToolCallRequest};
use std::{
    collections::{HashMap, VecDeque},
    time::{Duration, Instant},
};

const PREVIEW_LIMIT: usize = 32 * 1024;

#[derive(Default)]
struct Draft {
    path: String,
    line: String,
    pending: String,
    bytes: usize,
    seq: usize,
    started: bool,
    complete: bool,
    announced: bool,
    truncated: bool,
    blocked: bool,
}

impl Draft {
    fn set_path(&mut self, path: &str) {
        let relative = path.strip_prefix("./").unwrap_or(path);
        if !self.path.is_empty()
            || path.len() > 512
            || sensitive(path)
            || path.contains([':', '\\'])
            || path.chars().any(char::is_control)
            || relative.split('/').any(|part| {
                part.trim().is_empty()
                    || part.starts_with('.')
                    || matches!(part, "node_modules" | "__pycache__")
            })
            || !matches!(
                relative
                    .rsplit_once('.')
                    .map(|(_, ext)| ext.to_ascii_lowercase())
                    .as_deref(),
                Some(
                    "md" | "markdown"
                        | "mdx"
                        | "txt"
                        | "rst"
                        | "html"
                        | "htm"
                        | "css"
                        | "js"
                        | "ts"
                        | "jsx"
                        | "tsx"
                        | "rs"
                        | "go"
                        | "py"
                        | "java"
                        | "cpp"
                        | "c"
                        | "json"
                        | "csv"
                        | "tsv"
                        | "xml"
                        | "yaml"
                        | "yml"
                        | "toml"
                        | "sh"
                )
            )
        {
            self.blocked = true;
        } else {
            self.path = path.to_owned();
        }
    }

    fn push(&mut self, ch: char) {
        if self.truncated || self.blocked {
            return;
        }
        if ch == '\n' {
            self.flush_line(true);
        } else if self.line.len() >= 8192 {
            self.truncated = true;
            self.line.clear();
        } else if !ch.is_control() || ch == '\t' {
            self.line.push(ch);
        }
    }

    fn flush_line(&mut self, newline: bool) {
        if self.truncated || self.blocked {
            return;
        }
        let line = if sensitive(&self.line) {
            "[已隐藏敏感内容]"
        } else {
            &self.line
        };
        self.bytes += line.len() + usize::from(newline);
        if self.bytes > PREVIEW_LIMIT {
            self.truncated = true;
        } else {
            self.pending.push_str(line);
            if newline {
                self.pending.push('\n');
            }
        }
        self.line.clear();
    }
}

#[derive(Default)]
struct Preview {
    depth: usize,
    quoted: bool,
    escape: String,
    key: String,
    reading_key: bool,
    path: String,
    completed: VecDeque<String>,
    current: String,
    count: usize,
    hidden: bool,
    markup: bool,
    batch: bool,
    files: bool,
    stream_files: bool,
    drafts: Vec<Draft>,
}

fn sensitive(value: &str) -> bool {
    let lower = value.to_ascii_lowercase();
    [
        "password",
        "passwd",
        "secret",
        "token",
        "api_key",
        "api-key",
        "apikey",
        "bearer ",
        "authorization",
        "private key",
        "sk-",
        "cookie",
        "credential",
        "access_key",
        "private_key",
        "ghp_",
        "github_pat_",
        "akia",
    ]
    .iter()
    .any(|marker| lower.contains(marker))
}

impl Preview {
    fn push(&mut self, delta: &str) {
        for ch in delta.chars() {
            if !self.quoted {
                match ch {
                    '{' | '[' => {
                        if self.depth == 1
                            && ch == '['
                            && matches!(self.key.as_str(), "edits" | "files")
                        {
                            self.batch = true;
                            self.files = self.key == "files";
                        }
                        if self.batch && self.files && self.depth == 2 && ch == '{' {
                            self.path.clear();
                            self.completed.clear();
                            self.markup = false;
                            self.hidden = false;
                            self.count = 0;
                            self.current.clear();
                        }
                        self.depth += 1;
                        if self.at_field() {
                            if self.stream_files
                                && ch == '{'
                                && self.files
                                && self.drafts.len() < 10
                            {
                                self.drafts.push(Draft::default());
                            }
                            self.key.clear();
                            self.reading_key = true;
                        }
                    }
                    ']' if self.batch && self.depth == 2 => {
                        self.depth = 1;
                        self.batch = false;
                    }
                    '}' | ']' => {
                        if ch == '}' && self.at_field() {
                            if let Some(draft) = self.drafts.last_mut() {
                                draft.complete = true;
                            }
                        }
                        self.depth = self.depth.saturating_sub(1);
                    }
                    ',' if self.at_field() => {
                        self.key.clear();
                        self.reading_key = true;
                    }
                    ':' if self.at_field() => self.reading_key = false,
                    '"' => {
                        self.quoted = true;
                        if self.stream_files
                            && self.depth == 1
                            && !self.reading_key
                            && matches!(self.key.as_str(), "path" | "content")
                            && self.drafts.is_empty()
                        {
                            self.drafts.push(Draft::default());
                        }
                    }
                    _ => {}
                }
                continue;
            }
            if !self.escape.is_empty() {
                self.escape.push(ch);
                let raw = self.escape.as_bytes();
                if raw.len() == 2 && raw[1] != b'u' || raw.len() == 6 || raw.len() >= 12 {
                    if let Ok(value) = serde_json::from_str::<char>(&format!("\"{}\"", self.escape))
                    {
                        self.append(value);
                    } else if raw.len() == 6 {
                        continue;
                    }
                    self.escape.clear();
                }
            } else if ch == '\\' {
                self.escape.push(ch);
            } else if ch == '"' {
                self.quoted = false;
                if !self.reading_key && self.at_field() {
                    if let Some(draft) = self.drafts.last_mut().filter(|draft| !draft.complete) {
                        match self.key.as_str() {
                            "path" if self.hidden => draft.blocked = true,
                            "path" => draft.set_path(&self.path),
                            "content" => draft.flush_line(false),
                            _ => {}
                        }
                    }
                }
                if !self.reading_key && self.at_field() && !self.current.is_empty() {
                    self.finish_line();
                }
            } else {
                self.append(ch);
            }
        }
    }

    fn at_field(&self) -> bool {
        self.depth == if self.batch { 3 } else { 1 }
    }

    fn append(&mut self, ch: char) {
        if !self.at_field() {
            return;
        }
        if self.reading_key {
            if self.key.len() < 40 {
                self.key.push(ch);
            }
            return;
        }
        match self.key.as_str() {
            "path" => {
                if self.path.len() < 512 {
                    self.path.push(ch);
                } else {
                    self.hidden = true;
                }
            }
            "content" | "old_text" | "old_string" | "new_text" | "new_string" => {
                if self.key == "content" {
                    if let Some(draft) = self.drafts.last_mut().filter(|draft| !draft.complete) {
                        draft.push(ch);
                    }
                }
                self.count += 1;
                if ch == '\n' {
                    self.finish_line();
                } else if self.current.len() < 512 && (!ch.is_control() || ch == '\t') {
                    self.current.push(ch);
                }
            }
            _ => {}
        }
    }

    fn line(&self) -> String {
        let prefix = match self.key.as_str() {
            "old_text" | "old_string" => "− ",
            "new_text" | "new_string" => "+ ",
            _ => "",
        };
        let value = if sensitive(&self.current) {
            "[已隐藏敏感内容]"
        } else {
            &self.current
        };
        format!("{prefix}{value}")
    }

    fn finish_line(&mut self) {
        if self.key == "content"
            && self
                .current
                .trim_start()
                .to_ascii_lowercase()
                .starts_with("<!doctype html")
        {
            self.markup = true;
        }
        if self.completed.len() == 5 {
            self.completed.pop_front();
        }
        self.completed.push_back(self.line());
        self.current.clear();
    }

    fn lines(&self) -> Vec<String> {
        if self.hidden
            || ((self.path.is_empty() || (self.quoted && self.key == "path")) && !self.markup)
            || sensitive(&self.path)
            || self
                .path
                .split(['/', '\\'])
                .any(|part| part.starts_with('.') && part != ".")
        {
            return vec![];
        }
        let mut lines = self.completed.clone();
        if !self.current.is_empty() && !self.stream_files {
            if lines.len() == 5 {
                lines.pop_front();
            }
            lines.push_back(self.line());
        }
        lines.into()
    }
}

struct Activity {
    id: String,
    tool: String,
    preview: Preview,
    last: Option<Instant>,
}

pub(super) struct Activities<'a> {
    route: Option<(&'a broadcast::Sender<String>, &'a str)>,
    agent: &'a str,
    chat: &'a str,
    calls: HashMap<usize, Activity>,
    summary: String,
    summary_sent: Option<Instant>,
}

impl<'a> Activities<'a> {
    pub(super) fn new(
        tx: Option<&'a broadcast::Sender<String>>,
        agent: &'a str,
        msg: &'a InboundMessage,
    ) -> Self {
        let route = tx
            .zip(
                msg.metadata
                    .get("ws_connection_id")
                    .and_then(|value| value.as_str()),
            )
            .filter(|(_, connection)| msg.channel == "ws" && !connection.is_empty());
        Self {
            route,
            agent,
            chat: &msg.chat_id,
            calls: HashMap::new(),
            summary: String::new(),
            summary_sent: None,
        }
    }

    pub(super) fn summary(&mut self, delta: &str) {
        let Some((tx, connection)) = self.route else {
            return;
        };
        if delta.is_empty() {
            return;
        }
        self.summary.push_str(delta);
        if self.summary.len() > 4096 {
            let start = self.summary.ceil_char_boundary(self.summary.len() - 4096);
            self.summary = self.summary[start..].to_owned();
        }
        if self
            .summary_sent
            .is_some_and(|last| last.elapsed() < Duration::from_millis(120))
            && !delta.ends_with(['。', '.', '！', '？', '\n'])
        {
            return;
        }
        let summary = self
            .summary
            .lines()
            .filter(|line| !sensitive(line))
            .collect::<Vec<_>>()
            .join("\n");
        self.summary_sent = Some(Instant::now());
        let _ = tx.send(
            serde_json::json!({"type":"work_summary","channel":"ws","ws_connection_id":connection,
            "agent_id":self.agent,"chat_id":self.chat,"summary":summary})
            .to_string(),
        );
    }

    pub(super) fn update(&mut self, index: usize, tool: &str, delta: &str) {
        let Some((tx, connection)) = self.route else {
            return;
        };
        if !self.calls.contains_key(&index)
            && (!matches!(tool, "write_file" | "edit_file" | "apply_patch")
                || self.calls.len() >= 16)
        {
            return;
        }
        let activity = self.calls.entry(index).or_insert_with(|| Activity {
            id: uuid::Uuid::new_v4().to_string(),
            tool: tool.to_owned(),
            preview: Preview {
                stream_files: tool == "write_file",
                ..Default::default()
            },
            last: None,
        });
        activity.preview.push(delta);
        let throttled = activity
            .last
            .is_some_and(|last| last.elapsed() < Duration::from_millis(150));
        for (number, draft) in activity.preview.drafts.iter_mut().enumerate() {
            if draft.path.is_empty() || draft.blocked || draft.announced {
                continue;
            }
            let send = |kind: &str, seq: usize, delta: &str| {
                let _ = tx.send(serde_json::json!({"type":kind,"channel":"ws","ws_connection_id":connection,
                    "agent_id":self.agent,"chat_id":self.chat,"draft_id":format!("{}:{number}",activity.id),
                    "path":draft.path,"seq":seq,"delta":delta,"truncated":draft.truncated}).to_string());
            };
            if !draft.started {
                send("artifact_start", 0, "");
                draft.started = true;
            }
            if !draft.pending.is_empty() && (!throttled || draft.seq == 0 || draft.complete) {
                send("artifact_delta", draft.seq, &draft.pending);
                draft.pending.clear();
                draft.seq += 1;
            }
            if draft.complete {
                send("artifact_ready", draft.seq, "");
                draft.announced = true;
            }
        }
        if throttled {
            return;
        }
        let preview = &activity.preview;
        let lines = if preview.stream_files
            && !preview
                .drafts
                .last()
                .is_some_and(|draft| !draft.blocked && !draft.path.is_empty())
        {
            Vec::new()
        } else {
            preview.lines()
        };
        let filename = if lines.is_empty()
            || preview.path.is_empty()
            || (preview.key == "path" && preview.quoted)
        {
            None
        } else {
            preview.path.rsplit(['/', '\\']).next()
        };
        let kind = if activity.last.is_none() {
            "activity_start"
        } else {
            "activity_update"
        };
        activity.last = Some(Instant::now());
        let _ = tx.send(serde_json::json!({"type":kind,"channel":"ws","ws_connection_id":connection,
            "agent_id":self.agent,"chat_id":self.chat,"activity_id":activity.id,"tool":activity.tool,
            "filename":filename,"lines":lines,"count":preview.count}).to_string());
    }

    pub(super) fn finish(&mut self, calls: &[ToolCallRequest]) {
        let Some((tx, connection)) = self.route else {
            return;
        };
        let mut paths = HashMap::new();
        for call in calls.iter().filter(|call| call.name == "write_file") {
            let files = call.arguments["files"]
                .as_array()
                .map(Vec::as_slice)
                .unwrap_or_else(|| std::slice::from_ref(&call.arguments));
            for file in files {
                if let (Some(path), Some(_)) = (file["path"].as_str(), file["content"].as_str()) {
                    paths.insert(path, &call.id);
                }
            }
        }
        for activity in self.calls.values_mut() {
            for (number, draft) in activity.preview.drafts.iter_mut().enumerate() {
                if !draft.started {
                    continue;
                }
                let call_id = paths
                    .get(draft.path.as_str())
                    .filter(|_| draft.complete && !draft.blocked);
                let kind = if call_id.is_some() {
                    "artifact_ready"
                } else {
                    "artifact_cancelled"
                };
                let _ = tx.send(serde_json::json!({"type":kind,"channel":"ws","ws_connection_id":connection,
                    "agent_id":self.agent,"chat_id":self.chat,"draft_id":format!("{}:{number}",activity.id),
                    "call_id":call_id,"seq":draft.seq,"truncated":draft.truncated}).to_string());
                draft.started = false;
            }
        }
    }
}

impl Drop for Activities<'_> {
    fn drop(&mut self) {
        self.finish(&[]);
        let Some((tx, connection)) = self.route else {
            return;
        };
        if self.summary_sent.is_some() {
            let _ = tx.send(serde_json::json!({"type":"work_summary","channel":"ws","ws_connection_id":connection,
                "agent_id":self.agent,"chat_id":self.chat,"summary":""}).to_string());
        }
        for activity in self.calls.values() {
            let _ = tx.send(serde_json::json!({"type":"activity_end","channel":"ws","ws_connection_id":connection,
                "agent_id":self.agent,"chat_id":self.chat,"activity_id":activity.id}).to_string());
        }
    }
}
