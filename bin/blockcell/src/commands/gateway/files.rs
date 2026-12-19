use super::*;
// ---------------------------------------------------------------------------
// P2: File management endpoints
// ---------------------------------------------------------------------------

pub(super) const MAX_FILE_CONTENT_BYTES: u64 = 10 * 1024 * 1024;

#[derive(Deserialize)]
pub(super) struct MarkdownDocument {
    path: String,
    action: String,
    expected: Option<String>,
    content: Option<String>,
    #[serde(default)]
    raw: bool,
}

fn managed_markdown(path: &std::path::Path) -> bool {
    let name = path
        .to_string_lossy()
        .replace('\\', "/")
        .to_ascii_lowercase();
    matches!(name.as_str(), "user.md" | "agents.md" | "soul.md") || name.starts_with("memory/")
}

pub(super) async fn handle_markdown_document(
    State(state): State<GatewayState>,
    Query(scope): Query<AgentScopedQuery>,
    Json(request): Json<MarkdownDocument>,
) -> Json<serde_json::Value> {
    use blockcell_core::Error;
    use blockcell_storage::memory_file_store::{MemoryFileStore, MemoryFileTarget};
    use serde_json::json;
    let agent = match resolve_requested_agent_id(&state.config, scope.agent.as_deref()) {
        Ok(agent) => agent,
        Err(error) => return Json(json!({"error":error})),
    };
    let memory = match request.path.as_str() {
        "USER.md" => Some(MemoryFileTarget::User),
        "memory/MEMORY.md" => Some(MemoryFileTarget::Memory),
        _ => None,
    };
    let tools: &'static [&str] = match (memory, request.action.as_str()) {
        (Some(_), "read") => &["knowledge_read"],
        (Some(_), "save" | "convert") => &["knowledge_read", "memory_manage"],
        (None, "read") => &["read_file"],
        (None, "save") => &["read_file", "write_file"],
        _ => return Json(json!({"error":"无效的编辑操作"})),
    };
    center_operation(state, agent, tools, move |paths| {
        let relative =
            validate_workspace_relative_path(&request.path).map_err(Error::Validation)?;
        let persona = PERSONA_FILES.contains(&request.path.as_str());
        let workspace = paths.workspace();
        let mut path = workspace.clone();
        for component in relative.iter() {
            path.push(component);
            if component.to_string_lossy().starts_with('.') || path.is_symlink() {
                return Err(Error::Validation("不允许编辑隐藏文件或符号链接".into()));
            }
        }
        if !request.path.to_ascii_lowercase().ends_with(".md")
            || request.path.contains('\\')
            || (memory.is_none() && !persona && (managed_markdown(&relative) || !path.is_file()))
        {
            return Err(Error::Validation("请选择工作区中的 Markdown 文件".into()));
        }
        let _lock = if memory.is_none() && request.action == "save" {
            Some(
                blockcell_storage::learning_file_lock::OwnerAwareFileLock::acquire(
                    &paths.base.join(".workspace-markdown.lockdir"),
                )?,
            )
        } else {
            None
        };
        let max_bytes = 512 * 1024;
        if path.metadata().is_ok_and(|info| info.len() > max_bytes)
            || request
                .content
                .as_ref()
                .is_some_and(|text| text.len() as u64 > max_bytes)
        {
            return Err(Error::Validation(
                "仅支持编辑 512 KiB 以内的 Markdown 文件".into(),
            ));
        }
        let original = match std::fs::read_to_string(&path) {
            Ok(text) => Some(text),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => return Err(error.into()),
        };
        let saving = request.action == "save";
        let draft = if request.action == "read" {
            None
        } else {
            if original != request.expected {
                return Err(Error::Validation(
                    "文件已发生变化，请重新加载后再保存".into(),
                ));
            }
            Some(
                request
                    .content
                    .ok_or_else(|| Error::Validation("缺少文件正文".into()))?,
            )
        };
        let mut result = if let Some(target) = memory {
            let mut store = MemoryFileStore::open(paths)?;
            let source = if let Some(text) = draft {
                store.set_knowledge_index(
                    Arc::new(blockcell_storage::KnowledgeIndex::open(
                        &paths.knowledge_index_db(),
                    )?),
                    "USER.md",
                    "memory/MEMORY.md",
                );
                store.set_write_guard(Arc::new(
                    blockcell_runtime_api::write_guard::WriteGuard::new(paths.base.clone()),
                ));
                if saving {
                    store.save_document(target, original.as_deref(), &text, request.raw)?
                } else {
                    store.prepare_document(
                        target,
                        original.as_deref().unwrap_or_default(),
                        &text,
                        request.raw,
                    )?
                }
            } else {
                original.clone().unwrap_or_default()
            };
            store.document_view(target, &source)
        } else {
            if let Some(text) = &draft {
                blockcell_core::file_store::atomic_write(&path, text.as_bytes())?;
            }
            let text = draft.or_else(|| original.clone()).unwrap_or_default();
            json!({"source":text, "content":text})
        };
        result["exists"] = json!(saving || original.is_some());
        result["status"] = json!("ok");
        Ok(result)
    })
    .await
}

#[derive(Deserialize)]
pub(super) struct PreviewScope {
    agent: Option<String>,
}

pub(super) async fn handle_preview(
    State(state): State<GatewayState>,
    Query(scope): Query<PreviewScope>,
    Json(request): Json<blockcell_file_preview::Request>,
) -> Response {
    use blockcell_file_preview::{preview, Output};
    use std::sync::atomic::{AtomicBool, Ordering};
    static SLOTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(3);
    struct Cancel(Arc<AtomicBool>);
    impl Drop for Cancel {
        fn drop(&mut self) {
            self.0.store(true, Ordering::Relaxed);
        }
    }
    let agent = match resolve_requested_agent_id(&state.config, scope.agent.as_deref()) {
        Ok(agent) => agent,
        Err(error) => return (StatusCode::BAD_REQUEST, error).into_response(),
    };
    let workspace = state.paths.for_agent(&agent).workspace();
    let _cancel = Cancel(request.cancelled.clone());
    let Ok(permit) = SLOTS.acquire().await else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    let job = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        preview(&workspace, request)
    });
    let mut response = match tokio::time::timeout(std::time::Duration::from_secs(30), job).await {
        Ok(Ok(Ok(Output::Json(value)))) => Json(value).into_response(),
        Ok(Ok(Ok(Output::Bytes(bytes)))) => {
            ([(header::CONTENT_TYPE, "application/octet-stream")], bytes).into_response()
        }
        Ok(Ok(Err(error))) => (
            StatusCode::UNPROCESSABLE_ENTITY,
            Json(serde_json::json!({"error":error})),
        )
            .into_response(),
        Ok(Err(_)) => (StatusCode::INTERNAL_SERVER_ERROR, "文件解析失败").into_response(),
        Err(_) => (StatusCode::REQUEST_TIMEOUT, "文件解析超时").into_response(),
    };
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        axum::http::HeaderValue::from_static("no-store"),
    );
    response
}
const MAX_FILE_RESPONSE_BYTES: u64 = 64 * 1024 * 1024;
const MAX_FILE_UPLOAD_BYTES: usize = 10 * 1024 * 1024;
pub(super) const MAX_FILE_UPLOAD_BODY_BYTES: usize = 16 * 1024 * 1024;

pub(super) async fn validate_chat_media(
    workspace: &std::path::Path,
    media: &[String],
) -> Result<(), String> {
    if media.is_empty() {
        return Ok(());
    }
    if media.len() > 8 {
        return Err("每条消息最多 8 个附件".into());
    }
    let workspace = tokio::fs::canonicalize(workspace)
        .await
        .map_err(|_| "工作区不可用")?;
    let mut total = 0;
    for path in media {
        let relative = validate_workspace_relative_path(path)?;
        let target = tokio::fs::canonicalize(workspace.join(relative))
            .await
            .map_err(|_| "附件不存在")?;
        if !target.starts_with(&workspace) {
            return Err("附件不在当前智能体工作区".into());
        }
        let meta = tokio::fs::metadata(target)
            .await
            .map_err(|_| "无法读取附件")?;
        if !meta.is_file() || meta.len() > MAX_FILE_CONTENT_BYTES {
            return Err("附件必须是 10 MiB 以内的普通文件".into());
        }
        total += meta.len();
        if total > 20 * 1024 * 1024 {
            return Err("附件合计不能超过 20 MiB".into());
        }
    }
    Ok(())
}

fn file_size_within_limit(size: u64, limit: u64) -> bool {
    size <= limit
}

fn utf8_upload_within_limit(content: &str, limit: usize) -> bool {
    content.len() <= limit
}

fn base64_upload_within_decoded_limit(content: &str, limit: usize) -> bool {
    let normalized_len = content.chars().filter(|ch| !ch.is_whitespace()).count();
    let padding = content
        .chars()
        .rev()
        .take_while(|ch| *ch == '=')
        .count()
        .min(2);
    let decoded_upper_bound = normalized_len.div_ceil(4).saturating_mul(3);
    decoded_upper_bound.saturating_sub(padding) <= limit
}

fn resolve_workspace_upload_target(
    workspace: &std::path::Path,
    relative: &std::path::Path,
) -> Result<std::path::PathBuf, String> {
    let resolved_workspace = blockcell_core::path_policy::resolve_for_policy(workspace);
    let resolved_target =
        blockcell_core::path_policy::resolve_for_policy(&workspace.join(relative));
    if !resolved_target.starts_with(&resolved_workspace) {
        return Err("Access denied: upload path escapes workspace".to_string());
    }
    Ok(resolved_target)
}

async fn reject_if_file_too_large(path: &std::path::Path, limit: u64) -> Option<Response> {
    match tokio::fs::metadata(path).await {
        Ok(meta) if !file_size_within_limit(meta.len(), limit) => Some(
            (
                StatusCode::PAYLOAD_TOO_LARGE,
                format!("File too large: maximum {} bytes", limit),
            )
                .into_response(),
        ),
        Ok(_) => None,
        Err(e) => Some(
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("Metadata error: {}", e),
            )
                .into_response(),
        ),
    }
}

fn payload_too_large_response(limit: u64) -> Response {
    (
        StatusCode::PAYLOAD_TOO_LARGE,
        format!("File too large: maximum {} bytes", limit),
    )
        .into_response()
}

// `Response` is the gateway-wide error type (axum's response), so the large
// `Err` variant is intentional here rather than something to box.
#[allow(clippy::result_large_err)]
fn bounded_file_response_bytes(bytes: Vec<u8>, limit: u64) -> Result<Vec<u8>, Response> {
    if file_size_within_limit(bytes.len() as u64, limit) {
        Ok(bytes)
    } else {
        Err(payload_too_large_response(limit))
    }
}

#[allow(clippy::result_large_err)]
fn bounded_file_response_string(content: String, limit: u64) -> Result<String, Response> {
    if file_size_within_limit(content.len() as u64, limit) {
        Ok(content)
    } else {
        Err(payload_too_large_response(limit))
    }
}

async fn read_file_bytes_limited(path: &std::path::Path, limit: u64) -> Result<Vec<u8>, Response> {
    use tokio::io::AsyncReadExt;

    let file = tokio::fs::File::open(path).await.map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("Read error: {}", e),
        )
            .into_response()
    })?;
    let mut reader = file.take(limit.saturating_add(1));
    let mut bytes = Vec::new();
    reader.read_to_end(&mut bytes).await.map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("Read error: {}", e),
        )
            .into_response()
    })?;
    bounded_file_response_bytes(bytes, limit)
}

async fn read_file_string_limited(path: &std::path::Path, limit: u64) -> Result<String, Response> {
    let bytes = read_file_bytes_limited(path, limit).await?;
    let content = String::from_utf8(bytes).map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("Read error: {}", e),
        )
            .into_response()
    })?;
    bounded_file_response_string(content, limit)
}

#[derive(Deserialize)]
pub(super) struct FileListQuery {
    #[serde(default = "default_file_path")]
    path: String,
    #[serde(default)]
    agent: Option<String>,
}

fn default_file_path() -> String {
    ".".to_string()
}

/// GET /v1/files — list directory contents
pub(super) async fn handle_files_list(
    State(state): State<GatewayState>,
    Query(params): Query<FileListQuery>,
) -> impl IntoResponse {
    let agent_id = match resolve_requested_agent_id(&state.config, params.agent.as_deref()) {
        Ok(agent_id) => agent_id,
        Err(err) => return Json(serde_json::json!({ "error": err })),
    };
    let workspace = state.paths.for_agent(&agent_id).workspace();
    let target = if params.path == "." || params.path.is_empty() {
        workspace.to_path_buf()
    } else {
        workspace.join(&params.path)
    };

    // Security: ensure path is within workspace
    let canonical = match target.canonicalize() {
        Ok(p) => p,
        Err(_) => {
            if !target.exists() {
                return Json(serde_json::json!({ "error": "Path not found" }));
            }
            target.clone()
        }
    };
    let ws_canonical = workspace
        .canonicalize()
        .unwrap_or_else(|_| workspace.to_path_buf());
    if !canonical.starts_with(&ws_canonical) {
        return Json(serde_json::json!({ "error": "Access denied: path outside workspace" }));
    }

    if !target.is_dir() {
        return Json(serde_json::json!({ "error": "Not a directory" }));
    }

    // 使用 tokio::fs 异步 API 避免阻塞工作线程
    let mut entries = Vec::new();
    if let Ok(mut dir) = tokio::fs::read_dir(&target).await {
        while let Ok(Some(entry)) = dir.next_entry().await {
            let meta = entry.metadata().await.ok();
            let name = entry.file_name().to_string_lossy().to_string();
            let is_dir = meta.as_ref().map(|m| m.is_dir()).unwrap_or(false);
            let size = meta.as_ref().map(|m| m.len()).unwrap_or(0);
            let modified = meta.as_ref().and_then(|m| m.modified().ok()).map(|t| {
                let dt: chrono::DateTime<chrono::Utc> = t.into();
                dt.to_rfc3339()
            });

            // Relative path from workspace
            let rel_path = entry
                .path()
                .strip_prefix(&workspace)
                .map(|p| p.to_string_lossy().to_string())
                .unwrap_or_else(|_| name.clone());

            let ext = entry
                .path()
                .extension()
                .and_then(|e| e.to_str())
                .map(|s| s.to_lowercase())
                .unwrap_or_default();

            let file_type = if is_dir {
                "directory".to_string()
            } else {
                match ext.as_str() {
                    "png" | "jpg" | "jpeg" | "gif" | "webp" | "svg" | "bmp" => "image",
                    "mp3" | "wav" | "m4a" | "flac" | "ogg" => "audio",
                    "mp4" | "mkv" | "webm" | "avi" => "video",
                    "pdf" => "pdf",
                    "json" | "jsonl" => "json",
                    "md" | "txt" | "log" | "csv" | "yaml" | "yml" | "toml" | "xml" | "html"
                    | "css" | "js" | "ts" | "py" | "rs" | "sh" | "rhai" => "text",
                    "xlsx" | "xls" | "docx" | "pptx" => "office",
                    "zip" | "tar" | "gz" | "tgz" => "archive",
                    "db" | "sqlite" => "database",
                    _ => "file",
                }
                .to_string()
            };

            entries.push(serde_json::json!({
                "name": name,
                "path": rel_path,
                "is_dir": is_dir,
                "size": size,
                "type": file_type,
                "modified": modified,
            }));
        }
    }

    // Sort: directories first, then by name
    entries.sort_by(|a, b| {
        let a_dir = a.get("is_dir").and_then(|v| v.as_bool()).unwrap_or(false);
        let b_dir = b.get("is_dir").and_then(|v| v.as_bool()).unwrap_or(false);
        match (b_dir, a_dir) {
            (true, false) => std::cmp::Ordering::Greater,
            (false, true) => std::cmp::Ordering::Less,
            _ => {
                let a_name = a.get("name").and_then(|v| v.as_str()).unwrap_or("");
                let b_name = b.get("name").and_then(|v| v.as_str()).unwrap_or("");
                a_name.cmp(b_name)
            }
        }
    });

    let count = entries.len();
    Json(serde_json::json!({
        "path": params.path,
        "entries": entries,
        "count": count,
    }))
}

#[derive(Deserialize)]
pub(super) struct FileContentQuery {
    path: String,
    #[serde(default)]
    agent: Option<String>,
}

/// GET /v1/files/content — read file content
pub(super) async fn handle_files_content(
    State(state): State<GatewayState>,
    Query(params): Query<FileContentQuery>,
) -> Response {
    let agent_id = match resolve_requested_agent_id(&state.config, params.agent.as_deref()) {
        Ok(agent_id) => agent_id,
        Err(err) => return (StatusCode::BAD_REQUEST, err).into_response(),
    };
    let workspace = state.paths.for_agent(&agent_id).workspace();
    let target = workspace.join(&params.path);

    // Security check
    let canonical = match target.canonicalize() {
        Ok(p) => p,
        Err(_) => return (StatusCode::NOT_FOUND, "File not found").into_response(),
    };
    let ws_canonical = workspace
        .canonicalize()
        .unwrap_or_else(|_| workspace.to_path_buf());
    if !canonical.starts_with(&ws_canonical) {
        return (StatusCode::FORBIDDEN, "Access denied").into_response();
    }

    if !target.is_file() {
        return (StatusCode::NOT_FOUND, "Not a file").into_response();
    }
    if let Some(response) = reject_if_file_too_large(&target, MAX_FILE_CONTENT_BYTES).await {
        return response;
    }

    let ext = target
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_lowercase())
        .unwrap_or_default();

    // For binary files (images, etc.), return base64 encoded
    let is_binary = matches!(
        ext.as_str(),
        "png"
            | "jpg"
            | "jpeg"
            | "gif"
            | "webp"
            | "bmp"
            | "svg"
            | "mp3"
            | "wav"
            | "m4a"
            | "mp4"
            | "mkv"
            | "webm"
            | "pdf"
            | "xlsx"
            | "xls"
            | "docx"
            | "pptx"
            | "zip"
            | "tar"
            | "gz"
            | "db"
            | "sqlite"
    );

    let mime_type = match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        "bmp" => "image/bmp",
        "pdf" => "application/pdf",
        "json" | "jsonl" => "application/json",
        "html" => "text/html",
        "css" => "text/css",
        "js" => "application/javascript",
        _ => {
            if is_binary {
                "application/octet-stream"
            } else {
                "text/plain"
            }
        }
    };

    if is_binary {
        match read_file_bytes_limited(&target, MAX_FILE_CONTENT_BYTES).await {
            Ok(bytes) => {
                use base64::Engine;
                let b64 = base64::engine::general_purpose::STANDARD.encode(&bytes);
                Json(serde_json::json!({
                    "path": params.path,
                    "encoding": "base64",
                    "mime_type": mime_type,
                    "size": bytes.len(),
                    "content": b64,
                }))
                .into_response()
            }
            Err(response) => response,
        }
    } else {
        match read_file_string_limited(&target, MAX_FILE_CONTENT_BYTES).await {
            Ok(content) => Json(serde_json::json!({
                "path": params.path,
                "encoding": "utf-8",
                "mime_type": mime_type,
                "size": content.len(),
                "content": content,
            }))
            .into_response(),
            Err(response) => response,
        }
    }
}

/// GET /v1/files/download — download a file
pub(super) async fn handle_files_download(
    State(state): State<GatewayState>,
    Query(params): Query<FileContentQuery>,
) -> Response {
    let agent_id = match resolve_requested_agent_id(&state.config, params.agent.as_deref()) {
        Ok(agent_id) => agent_id,
        Err(err) => return (StatusCode::BAD_REQUEST, err).into_response(),
    };
    let workspace = state.paths.for_agent(&agent_id).workspace();
    let target = workspace.join(&params.path);

    let canonical = match target.canonicalize() {
        Ok(p) => p,
        Err(_) => return (StatusCode::NOT_FOUND, "File not found").into_response(),
    };
    let ws_canonical = workspace
        .canonicalize()
        .unwrap_or_else(|_| workspace.to_path_buf());
    if !canonical.starts_with(&ws_canonical) {
        return (StatusCode::FORBIDDEN, "Access denied").into_response();
    }
    if let Some(response) = reject_if_file_too_large(&target, MAX_FILE_RESPONSE_BYTES).await {
        return response;
    }

    match read_file_bytes_limited(&target, MAX_FILE_RESPONSE_BYTES).await {
        Ok(bytes) => {
            let filename = target
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("download");
            let headers = [
                (header::CONTENT_TYPE, "application/octet-stream".to_string()),
                (
                    header::CONTENT_DISPOSITION,
                    format!("attachment; filename=\"{}\"", filename),
                ),
            ];
            (headers, bytes).into_response()
        }
        Err(response) => response,
    }
}

/// GET /v1/files/serve — serve a file inline with proper Content-Type (for <img>/<audio> tags)
///
/// Security: only files under the requesting agent's `media_dir()` may be served.
/// The request `path` may be either absolute or relative to `media_dir()`; either
/// way it is canonicalized and required to remain inside `media_dir()`. This
/// prevents reading `config.json5`, other agents' workspaces, sessions, or any
/// file outside this agent's media directory.
pub(super) async fn handle_files_serve(
    State(state): State<GatewayState>,
    Query(params): Query<FileContentQuery>,
) -> Response {
    let agent_id = match resolve_requested_agent_id(&state.config, params.agent.as_deref()) {
        Ok(agent_id) => agent_id,
        Err(err) => return (StatusCode::BAD_REQUEST, err).into_response(),
    };

    // The allowed root is the agent's media directory, not ~/.blockcell/ base.
    let media_dir = state.paths.for_agent(&agent_id).media_dir();
    let media_canonical = media_dir
        .canonicalize()
        .unwrap_or_else(|_| media_dir.clone());

    // Accept absolute paths (as produced by the agent runtime) and paths
    // relative to media_dir. Canonicalize the candidate and enforce that it
    // stays inside media_dir — this is the sole security boundary.
    let candidate = if std::path::Path::new(&params.path).is_absolute() {
        std::path::PathBuf::from(&params.path)
    } else {
        media_dir.join(&params.path)
    };
    let canonical = match candidate.canonicalize() {
        Ok(p) => p,
        Err(_) => return (StatusCode::NOT_FOUND, "File not found").into_response(),
    };
    if !canonical.starts_with(&media_canonical) {
        return (StatusCode::FORBIDDEN, "Access denied").into_response();
    }

    if !canonical.is_file() {
        return (StatusCode::NOT_FOUND, "Not a file").into_response();
    }
    let target = canonical.clone();
    if let Some(response) = reject_if_file_too_large(&target, MAX_FILE_RESPONSE_BYTES).await {
        return response;
    }

    let ext = target
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_lowercase())
        .unwrap_or_default();

    let content_type = match ext.as_str() {
        // Images
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        "bmp" => "image/bmp",
        "ico" => "image/x-icon",
        "heic" | "heif" => "image/heic",
        "tiff" | "tif" => "image/tiff",
        // Audio
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "m4a" | "aac" => "audio/aac",
        "ogg" | "oga" => "audio/ogg",
        "flac" => "audio/flac",
        "opus" => "audio/opus",
        "weba" => "audio/webm",
        // Video
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        "mkv" => "video/x-matroska",
        "mov" => "video/quicktime",
        // Other
        "pdf" => "application/pdf",
        _ => "application/octet-stream",
    };

    match read_file_bytes_limited(&target, MAX_FILE_RESPONSE_BYTES).await {
        Ok(bytes) => {
            let headers = [
                (header::CONTENT_TYPE, content_type.to_string()),
                (header::CACHE_CONTROL, "public, max-age=3600".to_string()),
            ];
            (headers, bytes).into_response()
        }
        Err(response) => response,
    }
}

/// POST /v1/files/upload — upload a file to workspace
pub(super) async fn handle_files_upload(
    State(state): State<GatewayState>,
    Query(agent): Query<AgentScopedQuery>,
    Json(req): Json<serde_json::Value>,
) -> Response {
    let agent_id = match resolve_requested_agent_id(&state.config, agent.agent.as_deref()) {
        Ok(agent_id) => agent_id,
        Err(err) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(serde_json::json!({ "error": err })),
            )
                .into_response()
        }
    };
    let path = req.get("path").and_then(|v| v.as_str()).unwrap_or("");
    let content = req.get("content").and_then(|v| v.as_str()).unwrap_or("");
    let encoding = req
        .get("encoding")
        .and_then(|v| v.as_str())
        .unwrap_or("utf-8");

    let rel = match validate_workspace_relative_path(path) {
        Ok(p) => p,
        Err(e) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(serde_json::json!({ "error": e })),
            )
                .into_response()
        }
    };

    let upload_within_limit = if encoding == "base64" {
        base64_upload_within_decoded_limit(content, MAX_FILE_UPLOAD_BYTES)
    } else {
        utf8_upload_within_limit(content, MAX_FILE_UPLOAD_BYTES)
    };
    if !upload_within_limit {
        return (
            StatusCode::PAYLOAD_TOO_LARGE,
            Json(serde_json::json!({
                "error": format!("Upload too large: maximum {} bytes", MAX_FILE_UPLOAD_BYTES)
            })),
        )
            .into_response();
    }

    let workspace = state.paths.for_agent(&agent_id).workspace();
    let target = match resolve_workspace_upload_target(&workspace, &rel) {
        Ok(target) => target,
        Err(error) => {
            return (
                StatusCode::FORBIDDEN,
                Json(serde_json::json!({ "error": error })),
            )
                .into_response()
        }
    };
    let root = blockcell_core::path_policy::resolve_for_policy(&workspace);
    if managed_markdown(&rel) || target.strip_prefix(root).is_ok_and(managed_markdown) {
        return (
            StatusCode::FORBIDDEN,
            Json(serde_json::json!({"error":"请通过文件管理中的专用编辑器修改记忆或人格文件"})),
        )
            .into_response();
    }
    let path_echo = rel.to_string_lossy().to_string();
    let create_only = req
        .get("create_only")
        .and_then(|value| value.as_bool())
        .unwrap_or(false);
    let content = content.to_string();
    let encoding = encoding.to_string();

    let result = blockcell_core::blocking::spawn_blocking(move || {
        if let Some(parent) = target.parent() {
            if let Err(e) = std::fs::create_dir_all(parent) {
                return Err(format!("{}", e));
            }
        }

        let bytes = if encoding == "base64" {
            use base64::Engine;
            base64::engine::general_purpose::STANDARD
                .decode(content.as_bytes())
                .map_err(|e| format!("Base64 decode error: {}", e))?
        } else {
            content.into_bytes()
        };
        if create_only {
            use std::io::Write;
            let mut file = std::fs::File::create_new(&target).map_err(|error| {
                if error.kind() == std::io::ErrorKind::AlreadyExists {
                    "同名文件已存在，请改名后上传".to_string()
                } else {
                    error.to_string()
                }
            })?;
            if let Err(error) = file.write_all(&bytes) {
                let _ = std::fs::remove_file(&target);
                return Err(error.to_string());
            }
        } else {
            std::fs::write(&target, bytes).map_err(|e| e.to_string())?;
        }
        Ok(())
    })
    .await;

    match result {
        Ok(Ok(_)) => {
            Json(serde_json::json!({ "status": "uploaded", "path": path_echo })).into_response()
        }
        Ok(Err(e)) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": e })),
        )
            .into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "error": format!("{}", e) })),
        )
            .into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn gateway_chat_media_is_bounded_and_workspace_scoped() {
        let root = std::env::temp_dir().join(format!("blockcell-media-{}", uuid::Uuid::new_v4()));
        let workspace = root.join("workspace");
        std::fs::create_dir_all(&workspace).unwrap();
        std::fs::write(workspace.join("item.txt"), b"ok").unwrap();
        std::fs::write(root.join("other.txt"), b"other").unwrap();
        assert!(validate_chat_media(&workspace, &["item.txt".into()])
            .await
            .is_ok());
        assert!(validate_chat_media(&workspace, &vec!["item.txt".into(); 9])
            .await
            .is_err());
        for path in ["../other.txt", "/outside", "missing", "."] {
            assert!(validate_chat_media(&workspace, &[path.into()])
                .await
                .is_err());
        }
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink("../other.txt", workspace.join("link")).unwrap();
            assert!(validate_chat_media(&workspace, &["link".into()])
                .await
                .is_err());
        }
        std::fs::remove_dir_all(root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn gateway_upload_rejects_symlink_escape() {
        use std::os::unix::fs::symlink;

        let root = std::env::temp_dir().join(format!(
            "blockcell-gateway-upload-test-{}",
            uuid::Uuid::new_v4().simple()
        ));
        let workspace = root.join("workspace");
        let outside = root.join("outside");
        let real = workspace.join("real");
        std::fs::create_dir_all(&outside).expect("create outside dir");
        std::fs::create_dir_all(&real).expect("create real dir");
        symlink(&outside, workspace.join("link")).expect("create symlink");

        let escaped =
            resolve_workspace_upload_target(&workspace, std::path::Path::new("link/new.txt"));
        assert!(escaped.is_err(), "symlink escape must be rejected");

        let allowed =
            resolve_workspace_upload_target(&workspace, std::path::Path::new("real/new.txt"))
                .expect("real workspace target should be allowed");
        assert!(allowed.starts_with(std::fs::canonicalize(&workspace).unwrap()));

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn file_size_limit_rejects_values_above_limit() {
        assert!(file_size_within_limit(
            MAX_FILE_CONTENT_BYTES,
            MAX_FILE_CONTENT_BYTES
        ));
        assert!(!file_size_within_limit(
            MAX_FILE_CONTENT_BYTES + 1,
            MAX_FILE_CONTENT_BYTES
        ));
    }

    #[test]
    fn base64_upload_size_estimate_rejects_decoded_payload_above_limit() {
        assert!(base64_upload_within_decoded_limit("YWJj", 3));
        assert!(!base64_upload_within_decoded_limit("YWJj", 2));
    }

    #[test]
    fn utf8_upload_size_rejects_payload_above_limit() {
        assert!(utf8_upload_within_limit("abcd", 4));
        assert!(!utf8_upload_within_limit("abcd", 3));
    }

    #[test]
    fn bounded_file_response_rejects_bytes_read_after_metadata_check_limit() {
        let result = bounded_file_response_bytes(vec![0; 5], 4);

        assert!(result.is_err());
    }

    #[tokio::test]
    async fn read_file_bytes_limited_stops_after_limit_and_rejects() {
        let dir = std::env::temp_dir().join(format!(
            "blockcell-file-limit-test-{}",
            uuid::Uuid::new_v4().simple()
        ));
        tokio::fs::create_dir_all(&dir)
            .await
            .expect("create temp dir");
        let path = dir.join("large.txt");
        tokio::fs::write(&path, b"12345").await.expect("write file");

        let result = read_file_bytes_limited(&path, 4).await;

        assert!(result.is_err());
        let _ = tokio::fs::remove_dir_all(&dir).await;
    }
}
