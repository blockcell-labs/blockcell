//! Local large-output files and retention; selected by the executable host.
use async_trait::async_trait;
use blockcell_runtime_api::tool_results::ToolResultStoreOps;
use std::{
    io,
    path::{Path, PathBuf},
};

const OUTPUT_ROOT_DIR: &str = ".tool_results";
const LOG_TARGET: &str = "blockcell_agent::response_cache";

pub struct LocalToolResultStore {
    workspace: PathBuf,
}
impl LocalToolResultStore {
    pub fn new(workspace: PathBuf) -> Self {
        Self { workspace }
    }
}

fn validate_component(value: &str) -> io::Result<()> {
    if value.is_empty()
        || value == "."
        || value == ".."
        || value
            .chars()
            .any(|c| !c.is_ascii_alphanumeric() && c != '-' && c != '_')
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid tool result key",
        ));
    }
    Ok(())
}

/// Resolve existing ancestors before comparing a path that may not exist yet.
/// A dangling symlink is an existing resource, not a missing suffix to recreate.
fn resolve_pending_path(path: &Path) -> io::Result<PathBuf> {
    let mut ancestor = path.to_path_buf();
    let mut missing = Vec::new();
    loop {
        match std::fs::canonicalize(&ancestor) {
            Ok(mut resolved) => {
                for component in missing.iter().rev() {
                    resolved.push(component);
                }
                return Ok(resolved);
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                match std::fs::symlink_metadata(&ancestor) {
                    Ok(_) => return Err(error),
                    Err(metadata_error) if metadata_error.kind() == io::ErrorKind::NotFound => {}
                    Err(metadata_error) => return Err(metadata_error),
                }
                missing.push(ancestor.file_name().ok_or(error)?.to_os_string());
                ancestor = ancestor
                    .parent()
                    .filter(|parent| !parent.as_os_str().is_empty())
                    .unwrap_or_else(|| Path::new("."))
                    .to_path_buf();
            }
            Err(error) => return Err(error),
        }
    }
}

#[async_trait]
impl ToolResultStoreOps for LocalToolResultStore {
    async fn persist(
        &self,
        content: &str,
        session_directory: &str,
        tool_id: &str,
        call_uuid: &str,
    ) -> io::Result<PathBuf> {
        validate_component(session_directory)?;
        validate_component(tool_id)?;
        validate_component(call_uuid)?;
        let persistence_dir = self
            .workspace
            .join(OUTPUT_ROOT_DIR)
            .join(session_directory)
            .join(format!("{tool_id}_{call_uuid}"));
        // Resolve aliases consistently even when the session or workspace is
        // still lazy. Include the final file so directory and output symlinks
        // cannot bypass the workspace boundary.
        let output = persistence_dir.join("output.txt");
        let output_canonical = resolve_pending_path(&output)?;
        let workspace_canonical = resolve_pending_path(&self.workspace)?;
        if !output_canonical.starts_with(&workspace_canonical) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Path traversal detected: directory escapes workspace",
            ));
        }
        tokio::fs::create_dir_all(&persistence_dir).await?;
        tokio::fs::write(&output, content).await?;
        Ok(output)
    }

    async fn recall(
        &self,
        session_directory: &str,
        tool_id: &str,
        call_uuid: Option<&str>,
    ) -> io::Result<Option<String>> {
        validate_component(session_directory)?;
        validate_component(tool_id)?;
        let session_dir = self.workspace.join(OUTPUT_ROOT_DIR).join(session_directory);
        let output = if let Some(uuid) = call_uuid {
            validate_component(uuid)?;
            session_dir
                .join(format!("{tool_id}_{uuid}"))
                .join("output.txt")
        } else {
            let mut entries = match tokio::fs::read_dir(&session_dir).await {
                Ok(entries) => entries,
                Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
                Err(error) => return Err(error),
            };
            let mut candidates = Vec::new();
            let prefix = format!("{tool_id}_");
            // Legacy recall keeps any candidates collected before an entry
            // enumeration error, as the original best-effort reader did.
            while let Ok(Some(entry)) = entries.next_entry().await {
                if !entry.file_name().to_string_lossy().starts_with(&prefix) {
                    continue;
                }
                let output = entry.path().join("output.txt");
                if tokio::fs::metadata(&output).await.is_ok() {
                    if let Ok(metadata) = entry.metadata().await {
                        if let Ok(modified) = metadata.modified() {
                            candidates.push((modified, output));
                        }
                    }
                }
            }
            candidates.sort_by_key(|candidate| std::cmp::Reverse(candidate.0));
            match candidates.into_iter().next() {
                Some((_, output)) => output,
                None => return Ok(None),
            }
        };
        match tokio::fs::read_to_string(output).await {
            Ok(content) => Ok(Some(content)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }
    async fn cleanup(&self, max_age_days: i64, max_entries_per_session: usize) -> (usize, usize) {
        let workspace_dir = &self.workspace;
        let tool_results_dir = workspace_dir.join(OUTPUT_ROOT_DIR);
        if !tool_results_dir.exists() {
            return (0, 0);
        }

        let now = std::time::SystemTime::now();
        let cutoff = now - std::time::Duration::from_secs((max_age_days * 86400) as u64);

        let mut removed_entries: usize = 0;
        let mut removed_dirs: usize = 0;

        // 遍历每个会话目录
        let mut session_dirs: Vec<std::path::PathBuf> = Vec::new();
        if let Ok(mut entries) = tokio::fs::read_dir(&tool_results_dir).await {
            while let Ok(Some(entry)) = entries.next_entry().await {
                if entry.path().is_dir() {
                    session_dirs.push(entry.path());
                }
            }
        }

        for session_dir in &session_dirs {
            // 收集该会话下的所有条目目录及其修改时间
            let mut entries: Vec<(std::path::PathBuf, std::time::SystemTime)> = Vec::new();
            if let Ok(mut dir_entries) = tokio::fs::read_dir(session_dir).await {
                while let Ok(Some(entry)) = dir_entries.next_entry().await {
                    let path = entry.path();
                    if !path.is_dir() {
                        continue;
                    }
                    // 检查是否有 output.txt
                    if !path.join("output.txt").exists() {
                        continue;
                    }
                    if let Ok(meta) = entry.metadata().await {
                        if let Ok(modified) = meta.modified() {
                            entries.push((path, modified));
                            continue;
                        }
                    }
                    // 无法获取元数据时用 epoch 作为保守估计
                    entries.push((path, std::time::UNIX_EPOCH));
                }
            }

            if entries.is_empty() {
                continue;
            }

            // 按修改时间降序排列（最新的在前）
            entries.sort_by_key(|b| std::cmp::Reverse(b.1));

            // 阶段 1：TTL 过期清理
            let mut kept: Vec<&(std::path::PathBuf, std::time::SystemTime)> = Vec::new();
            for entry in &entries {
                if entry.1 < cutoff {
                    // 过期：删除
                    if let Err(e) = tokio::fs::remove_dir_all(&entry.0).await {
                        tracing::warn!(
                            target: LOG_TARGET,
                            path = %entry.0.display(),
                            error = %e,
                            "[tool_results cleanup] 删除过期条目目录失败"
                        );
                    } else {
                        removed_entries += 1;
                    }
                } else {
                    kept.push(entry);
                }
            }

            // 阶段 2：每会话上限清理（保留最新的 max_entries_per_session 个）
            if kept.len() > max_entries_per_session {
                for entry in kept.iter().skip(max_entries_per_session) {
                    if let Err(e) = tokio::fs::remove_dir_all(&entry.0).await {
                        tracing::warn!(
                            target: LOG_TARGET,
                            path = %entry.0.display(),
                            error = %e,
                            "[tool_results cleanup] 删除超限条目目录失败"
                        );
                    } else {
                        removed_entries += 1;
                    }
                }
            }

            // 阶段 3：如果会话目录为空，删除它
            if let Ok(mut remaining) = tokio::fs::read_dir(session_dir).await {
                if remaining.next_entry().await.ok().flatten().is_none() {
                    if let Err(e) = tokio::fs::remove_dir(session_dir).await {
                        tracing::warn!(
                            target: LOG_TARGET,
                            dir = %session_dir.display(),
                            error = %e,
                            "[tool_results cleanup] 删除空会话目录失败"
                        );
                    } else {
                        removed_dirs += 1;
                    }
                }
            }
        }

        if removed_entries > 0 || removed_dirs > 0 {
            tracing::info!(
                target: LOG_TARGET,
                removed_entries,
                removed_dirs,
                max_age_days,
                max_entries_per_session,
                "[tool_results cleanup] 清理完成"
            );
        }

        (removed_entries, removed_dirs)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[tokio::test]
    async fn aliased_existing_and_lazy_roots_allow_new_sessions_without_retargeting_output() {
        use std::os::unix::fs::symlink;
        let fixture = tempfile::tempdir().unwrap();
        let real = fixture.path().join("real");
        std::fs::create_dir(&real).unwrap();
        let alias = fixture.path().join("alias");
        symlink(&real, &alias).unwrap();
        for root in [alias.clone(), alias.join("lazy-workspace")] {
            let store = LocalToolResultStore::new(root.clone());
            for session in ["session_a", "session_b"] {
                let expected = root
                    .join(".tool_results")
                    .join(session)
                    .join("call_uuid/output.txt");
                let output = store
                    .persist("original🦀\r\n", session, "call", "uuid")
                    .await
                    .unwrap();
                assert_eq!(
                    output, expected,
                    "normalization must not retarget the returned output identity"
                );
                assert_eq!(std::fs::read(output).unwrap(), "original🦀\r\n".as_bytes());
                assert_eq!(
                    store
                        .recall(session, "call", Some("uuid"))
                        .await
                        .unwrap()
                        .as_deref(),
                    Some("original🦀\r\n")
                );
            }
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn existing_directory_symlinks_outside_workspace_are_rejected_before_writing() {
        use std::os::unix::fs::symlink;
        let fixture = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        for level in ["tool-results", "session", "invocation"] {
            let workspace = fixture.path().join(level);
            std::fs::create_dir(&workspace).unwrap();
            let link = match level {
                "tool-results" => workspace.join(".tool_results"),
                "session" => workspace.join(".tool_results/session"),
                "invocation" => workspace.join(".tool_results/session/call_uuid"),
                _ => unreachable!(),
            };
            std::fs::create_dir_all(link.parent().unwrap()).unwrap();
            symlink(outside.path(), &link).unwrap();
            let store = LocalToolResultStore::new(workspace);
            let error = store
                .persist("must not escape", "session", "call", "uuid")
                .await
                .unwrap_err();
            assert_eq!(
                error.kind(),
                io::ErrorKind::PermissionDenied,
                "link at {level}"
            );
            assert!(std::fs::read_dir(outside.path()).unwrap().next().is_none());
            assert!(std::fs::symlink_metadata(link)
                .unwrap()
                .file_type()
                .is_symlink());
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn dangling_directory_symlinks_are_errors_not_missing_suffixes() {
        use std::os::unix::fs::symlink;
        let fixture = tempfile::tempdir().unwrap();
        let workspace = fixture.path().join("workspace");
        std::fs::create_dir(&workspace).unwrap();
        let destination = fixture.path().join("missing-target");
        let link = workspace.join(".tool_results");
        symlink(&destination, &link).unwrap();
        let store = LocalToolResultStore::new(workspace);
        let error = store
            .persist("must not follow", "session", "call", "uuid")
            .await
            .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::NotFound);
        assert!(!destination.exists());
        assert!(std::fs::symlink_metadata(link)
            .unwrap()
            .file_type()
            .is_symlink());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn existing_output_symlink_cannot_overwrite_bytes_outside_workspace() {
        use std::os::unix::fs::symlink;
        let fixture = tempfile::tempdir().unwrap();
        let workspace = fixture.path().join("workspace");
        let output = workspace.join(".tool_results/session/call_uuid/output.txt");
        std::fs::create_dir_all(output.parent().unwrap()).unwrap();
        let outside = fixture.path().join("outside.txt");
        std::fs::write(&outside, "untouched🦀\r\n").unwrap();
        symlink(&outside, &output).unwrap();
        let store = LocalToolResultStore::new(workspace);
        let error = store
            .persist("must not overwrite", "session", "call", "uuid")
            .await
            .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
        assert_eq!(
            std::fs::read(outside).unwrap(),
            "untouched🦀\r\n".as_bytes()
        );
        assert!(std::fs::symlink_metadata(output)
            .unwrap()
            .file_type()
            .is_symlink());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn legacy_recall_uses_newest_directory_but_exact_missing_never_falls_back() {
        let root = tempfile::tempdir().unwrap();
        let store = LocalToolResultStore::new(root.path().to_path_buf());
        let old = store
            .persist("older", "session", "call", "old")
            .await
            .unwrap();
        let new = store
            .persist("newer", "session", "call", "new")
            .await
            .unwrap();
        for (path, seconds) in [(old, 1_000), (new, 2_000)] {
            let directory = std::fs::File::open(path.parent().unwrap()).unwrap();
            directory
                .set_times(
                    std::fs::FileTimes::new().set_modified(
                        std::time::UNIX_EPOCH + std::time::Duration::from_secs(seconds),
                    ),
                )
                .unwrap();
        }
        assert_eq!(
            store
                .recall("session", "call", None)
                .await
                .unwrap()
                .as_deref(),
            Some("newer")
        );
        assert_eq!(
            store
                .recall("session", "call", Some("old"))
                .await
                .unwrap()
                .as_deref(),
            Some("older")
        );
        assert_eq!(
            store
                .recall("session", "call", Some("missing"))
                .await
                .unwrap(),
            None
        );
        assert_eq!(
            store.recall("other_session", "call", None).await.unwrap(),
            None
        );
        assert!(store.recall("../session", "call", None).await.is_err());
    }

    #[tokio::test]
    async fn selected_root_preserves_bytes_and_rejects_traversal_without_writing() {
        let fixture = tempfile::tempdir().unwrap();
        let root = fixture.path().join("selected");
        let store = LocalToolResultStore::new(root.clone());
        assert!(!root.exists(), "constructing the backend must stay lazy");
        let path = store
            .persist("原始🦀\r\n", "session_a", "call", "invocation_a")
            .await
            .unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), "原始🦀\r\n".as_bytes());
        let other = store
            .persist("other", "session_b", "call", "invocation_a")
            .await
            .unwrap();
        assert_ne!(path, other);
        assert_eq!(std::fs::read(&path).unwrap(), "原始🦀\r\n".as_bytes());
        assert!(store
            .persist("escape", "../outside", "call", "id")
            .await
            .is_err());
        assert!(!fixture.path().join("outside").exists());
    }
    #[tokio::test]
    async fn test_cleanup_tool_results_empty_dir() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let tool_results = tmp.path().join(".tool_results");
        // 空目录或无目录都应返回 (0, 0)
        let (entries, dirs) = LocalToolResultStore::new(tmp.path().to_path_buf())
            .cleanup(7, 50)
            .await;
        assert_eq!(entries, 0);
        assert_eq!(dirs, 0);
        let _ = tool_results; // 未创建时也无错误
    }

    #[tokio::test]
    async fn test_cleanup_tool_results_removes_old_entries() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let session_dir = tmp
            .path()
            .join(".tool_results")
            .join("test_session_abc12345");
        let entry_dir = session_dir.join("tool_call_old_entry");
        tokio::fs::create_dir_all(&entry_dir).await.unwrap();
        tokio::fs::write(entry_dir.join("output.txt"), "old content")
            .await
            .unwrap();

        // 使用 TTL=0 天（立即清理所有条目）
        let (entries, _) = LocalToolResultStore::new(tmp.path().to_path_buf())
            .cleanup(0, 50)
            .await;
        assert!(entries >= 1, "应删除过期条目，实际删除: {entries}");

        // 条目目录应已删除
        assert!(!entry_dir.exists(), "过期条目目录应已删除");
    }

    #[tokio::test]
    async fn test_cleanup_tool_results_respects_max_entries() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let session_dir = tmp
            .path()
            .join(".tool_results")
            .join("test_session_def12345");
        // 创建 5 个条目
        for i in 0..5 {
            let entry_dir = session_dir.join(format!("tool_call_{i}_uuid{i}"));
            tokio::fs::create_dir_all(&entry_dir).await.unwrap();
            tokio::fs::write(entry_dir.join("output.txt"), format!("content {i}"))
                .await
                .unwrap();
        }
        // 限制为 2 个条目，TTL=365 天（不过期）
        let (removed, _) = LocalToolResultStore::new(tmp.path().to_path_buf())
            .cleanup(365, 2)
            .await;
        assert_eq!(removed, 3, "应删除超限的 3 个条目");

        // 验证只剩下 2 个条目
        let mut count = 0;
        if let Ok(mut entries) = tokio::fs::read_dir(&session_dir).await {
            while let Ok(Some(_)) = entries.next_entry().await {
                count += 1;
            }
        }
        assert_eq!(count, 2, "应保留 2 个条目");
    }
}
