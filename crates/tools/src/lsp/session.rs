use super::{response, send, Expected};
use crate::sandbox::{prepare_sandboxed, NativeSandboxProvider, SandboxPolicy, SandboxRequest};
use blockcell_core::{Error, Result};
use serde_json::{json, Value};
use std::{path::Path, process::Stdio};
use tokio::{
    io::BufReader,
    process::{Child, ChildStdin, ChildStdout},
};
use url::Url;

pub(super) struct Server {
    pub child: Child,
    reader: BufReader<ChildStdout>,
    writer: ChildStdin,
    implementation: bool,
    pull_diagnostics: bool,
    sync: Option<u64>,
    sequence: u64,
    document: Option<(String, String)>,
}

impl Server {
    pub async fn start(root: &Path, program: &Path, flags: &[&str]) -> Result<Self> {
        let root_uri = Url::from_directory_path(root)
            .map_err(|_| Error::Validation("Invalid workspace".into()))?;
        let workspace_name = root
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("workspace");
        let mut handle = prepare_sandboxed(
            &NativeSandboxProvider,
            SandboxRequest {
                agent_id: "lsp".into(),
                session_id: uuid::Uuid::new_v4().to_string(),
                policy: SandboxPolicy::ReadOnly,
                writable_roots: vec![],
                readonly_roots: vec![],
                program: program.to_string_lossy().into_owned(),
                args: flags.iter().map(|flag| flag.to_string()).collect(),
            },
        )
        .await?;
        let command = &mut handle.command;
        command.env_clear();
        for key in [
            "PATH",
            "HOME",
            "LANG",
            "RUSTUP_HOME",
            "CARGO_HOME",
            "TMPDIR",
        ] {
            if let Some(value) = std::env::var_os(key) {
                command.env(key, value);
            }
        }
        let mut child = command
            .current_dir(root)
            .kill_on_drop(true)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let mut reader = BufReader::new(child.stdout.take().unwrap());
        let mut writer = child.stdin.take().unwrap();
        send(&mut writer, json!({
            "jsonrpc":"2.0", "id":1, "method":"initialize",
            "params":{
                "processId":std::process::id(), "rootUri":root_uri.as_str(),
                "workspaceFolders":[{"uri":root_uri.as_str(),"name":workspace_name}],
                "capabilities":{
                    "general":{"positionEncodings":["utf-16"]},
                    "textDocument":{"publishDiagnostics":{"versionSupport":true},"diagnostic":{}}
                },
                "initializationOptions":{
                    "cargo":{"buildScripts":{"enable":false}},
                    "procMacro":{"enable":false}, "checkOnSave":false
                }
            }
        })).await?;
        let init = response(&mut reader, &mut writer, Expected::Reply(1)).await?;
        let capabilities = &init["capabilities"];
        if capabilities["positionEncoding"]
            .as_str()
            .is_some_and(|encoding| encoding != "utf-16")
        {
            return Err(Error::Tool("LSP requires UTF-16 positions".into()));
        }
        send(
            &mut writer,
            json!({"jsonrpc":"2.0","method":"initialized","params":{}}),
        )
        .await?;
        let sync = &capabilities["textDocumentSync"];
        Ok(Self {
            child,
            reader,
            writer,
            implementation: matches!(
                capabilities["implementationProvider"],
                Value::Bool(true) | Value::Object(_)
            ),
            pull_diagnostics: capabilities["diagnosticProvider"].is_object(),
            sync: sync.as_u64().or_else(|| sync["change"].as_u64()),
            sequence: 0,
            document: None,
        })
    }

    async fn sync_document(
        &mut self,
        uri: &str,
        language: &str,
        text: &str,
        refresh: bool,
    ) -> Result<()> {
        if let Some((previous_uri, previous_text)) = &self.document {
            if previous_uri == uri {
                if previous_text == text && !refresh {
                    return Ok(());
                }
                if previous_text != text && matches!(self.sync, Some(1 | 2)) {
                    let mut change = json!({"text":text});
                    if self.sync == Some(2) {
                        change["range"] = json!({
                            "start":{"line":0,"character":0},"end":document_end(previous_text)
                        });
                    }
                    send(&mut self.writer, json!({
                        "jsonrpc":"2.0", "method":"textDocument/didChange",
                        "params":{"textDocument":{"uri":uri,"version":self.sequence},"contentChanges":[change]}
                    })).await?;
                    self.document = Some((uri.into(), text.into()));
                    return Ok(());
                }
            }
            send(
                &mut self.writer,
                json!({
                    "jsonrpc":"2.0", "method":"textDocument/didClose",
                    "params":{"textDocument":{"uri":previous_uri}}
                }),
            )
            .await?;
        }
        send(&mut self.writer, json!({
            "jsonrpc":"2.0", "method":"textDocument/didOpen",
            "params":{"textDocument":{"uri":uri,"version":self.sequence,"languageId":language,"text":text}}
        })).await?;
        self.document = Some((uri.into(), text.into()));
        Ok(())
    }

    pub async fn request(
        &mut self,
        action: &str,
        uri: &str,
        language: &str,
        text: &str,
        params: &Value,
    ) -> Result<Value> {
        if self.child.try_wait()?.is_some() {
            return Err(std::io::Error::from(std::io::ErrorKind::BrokenPipe).into());
        }
        if action == "implementation" && !self.implementation {
            return Err(Error::Tool("Server does not advertise implementation lookup; use find_references(view=impact) or grep(view=symbols) and inspect candidates".into()));
        }
        self.sequence += 1;
        let push = action == "diagnostics" && !self.pull_diagnostics;
        self.sync_document(uri, language, text, push).await?;
        if push {
            return response(
                &mut self.reader,
                &mut self.writer,
                Expected::Diagnostics {
                    uri,
                    version: self.sequence,
                },
            )
            .await;
        }
        let method = if action == "diagnostics" {
            "diagnostic"
        } else {
            action
        };
        let id = self.sequence + 1;
        send(
            &mut self.writer,
            json!({
                "jsonrpc":"2.0", "id":id, "method":format!("textDocument/{method}"), "params":params
            }),
        )
        .await?;
        let result = response(&mut self.reader, &mut self.writer, Expected::Reply(id)).await?;
        if action == "diagnostics" {
            return result
                .get("items")
                .filter(|items| items.is_array())
                .cloned()
                .ok_or_else(|| Error::Tool("Invalid LSP diagnostic report".into()));
        }
        Ok(result)
    }
}

fn document_end(text: &str) -> Value {
    let mut lines = text.split('\n');
    let last = lines.next_back().unwrap_or_default();
    json!({"line":lines.count(),"character":last.encode_utf16().count()})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replacement_range_ends_at_utf16_position_in_the_old_document() {
        assert_eq!(document_end("中😀"), json!({"line":0,"character":3}));
        assert_eq!(document_end("a\r\n😀b"), json!({"line":1,"character":3}));
        assert_eq!(document_end("a\n"), json!({"line":1,"character":0}));
    }
}
