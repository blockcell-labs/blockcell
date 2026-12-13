//! NapCat streaming downloader for media download.
//!
//! This module provides the NapCat stream-based download implementation
//! that supports WebSocket connection modes:
//! - ws-client: WebSocket client mode
//! - ws-server: WebSocket server mode

use super::downloader::{MediaDownloader, UnifiedDownloadRequest, UnifiedDownloadResult};
use super::types::{DownloadStrategy, UrlDetectionResult};
use async_trait::async_trait;
use blockcell_core::config::NapCatConfig;
use blockcell_core::{Error, Result};
use std::time::Instant;
use tracing::{debug, info};

/// NapCat streaming downloader.
///
/// Downloads media through NapCat's `download_file_stream` API,
/// which returns file content in Base64-encoded chunks.
pub struct NapCatStreamDownloader {
    config: NapCatConfig,
}

impl NapCatStreamDownloader {
    /// Create a new NapCat stream downloader.
    pub fn new(config: NapCatConfig) -> Self {
        Self { config }
    }
}

#[async_trait]
impl MediaDownloader for NapCatStreamDownloader {
    fn can_handle(&self, url: &str, detection: &UrlDetectionResult) -> bool {
        matches!(
            detection.strategy,
            DownloadStrategy::NapCatStream | DownloadStrategy::NapCatRegular
        ) && !url.starts_with("base64://")
            && !url.starts_with("file:")
    }

    async fn download(&self, request: UnifiedDownloadRequest) -> Result<UnifiedDownloadResult> {
        let start_time = Instant::now();

        // Get the URL to download
        let url = &request.source;

        info!(
            url = %url,
            media_type = request.media_type.as_str(),
            "Starting NapCat stream download"
        );

        // Download via NapCat stream API
        let data = download_via_napcat_stream(url, &self.config).await?;
        if data.len() as u64 > request.config.max_auto_download_size {
            return Err(Error::Channel(format!(
                "Media download exceeds size limit of {} bytes",
                request.config.max_auto_download_size
            )));
        }

        // Determine filename - handle empty string case
        let filename = request
            .filename
            .clone()
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| {
                super::detector::extract_filename_from_url(url).unwrap_or_else(|| {
                    format!("media_{}", chrono::Utc::now().format("%Y%m%d_%H%M%S"))
                })
            });

        // Save to local file
        let local_path = save_to_local(
            &data,
            &filename,
            &request.workspace,
            &request.chat_id,
            &self.config.media_download_dir,
        )
        .await?;

        let duration_ms = start_time.elapsed().as_millis() as u64;

        Ok(UnifiedDownloadResult {
            local_path,
            source_url: request.source.clone(),
            actual_url: url.clone(),
            media_type: request.media_type,
            filename,
            size: data.len(),
            strategy_used: DownloadStrategy::NapCatStream,
            duration_ms,
        })
    }

    fn name(&self) -> &'static str {
        "napcat_stream"
    }
}

/// Download file data via NapCat streaming API.
///
/// This function uses WebSocket streaming API for all modes.
pub async fn download_via_napcat_stream(url: &str, config: &NapCatConfig) -> Result<Vec<u8>> {
    debug!(url = %url, "Starting NapCat stream download");

    let max_bytes = usize::try_from(config.max_auto_download_size).unwrap_or(usize::MAX);
    let data = download_via_ws_stream(url, max_bytes).await?;
    if data.len() as u64 > config.max_auto_download_size {
        return Err(Error::Channel(format!(
            "Media download exceeds size limit of {} bytes",
            config.max_auto_download_size
        )));
    }
    Ok(data)
}

/// Download via WebSocket streaming API.
async fn download_via_ws_stream(url: &str, max_bytes: usize) -> Result<Vec<u8>> {
    use crate::napcat::types::ApiRequest;
    use crate::napcat::websocket::sender::media_api;

    let request = ApiRequest::download_file_stream(url, Some(3), None, None);

    media_api()
        .map_err(Error::Channel)?
        .stream(request, max_bytes)
        .await
        .map_err(|e| Error::Channel(format!("WebSocket stream download failed: {}", e)))
}

/// Save downloaded data to a local file.
///
/// Creates the necessary directory structure and writes the file.
/// Returns the absolute path to the saved file.
pub async fn save_to_local(
    data: &[u8],
    filename: &str,
    workspace: &str,
    chat_id: &str,
    media_download_dir: &str,
) -> Result<String> {
    use chrono::Local;
    use std::path::Path;
    use tokio::io::AsyncWriteExt;

    // Expand workspace path
    let workspace_dir = expand_workspace_path(workspace);

    // Build download directory: downloads/YYYY-MM-DD_USER_or_GROUP_id/
    let date_str = Local::now().format("%Y-%m-%d").to_string();

    // Keep the prefix (user: or group:) for directory naming
    let subdir_name = if chat_id.starts_with("group:") {
        // Group chat: 2026-03-23_GROUP_1083997779
        let id = chat_id.strip_prefix("group:").unwrap_or(chat_id);
        format!(
            "{}_GROUP_{}",
            date_str,
            crate::security::safe_path_component(id)
        )
    } else if chat_id.starts_with("user:") {
        // Private chat: 2026-03-23_USER_123456
        let id = chat_id.strip_prefix("user:").unwrap_or(chat_id);
        format!(
            "{}_USER_{}",
            date_str,
            crate::security::safe_path_component(id)
        )
    } else {
        // Fallback: use chat_id as-is
        format!(
            "{}_{}",
            date_str,
            crate::security::safe_path_component(chat_id)
        )
    };

    let relative_download_dir = crate::security::safe_relative_dir(media_download_dir)?;
    let downloads_dir = Path::new(&workspace_dir)
        .join(relative_download_dir)
        .join(&subdir_name);

    // Create directory if needed
    if !downloads_dir.exists() {
        std::fs::create_dir_all(&downloads_dir)
            .map_err(|e| Error::Tool(format!("Failed to create downloads directory: {}", e)))?;
    }

    let canonical_workspace = std::fs::canonicalize(&workspace_dir)
        .map_err(|e| Error::Tool(format!("Failed to resolve workspace directory: {}", e)))?;
    let canonical_downloads = std::fs::canonicalize(&downloads_dir)
        .map_err(|e| Error::Tool(format!("Failed to resolve downloads directory: {}", e)))?;
    if !canonical_downloads.starts_with(&canonical_workspace) {
        return Err(Error::PermissionDenied(
            "Media download directory resolves outside the workspace".to_string(),
        ));
    }

    // Build file path
    let safe_name = crate::security::unique_media_filename(filename)?;
    let file_path = canonical_downloads.join(safe_name);

    // Write file
    let mut file = tokio::fs::File::create(&file_path)
        .await
        .map_err(|e| Error::Tool(format!("Failed to create file: {}", e)))?;

    file.write_all(data)
        .await
        .map_err(|e| Error::Tool(format!("Failed to write file: {}", e)))?;

    info!(
        file_path = %file_path.display(),
        size = data.len(),
        "File saved successfully"
    );

    Ok(file_path.to_string_lossy().to_string())
}

/// Expand workspace path (~ to home directory).
fn expand_workspace_path(workspace: &str) -> String {
    if workspace.starts_with('~') {
        if let Some(home) = dirs::home_dir() {
            return workspace.replacen('~', home.to_str().unwrap_or(""), 1);
        }
    }
    workspace.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_expand_workspace_path() {
        // Test with ~ expansion
        let expanded = expand_workspace_path("~/Downloads");
        assert!(!expanded.starts_with('~'));

        // Test without expansion
        let not_expanded = expand_workspace_path("/tmp/downloads");
        assert_eq!(not_expanded, "/tmp/downloads");
    }

    #[test]
    fn test_napcat_stream_downloader_can_handle() {
        let config = NapCatConfig::default();
        let downloader = NapCatStreamDownloader::new(config);

        // Can handle HTTP URLs with NapCat stream strategy
        let detection = UrlDetectionResult::simple(
            super::super::types::UrlType::NapCatProxy,
            DownloadStrategy::NapCatStream,
        );
        assert!(downloader.can_handle("http://example.com/file.jpg", &detection));

        // Cannot handle base64 URLs
        let detection = UrlDetectionResult::simple(
            super::super::types::UrlType::Base64Data,
            DownloadStrategy::DecodeBase64,
        );
        assert!(!downloader.can_handle("base64://data", &detection));

        // Cannot handle local file URLs
        let detection = UrlDetectionResult::simple(
            super::super::types::UrlType::LocalPath,
            DownloadStrategy::ReadLocalFile,
        );
        assert!(!downloader.can_handle("file:///tmp/file.jpg", &detection));
    }
}
