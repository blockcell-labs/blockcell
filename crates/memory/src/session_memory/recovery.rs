//! Session Memory 恢复机制
//!
//! 提供 Post-Compact 恢复和等待提取完成的功能。

use crate::memory_event;
use crate::token::estimate_tokens;
use blockcell_runtime_api::memory_io::{ExtractionKey, MemoryIoHandle};
use std::path::{Path, PathBuf};
use tokio::time::{timeout, Duration};

/// 获取 Session Memory 目录路径
pub fn get_session_memory_dir(workspace_dir: &Path, session_id: &str) -> PathBuf {
    use blockcell_core::session_file_stem;
    workspace_dir
        .join("sessions")
        .join(session_file_stem(session_id))
}

/// 获取 Session Memory 文件路径
pub fn get_session_memory_path(workspace_dir: &Path, session_id: &str) -> PathBuf {
    get_session_memory_dir(workspace_dir, session_id).join("memory.md")
}

pub use wait_for_session_memory_extraction_with_timeout as wait_for_session_memory_extraction;

/// Wait for the extraction marker to clear. On timeout, recovery uses the current notes.
pub async fn wait_for_session_memory_extraction_with_timeout(
    memory_io: &MemoryIoHandle,
    session_id: &str,
    extraction_started_at: Option<std::time::Instant>,
    wait_timeout_ms: u64,
    stale_threshold_ms: u64,
) -> std::io::Result<()> {
    let Some(started_at) = extraction_started_at else {
        return Ok(());
    };
    let elapsed = started_at.elapsed();
    let remaining = Duration::from_millis(wait_timeout_ms).saturating_sub(elapsed);
    if remaining.is_zero() && elapsed > Duration::from_millis(stale_threshold_ms) {
        tracing::warn!("[session_memory] extraction is stale, using current notes");
        return Ok(());
    }

    let key = ExtractionKey::Session(session_id.to_owned());
    match timeout(remaining, wait_for_marker_removal(memory_io, &key)).await {
        Ok(result) => result,
        Err(_) => {
            tracing::warn!(
                wait_timeout_ms,
                "[session_memory] extraction wait timed out, using current notes"
            );
            Ok(())
        }
    }
}

async fn wait_for_marker_removal(
    memory_io: &MemoryIoHandle,
    key: &ExtractionKey,
) -> std::io::Result<()> {
    loop {
        let memory_io = memory_io.clone();
        let key = key.clone();
        let exists = blockcell_core::blocking::spawn_blocking(move || {
            memory_io.extraction_marker_exists(&key)
        })
        .await
        .map_err(std::io::Error::other)??;
        if !exists {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    Ok(())
}

/// 获取 Session Memory 内容用于 Compact
///
/// 如果内容为空或不存在，返回模板。
pub async fn get_session_memory_content_for_compact(
    memory_io: &MemoryIoHandle,
    session_id: &str,
    template: &str,
    max_tokens: usize,
) -> Result<String, std::io::Error> {
    // 读取文件内容
    let memory_io = memory_io.clone();
    let session_id = session_id.to_owned();
    let content = match blockcell_core::blocking::spawn_blocking(move || {
        memory_io.read_session_summary(&session_id)
    })
    .await
    .map_err(std::io::Error::other)?
    {
        Ok(Some(c)) => c,
        Ok(None) => {
            // 文件不存在，返回模板
            return Ok(template.to_string());
        }
        Err(e) => return Err(e),
    };

    // 检查是否为空
    if super::template::is_session_memory_empty(&content) {
        return Ok(template.to_string());
    }

    // 检查是否需要截断
    let (truncated, was_truncated) =
        super::template::truncate_session_memory_for_compact(&content, max_tokens);

    if was_truncated {
        tracing::info!(
            original_tokens = estimate_tokens(&content),
            max_tokens = max_tokens,
            "[session_memory] truncated for compact"
        );
    }

    // 记录 Layer 3 加载事件
    let content_length = truncated.len();
    let line_count = truncated.lines().count() as u64;
    let section_count = truncated.matches("## ").count() as u64;
    memory_event!(layer3, loaded, content_length, line_count, section_count);

    Ok(truncated)
}

/// 创建 Session Memory 恢复上下文
///
/// 用于 Post-Compact 阶段恢复 Session Memory 信息。
///
/// ## 设计意图 (Layer 4 - Post-Compact 恢复)
/// 根据 7 层记忆系统设计文档，Post-Compact 阶段需要：
/// 1. 文件恢复 - 恢复最近读取的文件内容
/// 2. 技能恢复 - 恢复已加载的技能状态
/// 3. Session Memory 恢复 - 恢复会话摘要信息
///
/// 此结构体用于实现第 3 项。当前为预留接口，待后续集成。
#[allow(dead_code)]
pub struct SessionMemoryRecoveryContext {
    /// Session Memory 文件路径
    pub memory_path: PathBuf,
    /// 当前内容（已截断）
    pub content: String,
    /// 是否为模板（无实际内容）
    pub is_template: bool,
    /// 提取开始时间
    pub extraction_started_at: Option<std::time::Instant>,
}

impl SessionMemoryRecoveryContext {
    /// 创建恢复上下文
    ///
    /// 已集成到 Compact 流程：通过 `SessionMemoryRecoveryHook` 在 Post-Compact 阶段调用。
    #[allow(dead_code)]
    pub async fn create(
        memory_io: &MemoryIoHandle,
        session_id: &str,
        template: &str,
        max_tokens: usize,
        extraction_started_at: Option<std::time::Instant>,
        extraction_wait_timeout_ms: u64,
        extraction_stale_threshold_ms: u64,
    ) -> Result<Self, std::io::Error> {
        let memory_path = memory_io
            .session_edit_location(session_id)
            .map_err(std::io::Error::other)?
            .file;

        // 等待提取完成（使用可配置超时）
        wait_for_session_memory_extraction_with_timeout(
            memory_io,
            session_id,
            extraction_started_at,
            extraction_wait_timeout_ms,
            extraction_stale_threshold_ms,
        )
        .await?;

        // 获取内容
        let content =
            get_session_memory_content_for_compact(memory_io, session_id, template, max_tokens)
                .await?;

        // 判断是否为模板
        let is_template = content == template;

        Ok(Self {
            memory_path,
            content,
            is_template,
            extraction_started_at,
        })
    }

    /// 生成 Post-Compact 恢复消息
    ///
    /// 已集成到 `PostCompactResult::NeedRecovery`：当 Compact 完成后，
    /// 通过 `SessionMemoryRecoveryHook` 将恢复消息注入到对话历史中。
    #[allow(dead_code)]
    pub fn generate_recovery_message(&self) -> String {
        if self.is_template {
            // 无实际内容，提供简化恢复信息
            format!(
                "Session Memory file created at {} but contains no content yet.\n\
                 The session is fresh or no significant information accumulated.",
                self.memory_path.display()
            )
        } else {
            // 有内容，提供完整恢复信息
            format!(
                "## Session Memory Recovery\n\n\
                 Session Memory file: {}\n\n\
                 ```markdown\n{}\n```",
                self.memory_path.display(),
                self.content
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use blockcell_storage::memory_io::LocalMemoryIo;
    use std::path::Path;
    use tokio::fs;

    fn fixture_io(root: &Path) -> MemoryIoHandle {
        std::sync::Arc::new(LocalMemoryIo::new(root.to_path_buf(), root.to_path_buf()))
    }

    #[tokio::test]
    async fn recovery_reads_selected_summary_and_preserves_non_missing_errors() {
        let temp = tempfile::tempdir().unwrap();
        let memory_io = fixture_io(temp.path());
        let memory = get_session_memory_path(temp.path(), "selected-session");
        fs::create_dir_all(memory.parent().unwrap()).await.unwrap();
        fs::write(&memory, "# Current State\nSelected backend notes")
            .await
            .unwrap();
        assert_eq!(
            get_session_memory_content_for_compact(
                &memory_io,
                "selected-session",
                "fallback",
                12000
            )
            .await
            .unwrap(),
            "# Current State\nSelected backend notes"
        );
        fs::write(&memory, "# Session Title\n_Template only_\n")
            .await
            .unwrap();
        assert_eq!(
            get_session_memory_content_for_compact(
                &memory_io,
                "selected-session",
                "fallback",
                12000
            )
            .await
            .unwrap(),
            "fallback"
        );
        fs::write(&memory, [0xff]).await.unwrap();
        assert_eq!(
            get_session_memory_content_for_compact(
                &memory_io,
                "selected-session",
                "fallback",
                12000
            )
            .await
            .unwrap_err()
            .kind(),
            std::io::ErrorKind::InvalidData
        );
    }

    #[tokio::test]
    async fn regression_noop_extraction_finishes_without_touching_memory() {
        let session = tempfile::tempdir().unwrap();
        let memory_io = fixture_io(session.path());
        let memory = get_session_memory_path(session.path(), "test-session");
        fs::create_dir_all(memory.parent().unwrap()).await.unwrap();
        let marker = memory.with_file_name(".extraction_pending");
        fs::write(&memory, "unchanged").await.unwrap();
        fs::write(&marker, "pending").await.unwrap();
        let wait = wait_for_session_memory_extraction_with_timeout(
            &memory_io,
            "test-session",
            Some(std::time::Instant::now()),
            10_000,
            30_000,
        );
        tokio::pin!(wait);
        assert!(timeout(Duration::from_millis(20), &mut wait).await.is_err());
        fs::remove_file(marker).await.unwrap();
        timeout(Duration::from_secs(2), wait)
            .await
            .unwrap()
            .unwrap();
    }

    #[test]
    fn test_get_session_memory_path() {
        let workspace = Path::new("/workspace");
        let path = get_session_memory_path(workspace, "test-session");
        // Check path components instead of string representation (platform-independent)
        assert!(path.ends_with("memory.md"));
        assert!(path.to_str().unwrap().contains("sessions"));
        assert!(path.to_str().unwrap().contains("test-session"));
    }

    #[tokio::test]
    async fn pending_extraction_timeout_preserves_current_notes_and_marker() {
        let session = tempfile::tempdir().unwrap();
        let memory_io = fixture_io(session.path());
        let memory = get_session_memory_path(session.path(), "test-session");
        fs::create_dir_all(memory.parent().unwrap()).await.unwrap();
        let marker = memory.with_file_name(".extraction_pending");
        fs::write(&marker, "pending").await.unwrap();
        let started_at = std::time::Instant::now();
        fs::write(&memory, "current notes").await.unwrap();
        let wait = wait_for_session_memory_extraction_with_timeout(
            &memory_io,
            "test-session",
            Some(started_at),
            200,
            30_000,
        );
        tokio::pin!(wait);
        assert!(timeout(Duration::from_millis(20), &mut wait).await.is_err());
        timeout(Duration::from_secs(2), wait)
            .await
            .unwrap()
            .unwrap();
        assert!(fs::try_exists(marker).await.unwrap());
        assert_eq!(fs::read_to_string(&memory).await.unwrap(), "current notes");
    }

    #[test]
    fn test_get_session_memory_dir() {
        let workspace = Path::new("/workspace");
        let dir = get_session_memory_dir(workspace, "test-session");
        // Check path components instead of string representation (platform-independent)
        assert!(dir.to_str().unwrap().contains("sessions"));
        assert!(dir.to_str().unwrap().contains("test-session"));
    }

    #[tokio::test]
    async fn test_get_session_memory_content_for_compact_empty() {
        let template = "# Session Title\n_A title._\n";
        let temp = tempfile::tempdir().unwrap();
        let memory_io = fixture_io(temp.path());
        let content =
            get_session_memory_content_for_compact(&memory_io, "missing-session", template, 12000)
                .await
                .unwrap();

        assert_eq!(content, template);
    }

    #[test]
    fn test_recovery_context_generate_message_template() {
        let ctx = SessionMemoryRecoveryContext {
            memory_path: PathBuf::from("/workspace/sessions/test/memory.md"),
            content: "# Session Title\n_A title._\n".to_string(),
            is_template: true,
            extraction_started_at: None,
        };

        let msg = ctx.generate_recovery_message();
        assert!(msg.contains("no content yet"));
    }

    #[test]
    fn test_recovery_context_generate_message_with_content() {
        let ctx = SessionMemoryRecoveryContext {
            memory_path: PathBuf::from("/workspace/sessions/test/memory.md"),
            content: "# Session Title\nMy Session\n\n# Current State\nWorking\n".to_string(),
            is_template: false,
            extraction_started_at: None,
        };

        let msg = ctx.generate_recovery_message();
        assert!(msg.contains("Session Memory Recovery"));
        assert!(msg.contains("My Session"));
    }
}
