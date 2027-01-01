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
            "content" | "old_text" | "old_string" | "new_text" | "new_string" | "patch" => {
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
        if self.key == "patch" && self.current.starts_with("*** ") {
            if let Some(path) = self.current.strip_prefix("*** Update File: ")
                .or_else(|| self.current.strip_prefix("*** Add File: "))
            {
                self.path = path.trim().to_owned();
                self.completed.clear();
            }
            self.current.clear();
            return;
        }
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

    pub(super) async fn waiting_for_model<Output>(
        &mut self,
        retry: Option<&str>,
        request: impl std::future::Future<Output = Output>,
    ) -> Output {
        tokio::pin!(request);
        if let Some(message) = retry {
            self.summary(message);
        } else {
            tokio::select! {
                result = &mut request => return result,
                _ = tokio::time::sleep(Duration::from_secs(15)) => {
                    self.summary("正在等待模型返回首个结果，尚未收到输出。")
                }
            }
        }
        request.await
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_patch_preview_tracks_visible_files_and_hides_secrets() {
        let mut preview = Preview::default();
        preview.push(r#"{"patch":"*** Begin Patch\n*** Update File: src/a.rs\n@@\n-old\n+new\n"#);
        assert_eq!(preview.path, "src/a.rs");
        assert_eq!(preview.lines(), ["@@", "-old", "+new"]);
        preview.push(r#"*** Add File: .env\n+hidden\n"#);
        assert!(preview.lines().is_empty());
        preview.push(r#"*** Add File: b.rs\n+password=never-show\n*** End Patch"}"#);
        assert_eq!(preview.lines(), ["[已隐藏敏感内容]"]);
    }

    #[test]
    fn public_summary_is_scoped_bounded_and_cleared() {
        let (tx, mut rx) = broadcast::channel(8);
        let mut stream = Activities {
            route: Some((&tx, "owner")),
            agent: "default",
            chat: "chat",
            calls: HashMap::new(),
            summary: String::new(),
            summary_sent: None,
        };
        stream.summary(&format!(
            "{}\napi_key=never-send\n检查文件。",
            "中".repeat(2000)
        ));
        let frame: serde_json::Value = serde_json::from_str(&rx.try_recv().unwrap()).unwrap();
        assert_eq!(frame["ws_connection_id"], "owner");
        let text = frame["summary"].as_str().unwrap();
        assert!(text.len() <= 4096 && text.ends_with("检查文件。"));
        assert!(!text.contains("never-send"));
        drop(stream);
        let end: serde_json::Value = serde_json::from_str(&rx.try_recv().unwrap()).unwrap();
        assert_eq!(end["summary"], "");
    }

    #[test]
    fn path_first_stream_publishes_lines_and_binds_final_call() {
        let (tx, mut rx) = broadcast::channel(32);
        let mut stream = Activities {
            route: Some((&tx, "owner")),
            agent: "default",
            chat: "chat",
            calls: HashMap::new(),
            summary: String::new(),
            summary_sent: None,
        };
        stream.update(4, "write_file", r#"{"path":"a.md","content":"first\nsec"#);
        let mut frames = std::iter::from_fn(|| rx.try_recv().ok()).collect::<Vec<_>>();
        assert!(frames
            .iter()
            .any(|raw| raw.contains("artifact_delta") && raw.contains("first")));
        assert!(!frames.iter().any(|raw| raw.contains("sec")));
        stream.update(4, "write_file", r#"ond"}"#);
        stream.finish(&[ToolCallRequest {
            id: "actual-call".into(),
            name: "write_file".into(),
            arguments: serde_json::json!({"path":"a.md","content":"first\nsecond"}),
            thought_signature: None,
        }]);
        drop(stream);
        frames.extend(std::iter::from_fn(|| rx.try_recv().ok()));
        assert!(frames
            .iter()
            .any(|raw| raw.contains("artifact_ready") && raw.contains("actual-call")));
        assert!(!frames.iter().any(|raw| raw.contains("artifact_cancelled")));
    }

    #[test]
    #[ignore = "requires a local session event log"]
    fn replay_document_stream() {
        let log = std::fs::read_to_string(std::env::var("BLOCKCELL_REPLAY_LOG").unwrap()).unwrap();
        let mut count = 0;
        for line in log.lines() {
            let event: serde_json::Value = serde_json::from_str(line).unwrap();
            if event["kind"] != "tool/call" || event["payload"]["tool"] != "write_file" {
                continue;
            }
            let raw = event["payload"]["arguments"].to_string();
            let (tx, mut rx) = broadcast::channel(128);
            let mut stream = Activities {
                route: Some((&tx, "owner")),
                agent: "default",
                chat: "chat",
                calls: HashMap::new(),
                summary: String::new(),
                summary_sent: None,
            };
            let mut first = None;
            for (position, ch) in raw.chars().enumerate() {
                stream.update(0, "write_file", &ch.to_string());
                while let Ok(frame) = rx.try_recv() {
                    if frame.contains("artifact_delta") {
                        first.get_or_insert(position + 1);
                    }
                    if frame.contains("artifact_ready") {
                        count += 1;
                    }
                }
            }
            println!(
                "first readable at {}/{} characters; cumulative documents: {count}",
                first.unwrap(),
                raw.chars().count()
            );
        }
        assert!(count > 0);
    }

    #[test]
    fn streamed_batch_is_readable_before_done_and_cancelled_on_retry() {
        let (tx, mut rx) = broadcast::channel(128);
        let mut stream = Activities {
            route: Some((&tx, "owner")),
            agent: "default",
            chat: "chat",
            calls: HashMap::new(),
            summary: String::new(),
            summary_sent: None,
        };
        let first = r##"{"files":[{"content":"# 第一份\nhello \uD83D\uDE00\napi_key=never-send","path":"报告/01.md"},"##;
        for ch in first.chars() {
            stream.update(0, "write_file", &ch.to_string());
        }
        let mut frames = Vec::new();
        while let Ok(raw) = rx.try_recv() {
            let frame: serde_json::Value = serde_json::from_str(&raw).unwrap();
            assert_eq!(frame["ws_connection_id"], "owner");
            assert!(!raw.contains("never-send"));
            frames.push(frame);
        }
        assert!(frames.iter().any(|frame| frame["type"] == "artifact_ready"));
        let text: String = frames
            .iter()
            .filter_map(|frame| frame["delta"].as_str())
            .collect();
        assert_eq!(text, "# 第一份\nhello 😀\n[已隐藏敏感内容]");
        stream.update(
            0,
            "write_file",
            r#"{"path":".env","content":"private-value"},{"path":"two.md","content":"two"}]}"#,
        );
        drop(stream);
        let mut cancelled = 0;
        while let Ok(raw) = rx.try_recv() {
            assert!(!raw.contains("private-value"));
            if raw.contains("artifact_cancelled") {
                cancelled += 1;
            }
        }
        assert_eq!(cancelled, 2);
    }

    #[test]
    fn activity_accepts_split_escapes_and_ignores_nested_values() {
        let mut preview = Preview::default();
        let raw = r#"{"meta":{"content":"not code"},"content":"a\n\"b\"\n\uD83D\uDE00","path":"ui/page.html"}"#;
        for ch in raw.chars() {
            preview.push(&ch.to_string());
        }
        assert_eq!(preview.path, "ui/page.html");
        assert_eq!(preview.lines(), vec!["a", "\"b\"", "😀"]);
        assert_eq!(preview.count, 7);
    }

    #[test]
    fn activity_previews_html_before_path_and_resets_files() {
        let mut preview = Preview::default();
        preview.push(r#"{"files":[{"content":"<!DOCTYPE html>\n<body>"#);
        assert_eq!(preview.lines(), vec!["<!DOCTYPE html>", "<body>"]);
        preview.push(r#"","path":"ui.html"},{"content":"hidden"#);
        assert!(preview.lines().is_empty());
    }

    #[test]
    fn activity_bounds_and_redacts_long_lines_and_edits() {
        let mut preview = Preview::default();
        preview.push(
            r#"{"path":"app.js","old_text":"before","new_text":"after\napi_key=never-display"}"#,
        );
        assert_eq!(
            preview.lines(),
            vec!["− before", "+ after", "+ [已隐藏敏感内容]"]
        );
        let mut large = Preview::default();
        large.push(&serde_json::json!({"content":"x".repeat(50000),"path":"test.js"}).to_string());
        assert!(large.lines()[0].len() < 600);
        assert_eq!(large.count, 50000);
    }
}
