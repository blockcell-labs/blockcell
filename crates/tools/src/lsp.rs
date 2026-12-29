mod pool;
mod session;

use crate::{Tool, ToolContext, ToolSchema};
use blockcell_core::{Error, Result};
use serde_json::{json, Value};
use std::{
    path::{Path, PathBuf},
    sync::LazyLock,
    time::Duration,
};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::time::{timeout_at, Instant};
use url::Url;

const QUERY_BUDGET: Duration = Duration::from_secs(15);
const QUEUE_LIMIT: Duration = Duration::from_secs(3);

#[derive(Default)]
pub(crate) struct LspTool {
    pool: pool::Pool,
}

#[async_trait::async_trait]
impl Tool for LspTool {
    fn schema(&self) -> ToolSchema {
        ToolSchema{name:"lsp".into(),description:"Query an installed language server in a read-only sandbox. Rust, C/C++, Python, JS/TS. Use 1-based UTF-16 positions on an identifier. Results may be incomplete while indexing. If semantic=false, candidates are file-local text matches only; verify with find_references or grep instead of retrying.".into(),parameters:json!({"type":"object","properties":{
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
        query(&self.pool, &ctx.workspace.canonicalize()?, &args).await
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

enum Expected<'request> {
    Reply(u64),
    Diagnostics { uri: &'request str, version: u64 },
}

async fn response(
    reader: &mut (impl AsyncRead + Unpin),
    writer: &mut (impl AsyncWrite + Unpin),
    expected: Expected<'_>,
) -> Result<Value> {
    for _ in 0..256 {
        let frame = receive(reader).await?;
        if let Some(method) = frame["method"].as_str() {
            if frame.get("id").is_some() {
                send(writer,json!({"jsonrpc":"2.0","id":frame["id"],"error":{"code":-32601,"message":"Unsupported client request"}})).await?;
            } else if let Expected::Diagnostics { uri, version } = expected {
                let params = &frame["params"];
                if method != "textDocument/publishDiagnostics"
                    || params["uri"] != uri
                    || !params["diagnostics"].is_array()
                {
                    continue;
                }
                if params["version"].is_null() && version > 1 {
                    return Ok(Value::Null);
                }
                if params["version"].is_null() || params["version"] == version {
                    return Ok(params["diagnostics"].clone());
                }
            }
        } else if matches!(expected, Expected::Reply(id) if frame["id"] == id) {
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

fn text_fallback(text: &str, args: &Value, path: &Path, reason: &str) -> Result<Value> {
    static IDENTIFIER: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"\b[\p{L}_]\w*\b").unwrap());
    let unavailable = || {
        Error::Tool(format!(
            "LSP {reason}; use find_references or grep instead of retrying"
        ))
    };
    if !matches!(
        args["action"].as_str(),
        Some("definition" | "implementation" | "references")
    ) {
        return Err(unavailable());
    }
    let row = args["line"].as_u64().unwrap_or_default() as usize;
    let column = args["column"].as_u64().unwrap_or_default() as usize;
    let line = text
        .lines()
        .nth(row.saturating_sub(1))
        .ok_or_else(unavailable)?;
    let mut offset = 1;
    let (byte, _) = line
        .char_indices()
        .find(|(_, ch)| {
            let found = offset == column;
            offset += ch.len_utf16();
            found
        })
        .ok_or_else(unavailable)?;
    let symbol = IDENTIFIER
        .find_iter(line)
        .find(|token| token.range().contains(&byte) && token.len() <= 128)
        .ok_or_else(unavailable)?
        .as_str();
    let mut candidates = Vec::new();
    'lines: for (index, line) in text.lines().enumerate() {
        for token in IDENTIFIER
            .find_iter(line)
            .filter(|token| token.as_str() == symbol)
        {
            candidates.push(
                json!({"line":index+1,"column":line[..token.start()].encode_utf16().count()+1}),
            );
            if candidates.len() > 20 {
                break 'lines;
            }
        }
    }
    let truncated = candidates.len() > 20;
    candidates.truncate(20);
    Ok(
        json!({"action":args["action"],"path":path,"semantic":false,"fallback":"file_text",
        "reason":reason,"symbol":symbol,"one_based":true,"position_encoding":"utf-16",
        "candidates":candidates,"truncated":truncated,
        "hint":"Text matches only, not resolved locations. Use find_references(view=impact) or grep for project-wide results."}),
    )
}

async fn query(pool: &pool::Pool, root: &Path, args: &Value) -> Result<Value> {
    let started = Instant::now();
    let deadline = started + QUERY_BUDGET;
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
    let slot = timeout_at(started + QUEUE_LIMIT, pool.checkout(root, &program))
        .await
        .ok()
        .transpose()?;
    if path.canonicalize()? != path || !path.is_file() {
        return Err(Error::Validation(
            "LSP workspace file changed while queued".into(),
        ));
    }
    let mut text = String::new();
    timeout_at(deadline, async {
        tokio::fs::File::open(&path)
            .await?
            .take(1_048_577)
            .read_to_string(&mut text)
            .await
    })
    .await
    .map_err(|_| Error::Tool("LSP workspace read timed out".into()))??;
    if text.len() > 1_048_576 {
        return Err(Error::Validation("LSP file exceeds 1 MiB".into()));
    }
    let uri = Url::from_file_path(&path)
        .map_err(|_| Error::Validation("Invalid LSP path".into()))?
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
    let relative = path.strip_prefix(root).unwrap();
    let fallback = |reason| text_fallback(&text, args, relative, reason);
    let Some(mut slot) = slot else {
        return fallback("server busy");
    };
    if slot.cooling_down() {
        return fallback("cooling down after repeated failures");
    }
    let mut cached = slot.server.take();
    let value = loop {
        let reused = cached.is_some();
        let result = timeout_at(deadline, async {
            let mut server = match cached.take() {
                Some(server) => server,
                None => session::Server::start(root, &program, &flags).await?,
            };
            let value = server
                .request(action, &uri, language, &text, &params)
                .await?;
            Ok((server, value))
        })
        .await;
        let Ok(result) = result else {
            slot.failed();
            drop(slot);
            return fallback("request timed out");
        };
        match result {
            Err(Error::Io(_)) if reused => continue,
            Err(error @ Error::Io(_)) => {
                slot.failed();
                return Err(error);
            }
            Ok((_, Value::Null)) if reused && action == "diagnostics" => continue,
            Ok((server, value)) => {
                slot.store(server);
                break value;
            }
            Err(error) => return Err(error),
        }
    };
    drop(slot);
    let mut output = json!({"server":name,"action":action,"path":relative,"position_encoding":"utf-16","one_based":true});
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
            let items = value
                .as_array()
                .ok_or_else(|| Error::Tool("Invalid LSP diagnostics".into()))?;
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
    use tokio::io::BufReader;

    #[test]
    fn reliability_implementation_requires_valid_position_and_confirmation() {
        let mut args = json!({"path":"lib.rs","action":"implementation"});
        let tool = LspTool::default();
        assert!(tool.validate(&args).is_err());
        args["line"] = json!(1);
        args["column"] = json!(8);
        tool.validate(&args).unwrap();
        assert!(tool.requires_confirmation(&args));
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
    async fn ignores_diagnostics_for_an_older_document_version() {
        let uri = "file:///workspace/main.cpp";
        let mut frames = Vec::new();
        for version in [0, 1] {
            send(
                &mut frames,
                json!({
                    "jsonrpc":"2.0", "method":"textDocument/publishDiagnostics",
                    "params":{"uri":uri,"version":version,"diagnostics":[{"message":version}]}
                }),
            )
            .await
            .unwrap();
        }
        let result = response(
            &mut frames.as_slice(),
            &mut tokio::io::sink(),
            Expected::Diagnostics { uri, version: 1 },
        )
        .await
        .unwrap();
        assert_eq!(result[0]["message"], 1);
    }

    #[tokio::test]
    async fn stale_replies_and_unversioned_pushes_cannot_complete_a_new_request() {
        let mut frames = Vec::new();
        for id in [2, 3] {
            send(&mut frames, json!({"id":id,"result":id}))
                .await
                .unwrap();
        }
        let result = response(
            &mut frames.as_slice(),
            &mut tokio::io::sink(),
            Expected::Reply(3),
        )
        .await
        .unwrap();
        assert_eq!(result, 3);
        let uri = "file:///workspace/main.cpp";
        frames.clear();
        send(
            &mut frames,
            json!({
                "method":"textDocument/publishDiagnostics", "params":{"uri":uri,"diagnostics":[]}
            }),
        )
        .await
        .unwrap();
        for version in [1, 2] {
            let result = response(
                &mut frames.as_slice(),
                &mut tokio::io::sink(),
                Expected::Diagnostics { uri, version },
            )
            .await
            .unwrap();
            assert_eq!(result.is_array(), version == 1);
        }
    }

    #[tokio::test]
    async fn busy_server_falls_back_to_scoped_text_without_claiming_semantic_results() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let Some(program) = executable("clangd", &root) else {
            return;
        };
        std::fs::write(
            root.join("demo.cpp"),
            "int value;\n/*😀*/ value = value2;\n",
        )
        .unwrap();
        let pool = pool::Pool::default();
        let _active = pool.checkout(&root, &program).await.unwrap();
        let args = json!({"path":"demo.cpp","action":"references","line":2,"column":10});
        let result = tokio::time::timeout(Duration::from_secs(5), query(&pool, &root, &args))
            .await
            .expect("a busy server must not consume the full execution budget")
            .unwrap();
        assert_eq!(result["semantic"], false);
        assert_eq!(result["symbol"], "value");
        assert!(result.get("locations").is_none());
        assert_eq!(
            result["candidates"],
            json!([{"line":1,"column":5},{"line":2,"column":8}])
        );
    }

    #[tokio::test]
    async fn cooldown_never_fabricates_diagnostics_or_bypasses_position_validation() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let Some(program) = executable("clangd", &root) else {
            return;
        };
        let pool = pool::Pool::default();
        let mut slot = pool.checkout(&root, &program).await.unwrap();
        slot.failed();
        slot.failed();
        drop(slot);
        std::fs::write(root.join("demo.cpp"), "int value;\n".repeat(30)).unwrap();
        let mut args = json!({"path":"demo.cpp","action":"diagnostics"});
        assert!(query(&pool, &root, &args)
            .await
            .unwrap_err()
            .to_string()
            .contains("cooling down"));
        args = json!({"path":"demo.cpp","action":"definition","line":1,"column":200});
        assert!(matches!(
            query(&pool, &root, &args).await,
            Err(Error::Validation(_))
        ));
        args["column"] = json!(5);
        let result = query(&pool, &root, &args).await.unwrap();
        assert_eq!(result["fallback"], "file_text");
        assert_eq!(result["truncated"], true);
        assert_eq!(result["candidates"].as_array().unwrap().len(), 20);
        assert!(pool
            .checkout(&root, &program)
            .await
            .unwrap()
            .server
            .is_none());
    }

    #[tokio::test]
    async fn pyright_loads_project_imports_and_refreshes_diagnostics_when_available() {
        if std::env::var_os("BLOCKCELL_CODING_SMOKE").is_none() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        if executable("pyright-langserver", &root).is_none() {
            return;
        }
        std::fs::create_dir(root.join("vendor")).unwrap();
        std::fs::write(root.join("vendor/local_widget.py"), "value = 1\n").unwrap();
        std::fs::write(
            root.join("pyrightconfig.json"),
            r#"{"extraPaths":["vendor"],"reportMissingImports":"error"}"#,
        )
        .unwrap();
        let pool = pool::Pool::default();
        let args = json!({"path":"demo.py","action":"diagnostics"});
        let source = root.join("demo.py");
        std::fs::write(&source, "from local_widget import value\nprint(value)\n").unwrap();
        let clean = query(&pool, &root, &args).await.unwrap();
        assert_eq!(clean["diagnostics"], json!([]), "{clean}");
        std::fs::write(
            &source,
            "from local_widget import value\nprint(missing_name)\n",
        )
        .unwrap();
        let broken = query(&pool, &root, &args).await.unwrap();
        assert!(
            broken["diagnostics"].to_string().contains("missing_name"),
            "{broken}"
        );
        std::fs::write(&source, "from local_widget import value\nprint(value)\n").unwrap();
        assert_eq!(query(&pool, &root, &args).await.unwrap(), clean);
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
        let args = json!({"path":"demo.cpp","action":"definition","line":2,"column":20});
        let start = std::time::Instant::now();
        let pool = pool::Pool::default();
        let result = query(&pool, &root, &args).await.unwrap();
        assert_eq!(result["locations"][0]["line"], 1, "{result}");
        let first = start.elapsed();
        let program = executable("clangd", &root).unwrap();
        let pid = pool
            .checkout(&root, &program)
            .await
            .unwrap()
            .server
            .as_ref()
            .unwrap()
            .child
            .id()
            .unwrap();
        let start = std::time::Instant::now();
        for _ in 0..5 {
            assert_eq!(query(&pool, &root, &args).await.unwrap(), result);
        }
        eprintln!(
            "clangd: first={first:?}, mean repeat={:?}",
            start.elapsed() / 5
        );
        std::fs::write(
            root.join("demo.cpp"),
            "\nint value;\nint main(){return value;}\n",
        )
        .unwrap();
        let mut moved = args;
        moved["line"] = json!(3);
        let updated = query(&pool, &root, &moved).await.unwrap();
        assert_eq!(updated["locations"][0]["line"], 2, "{updated}");
        std::fs::write(
            root.join("other.cpp"),
            "int other;\nint main(){return other;}\n",
        )
        .unwrap();
        let other = json!({"path":"other.cpp","action":"definition","line":2,"column":20});
        let (left, right) = tokio::join!(query(&pool, &root, &moved), query(&pool, &root, &other));
        assert_eq!(left.unwrap()["locations"][0]["path"], "demo.cpp");
        assert_eq!(right.unwrap()["locations"][0]["path"], "other.cpp");
        let mut slot = pool.checkout(&root, &program).await.unwrap();
        let child = &mut slot.server.as_mut().unwrap().child;
        assert_eq!(child.id(), Some(pid));
        child.kill().await.unwrap();
        drop(slot);
        assert_eq!(query(&pool, &root, &moved).await.unwrap(), updated);
        let mut slot = pool.checkout(&root, &program).await.unwrap();
        assert_ne!(slot.server.as_ref().unwrap().child.id(), Some(pid));
        slot.last_used -= Duration::from_secs(301);
        drop(slot);
        assert!(pool
            .checkout(&root, &program)
            .await
            .unwrap()
            .server
            .is_none());
    }

    #[tokio::test]
    async fn clangd_diagnostics_refresh_after_fix_when_available() {
        if std::env::var_os("BLOCKCELL_CODING_SMOKE").is_none() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let pool = pool::Pool::default();
        let args = json!({"path":"demo.cpp","action":"diagnostics"});
        std::fs::write(root.join("demo.cpp"), "int value = ;\n").unwrap();
        let broken = query(&pool, &root, &args).await.unwrap();
        assert!(
            !broken["diagnostics"].as_array().unwrap().is_empty(),
            "{broken}"
        );
        std::fs::write(root.join("demo.cpp"), "int value = 42;\n").unwrap();
        let fixed = query(&pool, &root, &args).await.unwrap();
        assert_eq!(fixed["diagnostics"], json!([]), "{fixed}");
    }
}
