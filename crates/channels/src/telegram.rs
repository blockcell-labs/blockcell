use crate::account::telegram_account_id;
use blockcell_core::{Config, Error, InboundMessage, Result};
use reqwest::Client;
use reqwest::Proxy;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::AsyncWriteExt;
use tokio::sync::mpsc;
use tracing::{debug, error, info, warn};

const TELEGRAM_API_BASE: &str = "https://api.telegram.org";

#[derive(Debug, Deserialize)]
struct TelegramResponse<T> {
    ok: bool,
    result: Option<T>,
    description: Option<String>,
}

#[derive(Debug, Deserialize)]
struct Update {
    update_id: i64,
    message: Option<Message>,
}

#[derive(Debug, Deserialize)]
struct Message {
    message_id: i64,
    from: Option<User>,
    chat: Chat,
    text: Option<String>,
    caption: Option<String>,
    photo: Option<Vec<PhotoSize>>,
    voice: Option<Voice>,
    document: Option<Document>,
}

#[derive(Debug, Deserialize)]
#[allow(dead_code)]
struct PhotoSize {
    file_id: String,
    file_unique_id: String,
    width: i32,
    height: i32,
    file_size: Option<i64>,
}

#[derive(Debug, Deserialize)]
#[allow(dead_code)]
struct Voice {
    file_id: String,
    file_unique_id: String,
    duration: i32,
    file_size: Option<i64>,
}

#[derive(Debug, Deserialize)]
#[allow(dead_code)]
struct Document {
    file_id: String,
    file_unique_id: String,
    file_name: Option<String>,
    file_size: Option<i64>,
}

#[derive(Debug, Deserialize)]
#[allow(dead_code)]
struct FileResponse {
    file_id: String,
    file_unique_id: String,
    file_size: Option<i64>,
    file_path: Option<String>,
}

#[derive(Debug, Deserialize)]
struct User {
    id: i64,
    username: Option<String>,
}

#[derive(Debug, Deserialize)]
struct Chat {
    id: i64,
}

pub struct TelegramChannel {
    config: Config,
    client: Client,
    inbound_tx: mpsc::Sender<InboundMessage>,
    media_dir: PathBuf,
}

impl TelegramChannel {
    pub fn new(
        config: Config,
        inbound_tx: mpsc::Sender<InboundMessage>,
        media_dir: std::path::PathBuf,
    ) -> Self {
        let mut builder = Client::builder().timeout(Duration::from_secs(60));

        if let Some(proxy) = config.channels.telegram.proxy.as_deref() {
            match Proxy::all(proxy) {
                Ok(p) => {
                    builder = builder.proxy(p);
                    info!(proxy = %proxy, "Telegram proxy configured");
                }
                Err(e) => {
                    warn!(error = %e, proxy = %proxy, "Invalid Telegram proxy, ignoring");
                }
            }
        }

        let client = builder.build().expect("Failed to create HTTP client");

        // Ensure media directory exists
        let _ = std::fs::create_dir_all(&media_dir);

        Self {
            config,
            client,
            inbound_tx,
            media_dir,
        }
    }

    fn api_url(&self, method: &str) -> String {
        format!(
            "{}/bot{}/{}",
            TELEGRAM_API_BASE, self.config.channels.telegram.token, method
        )
    }

    fn is_allowed(&self, user: &User) -> bool {
        let allow_from = &self.config.channels.telegram.allow_from;

        if allow_from.is_empty() {
            return true;
        }

        let user_id = user.id.to_string();
        let username = user.username.as_deref().unwrap_or("");

        allow_from.iter().any(|allowed| {
            if allowed.contains('|') {
                let parts: Vec<&str> = allowed.split('|').collect();
                parts.contains(&user_id.as_str()) || parts.contains(&username)
            } else {
                allowed == &user_id || allowed == username
            }
        })
    }

    async fn get_updates(&self, offset: Option<i64>) -> Result<Vec<Update>> {
        let mut params = vec![("timeout", "30".to_string())];
        if let Some(off) = offset {
            params.push(("offset", off.to_string()));
        }

        let response = self
            .client
            .get(self.api_url("getUpdates"))
            .query(&params)
            .send()
            .await
            .map_err(|e| Error::Channel(format!("Telegram request failed: {}", e)))?;

        let telegram_response: TelegramResponse<Vec<Update>> = response
            .json()
            .await
            .map_err(|e| Error::Channel(format!("Failed to parse Telegram response: {}", e)))?;

        if !telegram_response.ok {
            return Err(Error::Channel(
                telegram_response
                    .description
                    .unwrap_or_else(|| "Unknown error".to_string()),
            ));
        }

        Ok(telegram_response.result.unwrap_or_default())
    }

    pub async fn run_loop(self: Arc<Self>, mut shutdown: tokio::sync::broadcast::Receiver<()>) {
        if !self.config.channels.telegram.enabled {
            info!("Telegram channel disabled");
            return;
        }

        if self.config.channels.telegram.token.is_empty() {
            warn!("Telegram token not configured");
            return;
        }

        info!("Telegram channel started");
        let mut offset: Option<i64> = None;

        loop {
            tokio::select! {
                result = self.get_updates(offset) => {
                    match result {
                        Ok(updates) => {
                            for update in updates {
                                offset = Some(update.update_id + 1);

                                if let Some(message) = update.message {
                                    if let Err(e) = self.handle_message(message).await {
                                        error!(error = %e, "Failed to handle Telegram message");
                                    }
                                }
                            }
                        }
                        Err(e) => {
                            error!(error = %e, "Failed to get Telegram updates");
                            tokio::select! {
                                _ = tokio::time::sleep(Duration::from_secs(5)) => {}
                                _ = shutdown.recv() => {
                                    info!("Telegram channel shutting down");
                                    break;
                                }
                            }
                        }
                    }
                }
                _ = shutdown.recv() => {
                    info!("Telegram channel shutting down");
                    break;
                }
            }
        }
    }

    async fn download_file(&self, file_id: &str, filename: &str) -> Result<String> {
        // Get file path from Telegram
        let file_info_url = self.api_url("getFile");
        let response = self
            .client
            .get(&file_info_url)
            .query(&[("file_id", file_id)])
            .send()
            .await
            .map_err(|e| Error::Channel(format!("Failed to get file info: {}", e)))?;

        let file_response: TelegramResponse<FileResponse> = response
            .json()
            .await
            .map_err(|e| Error::Channel(format!("Failed to parse file response: {}", e)))?;

        if !file_response.ok {
            return Err(Error::Channel(
                file_response
                    .description
                    .unwrap_or_else(|| "Failed to get file".to_string()),
            ));
        }

        let file_path = file_response
            .result
            .and_then(|r| r.file_path)
            .ok_or_else(|| Error::Channel("No file path in response".to_string()))?;

        // Download file
        let download_url = format!(
            "{}/file/bot{}/{}",
            TELEGRAM_API_BASE, self.config.channels.telegram.token, file_path
        );

        let response = self
            .client
            .get(&download_url)
            .send()
            .await
            .map_err(|e| Error::Channel(format!("Failed to download file: {}", e)))?;
        let file_data = crate::security::read_response_limited(
            response,
            crate::security::MAX_MEDIA_DOWNLOAD_BYTES,
        )
        .await?;

        // Save to media directory
        let safe_name = crate::security::unique_media_filename(filename)?;
        let local_path = self.media_dir.join(safe_name);
        let mut file = tokio::fs::File::create(&local_path)
            .await
            .map_err(|e| Error::Channel(format!("Failed to create file: {}", e)))?;

        file.write_all(&file_data)
            .await
            .map_err(|e| Error::Channel(format!("Failed to write file: {}", e)))?;

        Ok(local_path.to_string_lossy().to_string())
    }

    async fn handle_message(&self, message: Message) -> Result<()> {
        let user = match &message.from {
            Some(u) => u,
            None => return Ok(()),
        };

        if !self.is_allowed(user) {
            debug!(user_id = user.id, "User not in allowlist, ignoring");
            return Ok(());
        }

        let mut content = message.text.or(message.caption).unwrap_or_default();

        let mut media_files = vec![];

        // Handle photos
        if let Some(photos) = &message.photo {
            if let Some(largest) = photos.iter().max_by_key(|p| p.width * p.height) {
                let filename = format!(
                    "telegram_photo_{}_{}.jpg",
                    message.message_id, largest.file_unique_id
                );
                match self.download_file(&largest.file_id, &filename).await {
                    Ok(path) => {
                        media_files.push(path);
                        // Send immediate ack
                        let _ = send_message(
                            &self.config,
                            &message.chat.id.to_string(),
                            "📷 图片已收到，请问您需要我做什么？",
                        )
                        .await;
                        if content.is_empty() {
                            content = "用户发来了一张图片，请问您需要我做什么？（例如：描述图片内容、识别文字、发回给您等）".to_string();
                        }
                        debug!("Downloaded photo: {}", filename);
                    }
                    Err(e) => {
                        error!(error = %e, "Failed to download photo");
                    }
                }
            }
        }

        // Handle voice messages — download then auto-transcribe
        if let Some(voice) = &message.voice {
            let filename = format!(
                "telegram_voice_{}_{}.ogg",
                message.message_id, voice.file_unique_id
            );
            match self.download_file(&voice.file_id, &filename).await {
                Ok(path) => {
                    media_files.push(path.clone());
                    let transcript = self.transcribe_voice(&path).await;
                    match transcript {
                        Some(text) => {
                            info!(path = %path, "Voice transcribed");
                            if content.is_empty() {
                                content = text;
                            } else {
                                content = format!("{}\n[语音转写: {}]", content, text);
                            }
                        }
                        None => {
                            if content.is_empty() {
                                content = "[语音消息，已下载到本地，请用 audio_transcribe 工具转写后回复]".to_string();
                            } else {
                                content = format!("{}\n[语音消息，已下载到本地，请用 audio_transcribe 工具转写后回复]", content);
                            }
                        }
                    }
                    debug!("Downloaded voice: {}", filename);
                }
                Err(e) => {
                    error!(error = %e, "Failed to download voice");
                }
            }
        }

        // Handle documents
        if let Some(doc) = &message.document {
            let doc_name = doc.file_name.clone().unwrap_or_else(|| {
                format!("telegram_doc_{}_{}", message.message_id, doc.file_unique_id)
            });
            match self.download_file(&doc.file_id, &doc_name).await {
                Ok(path) => {
                    media_files.push(path);
                    // Send immediate ack
                    let ack = format!("📎 文件「{}」已收到，请问您需要我做什么？", doc_name);
                    let _ = send_message(&self.config, &message.chat.id.to_string(), &ack).await;
                    if content.is_empty() {
                        content = format!("用户发来了文件「{}」，请问您需要我做什么？（例如：读取内容、分析数据等）", doc_name);
                    }
                    debug!("Downloaded document: {}", doc_name);
                }
                Err(e) => {
                    error!(error = %e, "Failed to download document");
                }
            }
        }

        // Skip if no content and no media
        if content.is_empty() && media_files.is_empty() {
            return Ok(());
        }

        let inbound = InboundMessage {
            channel: "telegram".to_string(),
            account_id: telegram_account_id(&self.config),
            sender_id: user.id.to_string(),
            chat_id: message.chat.id.to_string(),
            content,
            media: media_files,
            metadata: serde_json::json!({
                "message_id": message.message_id,
                "username": user.username,
            }),
            timestamp_ms: chrono::Utc::now().timestamp_millis(),
        };

        self.inbound_tx
            .send(inbound)
            .await
            .map_err(|e| Error::Channel(e.to_string()))?;

        Ok(())
    }

    /// Attempt to transcribe a voice file.
    /// Priority: local `whisper` CLI → OpenAI Whisper API → None (caller shows raw path).
    async fn transcribe_voice(&self, path: &str) -> Option<String> {
        // 1. Try local whisper CLI
        if let Ok(output) = blockcell_core::background::async_command("whisper")
            .args([
                path,
                "--model",
                "base",
                "--output_format",
                "txt",
                "--output_dir",
                "/tmp",
            ])
            .output()
            .await
        {
            if output.status.success() {
                // whisper writes <filename>.txt in output_dir
                let txt_path = format!(
                    "/tmp/{}.txt",
                    std::path::Path::new(path)
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or("voice")
                );
                if let Ok(text) = tokio::fs::read_to_string(&txt_path).await {
                    let trimmed = text.trim().to_string();
                    if !trimmed.is_empty() {
                        return Some(trimmed);
                    }
                }
            }
        }

        // 2. Try OpenAI Whisper API
        let api_key = self
            .config
            .providers
            .get("openai")
            .map(|p| p.api_key.clone())
            .filter(|k| !k.is_empty())
            .or_else(|| {
                std::env::var("OPENAI_API_KEY")
                    .ok()
                    .filter(|k| !k.is_empty())
            });

        let api_key = match api_key {
            Some(k) => k,
            None => {
                debug!("No OpenAI API key for voice transcription");
                return None;
            }
        };

        let file_bytes = match tokio::fs::read(path).await {
            Ok(b) => b,
            Err(e) => {
                warn!(error = %e, "Failed to read voice file for transcription");
                return None;
            }
        };

        let filename = std::path::Path::new(path)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("voice.ogg")
            .to_string();

        let part = reqwest::multipart::Part::bytes(file_bytes)
            .file_name(filename)
            .mime_str("audio/ogg")
            .ok()?;

        let form = reqwest::multipart::Form::new()
            .text("model", "whisper-1")
            .part("file", part);

        match self
            .client
            .post("https://api.openai.com/v1/audio/transcriptions")
            .header("Authorization", format!("Bearer {}", api_key))
            .multipart(form)
            .send()
            .await
        {
            Ok(resp) if resp.status().is_success() => {
                #[derive(serde::Deserialize)]
                struct TranscribeResp {
                    text: String,
                }
                if let Ok(body) = resp.json::<TranscribeResp>().await {
                    let trimmed = body.text.trim().to_string();
                    if !trimmed.is_empty() {
                        return Some(trimmed);
                    }
                }
                None
            }
            Ok(resp) => {
                warn!(status = %resp.status(), "OpenAI Whisper API error");
                None
            }
            Err(e) => {
                warn!(error = %e, "OpenAI Whisper API request failed");
                None
            }
        }
    }
}

/// Escape special characters for Telegram MarkdownV2 parse mode.
/// 使用状态机追踪代码块（``` 多行 和 ` 内联），代码块内字符不转义。
pub fn escape_markdown_v2(text: &str) -> String {
    // MarkdownV2 中需要在代码块外转义的字符
    const SPECIAL: &[char] = &[
        '_', '*', '[', ']', '(', ')', '~', '`', '>', '#', '+', '-', '=', '|', '{', '}', '.', '!',
    ];
    let mut out = String::with_capacity(text.len() + 32);
    let chars: Vec<char> = text.chars().collect();
    let n = chars.len();
    let mut i = 0;

    while i < n {
        // 检测 ``` 代码块开始或结束
        if i + 2 < n && chars[i] == '`' && chars[i + 1] == '`' && chars[i + 2] == '`' {
            out.push_str("```");
            i += 3;
            // 代码块内部不转义，直到遇到结束 ```
            while i < n {
                if i + 2 < n && chars[i] == '`' && chars[i + 1] == '`' && chars[i + 2] == '`' {
                    out.push_str("```");
                    i += 3;
                    break;
                }
                out.push(chars[i]);
                i += 1;
            }
        }
        // 检测 ` 内联代码
        else if chars[i] == '`' {
            out.push('`');
            i += 1;
            // 内联代码内部不转义，直到遇到结束 `
            while i < n && chars[i] != '`' {
                out.push(chars[i]);
                i += 1;
            }
            if i < n {
                out.push('`');
                i += 1;
            }
        }
        // 普通文本中的特殊字符需要转义
        else if SPECIAL.contains(&chars[i]) {
            out.push('\\');
            out.push(chars[i]);
            i += 1;
        } else {
            out.push(chars[i]);
            i += 1;
        }
    }

    out
}

pub async fn send_message(config: &Config, chat_id: &str, text: &str) -> Result<()> {
    crate::rate_limit::telegram_limiter().acquire().await;
    let mut builder = Client::builder().timeout(Duration::from_secs(30));
    if let Some(proxy) = config.channels.telegram.proxy.as_deref() {
        if let Ok(p) = Proxy::all(proxy) {
            builder = builder.proxy(p);
        }
    }
    let client = builder.build().unwrap_or_else(|_| Client::new());
    let url = format!(
        "{}/bot{}/sendMessage",
        TELEGRAM_API_BASE, config.channels.telegram.token
    );

    let chunks = split_message(text, 4096);
    for (i, chunk) in chunks.iter().enumerate() {
        do_send_message(&client, &url, chat_id, chunk, None).await?;
        if i + 1 < chunks.len() {
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
    }
    Ok(())
}

/// Send a message to a Telegram chat, quoting a specific message when `reply_to_message_id` is set.
/// Only the first chunk of a long message carries the reply reference.
pub async fn send_message_reply(
    config: &Config,
    chat_id: &str,
    text: &str,
    reply_to_message_id: Option<i64>,
) -> Result<()> {
    crate::rate_limit::telegram_limiter().acquire().await;
    let mut builder = Client::builder().timeout(Duration::from_secs(30));
    if let Some(proxy) = config.channels.telegram.proxy.as_deref() {
        if let Ok(p) = Proxy::all(proxy) {
            builder = builder.proxy(p);
        }
    }
    let client = builder.build().unwrap_or_else(|_| Client::new());
    let url = format!(
        "{}/bot{}/sendMessage",
        TELEGRAM_API_BASE, config.channels.telegram.token
    );

    let chunks = split_message(text, 4096);
    for (i, chunk) in chunks.iter().enumerate() {
        // Only quote-reply the first chunk; subsequent chunks are plain follow-ups
        let reply_id = if i == 0 { reply_to_message_id } else { None };
        do_send_message(&client, &url, chat_id, chunk, reply_id).await?;
        if i + 1 < chunks.len() {
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
    }
    Ok(())
}

async fn do_send_message(
    client: &Client,
    url: &str,
    chat_id: &str,
    text: &str,
    reply_to_message_id: Option<i64>,
) -> Result<()> {
    #[derive(Serialize)]
    struct SendMessageRequest {
        chat_id: String,
        text: String,
        parse_mode: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        reply_to_message_id: Option<i64>,
    }

    // Try MarkdownV2 first; fall back to plain text if Telegram rejects the formatting.
    let escaped = escape_markdown_v2(text);
    let request = SendMessageRequest {
        chat_id: chat_id.to_string(),
        text: escaped,
        parse_mode: "MarkdownV2".to_string(),
        reply_to_message_id,
    };

    let response = client
        .post(url)
        .json(&request)
        .send()
        .await
        .map_err(|e| Error::Channel(format!("Failed to send Telegram message: {}", e)))?;

    if response.status().is_success() {
        return Ok(());
    }

    let status = response.status();
    let body = response.text().await.unwrap_or_default();

    // 400 with "can't parse entities" → retry as plain text
    if status.as_u16() == 400 && body.contains("parse") {
        warn!("Telegram MarkdownV2 parse error, retrying as plain text");
        // 直接使用 serde_json 构建请求体，避免构造未使用的 SendMessageRequest 结构体
        let mut plain_body = serde_json::json!({
            "chat_id": chat_id,
            "text": text,
        });
        if let Some(rid) = reply_to_message_id {
            plain_body["reply_to_message_id"] = serde_json::json!(rid);
        }
        let retry = client
            .post(url)
            .json(&plain_body)
            .send()
            .await
            .map_err(|e| Error::Channel(format!("Failed to send Telegram plain message: {}", e)))?;
        if !retry.status().is_success() {
            let err = retry.text().await.unwrap_or_default();
            return Err(Error::Channel(format!(
                "Telegram API error (plain): {}",
                err
            )));
        }
        return Ok(());
    }

    Err(Error::Channel(format!("Telegram API error: {}", body)))
}

/// Split a message into chunks at newline boundaries, respecting a max length.
/// max_len 基于字符数（例如 Telegram 的 4096 字符限制），非字节数。
fn split_message(text: &str, max_len: usize) -> Vec<String> {
    if text.chars().count() <= max_len {
        return vec![text.to_string()];
    }

    let mut chunks = Vec::new();
    let mut remaining = text;

    while !remaining.is_empty() {
        if remaining.chars().count() <= max_len {
            chunks.push(remaining.to_string());
            break;
        }

        // 找到第 max_len 个字符的字节偏移
        let split_at = remaining
            .char_indices()
            .nth(max_len)
            .map(|(i, _)| i)
            .unwrap_or(remaining.len());

        // 在安全边界内尝试按换行符分割
        let split_at = remaining[..split_at]
            .rfind('\n')
            .map(|i| i + 1) // 包含换行符在 chunk 中
            .unwrap_or(split_at);

        chunks.push(remaining[..split_at].to_string());
        remaining = &remaining[split_at..];
    }

    chunks
}

/// Send a media file (photo/audio/video/document) to a Telegram chat.
/// Automatically selects the correct Telegram API method based on file extension.
pub async fn send_media_message(config: &Config, chat_id: &str, file_path: &str) -> Result<()> {
    crate::rate_limit::telegram_limiter().acquire().await;

    let mut builder = Client::builder().timeout(Duration::from_secs(120));
    if let Some(proxy) = config.channels.telegram.proxy.as_deref() {
        if let Ok(p) = Proxy::all(proxy) {
            builder = builder.proxy(p);
        }
    }
    let client = builder.build().unwrap_or_else(|_| Client::new());
    let token = &config.channels.telegram.token;

    let ext = file_path.rsplit('.').next().unwrap_or("").to_lowercase();
    let (method, field) = telegram_method_for_ext(&ext);

    let path = std::path::Path::new(file_path);
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("file")
        .to_string();

    let bytes = tokio::fs::read(path)
        .await
        .map_err(|e| Error::Channel(format!("Failed to read file {}: {}", file_path, e)))?;

    let mime = telegram_mime_for_ext(&ext);
    let part = reqwest::multipart::Part::bytes(bytes)
        .file_name(file_name)
        .mime_str(mime)
        .map_err(|e| Error::Channel(format!("Invalid MIME: {}", e)))?;

    let form = reqwest::multipart::Form::new()
        .text("chat_id", chat_id.to_string())
        .part(field, part);

    let url = format!("{}/bot{}/{}", TELEGRAM_API_BASE, token, method);
    info!(file_path = %file_path, method = %method, "Telegram: sending media");

    let resp = client
        .post(&url)
        .multipart(form)
        .send()
        .await
        .map_err(|e| Error::Channel(format!("Telegram send media failed: {}", e)))?;

    if !resp.status().is_success() {
        let body = resp.text().await.unwrap_or_default();
        return Err(Error::Channel(format!(
            "Telegram send media error: {}",
            body
        )));
    }
    Ok(())
}

fn telegram_method_for_ext(ext: &str) -> (&'static str, &'static str) {
    match ext {
        "jpg" | "jpeg" | "png" | "gif" | "webp" | "bmp" => ("sendPhoto", "photo"),
        "ogg" | "opus" | "mp3" | "wav" | "m4a" | "amr" | "flac" => ("sendAudio", "audio"),
        "mp4" | "mov" | "avi" | "mkv" => ("sendVideo", "video"),
        _ => ("sendDocument", "document"),
    }
}

fn telegram_mime_for_ext(ext: &str) -> &'static str {
    match ext {
        "jpg" | "jpeg" => "image/jpeg",
        "png" => "image/png",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "ogg" | "opus" => "audio/ogg",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "m4a" => "audio/mp4",
        "amr" => "audio/amr",
        "mp4" => "video/mp4",
        "pdf" => "application/pdf",
        _ => "application/octet-stream",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_escape_plain_text() {
        assert_eq!(escape_markdown_v2("hello world"), "hello world");
    }

    #[test]
    fn test_escape_special_chars() {
        let result = escape_markdown_v2("price: $1.99 (sale!)");
        assert!(result.contains("\\."));
        assert!(result.contains("\\!"));
        assert!(result.contains("\\("));
        assert!(result.contains("\\)"));
    }

    #[test]
    fn test_escape_markdown_symbols() {
        let result = escape_markdown_v2("**bold** _italic_");
        assert!(result.contains("\\*"));
        assert!(result.contains("\\_"));
    }

    #[test]
    fn test_split_message_short() {
        let chunks = split_message("hello world", 4096);
        assert_eq!(chunks.len(), 1);
        assert_eq!(chunks[0], "hello world");
    }

    #[test]
    fn test_split_message_long_with_newlines() {
        let line = "a".repeat(100);
        let text = (0..50).map(|_| line.clone()).collect::<Vec<_>>().join("\n");
        let chunks = split_message(&text, 4096);
        assert!(chunks.len() > 1);
        for chunk in &chunks {
            assert!(chunk.len() <= 4096);
            assert!(chunk.ends_with('\n') || chunk == chunks.last().unwrap());
        }
    }

    #[test]
    fn test_split_message_utf8_boundary() {
        // "你好" is 6 bytes (3 bytes per char).
        let text = "你好".repeat(3000); // 6000 chars, 18000 bytes
        let chunks = split_message(&text, 4096);
        assert_eq!(chunks.len(), 2);
        // 第一块应包含 4096 个字符
        assert_eq!(chunks[0].chars().count(), 4096);
        // 第二块应包含剩余的字符
        assert_eq!(chunks[1].chars().count(), 6000 - 4096);
        // 确保在有效字符边界分割（无 panic，有效字符串）
        assert!(String::from_utf8(chunks[0].as_bytes().to_vec()).is_ok());
        assert!(String::from_utf8(chunks[1].as_bytes().to_vec()).is_ok());
    }
}
