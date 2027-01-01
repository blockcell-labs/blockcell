use async_trait::async_trait;
use blockcell_core::{Error, Result};
use serde_json::{json, Value};
use std::path::Path;
use std::sync::Arc;

use crate::fs_backend::{FilesystemBackend, FsEntryKind, LocalFilesystem};
use crate::{expand_path, Tool, ToolContext, ToolSchema};

/// 文件工具通过注入的 [`FilesystemBackend`] 访问文件，工具本身只负责路径解析与参数语义。
macro_rules! filesystem_tool {
    ($name:ident) => {
        pub struct $name {
            fs: Arc<dyn FilesystemBackend>,
        }

        impl $name {
            pub fn new(fs: Arc<dyn FilesystemBackend>) -> Self {
                Self { fs }
            }
        }

        impl Default for $name {
            fn default() -> Self {
                Self::new(Arc::new(LocalFilesystem))
            }
        }
    };
}

filesystem_tool!(ReadFileTool);
filesystem_tool!(WriteFileTool);
filesystem_tool!(EditFileTool);
filesystem_tool!(ListDirTool);

// ============ read_file ============

enum ReadTargets<'a> {
    Single(&'a str),
    Batch(Vec<&'a str>),
}

fn read_targets(params: &Value) -> Result<ReadTargets<'_>> {
    fn nonempty_path(value: &Value) -> Result<&str> {
        value
            .as_str()
            .filter(|path| !path.trim().is_empty())
            .ok_or_else(|| Error::Validation("Each file path must be a non-empty string".into()))
    }

    match (params.get("path"), params.get("paths")) {
        (Some(path), None) => Ok(ReadTargets::Single(nonempty_path(path)?)),
        (Some(path), Some(Value::Array(paths))) if paths.as_slice() == std::slice::from_ref(path) => {
            Ok(ReadTargets::Single(nonempty_path(path)?))
        }
        (None, Some(Value::Array(paths))) if (1..=10).contains(&paths.len()) => {
            let files = paths.iter().map(nonempty_path).collect::<Result<_>>()?;
            Ok(ReadTargets::Batch(files))
        }
        (None, Some(_)) => Err(Error::Validation(
            "paths must contain between 1 and 10 file paths".into(),
        )),
        _ => Err(Error::Validation(
            r#"Use one form only: {"path":"src/main.rs"} or {"paths":["src/main.rs","Cargo.toml"]}. Replace examples with actual file paths."#.into(),
        )),
    }
}

#[async_trait]
impl Tool for ReadFileTool {
    fn coding_exposure(&self) -> crate::base_packs::CodingExposure {
        crate::base_packs::CodingExposure::primary()
    }

    fn execution_environment(&self, _params: &Value) -> crate::ExecutionEnvironment {
        crate::ExecutionEnvironment::Local
    }

    fn idempotency(&self, _params: &Value) -> blockcell_core::Idempotency {
        blockcell_core::Idempotency::Safe
    }

    fn schema(&self) -> ToolSchema {
        ToolSchema {
            name: "read_file".to_string(),
            description: concat!(
                "Read an existing file via path or up to 10 via paths, not both; do not call this tool with `{}`. ",
                "Use exact workspace-relative names, including case and extension. If unsure or not found, locate with glob or list_dir instead of guessing or retrying the same path. ",
                "Read current text before editing; use 1-based offset and limit for large files. Data files (csv/tsv/jsonl/ndjson/log) default to a 20-line, 4000-character sample; set limit explicitly for more."
            ).to_string(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "path": {"type": "string", "minLength": 1, "description": "Single file. Omit paths."},
                    "view": {"type":"string","enum":["text","outline"],"description":"outline returns lexical declarations and line numbers only; read text before editing."},
                    "symbol": {"type":"string","description":"Optional substring filter for outline."},
                    "if_sha256": {
                        "description":"Full text only, when prior text is still visible. For path use one digest; for paths use an object mapping exact requested paths to digests. Omit unknown entries. Matches return unchanged instead of text.",
                        "oneOf":[
                            {"type":"string","pattern":"^[a-fA-F0-9]{64}$"},
                            {"type":"object","minProperties":1,"maxProperties":10,"additionalProperties":{"type":"string","pattern":"^[a-fA-F0-9]{64}$"}}
                        ]
                    },
                    "paths": {
                        "type": "array",
                        "description": "Batch of files. Omit path.",
                        "items": {"type": "string", "minLength": 1},
                        "minItems": 1,
                        "maxItems": 10
                    },
                    "offset": {
                        "type": "integer",
                        "minimum": 1
                    },
                    "limit": {
                        "type": "integer",
                        "minimum": 1,
                        "description": "Maximum lines to return. Set explicitly to override default data-file sampling."
                    }
                },
                "oneOf": [{"required": ["path"]}, {"required": ["paths"]}]
            }),
        }
    }

    fn prompt_rule(&self, ctx: &crate::PromptContext) -> Option<String> {
        if ctx.has_intent("Coding") {
            return Some("- **read_file**: Use `path` or `paths` (up to 10), not both. Use `offset` and `limit` to continue a partial read.".into());
        }
        Some("- **read_file**: Use `path` or `paths` (up to 10), not both. Data files default to a small sample; process the original file with a script, not the sample. Use explicit `offset`/`limit` only when more rows are necessary.".to_string())
    }

    fn validate(&self, params: &Value) -> Result<()> {
        let targets = read_targets(params)?;
        if params
            .get("view")
            .is_some_and(|view| view != "outline" && view != "text")
            || params
                .get("symbol")
                .is_some_and(|symbol| !symbol.is_string() || params["view"] != "outline")
        {
            return Err(Error::Validation(
                "Use view=outline with an optional symbol string or view=text".into(),
            ));
        }
        if params["view"] == "outline"
            && (params.get("offset").is_some() || params.get("limit").is_some())
        {
            return Err(Error::Validation(
                "Use offset/limit for text, not outline".into(),
            ));
        }
        if let Some(hash) = params.get("if_sha256") {
            let valid_digest = |digest: &Value| {
                digest.as_str().is_some_and(|value| {
                    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
                })
            };
            let valid = match targets {
                ReadTargets::Single(_) => params.get("paths").is_none() && valid_digest(hash),
                ReadTargets::Batch(paths) => hash.as_object().is_some_and(|entries| {
                    !entries.is_empty()
                        && entries.len() <= paths.len()
                        && entries.iter().all(|(path, digest)| {
                            paths.contains(&path.as_str()) && valid_digest(digest)
                        })
                }),
            };
            if !valid
                || params["view"] == "outline"
                || params.get("offset").is_some()
                || params.get("limit").is_some()
            {
                return Err(Error::Validation(
                    "if_sha256 requires full text and a 64-digit hex digest for path or a digest map keyed by requested paths".into(),
                ));
            }
        }
        if params
            .get("offset")
            .is_some_and(|value| value.as_u64().is_none_or(|offset| offset == 0))
        {
            return Err(Error::Validation(
                "offset must be a positive integer".to_string(),
            ));
        }
        if params
            .get("limit")
            .is_some_and(|value| value.as_u64().is_none_or(|limit| limit == 0))
        {
            return Err(Error::Validation(
                "limit must be a positive integer".to_string(),
            ));
        }
        Ok(())
    }

    async fn execute(&self, ctx: ToolContext, params: Value) -> Result<Value> {
        self.validate(&params)?;
        let read = |path| read_file_result(self.fs.as_ref(), &ctx.workspace, path, &params);
        match read_targets(&params)? {
            ReadTargets::Single(path) => read(path).await,
            ReadTargets::Batch(paths) => {
                let mut results = Vec::with_capacity(paths.len());
                for path in paths {
                    results.push(read(path).await?);
                }
                Ok(json!({"files": results}))
            }
        }
    }
}

async fn read_file_result(
    fs: &dyn FilesystemBackend,
    workspace: &Path,
    path_str: &str,
    params: &Value,
) -> Result<Value> {
    let offset = params.get("offset").and_then(Value::as_u64);
    let limit = params.get("limit").and_then(Value::as_u64);
    let path = expand_path(path_str, workspace);
    match fs.kind(&path).await? {
        None => {
            return Err(Error::NotFound(format!(
                "File not found: {}",
                path.display()
            )))
        }
        Some(FsEntryKind::File) => {}
        Some(_) => return Err(Error::Tool(format!("Not a file: {}", path.display()))),
    }

    if !crate::office::is_office_file(&path) {
        const MAX_READ_BYTES: u64 = 32 * 1024 * 1024;
        if let Some(size) = fs.size(&path).await? {
            if size > MAX_READ_BYTES {
                return Err(Error::Validation(format!(
                    "File is too large to read as text ({} bytes, limit {}). \
                     Use grep/code_search or read a slice with another tool.",
                    size, MAX_READ_BYTES
                )));
            }
        }
    }

    let content = fs.read_document(&path).await?;
    if params["view"] == "outline" {
        return Ok(crate::outline::outline(
            &path,
            &content,
            params["symbol"].as_str(),
        ));
    }
    let format = crate::office::is_office_file(&path).then(|| {
        path.extension()
            .and_then(|extension| extension.to_str())
            .unwrap_or("unknown")
    });
    let mut result = read_result(&path, content, offset, limit, format);
    if offset.is_none() && limit.is_none() && format.is_none() && result["truncated"] != true {
        use sha2::{Digest, Sha256};
        let digest = hex::encode(Sha256::digest(
            result["content"].as_str().unwrap_or_default().as_bytes(),
        ));
        let hashes = &params["if_sha256"];
        let expected = hashes.as_str().or_else(|| hashes.get(path_str)?.as_str());
        if expected.is_some_and(|hash| hash.eq_ignore_ascii_case(&digest)) {
            return Ok(json!({"path":path,"sha256":digest,"unchanged":true}));
        }
        result["sha256"] = json!(digest);
    }
    Ok(result)
}

fn read_result(
    path: &std::path::Path,
    content: String,
    offset: Option<u64>,
    limit: Option<u64>,
    format: Option<&str>,
) -> Value {
    // Record-oriented data is normally processed by a script, not copied into
    // every subsequent model request. Explicit limits retain deliberate reads.
    let sample_data = limit.is_none()
        && path
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| {
                matches!(
                    ext.to_ascii_lowercase().as_str(),
                    "csv" | "tsv" | "jsonl" | "ndjson" | "log"
                )
            });
    let lines: Vec<&str> = content.lines().collect();
    let total_lines = lines.len();
    let start_index = offset.unwrap_or(1).saturating_sub(1) as usize;
    let start_index = start_index.min(total_lines);
    let effective_limit = limit.or(sample_data.then_some(20));
    let mut end_index = effective_limit
        .map(|limit| start_index.saturating_add(limit as usize).min(total_lines))
        .unwrap_or(total_lines);
    let mut selected_content = if offset.is_none() && limit.is_none() && end_index == total_lines {
        content.clone()
    } else {
        lines[start_index..end_index].join("\n")
    };
    let char_truncated = sample_data && selected_content.chars().count() > 4000;
    if char_truncated {
        selected_content = crate::safe_truncate(&selected_content, 4000).to_string();
        end_index = start_index + selected_content.lines().count();
    }
    let mut result = json!({
        "path": path.display().to_string(),
        "content": selected_content,
        "start_line": if start_index < total_lines { start_index + 1 } else { 0 },
        "end_line": end_index,
        "total_lines": total_lines,
    });
    if let Some(format) = format {
        result["format"] = json!(format);
    }
    if sample_data {
        let truncated = end_index < total_lines || char_truncated;
        result["truncated"] = json!(truncated);
        if truncated {
            // Do not skip a partially returned record. An explicit limit can
            // retrieve that whole line, even when it exceeds the sample cap.
            let next_offset = if char_truncated && !selected_content.ends_with('\n') {
                end_index
            } else {
                end_index + 1
            };
            result["next_offset"] = json!(next_offset);
            result["hint"] = json!("Sample only. Process the original file with one script and validate the output there. Do not infer totals from this sample or page through all rows unnecessarily. For a required full row/range, set offset and limit explicitly; next_offset may repeat a partially returned line.");
        }
    }
    result
}

async fn write_file_result(
    fs: &dyn FilesystemBackend,
    workspace: &Path,
    path_str: &str,
    content: &str,
) -> Result<Value> {
    let path = expand_path(path_str, workspace);
    let _write_guard = fs.lock_for_write(&path).await?;
    let status = match fs.kind(&path).await {
        Ok(None) => "created",
        Ok(Some(FsEntryKind::File)) => "updated",
        _ => "written",
    };
    blockcell_tool_api::write_observer::validate(&path, content)?;
    let pending = blockcell_tool_api::write_observer::begin(&[(&path, Some(content))]).await?;
    fs.write(&path, content).await?;
    blockcell_tool_api::write_observer::finish(pending)?;
    Ok(json!({
        "status": status,
        "path": path.display().to_string(),
        "bytes_written": content.len()
    }))
}

// ============ write_file ============

#[async_trait]
impl Tool for WriteFileTool {
    fn coding_exposure(&self) -> crate::base_packs::CodingExposure {
        crate::base_packs::CodingExposure::primary()
    }

    fn accepts_execution_annotations(&self) -> bool {
        true
    }

    fn execution_environment(&self, _params: &Value) -> crate::ExecutionEnvironment {
        crate::ExecutionEnvironment::WorkspaceWrite
    }

    fn idempotency(&self, _params: &Value) -> blockcell_core::Idempotency {
        blockcell_core::Idempotency::Required
    }

    fn schema(&self) -> ToolSchema {
        ToolSchema {
            name: "write_file".to_string(),
            description: "Write one file or up to 10 related text files (1 MiB each); never mix. For independent documents, deliver the first alone before generating more. Emit path before content.".to_string(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "path": {"type": "string", "minLength": 1},
                    "content": {"type": "string"},
                    "files": {
                        "type": "array",
                        "minItems": 1,
                        "maxItems": 10,
                        "items": {
                            "type": "object",
                            "properties": {
                                "path": {"type": "string", "minLength": 1},
                                "content": {"type": "string"}
                            },
                            "required": ["path", "content"]
                        }
                    }
                },
                "oneOf": [
                    {"required": ["path", "content"]},
                    {"required": ["files"]}
                ]
            }),
        }
    }

    fn prompt_rule(&self, ctx: &crate::PromptContext) -> Option<String> {
        if ctx.has_intent("Coding") {
            return Some("- **write_file**: Use `path` and `content` or up to 10 `files`. On FS_NOT_OBSERVED, read the current file before retrying. Never replace a file from a partial preview.".into());
        }
        Some("- **write_file**: Use `path`+`content` or up to 10 `files`; batch small related project files. For independent documents write the first alone in a separate step, then 2–3 short documents or one long report per step. Emit relative path before content. Never call with `{}`. Example: `{\"path\":\"out.txt\",\"content\":\"text\"}`. To change an existing file, use `read_file` first so its current version is recorded. If a write returns FS_NOT_OBSERVED, follow its read_file instruction before retrying; the diagnostic preview alone does not record an observation. Never replace a whole file based on a truncated preview.".to_string())
    }

    fn validate(&self, params: &Value) -> Result<()> {
        if let Some(files) = params.get("files") {
            if params.get("path").is_some() || params.get("content").is_some() {
                return Err(Error::Validation(
                    "files is mutually exclusive with path and content".to_string(),
                ));
            }
            let files = files
                .as_array()
                .filter(|files| !files.is_empty() && files.len() <= 10)
                .ok_or_else(|| {
                    Error::Validation("files must contain between 1 and 10 objects".to_string())
                })?;
            if files.iter().any(|file| {
                file.get("path")
                    .and_then(Value::as_str)
                    .is_none_or(|path| path.trim().is_empty())
                    || file.get("content").and_then(Value::as_str).is_none()
            }) {
                return Err(Error::Validation(
                    "each files entry requires string path and content".to_string(),
                ));
            }
            return Ok(());
        }
        if params
            .get("path")
            .and_then(|value| value.as_str())
            .is_none_or(|path| path.trim().is_empty())
        {
            return Err(Error::Validation(
                "Missing required parameter: path".to_string(),
            ));
        }
        if params
            .get("content")
            .and_then(|value| value.as_str())
            .is_none()
        {
            return Err(Error::Validation(
                "Missing required parameter: content".to_string(),
            ));
        }
        Ok(())
    }

    async fn execute(&self, ctx: ToolContext, params: Value) -> Result<Value> {
        self.validate(&params)?;
        if let Some(files) = params.get("files").and_then(Value::as_array) {
            if let Some(result) = self.fs.write_batch(&ctx.workspace, files).await? {
                return Ok(result);
            }
            let mut results = Vec::with_capacity(files.len());
            for file in files {
                let path = file["path"].as_str().unwrap();
                let content = file["content"].as_str().unwrap();
                match write_file_result(self.fs.as_ref(), &ctx.workspace, path, content).await {
                    Ok(result) => results.push(json!({"ok": true, "result": result})),
                    Err(error) => results.push(json!({
                        "ok": false,
                        "path": path,
                        "error": error.to_string()
                    })),
                }
            }
            return Ok(json!({"files": results}));
        }
        let path_str = params["path"].as_str().unwrap();
        let content = params["content"].as_str().unwrap();
        write_file_result(self.fs.as_ref(), &ctx.workspace, path_str, content).await
    }
}

// ============ edit_file ============

pub(crate) fn edit_item_schema() -> Value {
    json!({
        "type": "object",
        "description": "Exact JSON keys, no padding. Put indentation and code inside the string values: {\"old_text\":\"before\",\"new_text\":\"after\"}. Use an empty new_text only for deletion.",
        "properties": {
            "old_text": {"type": "string", "minLength": 1},
            "new_text": {"type": "string"},
            "replace_all": {"type": "boolean"}
        },
        "required": ["old_text", "new_text"],
        "additionalProperties": false
    })
}

#[async_trait]
impl Tool for EditFileTool {
    fn coding_exposure(&self) -> crate::base_packs::CodingExposure {
        crate::base_packs::CodingExposure::primary()
    }

    fn accepts_execution_annotations(&self) -> bool {
        true
    }

    fn execution_environment(&self, _params: &Value) -> crate::ExecutionEnvironment {
        crate::ExecutionEnvironment::WorkspaceWrite
    }

    fn idempotency(&self, _params: &Value) -> blockcell_core::Idempotency {
        blockcell_core::Idempotency::Required
    }

    fn schema(&self) -> ToolSchema {
        ToolSchema {
            name: "edit_file".to_string(),
            description: concat!(
                "Edit one existing file. Supply path and either old_text + new_text or an ordered edits array, never both; do not call this tool with `{}`. ",
                "Copy exact text from the latest read_file. Include enough adjacent lines for a unique match and retain that context in new_text. ",
                "Each edit sees earlier replacements. Use replace_all=true on an edit only when every match should change; new_text=\"\" deletes. ",
                "On stale or missing text, reread the affected region and rebuild the failed batch."
            ).to_string(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "path": {"type": "string", "minLength": 1},
                    "old_text": {"type": "string", "minLength": 1},
                    "new_text": {"type": "string"},
                    "replace_all": {"type": "boolean"},
                    "edits": {
                        "type": "array",
                        "minItems": 1,
                        "items": edit_item_schema()
                    }
                },
                "required": ["path"],
                "oneOf": [{"required":["old_text","new_text"]},{"required":["edits"]}]
            }),
        }
    }

    fn prompt_rule(&self, _ctx: &crate::PromptContext) -> Option<String> {
        Some(
            "- **edit_file**: Read first; `old_text` must match exactly. Edits are atomic."
                .to_string(),
        )
    }

    fn validate(&self, params: &Value) -> Result<()> {
        if params
            .get("path")
            .and_then(Value::as_str)
            .is_none_or(|path| path.trim().is_empty())
        {
            return Err(Error::Validation(
                "Missing required parameter: path".to_string(),
            ));
        }
        let edits = parse_edits(params)?;
        if edits.is_empty() {
            return Err(Error::Validation("edits must not be empty".to_string()));
        }
        Ok(())
    }

    async fn execute(&self, ctx: ToolContext, params: Value) -> Result<Value> {
        let path_str = params["path"].as_str().unwrap();
        let edits = parse_edits(&params)?;
        let path = expand_path(path_str, &ctx.workspace);
        let _write_guard = self.fs.lock_for_write(&path).await?;

        if self.fs.kind(&path).await?.is_none() {
            return Err(Error::NotFound(format!(
                "File not found: {}",
                path.display()
            )));
        }

        let original = self.fs.read_to_string(&path).await?;
        let new_content = replace_edits(&path, original, &edits)?;
        blockcell_tool_api::write_observer::validate(&path, &new_content)?;
        let pending = blockcell_tool_api::write_observer::begin(&[(&path, Some(&new_content))]).await?;
        self.fs.write(&path, &new_content).await?;
        blockcell_tool_api::write_observer::finish(pending)?;
        Ok(json!({"path":path,"status":"edited","edits_applied":edits.len()}))
    }
}

pub(crate) fn replace_edits(
    path: &Path,
    mut new_content: String,
    edits: &[Edit<'_>],
) -> Result<String> {
    for (index, edit) in edits.iter().enumerate() {
        let count = new_content.matches(edit.old_text).count();
        if count == 0 {
            let closest = crate::fuzzy_match::closest_line_context(&new_content, edit.old_text, 5)
                .unwrap_or_else(|| "<empty file>".to_string());
            return Err(Error::Tool(format!(
                    "FS_EDIT_PRECONDITION: edit {} failed: old_text not found in {}. No changes applied. Re-read and correct the batch.\nclosest matching context (±5 lines):\n{}",
                    index + 1,
                    path.display(),
                    closest
                )));
        }
        if count > 1 && !edit.replace_all {
            let locations = new_content
                .match_indices(edit.old_text)
                .take(4)
                .map(|(offset, _)| {
                    let before = &new_content[..offset];
                    let line = before.matches('\n').count() + 1;
                    let column = before.rsplit('\n').next().unwrap_or_default().chars().count() + 1;
                    format!("{line}:{column}")
                })
                .collect::<Vec<_>>()
                .join(", ");
            return Err(Error::Tool(format!(
                "FS_EDIT_PRECONDITION: edit {} failed: old_text appears {count} times in {} (line:column before this edit: {locations}). No changes applied. Resubmit with unique surrounding text in both old_text and new_text, or set replace_all=true on this edit only if every match should change.",
                index + 1, path.display()
            )));
        }
        let growth = edit.new_text.len().saturating_sub(edit.old_text.len());
        if count > 1 && growth.saturating_mul(count) > 32 * 1024 * 1024 {
            return Err(Error::Validation("replace_all would add over 32 MiB".into()));
        }
        new_content = new_content.replacen(edit.old_text, edit.new_text, count);
    }
    Ok(new_content)
}

pub(crate) struct Edit<'a> {
    old_text: &'a str,
    new_text: &'a str,
    replace_all: bool,
}

pub(crate) fn parse_edits(params: &Value) -> Result<Vec<Edit<'_>>> {
    if let Some(edits) = params.get("edits") {
        if params.as_object().is_some_and(|fields| fields.keys().any(|key| {
            matches!(key.trim(), "old_text" | "new_text" | "old_string" | "new_string" | "replace_all")
        }))
        {
            return Err(Error::Validation(
                "FS_EDIT_PRECONDITION: No changes applied. Use edits OR old_text + new_text, never both. Put replace_all on the individual edit.".into(),
            ));
        }
        let edits = edits
            .as_array()
            .filter(|edits| !edits.is_empty())
            .ok_or_else(|| Error::Validation("edits must be a non-empty array".to_string()))?;
        return edits
            .iter()
            .enumerate()
            .map(|(index, edit)| parse_edit(edit, Some(index + 1)))
            .collect();
    }
    parse_edit(params, None).map(|edit| vec![edit])
}

fn edit_text<'a>(params: &'a Value, key: &str, alias: &str) -> Result<Option<&'a str>> {
    let mut found = None;
    for (name, value) in params.as_object().into_iter().flatten() {
        let name = name.trim();
        if name != key && name != alias {
            continue;
        }
        if found.is_some_and(|previous| previous != value) {
            return Err(Error::Validation(format!("Conflicting {key} and {alias}")));
        }
        found = Some(value);
    }
    Ok(found.and_then(Value::as_str))
}

fn parse_edit(params: &Value, index: Option<usize>) -> Result<Edit<'_>> {
    let label = index
        .map(|index| format!("edit {index}"))
        .unwrap_or_else(|| "edit".to_string());
    let old_text = edit_text(params, "old_text", "old_string")?
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            Error::Validation(format!("{label} requires non-empty old_text or old_string"))
        })?;
    let new_text = edit_text(params, "new_text", "new_string")?
        .ok_or_else(|| Error::Validation(format!(
            "FS_EDIT_PRECONDITION: {label} requires new_text or new_string. No changes applied. Resubmit with replacement text as a string value, not a JSON key: {{\"old_text\":\"before\",\"new_text\":\"after\"}}. Use new_text=\"\" only for deletion."
        )))?;
    let replace_all = match params.get("replace_all") {
        None => false,
        Some(Value::Bool(value)) => *value,
        _ => return Err(Error::Validation(format!(
            "FS_EDIT_PRECONDITION: {label} replace_all must be a boolean. No changes applied."
        ))),
    };
    Ok(Edit { old_text, new_text, replace_all })
}

#[async_trait]
impl Tool for ListDirTool {
    fn coding_exposure(&self) -> crate::base_packs::CodingExposure {
        crate::base_packs::CodingExposure::full()
    }

    fn execution_environment(&self, _params: &Value) -> crate::ExecutionEnvironment {
        crate::ExecutionEnvironment::Local
    }

    fn idempotency(&self, _params: &Value) -> blockcell_core::Idempotency {
        blockcell_core::Idempotency::Safe
    }

    fn schema(&self) -> ToolSchema {
        ToolSchema {
            name: "list_dir".to_string(),
            description: "List contents of a directory. REQUIRED: always provide string parameter `path`; do not call this tool with `{}` and do not assume an implicit current directory. Use `{\"path\":\".\"}` for the current workspace directory, or pass an absolute / `~/...` / workspace-relative directory path explicitly.".to_string(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "path": {
                        "type": "string",
                        "description": "Required. Absolute path, ~/path, or workspace-relative path to the directory to list. No default value."
                    }
                },
                "required": ["path"]
            }),
        }
    }

    fn prompt_rule(&self, _ctx: &crate::PromptContext) -> Option<String> {
        Some("- **list_dir**: Always pass `path` explicitly. Never call `list_dir` with `{}`. For the current workspace directory, use exactly `{\"path\":\".\"}`.".to_string())
    }

    fn validate(&self, params: &Value) -> Result<()> {
        if params.get("path").and_then(|v| v.as_str()).is_none() {
            return Err(Error::Validation(
                "Missing required parameter: path".to_string(),
            ));
        }
        Ok(())
    }

    async fn execute(&self, ctx: ToolContext, params: Value) -> Result<Value> {
        let path_str = params["path"].as_str().unwrap();
        let path = expand_path(path_str, &ctx.workspace);

        match self.fs.kind(&path).await? {
            None => {
                return Err(Error::NotFound(format!(
                    "Directory not found: {}",
                    path.display()
                )));
            }
            Some(FsEntryKind::Directory) => {}
            Some(_) => {
                return Err(Error::Tool(format!("Not a directory: {}", path.display())));
            }
        }

        let entries: Vec<Value> = self
            .fs
            .list_dir(&path)
            .await?
            .into_iter()
            .filter(|entry| {
                entry.kind.as_str() != "directory"
                    || !matches!(
                        entry.name.as_str(),
                        ".git" | "__pycache__" | "node_modules" | "target" | ".blockcell"
                    )
            })
            .map(|entry| {
                json!({
                    "name": entry.name,
                    "type": entry.kind.as_str()
                })
            })
            .collect();

        Ok(json!({
            "path": path.display().to_string(),
            "entries": entries
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn efficiency_regression_default_data_reads_sample_but_explicit_ranges_recover_rows() {
        let path = std::path::Path::new("events.jsonl");
        let content = (1..=100)
            .map(|n| format!("{{\"id\":{n},\"name\":\"用户\"}}\n"))
            .collect::<String>();
        let sampled = read_result(path, content.clone(), None, None, None);
        assert_eq!(sampled["content"].as_str().unwrap().lines().count(), 20);
        assert_eq!(sampled["start_line"], 1);
        assert_eq!(sampled["end_line"], 20);
        assert_eq!(sampled["total_lines"], 100);
        assert_eq!(sampled["truncated"], true);
        assert_eq!(sampled["next_offset"], 21);
        assert!(sampled["hint"].as_str().unwrap().contains("original file"));
        let remaining = read_result(path, content.clone(), Some(21), Some(80), None);
        let recovered = format!(
            "{}\n{}",
            sampled["content"].as_str().unwrap(),
            remaining["content"].as_str().unwrap()
        );
        assert_eq!(recovered, content.trim_end());
        let full = read_result(path, content.clone(), None, Some(100), None);
        assert_eq!(full["content"], content.trim_end());
        let offset_only = read_result(path, content, Some(21), None, None);
        assert_eq!(offset_only["end_line"], 40);
    }

    #[test]
    fn efficiency_regression_unicode_record_is_bounded_without_skipping_partial_line() {
        let content = format!("{{\"message\":\"{}\"}}\n", "数".repeat(6000));
        let sampled = read_result(
            std::path::Path::new("records.ndjson"),
            content.clone(),
            None,
            None,
            None,
        );
        assert!(sampled["content"].as_str().unwrap().chars().count() <= 4000);
        assert_eq!(sampled["truncated"], true);
        assert_eq!(sampled["end_line"], 1);
        assert_eq!(
            sampled["next_offset"], 1,
            "retry the partial line with an explicit limit"
        );
        let full = read_result(
            std::path::Path::new("records.ndjson"),
            content.clone(),
            Some(1),
            Some(1),
            None,
        );
        assert_eq!(full["content"], content.trim_end());
        let source = read_result(
            std::path::Path::new("src.rs"),
            content.clone(),
            None,
            None,
            None,
        );
        assert_eq!(source["content"], content);
        let small = read_result(
            std::path::Path::new("small.csv"),
            "id,value\n1,2\n".into(),
            None,
            None,
            None,
        );
        assert_eq!(small["content"], "id,value\n1,2\n");
    }
    use crate::PromptContext;
    use serde_json::json;
    use std::path::PathBuf;
    use tempfile::tempdir;

    fn tool_context(workspace: &std::path::Path) -> ToolContext {
        ToolContext {
            workspace: workspace.to_path_buf(),
            sandbox_writable_roots: None,
            base: workspace.to_path_buf(),
            builtin_skills_dir: None,
            active_skill_dir: None,
            session_key: "test-session".to_string(),
            channel: "cli".to_string(),
            account_id: None,
            sender_id: None,
            sender_role: None,
            chat_id: "test-chat".to_string(),
            config: blockcell_core::Config::default(),
            permissions: crate::PermissionSet::new(),
            task_manager: None,
            memory_store: None,
            memory_file_store: None,
            ghost_memory_lifecycle: None,
            skill_file_store: None,
            session_search: None,
            outbound_tx: None,
            capability_registry: None,
            core_evolution: None,
            event_emitter: None,
            channel_contacts_file: None,
            channel_contacts: None,
            response_cache: None,
            tool_results: None,
            runtime_handle: None,
            agent_identity: None,
            skill_mutex: None,
            agent_type_registry: None,
            evolution_workflow_store: None,
        }
    }

    #[tokio::test]
    async fn read_file_supports_one_based_offset_and_limit() {
        let dir = tempdir().unwrap();
        std::fs::write(dir.path().join("sample.txt"), "one\ntwo\nthree\nfour\n").unwrap();

        let result = ReadFileTool::default()
            .execute(
                tool_context(dir.path()),
                json!({"path": "sample.txt", "offset": 2, "limit": 2}),
            )
            .await
            .unwrap();

        assert_eq!(result["content"], "two\nthree");
        assert_eq!(result["start_line"], 2);
        assert_eq!(result["end_line"], 3);
        assert_eq!(result["total_lines"], 4);
    }

    #[tokio::test]
    async fn read_file_accepts_redundant_single_target_and_keeps_range() {
        let dir = tempdir().unwrap();
        std::fs::write(dir.path().join("build.sh"), "first\nsecond\nthird").unwrap();
        let tool = ReadFileTool::default();
        let params = json!({"path":"build.sh", "paths":["build.sh"], "offset":2, "limit":1});
        tool.validate(&params).unwrap();
        let result = tool
            .execute(tool_context(dir.path()), params)
            .await
            .unwrap();
        assert_eq!(result["content"], "second");
        assert!(result.get("files").is_none());
    }

    #[tokio::test]
    async fn read_file_rejects_missing_or_ambiguous_targets_before_io() {
        let dir = tempdir().unwrap();
        let tool = ReadFileTool::default();
        let error = tool.validate(&json!({})).unwrap_err().to_string();
        assert!(error.contains(r#"{"path":"src/main.rs"}"#));
        for params in [
            json!({}),
            json!({"path":"  "}),
            json!({"paths":[""]}),
            json!({"path":"a", "paths":["a","b"]}),
            json!({"path":"a", "paths":"a"}),
        ] {
            assert!(tool.validate(&params).is_err());
            assert!(matches!(
                tool.execute(tool_context(dir.path()), params).await,
                Err(Error::Validation(_))
            ));
        }
    }

    #[tokio::test]
    async fn conditional_read_returns_changed_text_and_outline_is_not_content() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("lib.rs");
        std::fs::write(&path, "fn start() {}").unwrap();
        let tool = ReadFileTool::default();
        let read = |args| tool.execute(tool_context(dir.path()), args);
        let first = read(json!({"path":"lib.rs"})).await.unwrap();
        let args = json!({"path":"lib.rs","if_sha256":first["sha256"]});
        let unchanged = read(args.clone()).await.unwrap();
        assert_eq!(unchanged["unchanged"], true);
        assert!(unchanged.get("content").is_none());
        std::fs::write(&path, "fn changed() {}").unwrap();
        assert_eq!(read(args).await.unwrap()["content"], "fn changed() {}");
        let outline = read(json!({"path":"lib.rs","view":"outline"}))
            .await
            .unwrap();
        assert_eq!(outline["symbols"][0]["name"], "changed");
        assert!(outline.get("content").is_none());
    }

    #[tokio::test]
    async fn incremental_batch_matches_by_path_and_keeps_changed_content() {
        let dir = tempdir().unwrap();
        let tool = ReadFileTool::default();
        let read = |args| tool.execute(tool_context(dir.path()), args);
        std::fs::write(dir.path().join("a"), "first").unwrap();
        std::fs::write(dir.path().join("b"), "second").unwrap();
        std::fs::write(dir.path().join("c"), "last").unwrap();
        let initial = read(json!({"paths":["a","b"]})).await.unwrap();
        let hashes = json!({"a":initial["files"][0]["sha256"],"b":initial["files"][1]["sha256"]});
        std::fs::write(dir.path().join("b"), "edited").unwrap();
        let result = read(json!({"paths":["b","a","c"],"if_sha256":hashes}))
            .await
            .unwrap();
        assert_eq!(result["files"][0]["content"], "edited");
        assert_eq!(result["files"][1]["unchanged"], true);
        assert!(result["files"][1].get("content").is_none());
        assert_eq!(result["files"][2]["content"], "last");
        for invalid in [
            json!({"paths":["a"],"if_sha256":hashes}),
            json!({"paths":["a"],"if_sha256":{"a":"invalid"}}),
            json!({"paths":["a","b"],"if_sha256":hashes,"offset":1}),
            json!({"paths":["a","b"],"if_sha256":hashes,"view":"outline"}),
            json!({"path":"a","if_sha256":hashes}),
        ] {
            assert!(tool.validate(&invalid).is_err());
        }
    }

    #[tokio::test]
    async fn read_file_batches_multiple_paths() {
        let dir = tempdir().unwrap();
        std::fs::write(dir.path().join("one.txt"), "first").unwrap();
        std::fs::write(dir.path().join("two.txt"), "second").unwrap();

        let result = ReadFileTool::default()
            .execute(
                tool_context(dir.path()),
                json!({"paths": ["one.txt", "two.txt"]}),
            )
            .await
            .unwrap();

        assert_eq!(result["files"].as_array().unwrap().len(), 2);
        assert_eq!(result["files"][0]["content"], "first");
        assert_eq!(result["files"][1]["content"], "second");
    }

    #[tokio::test]
    async fn review_tracks_write_edit_and_patch_after_install() {
        use blockcell_tool_api::write_observer;
        let temp = tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let receipts = Arc::new(std::sync::Mutex::new(Vec::new()));
        let output = receipts.clone();
        let tracker: write_observer::Tracker = Arc::new(move |files| {
            let output = output.clone();
            let path = files[0].0.to_owned();
            let next = files[0].1.unwrap().to_owned();
            let old = std::fs::read_to_string(&path).unwrap_or_default();
            Ok(Box::new(move || {
                assert_eq!(std::fs::read_to_string(&path).unwrap(), next);
                output.lock().unwrap().push(old);
                Ok(())
            }))
        });
        write_observer::tracked(tracker, async {
            write_file_result(&LocalFilesystem, &root, "a", "one").await.unwrap();
            EditFileTool::default().execute(tool_context(&root), json!({"path":"a","old_text":"one","new_text":"two"})).await.unwrap();
            crate::patch::ApplyPatch.execute(tool_context(&root), json!({"files":[{"path":"a","edits":[{"old_text":"two","new_text":"three"}]}]})).await.unwrap();
        }).await;
        assert_eq!(*receipts.lock().unwrap(), ["", "one", "two"]);
    }

    #[tokio::test]
    async fn write_receipt_distinguishes_creation_from_overwrite() {
        let dir = tempdir().unwrap();
        for expected in ["created", "updated"] {
            let result = write_file_result(&LocalFilesystem, dir.path(), "sample.txt", expected)
                .await
                .unwrap();
            assert_eq!(result["status"], expected);
        }
    }

    #[tokio::test]
    async fn edit_file_accepts_old_string_and_new_string_aliases() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("sample.txt");
        std::fs::write(&path, "before\n").unwrap();

        EditFileTool::default()
            .execute(
                tool_context(dir.path()),
                json!({"path": "sample.txt", "old_string": "before", "new_string": "after"}),
            )
            .await
            .unwrap();

        assert_eq!(std::fs::read_to_string(path).unwrap(), "after\n");
    }

    #[tokio::test]
    async fn edit_file_applies_multiple_edits_atomically() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("sample.txt");
        std::fs::write(&path, "alpha\nbeta\ngamma\n").unwrap();

        let result = EditFileTool::default()
            .execute(
                tool_context(dir.path()),
                json!({
                    "path": "sample.txt",
                    "edits": [
                        {"old_text": "alpha", "new_text": "one"},
                        {"old_string": "gamma", "new_string": "three"}
                    ]
                }),
            )
            .await
            .unwrap();

        assert_eq!(result["edits_applied"], 2);
        assert_eq!(std::fs::read_to_string(path).unwrap(), "one\nbeta\nthree\n");
    }

    #[tokio::test]
    async fn edit_file_reports_failed_edit_and_leaves_file_unchanged() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("sample.txt");
        let original = "header\nalpha value\nbeta value\ngamma value\nfooter\n";
        std::fs::write(&path, original).unwrap();

        let error = EditFileTool::default()
            .execute(
                tool_context(dir.path()),
                json!({
                    "path": "sample.txt",
                    "edits": [
                        {"old_text": "header", "new_text": "changed"},
                        {"old_text": "beta values", "new_text": "replacement"}
                    ]
                }),
            )
            .await
            .unwrap_err()
            .to_string();

        assert!(error.contains("edit 2"), "{error}");
        assert!(error.contains("beta value"), "{error}");
        assert!(error.contains("closest"), "{error}");
        assert_eq!(std::fs::read_to_string(path).unwrap(), original);
    }

    /// 只存在于内存中的文件系统，用于验证文件工具完全经由 backend 访问文件。
    #[derive(Default)]
    struct MemoryFs(std::sync::Mutex<std::collections::BTreeMap<PathBuf, String>>);

    #[async_trait]
    impl FilesystemBackend for MemoryFs {
        async fn kind(&self, path: &std::path::Path) -> Result<Option<FsEntryKind>> {
            let files = self.0.lock().unwrap();
            Ok(if files.contains_key(path) {
                Some(FsEntryKind::File)
            } else if files.keys().any(|file| file.parent() == Some(path)) {
                Some(FsEntryKind::Directory)
            } else {
                None
            })
        }
        async fn read_to_string(&self, path: &std::path::Path) -> Result<String> {
            let content = self
                .0
                .lock()
                .unwrap()
                .get(path)
                .cloned()
                .ok_or_else(|| Error::NotFound(path.display().to_string()));
            tokio::task::yield_now().await;
            content
        }
        async fn read_document(&self, path: &std::path::Path) -> Result<String> {
            self.read_to_string(path).await
        }
        async fn size(&self, path: &std::path::Path) -> Result<Option<u64>> {
            Ok(self
                .0
                .lock()
                .unwrap()
                .get(path)
                .map(|content| content.len() as u64))
        }
        async fn write(&self, path: &std::path::Path, content: &str) -> Result<()> {
            self.0
                .lock()
                .unwrap()
                .insert(path.to_path_buf(), content.to_string());
            Ok(())
        }
        async fn list_dir(
            &self,
            path: &std::path::Path,
        ) -> Result<Vec<crate::fs_backend::FsEntry>> {
            Ok(self
                .0
                .lock()
                .unwrap()
                .keys()
                .filter(|file| file.parent() == Some(path))
                .map(|file| crate::fs_backend::FsEntry {
                    name: file.file_name().unwrap().to_string_lossy().to_string(),
                    kind: FsEntryKind::File,
                })
                .collect())
        }
    }

    #[tokio::test]
    async fn concurrent_edits_from_separate_tools_preserve_both_changes() {
        let workspace = std::path::Path::new("/virtual-workspace");
        let fs = Arc::new(MemoryFs::default());
        let path = workspace.join("shared.txt");
        fs.write(&path, "alpha beta").await.unwrap();
        let first = EditFileTool::new(fs.clone());
        let second = EditFileTool::new(fs.clone());
        let (a, b) = tokio::join!(
            first.execute(
                tool_context(workspace),
                json!({"path":"shared.txt", "old_text":"alpha", "new_text":"A"})
            ),
            second.execute(
                tool_context(workspace),
                json!({"path":"shared.txt", "old_text":"beta", "new_text":"B"})
            ),
        );
        a.unwrap();
        b.unwrap();
        assert_eq!(fs.read_to_string(&path).await.unwrap(), "A B");
    }

    #[tokio::test]
    async fn file_tools_route_through_injected_backend() {
        let workspace = std::path::Path::new("/virtual-workspace");
        let fs: Arc<dyn FilesystemBackend> = Arc::new(MemoryFs::default());
        let ctx = || tool_context(workspace);

        let batch = WriteFileTool::new(fs.clone())
            .execute(
                ctx(),
                json!({"files":[
                    {"path":"notes/a.txt","content":"alpha"},
                    {"path":"batch/b.txt","content":"bravo"}
                ]}),
            )
            .await
            .unwrap();
        assert_eq!(batch["files"].as_array().unwrap().len(), 2);
        assert_eq!(batch["files"][0]["ok"], true);
        assert_eq!(batch["files"][1]["ok"], true);

        WriteFileTool::new(fs.clone())
            .execute(ctx(), json!({"path": "notes/a.txt", "content": "alpha"}))
            .await
            .unwrap();
        EditFileTool::new(fs.clone())
            .execute(
                ctx(),
                json!({"path": "notes/a.txt", "old_text": "alpha", "new_text": "beta"}),
            )
            .await
            .unwrap();
        let read = ReadFileTool::new(fs.clone())
            .execute(ctx(), json!({"path": "notes/a.txt"}))
            .await
            .unwrap();
        assert_eq!(read["content"], "beta");

        let listed = ListDirTool::new(fs.clone())
            .execute(ctx(), json!({"path": "notes"}))
            .await
            .unwrap();
        assert_eq!(
            listed["entries"],
            json!([{"name": "a.txt", "type": "file"}])
        );

        let error = ReadFileTool::new(fs)
            .execute(ctx(), json!({"path": "notes"}))
            .await
            .unwrap_err();
        assert!(error.to_string().contains("Not a file"), "{error}");
        assert!(!workspace.exists());
    }

    #[tokio::test]
    async fn list_dir_skips_common_noise_directories() {
        let workspace = tempdir().unwrap();
        for name in [
            ".git",
            "__pycache__",
            "node_modules",
            "target",
            ".blockcell",
            "src",
        ] {
            std::fs::create_dir(workspace.path().join(name)).unwrap();
        }
        let listed = ListDirTool::default()
            .execute(tool_context(workspace.path()), json!({"path": "."}))
            .await
            .unwrap();
        let names = listed["entries"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|entry| entry["name"].as_str())
            .collect::<Vec<_>>();
        assert_eq!(names, vec!["src"]);
    }

    #[test]
    fn enhanced_file_schemas_expose_ranges_and_canonical_edits() {
        let read = ReadFileTool::default().schema();
        let edit = EditFileTool::default().schema();
        assert!(read.parameters["properties"].get("offset").is_some());
        assert!(read.parameters["properties"].get("limit").is_some());
        assert!(edit.parameters["properties"].get("old_text").is_some());
        assert!(edit.parameters["properties"].get("new_text").is_some());
        assert!(edit.parameters["properties"].get("old_string").is_none());
        assert!(edit.parameters["properties"].get("new_string").is_none());
        assert_eq!(edit.parameters["properties"]["edits"]["type"], "array");
        assert!(
            edit.parameters["properties"]["edits"]["items"]["properties"]
                .get("old_text")
                .is_some()
        );
        assert!(
            edit.parameters["properties"]["edits"]["items"]["properties"]
                .get("new_text")
                .is_some()
        );
        assert!(
            edit.parameters["properties"]["edits"]["items"]["properties"]
                .get("old_string")
                .is_none()
        );
        assert!(
            edit.parameters["properties"]["edits"]["items"]["properties"]
                .get("new_string")
                .is_none()
        );
    }

    #[test]
    fn test_read_file_schema() {
        let tool = ReadFileTool::default();
        let schema = tool.schema();
        assert_eq!(schema.name, "read_file");
    }

    #[test]
    fn test_read_file_validate() {
        let tool = ReadFileTool::default();
        assert!(tool.validate(&json!({"path": "/tmp/test.txt"})).is_ok());
        assert!(tool.validate(&json!({"paths": ["a", "b"]})).is_ok());
        assert!(tool
            .validate(&json!({"path": "a", "paths": ["b"]}))
            .is_err());
        assert!(tool.validate(&json!({"paths": []})).is_err());
        assert!(tool
            .validate(&json!({"paths": ["a", "b", "c", "d", "e", "f", "g", "h", "i", "j", "k"]}))
            .is_err());
        assert!(tool.validate(&json!({})).is_err());
    }

    #[test]
    fn test_write_file_schema() {
        let tool = WriteFileTool::default();
        let schema = tool.schema();
        assert_eq!(schema.name, "write_file");
    }

    #[test]
    fn test_write_file_validate() {
        let tool = WriteFileTool::default();
        assert!(tool
            .validate(&json!({"path": "/tmp/t.txt", "content": "hi"}))
            .is_ok());
        assert!(tool.validate(&json!({"path": "/tmp/t.txt"})).is_err());
        assert!(tool.validate(&json!({"content": "hi"})).is_err());
        assert!(tool
            .validate(&json!({"files":[{"path":"a","content":"1"}]}))
            .is_ok());
        assert!(tool
            .validate(&json!({"files":[{"path":"a","content":"1"}],"path":"b","content":"2"}))
            .is_err());
        let too_many = (0..11)
            .map(|index| json!({"path":format!("{index}.txt"),"content":"x"}))
            .collect::<Vec<_>>();
        assert!(tool.validate(&json!({"files":too_many})).is_err());
    }

    #[test]
    fn test_edit_file_schema() {
        let tool = EditFileTool::default();
        let schema = tool.schema();
        assert_eq!(schema.name, "edit_file");
    }

    #[test]
    fn malformed_replacement_explains_how_to_repair_without_guessing() {
        let args = json!({"path":"a", "edits":[
            {"old_text":"first","new_text":"ok"},
            {"old_text":"second","replacement code":"unused"}
        ]});
        let message = EditFileTool::default().validate(&args).unwrap_err().to_string();
        assert!(message.contains("edit 2"));
        assert!(message.contains("new_text") && message.contains("JSON key"));
        assert!(message.contains("No changes") && !message.contains("replacement code"));
    }

    #[tokio::test]
    async fn repeated_edit_reports_locations_and_preserves_atomicity() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("a");
        let original = "first\n左:old\n右:old\n";
        std::fs::write(&path, original).unwrap();
        let mut args = json!({"files":[{"path":"a","edits":[
            {"old_text":"first","new_text":"changed"},
            {"old_text":"old","new_text":"new"}
        ]}]});
        let tool = crate::patch::ApplyPatch;
        let message = tool.execute(tool_context(dir.path()), args.clone()).await.unwrap_err().to_string();
        assert!(message.contains("edit 2") && message.contains("2:3, 3:3"));
        assert!(message.contains("replace_all") && message.contains("No changes"));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), original);
        args["files"][0]["edits"][1]["replace_all"] = json!(true);
        tool.execute(tool_context(dir.path()), args).await.unwrap();
        assert_eq!(std::fs::read_to_string(path).unwrap(), "changed\n左:new\n右:new\n");
    }

    #[tokio::test]
    async fn replace_all_is_explicit_and_scoped_to_one_edit() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("a");
        std::fs::write(&path, "abc abc").unwrap();
        let tool = EditFileTool::default();
        let mut args = json!({"path":"a","old_string":"abc","new_string":"","replace_all":true});
        tool.execute(tool_context(dir.path()), args.clone()).await.unwrap();
        assert_eq!(std::fs::read_to_string(path).unwrap(), " ");
        args["replace_all"] = json!("true");
        assert!(tool.validate(&args).is_err());
        assert!(tool.validate(&json!({"path":"a","replace_all":true,"edits":[{"old_text":"a","new_text":"b"}]})).is_err());
    }

    #[test]
    fn edit_forms_are_exclusive_and_complete() {
        let tool = EditFileTool::default();
        assert!(tool
            .validate(&json!({"path":" ","old_text":"a","new_text":"b"}))
            .is_err());
        assert!(tool.validate(&json!({"path":"a","old_text":"a","new_text":"b","edits":[{"old_text":"b","new_text":"c"}]})).is_err());
        assert_eq!(
            tool.schema().parameters["properties"]["edits"]["items"]["required"],
            json!(["old_text", "new_text"])
        );
    }

    #[tokio::test]
    async fn text_patch_updates_whole_lines_and_preserves_line_endings() {
        let dir = tempdir().unwrap();
        let root = dir.path();
        std::fs::write(root.join("a"), "prefix old\r\nold\r\nend").unwrap();
        let args = json!({"patch": "*** Begin Patch\n*** Update File: a\n@@\n-old\n+new\n@@\n end\n+last\n\n*** Add File: b\n+你好\n+\n+end\n*** End Patch\n"});
        let result = crate::patch::ApplyPatch.execute(tool_context(root), args).await.unwrap();
        assert_eq!(result["files"].as_array().unwrap().len(), 2);
        assert_eq!(std::fs::read_to_string(root.join("a")).unwrap(), "prefix old\r\nnew\r\nend\r\nlast");
        assert_eq!(std::fs::read_to_string(root.join("b")).unwrap(), "你好\n\nend\n");
    }

    #[tokio::test]
    async fn text_patch_rejects_bad_batches_before_writing() {
        let dir = tempdir().unwrap();
        let root = dir.path();
        std::fs::write(root.join("a"), "first\nsame\nsame\nend\n").unwrap();
        let tool = crate::patch::ApplyPatch;
        for bad in ["@@\n-same\n+x", "@@\n-missing\n+x", "@@\n+unanchored", "@@\n first", "@@\n-first\npartial"] {
            let args = json!({"patch":format!("*** Begin Patch\n*** Add File: b\n+new\n*** Update File: a\n{bad}\n*** End Patch")});
            assert!(tool.execute(tool_context(root), args).await.is_err(), "{bad}");
            assert!(!root.join("b").exists());
            assert_eq!(std::fs::read_to_string(root.join("a")).unwrap(), "first\nsame\nsame\nend\n");
        }
        let args = json!({"patch":"*** Begin Patch\n*** Update File: a\n@@\n first\n-same\n+changed\n@@\n-end\n*** End Patch"});
        tool.execute(tool_context(root), args).await.unwrap();
        assert_eq!(std::fs::read_to_string(root.join("a")).unwrap(), "first\nchanged\nsame\n");
    }

    #[tokio::test]
    async fn patch_preflights_every_path_and_preserves_originals() {
        let dir = tempdir().unwrap();
        let root = dir.path();
        std::fs::write(root.join("a"), "first").unwrap();
        std::fs::write(root.join("b"), "second").unwrap();
        let tool = crate::patch::ApplyPatch;
        for bad in [
            json!({"path":"b","edits":[{"old_text":"missing","new_text":"x"}]}),
            json!({"path":"../escape","content":"bad"}),
            json!({"path":"a","delete":true}),
            json!({"path":"b","move_to":"a"}),
        ] {
            let args = json!({"files":[{"path":"a","edits":[{"old_text":"first","new_text":"changed"}]},bad]});
            assert!(tool.execute(tool_context(root), args).await.is_err());
            assert_eq!(std::fs::read_to_string(root.join("a")).unwrap(), "first");
        }
        tool.execute(tool_context(root),json!({"files":[{"path":"a","move_to":"c"},{"path":"b","delete":true},{"path":"d","content":"created"}]})).await.unwrap();
        assert!(!root.join("a").exists() && !root.join("b").exists());
        assert_eq!(std::fs::read_to_string(root.join("c")).unwrap(), "first");
        assert_eq!(std::fs::read_to_string(root.join("d")).unwrap(), "created");
    }

    #[tokio::test]
    async fn batch_failure_leaves_first_file_unchanged() {
        let dir = tempdir().unwrap();
        std::fs::write(dir.path().join("a"), "old").unwrap();
        std::fs::create_dir(dir.path().join("b")).unwrap();
        assert!(WriteFileTool::default().execute(tool_context(dir.path()),json!({"files":[{"path":"a","content":"new"},{"path":"b","content":"bad"}]})).await.is_err());
        assert_eq!(std::fs::read_to_string(dir.path().join("a")).unwrap(),"old");
    }

    #[test]
    fn test_edit_file_validate() {
        let tool = EditFileTool::default();
        assert!(tool
            .validate(&json!({"path": "f", "old_text": "a", "new_text": "b"}))
            .is_ok());
        assert!(tool
            .validate(&json!({"path": "f", "old_text": "a"}))
            .is_err());
    }

    #[test]
    fn test_list_dir_schema() {
        let tool = ListDirTool::default();
        let schema = tool.schema();
        assert_eq!(schema.name, "list_dir");
    }

    #[test]
    fn test_list_dir_validate() {
        let tool = ListDirTool::default();
        assert!(tool.validate(&json!({"path": "/tmp"})).is_ok());
        assert!(tool.validate(&json!({})).is_err());
    }

    #[test]
    fn test_list_dir_prompt_rule_requires_explicit_path_and_current_dir_example() {
        let tool = ListDirTool::default();
        let rule = tool
            .prompt_rule(&PromptContext {
                channel: "webui",
                intents: &[],
                default_timezone: None,
            })
            .expect("list_dir should expose a prompt rule");
        assert!(rule.contains("`path`"));
        assert!(rule.contains("{\"path\":\".\"}"));
        assert!(rule.contains("`{}`"));
    }

    #[test]
    fn test_write_file_prompt_rule_requires_path_and_content() {
        let tool = WriteFileTool::default();
        let rule = tool
            .prompt_rule(&PromptContext {
                channel: "webui",
                intents: &[],
                default_timezone: None,
            })
            .expect("write_file should expose a prompt rule");
        assert!(rule.contains("`path`"));
        assert!(rule.contains("`content`"));
        assert!(rule.contains("{\"path\":"));
        assert!(rule.contains("`{}`"));
    }

    #[test]
    fn test_read_and_edit_file_schemas_warn_against_empty_args() {
        let read_schema = ReadFileTool::default().schema();
        let edit_schema = EditFileTool::default().schema();
        assert!(read_schema
            .description
            .contains("do not call this tool with `{}`"));
        assert!(edit_schema
            .description
            .contains("do not call this tool with `{}`"));
    }

    #[test]
    fn test_expand_path_absolute() {
        let ws = std::path::PathBuf::from("/workspace");
        assert_eq!(
            expand_path("/etc/hosts", &ws),
            std::path::PathBuf::from("/etc/hosts")
        );
    }

    #[test]
    fn test_expand_path_relative() {
        let ws = std::path::PathBuf::from("/workspace");
        assert_eq!(
            expand_path("foo/bar.txt", &ws),
            std::path::PathBuf::from("/workspace/foo/bar.txt")
        );
    }

    #[test]
    fn test_expand_path_tilde() {
        let ws = std::path::PathBuf::from("/workspace");
        let expanded = expand_path("~/test.txt", &ws);
        assert!(expanded.to_string_lossy().contains("test.txt"));
        assert!(!expanded.starts_with("/workspace"));
    }
}
