//! Git worktree mechanism adapter; subagent policy stays in Agent.
use blockcell_core::Result;
use blockcell_runtime_api::workspace_isolation::{
    WorkspaceIsolationLeaseHandle, WorkspaceIsolationLeaseOps, WorkspaceIsolationOps,
};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};
use tracing::{info, warn};

pub struct GitWorkspaceIsolation;

struct GitWorkspaceIsolationLease {
    workspace: PathBuf,
    task_id: String,
    working_dir: PathBuf,
}

#[cfg(test)]
mod tests {
    use super::*;

    struct ScriptedCleanup {
        outputs: std::sync::Mutex<std::collections::VecDeque<std::io::Result<CleanupOutput>>>,
        calls: std::sync::Mutex<Vec<(PathBuf, Vec<String>)>>,
    }

    impl ScriptedCleanup {
        fn new(outputs: Vec<std::io::Result<CleanupOutput>>) -> Self {
            Self {
                outputs: std::sync::Mutex::new(outputs.into()),
                calls: std::sync::Mutex::new(Vec::new()),
            }
        }
        fn commands(&self) -> Vec<Vec<String>> {
            self.calls
                .lock()
                .unwrap()
                .iter()
                .map(|(_, args)| args.clone())
                .collect()
        }
    }

    fn clean_output() -> std::io::Result<CleanupOutput> {
        Ok(CleanupOutput {
            success: true,
            stdout: Vec::new(),
        })
    }

    fn failure_output(io_error: bool) -> std::io::Result<CleanupOutput> {
        if io_error {
            Err(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "fixture command unavailable",
            ))
        } else {
            Ok(CleanupOutput {
                success: false,
                stdout: Vec::new(),
            })
        }
    }

    #[async_trait::async_trait]
    impl WorktreeCleanupRunner for ScriptedCleanup {
        async fn run(&self, directory: &Path, args: &[&str]) -> std::io::Result<CleanupOutput> {
            self.calls.lock().unwrap().push((
                directory.to_path_buf(),
                args.iter().map(|arg| (*arg).to_string()).collect(),
            ));
            // Record unexpected extra commands rather than panic before the regression assertion.
            self.outputs
                .lock()
                .unwrap()
                .pop_front()
                .unwrap_or_else(clean_output)
        }
    }

    #[tokio::test]
    async fn cleanup_status_failure_preserves_worktree_and_branch() {
        for io_error in [false, true] {
            let runner = ScriptedCleanup::new(vec![failure_output(io_error)]);
            cleanup_worktree_with(&runner, Path::new("virtual-workspace"), "task").await;
            assert_eq!(
                runner.commands(),
                vec![vec!["status".to_string(), "--porcelain".to_string()]],
                "status failure must not authorize worktree or branch removal"
            );
        }
    }

    #[tokio::test]
    async fn cleanup_remove_failure_preserves_branch() {
        for io_error in [false, true] {
            let runner = ScriptedCleanup::new(vec![clean_output(), failure_output(io_error)]);
            cleanup_worktree_with(&runner, Path::new("virtual-workspace"), "task").await;
            let commands = runner.commands();
            assert_eq!(
                commands.len(),
                2,
                "failed worktree removal must not authorize branch deletion"
            );
            assert_eq!(commands[1][..2], ["worktree", "remove"]);
        }
    }

    #[tokio::test]
    async fn cleanup_dirty_worktree_is_preserved_without_remove_commands() {
        let runner = ScriptedCleanup::new(vec![Ok(CleanupOutput {
            success: true,
            stdout: b" M modified-file\n".to_vec(),
        })]);
        cleanup_worktree_with(&runner, Path::new("virtual-workspace"), "task").await;
        assert_eq!(runner.commands().len(), 1);
    }

    #[tokio::test]
    async fn cleanup_clean_success_preserves_command_order_and_resource_identity() {
        let runner = ScriptedCleanup::new(vec![clean_output(), clean_output(), clean_output()]);
        let workspace = Path::new("virtual-workspace");
        cleanup_worktree_with(&runner, workspace, "task").await;
        let calls = runner.calls.lock().unwrap();
        assert_eq!(calls.len(), 3);
        assert_eq!(calls[0].0, worktree_path(workspace, "task"));
        assert_eq!(calls[1].0, workspace);
        assert_eq!(calls[2].0, workspace);
        assert_eq!(
            calls[1].1,
            vec![
                "worktree".to_string(),
                "remove".to_string(),
                worktree_path(workspace, "task").display().to_string()
            ]
        );
        assert_eq!(
            calls[2].1,
            vec![
                "branch".to_string(),
                "-D".to_string(),
                "agent-task".to_string()
            ]
        );
    }

    #[test]
    fn worktree_identity_preserves_existing_task_prefix_and_workspace_location() {
        let task = "1234567890abcdef-extra";
        assert_eq!(worktree_name(task), "agent-1234567890abcdef");
        assert_eq!(worktree_name("short"), "agent-short");
        assert_eq!(
            worktree_path(Path::new("workspace"), task),
            Path::new("workspace").join(".claude/worktrees/agent-1234567890abcdef")
        );
    }

    #[tokio::test]
    async fn nested_detection_uses_gitdir_marker_without_running_git() {
        let temp = tempfile::tempdir().unwrap();
        let adapter = GitWorkspaceIsolation;
        assert!(!adapter.is_isolated(temp.path()).await);
        let marker = temp.path().join(".git");
        tokio::fs::create_dir(&marker).await.unwrap();
        assert!(!adapter.is_isolated(temp.path()).await);
        tokio::fs::remove_dir(&marker).await.unwrap();
        tokio::fs::write(&marker, "gitdir: /fixture/main/.git/worktrees/agent\n")
            .await
            .unwrap();
        assert!(adapter.is_isolated(temp.path()).await);
        tokio::fs::write(&marker, "not-a-gitdir-marker")
            .await
            .unwrap();
        assert!(!adapter.is_isolated(temp.path()).await);
    }
}

#[async_trait::async_trait]
impl WorkspaceIsolationOps for GitWorkspaceIsolation {
    async fn is_isolated(&self, workspace: &Path) -> bool {
        is_in_worktree(workspace).await
    }
    async fn create(
        &self,
        workspace: &Path,
        task_id: &str,
    ) -> Result<WorkspaceIsolationLeaseHandle> {
        let working_dir = create_worktree(workspace, task_id).await?;
        Ok(Arc::new(GitWorkspaceIsolationLease {
            workspace: workspace.to_path_buf(),
            task_id: task_id.to_owned(),
            working_dir,
        }))
    }
}

#[async_trait::async_trait]
impl WorkspaceIsolationLeaseOps for GitWorkspaceIsolationLease {
    fn working_dir(&self) -> &Path {
        &self.working_dir
    }
    async fn release(&self) {
        cleanup_worktree(&self.workspace, &self.task_id).await;
    }
}

/// Detect if the workspace is already inside a git worktree.
async fn is_in_worktree(workspace: &std::path::Path) -> bool {
    let git_file = workspace.join(".git");
    if !tokio::fs::try_exists(&git_file).await.unwrap_or(false) {
        return false;
    }
    tokio::fs::read_to_string(&git_file)
        .await
        .is_ok_and(|content| content.starts_with("gitdir:"))
}

fn worktree_name(task_id: &str) -> String {
    format!("agent-{}", &task_id[..16.min(task_id.len())])
}

fn worktree_path(workspace: &std::path::Path, task_id: &str) -> PathBuf {
    workspace
        .join(".claude")
        .join("worktrees")
        .join(worktree_name(task_id))
}

/// Create a git worktree for isolated agent execution.
async fn create_worktree(workspace: &std::path::Path, task_id: &str) -> Result<PathBuf> {
    let worktree_name = worktree_name(task_id);
    let worktree_path = worktree_path(workspace, task_id);
    let worktree_parent = worktree_path.parent().ok_or_else(|| {
        blockcell_core::Error::Other(format!(
            "Invalid worktree path: {}",
            worktree_path.display()
        ))
    })?;
    tokio::fs::create_dir_all(worktree_parent)
        .await
        .map_err(blockcell_core::Error::Io)?;

    let output = blockcell_core::background::async_command("git")
        .args([
            "worktree",
            "add",
            "-b",
            &worktree_name,
            &worktree_path.display().to_string(),
        ])
        .current_dir(workspace)
        .output()
        .await
        .map_err(blockcell_core::Error::Io)?;
    if !output.status.success() {
        return Err(blockcell_core::Error::Other(format!(
            "Failed to create worktree: {}",
            String::from_utf8_lossy(&output.stderr)
        )));
    }
    info!(
        "Created worktree at {} with branch {}",
        worktree_path.display(),
        worktree_name
    );
    Ok(worktree_path)
}

struct CleanupOutput {
    success: bool,
    stdout: Vec<u8>,
}

#[async_trait::async_trait]
trait WorktreeCleanupRunner: Send + Sync {
    async fn run(&self, directory: &Path, args: &[&str]) -> std::io::Result<CleanupOutput>;
}

struct GitCleanupRunner;

#[async_trait::async_trait]
impl WorktreeCleanupRunner for GitCleanupRunner {
    async fn run(&self, directory: &Path, args: &[&str]) -> std::io::Result<CleanupOutput> {
        let output = blockcell_core::background::async_command("git")
            .args(args)
            .current_dir(directory)
            .output()
            .await?;
        Ok(CleanupOutput {
            success: output.status.success(),
            stdout: output.stdout,
        })
    }
}

/// Clean up a git worktree after agent task completion.
/// 检查未提交更改，避免 --force 丢失工作。
async fn cleanup_worktree(workspace: &std::path::Path, task_id: &str) {
    cleanup_worktree_with(&GitCleanupRunner, workspace, task_id).await;
}

async fn cleanup_worktree_with(
    runner: &dyn WorktreeCleanupRunner,
    workspace: &Path,
    task_id: &str,
) {
    let worktree_name = worktree_name(task_id);
    let worktree_path = worktree_path(workspace, task_id);
    let status_result = runner.run(&worktree_path, &["status", "--porcelain"]).await;
    if !status_result.as_ref().is_ok_and(|output| output.success) {
        warn!(worktree = %worktree_name, "Failed to inspect worktree status, preserving worktree and branch");
        return;
    }
    if status_result
        .as_ref()
        .is_ok_and(|o| o.success && !o.stdout.is_empty())
    {
        warn!(
            worktree = %worktree_name,
            "Worktree has uncommitted changes, preserving it for manual review"
        );
        return;
    }

    let removed = runner
        .run(
            workspace,
            &["worktree", "remove", &worktree_path.display().to_string()],
        )
        .await;
    if !removed.is_ok_and(|output| output.success) {
        warn!("Failed to remove worktree: {}", worktree_name);
        return;
    }
    let branch = runner
        .run(workspace, &["branch", "-D", &worktree_name])
        .await;
    if branch.is_ok_and(|output| output.success) {
        info!("Cleaned up worktree and branch {}", worktree_name);
    }
}
