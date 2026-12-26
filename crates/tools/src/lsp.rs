use crate::sandbox::{prepare_sandboxed, NativeSandboxProvider, SandboxPolicy, SandboxRequest};
use crate::{Tool, ToolContext, ToolSchema};
use blockcell_core::{Error, Result};
use serde_json::{json, Value};
use std::{
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use url::Url;

pub(crate) struct LspTool;

#[async_trait::async_trait]
impl Tool for LspTool {
    fn schema(&self) -> ToolSchema {
        ToolSchema{name:"lsp".into(),description:"Query an installed language server in a read-only sandbox. Rust, C/C++, Python, JS/TS. Positions are 1-based UTF-16. Results may be incomplete while indexing. Fall back to grep or read_file(view=outline) if unavailable.".into(),parameters:json!({"type":"object","properties":{
            "path":{"type":"string","minLength":1},"action":{"type":"string","enum":["definition","implementation","references","hover","diagnostics"]},
            "line":{"type":"integer","minimum":1},"column":{"type":"integer","minimum":1}
        },"required":["path","action"],"additionalProperties":false})}
    }
    fn coding_exposure(&self) -> crate::base_packs::CodingExposure {
        crate::base_packs::CodingExposure::primary()
    }
    fn requires_confirmation(&self, _: &Value) -> bool {
        true
    }
    fn execution_environment(&self, _: &Value) -> crate::ExecutionEnvironment {
        crate::ExecutionEnvironment::Shell
    }
    fn validate(&self, args: &Value) -> Result<()> {
        if !args["path"]
            .as_str()
            .is_some_and(|path| !path.trim().is_empty())
            || !matches!(
                args["action"].as_str(),
                Some("definition" | "implementation" | "references" | "hover" | "diagnostics")
            )
            || (args["action"] != "diagnostics"
                && ["line", "column"].iter().any(|key| {
                    !args[*key]
                        .as_u64()
                        .is_some_and(|number| number > 0 && number <= u32::MAX as u64)
                }))
        {
            return Err(Error::Validation(
                "Expected path and LSP action; line and column required except for diagnostics"
                    .into(),
            ));
        }
        Ok(())
    }
    async fn execute(&self, ctx: ToolContext, args: Value) -> Result<Value> {
        self.validate(&args)?;
        query(&ctx.workspace.canonicalize()?, &args).await
    }
}

fn executable(name: &str, root: &Path) -> Option<PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH")?)
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join(name))
        .find(|path| {
            path.is_file()
                && path
                    .canonicalize()
                    .is_ok_and(|real| !real.starts_with(root))
        })
}

fn position(text: &str, line: usize, column: usize) -> Result<Value> {
    let invalid = || Error::Validation("Invalid 1-based UTF-16 position".into());
    let row = line.checked_sub(1).ok_or_else(invalid)?;
    let target = column.checked_sub(1).ok_or_else(invalid)?;
    let source = text
        .split('\n')
        .nth(row)
        .ok_or_else(invalid)?
        .trim_end_matches('\r');
    let mut offset = 0;
    for ch in source.chars() {
        if offset >= target {
            break;
        }
        offset += ch.len_utf16();
    }
    if offset != target {
        return Err(invalid());
    }
    Ok(json!({"line":row,"character":target}))
}

fn location(root: &Path, item: &Value) -> Option<Value> {
    let uri = item
        .get("uri")
        .or_else(|| item.get("targetUri"))?
        .as_str()?;
    let path = Url::parse(uri)
        .ok()?
        .to_file_path()
        .ok()?
        .canonicalize()
        .ok()?;
    let relative = path.strip_prefix(root).ok()?;
    let start = &item
        .get("range")
        .or_else(|| item.get("targetSelectionRange"))?["start"];
    Some(
        json!({"path":relative,"line":start["line"].as_u64()?.checked_add(1)?,"column":start["character"].as_u64()?.checked_add(1)?}),
    )
}

async fn send(writer: &mut (impl AsyncWrite + Unpin), message: Value) -> Result<()> {
    let body = serde_json::to_vec(&message)?;
    writer
        .write_all(format!("Content-Length: {}\r\n\r\n", body.len()).as_bytes())
        .await?;
    writer.write_all(&body).await?;
    writer.flush().await?;
    Ok(())
}

async fn receive(reader: &mut (impl AsyncRead + Unpin)) -> Result<Value> {
    let mut header = Vec::new();
    while !header.ends_with(b"\r\n\r\n") {
        if header.len() >= 4096 {
            return Err(Error::Tool("LSP header too long".into()));
        }
        header.push(reader.read_u8().await?);
    }
    let size = String::from_utf8_lossy(&header)
        .lines()
        .filter_map(|line| line.split_once(':'))
        .find(|(key, _)| key.eq_ignore_ascii_case("Content-Length"))
        .and_then(|(_, value)| value.trim().parse::<usize>().ok())
        .filter(|size| *size <= 2_097_152)
        .ok_or_else(|| Error::Tool("Invalid or oversized LSP frame".into()))?;
    let mut body = vec![0; size];
    reader.read_exact(&mut body).await?;
    Ok(serde_json::from_slice(&body)?)
}

async fn response(
    reader: &mut (impl AsyncRead + Unpin),
    writer: &mut (impl AsyncWrite + Unpin),
    id: u64,
    uri: &str,
) -> Result<Value> {
    for _ in 0..256 {
        let frame = receive(reader).await?;
        if let Some(method) = frame["method"].as_str() {
            if frame.get("id").is_some() {
                send(writer,json!({"jsonrpc":"2.0","id":frame["id"],"error":{"code":-32601,"message":"Unsupported client request"}})).await?;
            } else if id == 0
                && method == "textDocument/publishDiagnostics"
                && frame["params"]["uri"] == uri
                && frame["params"]["diagnostics"].is_array()
            {
                return Ok(frame["params"]["diagnostics"].clone());
            }
        } else if frame["id"] == id && id != 0 {
            return frame.get("result").cloned().ok_or_else(|| {
                Error::Tool(format!(
                    "LSP request failed: {}",
                    frame["error"]["message"]
                        .as_str()
                        .unwrap_or("missing result")
                        .chars()
                        .take(400)
                        .collect::<String>()
                ))
            });
        }
    }
    Err(Error::Tool("LSP response limit exceeded".into()))
}

async fn query(root: &Path, args: &Value) -> Result<Value> {
    let path = root
        .join(args["path"].as_str().unwrap_or_default())
        .canonicalize()?;
    if !path.starts_with(root) || !path.is_file() {
        return Err(Error::Validation("LSP requires a workspace file".into()));
    }
    let (name, language, flags) = match path
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or_default()
    {
        "rs" => ("rust-analyzer", "rust", vec![]),
        ext @ ("c" | "h" | "cpp" | "cc" | "cxx" | "hpp") => (
            "clangd",
            if ext == "c" { "c" } else { "cpp" },
            vec![
                "--background-index=false",
                "--clang-tidy=false",
                "--enable-config=false",
            ],
        ),
        "py" => ("pyright-langserver", "python", vec!["--stdio"]),
        ext @ ("ts" | "tsx" | "js" | "jsx") => (
            "typescript-language-server",
            match ext {
                "tsx" => "typescriptreact",
                "jsx" => "javascriptreact",
                "ts" => "typescript",
                _ => "javascript",
            },
            vec!["--stdio"],
        ),
        _ => {
            return Err(Error::Validation(
                "Unsupported LSP language; use grep or read_file(view=outline)".into(),
            ))
        }
    };
    let program = executable(name, root).ok_or_else(|| {
        Error::Tool(format!(
            "{name} unavailable; use grep or read_file(view=outline)"
        ))
    })?;
    let mut text = String::new();
    tokio::fs::File::open(&path)
        .await?
        .take(1_048_577)
        .read_to_string(&mut text)
        .await?;
    if text.len() > 1_048_576 {
        return Err(Error::Validation("LSP file exceeds 1 MiB".into()));
    }
    let uri = Url::from_file_path(&path)
        .map_err(|_| Error::Validation("Invalid LSP path".into()))?
        .to_string();
    let root_uri = Url::from_directory_path(root)
        .map_err(|_| Error::Validation("Invalid workspace".into()))?
        .to_string();
    let action = args["action"].as_str().unwrap_or_default();
    let mut params = json!({"textDocument":{"uri":uri}});
    if action != "diagnostics" {
        params["position"] = position(
            &text,
            args["line"].as_u64().unwrap_or_default() as usize,
            args["column"].as_u64().unwrap_or_default() as usize,
        )?;
    }
    if action == "references" {
        params["context"] = json!({"includeDeclaration":true});
    }
    let mut handle = prepare_sandboxed(
        &NativeSandboxProvider,
        SandboxRequest {
            agent_id: "lsp".into(),
            session_id: uuid::Uuid::new_v4().to_string(),
            policy: SandboxPolicy::ReadOnly,
            writable_roots: vec![],
            readonly_roots: vec![],
            program: program.to_string_lossy().into_owned(),
            args: flags.into_iter().map(str::to_owned).collect(),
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
    let result=tokio::time::timeout(Duration::from_secs(15),async {
        send(&mut writer,json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"processId":null,"rootUri":root_uri,"capabilities":{"general":{"positionEncodings":["utf-16"]}},"initializationOptions":{"cargo":{"buildScripts":{"enable":false}},"procMacro":{"enable":false},"checkOnSave":false}}})).await?;
        let init=response(&mut reader,&mut writer,1,&uri).await?;
        if action == "implementation" && !matches!(&init["capabilities"]["implementationProvider"], Value::Bool(true) | Value::Object(_)) {
            return Err(Error::Tool("Server does not advertise implementation lookup; use find_references(view=impact) or grep(view=symbols) and inspect candidates".into()));
        }
        if init["capabilities"]["positionEncoding"].as_str().is_some_and(|encoding|encoding!="utf-16"){return Err(Error::Tool("LSP requires UTF-16 positions".into()));}
        send(&mut writer,json!({"jsonrpc":"2.0","method":"initialized","params":{}})).await?;
        send(&mut writer,json!({"jsonrpc":"2.0","method":"textDocument/didOpen","params":{"textDocument":{"uri":uri,"version":1,"languageId":language,"text":text}}})).await?;
        if action=="diagnostics" {return response(&mut reader,&mut writer,0,&uri).await;}
        send(&mut writer,json!({"jsonrpc":"2.0","id":2,"method":format!("textDocument/{action}"),"params":params})).await?;
        response(&mut reader,&mut writer,2,&uri).await
    }).await;
    let _ = child.kill().await;
    let value = result
        .map_err(|_| Error::Tool(format!("{name} timed out; no semantic result available")))??;
    let mut output = json!({"server":name,"action":action,"path":path.strip_prefix(root).unwrap(),"position_encoding":"utf-16","one_based":true});
    match action {
        "hover" => {
            let contents = &value["contents"];
            let items = contents
                .as_array()
                .map(Vec::as_slice)
                .unwrap_or(std::slice::from_ref(contents));
            output["hover"] = json!(items
                .iter()
                .filter_map(|part| part.as_str().or_else(|| part["value"].as_str()))
                .take(16)
                .collect::<Vec<_>>()
                .join("\n")
                .chars()
                .take(4096)
                .collect::<String>());
        }
        "diagnostics" => {
            let items = value.as_array().unwrap();
            output["truncated"] = json!(items.len() > 32);
            output["diagnostics"]=json!(items.iter().take(32).filter_map(|item|{
                let start=&item["range"]["start"];
                Some(json!({"line":start["line"].as_u64()?.checked_add(1)?,"column":start["character"].as_u64()?.checked_add(1)?,"severity":item["severity"].as_u64(),"message":item["message"].as_str()?.chars().take(400).collect::<String>()}))
            }).collect::<Vec<_>>());
        }
        _ => {
            let items = value
                .as_array()
                .map(Vec::as_slice)
                .unwrap_or(std::slice::from_ref(&value));
            let mut locations = Vec::new();
            for item in items
                .iter()
                .take(64)
                .filter_map(|item| location(root, item))
            {
                if !locations.contains(&item) {
                    locations.push(item);
                }
            }
            if locations.is_empty() {
                output["hint"] = json!("No workspace locations returned. Try find_references(view=impact) or grep(view=symbols); verify candidates in source.");
            }
            output["truncated"] = json!(items.len() > 64);
            output["locations"] = Value::Array(locations);
        }
    }
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reliability_implementation_requires_valid_position_and_confirmation() {
        let mut args = json!({"path":"lib.rs","action":"implementation"});
        assert!(LspTool.validate(&args).is_err());
        args["line"] = json!(1);
        args["column"] = json!(8);
        LspTool.validate(&args).unwrap();
        assert!(LspTool.requires_confirmation(&args));
    }

    #[test]
    fn positions_are_one_based_utf16_and_reject_split_surrogates() {
        assert_eq!(
            position("中😀foo", 1, 4).unwrap(),
            json!({"line":0,"character":3})
        );
        assert!(position("中😀foo", 1, 3).is_err());
        assert!(position("a", 0, 1).is_err());
        assert!(position("a", 1, 3).is_err());
    }

    #[test]
    fn locations_are_scoped_to_workspace() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let file = root.join("a b.cpp");
        std::fs::write(&file, "int value;").unwrap();
        let mut item = json!({"uri":Url::from_file_path(file).unwrap().to_string(),"range":{"start":{"line":1,"character":3}}});
        assert_eq!(location(&root, &item).unwrap()["column"], 4);
        item["uri"] = json!("file:///etc/hosts");
        assert!(location(&root, &item).is_none());
    }

    #[tokio::test]
    async fn rejects_oversized_or_missing_frames() {
        for bytes in [
            "Content-Length: 999999999\r\n\r\n",
            "\r\n",
            "Content-Length: 40\r\n\r\n{}",
        ] {
            assert!(receive(&mut BufReader::new(bytes.as_bytes()))
                .await
                .is_err());
        }
    }

    #[tokio::test]
    async fn clangd_local_definition_when_available() {
        if std::env::var_os("BLOCKCELL_CODING_SMOKE").is_none() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        std::fs::write(
            root.join("demo.cpp"),
            "int value;\nint main(){return value;}\n",
        )
        .unwrap();
        let result = query(
            &root,
            &json!({"path":"demo.cpp","action":"definition","line":2,"column":20}),
        )
        .await
        .unwrap();
        assert_eq!(result["locations"][0]["line"], 1, "{result}");
    }
}
