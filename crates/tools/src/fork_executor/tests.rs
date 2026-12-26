use super::*;
use crate::shell_executor::ShellResult;
use std::sync::Mutex;

#[test]
fn preflight_requires_original_string_parameters_in_original_order() {
    for (name, input, missing) in [
        ("read_file", json!({"file_path": 1}), "file_path"),
        ("file_edit", json!({}), "file_path"),
        ("edit_file", json!({"file_path": "../escape"}), "old_string"),
        (
            "edit_file",
            json!({"file_path": "x", "old_string": "a", "new_string": null}),
            "new_string",
        ),
        ("file_write", json!({}), "file_path"),
        ("write_file", json!({"file_path": "../escape"}), "content"),
        ("exec", json!({"command": false}), "command"),
        ("shell", json!({}), "command"),
        ("grep", json!({"pattern": []}), "pattern"),
        ("glob", json!({}), "pattern"),
    ] {
        let error = validate_fork_tool_inputs(name, &input, &None, &[]).unwrap_err();
        assert_eq!(
            error.to_string(),
            format!("Tool execution error: Missing {} parameter", missing)
        );
    }
}

#[test]
fn preflight_preserves_optional_path_defaults_and_list_dir_alias_precedence() {
    for (name, input) in [
        ("list_dir", json!({})),
        ("list_dir", json!({"path": null, "dir_path": "../ignored"})),
        ("grep", json!({"pattern": "[", "path": 1})),
        ("glob", json!({"pattern": "[", "path": null})),
        ("exec", json!({"command": "echo sample", "working_dir": 1})),
    ] {
        validate_fork_tool_inputs(name, &input, &None, &[]).unwrap();
    }
    assert!(
        validate_fork_tool_inputs("list_dir", &json!({"dir_path": "../escape"}), &None, &[])
            .is_err()
    );
    // Grep is literal and glob uses the original simple matcher, not regex parsing.
    for name in ["grep", "glob"] {
        assert!(validate_fork_tool_inputs(
            name,
            &json!({"pattern": "[", "path": "../escape"}),
            &None,
            &[]
        )
        .is_err());
    }
}

#[test]
fn preflight_checks_size_before_paths_and_preserves_edit_growth_limit() {
    for name in ["file_edit", "edit_file"] {
        let error = validate_fork_tool_inputs(name, &json!({
            "file_path": "../escape", "old_string": "a", "new_string": "x".repeat(MAX_EDIT_SIZE + 1)
        }), &None, &[]).unwrap_err();
        assert!(error.to_string().contains("new_string too large"));
        let error = validate_fork_tool_inputs(
            name,
            &json!({
                "file_path": "x", "old_string": "", "new_string": "x".repeat(101)
            }),
            &None,
            &[],
        )
        .unwrap_err();
        assert!(error.to_string().contains("Content growth ratio too high"));
    }
    for name in ["file_write", "write_file"] {
        let error = validate_fork_tool_inputs(
            name,
            &json!({
                "file_path": "../escape", "content": "x".repeat(MAX_FILE_SIZE + 1)
            }),
            &None,
            &[],
        )
        .unwrap_err();
        assert!(error.to_string().contains("Content too large"));
    }
}

#[test]
fn preflight_allows_missing_targets_but_enforces_working_directory_and_write_scope() {
    let dir = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(dir.path()).unwrap();
    let working_dir = Some(root.clone());
    let scope = vec![WorkspaceScopeEntry::directory(root.join("allowed"))];
    validate_fork_tool_inputs(
        "read_file",
        &json!({"file_path": "missing.txt"}),
        &working_dir,
        &scope,
    )
    .unwrap();
    for (name, input) in [
        (
            "file_edit",
            json!({"file_path": "allowed/new.txt", "old_string": "a", "new_string": "b"}),
        ),
        (
            "write_file",
            json!({"file_path": "allowed/new.txt", "content": "b"}),
        ),
    ] {
        validate_fork_tool_inputs(name, &input, &working_dir, &scope).unwrap();
        let mut denied = input.clone();
        denied["file_path"] = json!("outside.txt");
        assert!(
            validate_fork_tool_inputs(name, &denied, &working_dir, &scope)
                .unwrap_err()
                .to_string()
                .contains("outside the assigned workspace_scope")
        );
    }
    assert!(!root.join("allowed").exists());
    assert!(!root.join("missing.txt").exists());
    let outside = tempfile::tempdir().unwrap();
    assert!(validate_fork_tool_inputs(
        "read_file",
        &json!({"file_path": outside.path()}),
        &working_dir,
        &[]
    )
    .is_err());
}

#[cfg(unix)]
#[test]
fn preflight_rejects_symlink_escapes_for_reads_writes_and_shell_working_directory() {
    let inside = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink(outside.path(), inside.path().join("escape")).unwrap();
    let working_dir = Some(inside.path().to_path_buf());
    for (name, input) in [
        ("read_file", json!({"file_path": "escape/missing"})),
        (
            "write_file",
            json!({"file_path": "escape/missing", "content": "x"}),
        ),
        ("list_dir", json!({"path": "escape"})),
        ("grep", json!({"pattern": "x", "path": "escape/missing"})),
        ("glob", json!({"pattern": "*", "path": "escape"})),
        (
            "shell",
            json!({"command": "echo sample", "working_dir": "escape"}),
        ),
    ] {
        assert!(validate_fork_tool_inputs(name, &input, &working_dir, &[])
            .unwrap_err()
            .to_string()
            .contains("outside isolated working directory"));
    }
}

#[test]
fn preflight_checks_shell_directory_before_dangerous_command() {
    for name in ["exec", "shell"] {
        let error = validate_fork_tool_inputs(name, &json!({"command": "rm -rf /"}), &None, &[])
            .unwrap_err();
        assert!(error.to_string().contains("dangerous pattern"));
        let error = validate_fork_tool_inputs(
            name,
            &json!({
                "command": "rm -rf /", "working_dir": "../escape"
            }),
            &None,
            &[],
        )
        .unwrap_err();
        assert!(error.to_string().contains("Path traversal"));
    }
}

#[test]
fn preflight_leaves_skill_memory_and_unknown_operations_to_executor() {
    for name in [
        "skill_manage",
        "list_skills",
        "memory_manage",
        "memory_upsert",
        "memory_query",
        "memory_search",
        "memory_forget",
        "unknown",
    ] {
        validate_fork_tool_inputs(name, &json!({}), &None, &[]).unwrap();
    }
}

fn request(name: &str, input: serde_json::Value) -> ForkToolRequest {
    ForkToolRequest {
        name: name.to_string(),
        input,
        can_use_tool: Arc::new(|_, _| ToolPermission::Allow),
        disallowed_tools: Vec::new(),
        memory_store: None,
        memory_file_store: None,
        skill_file_store: None,
        skills_dir: None,
        external_skills_dirs: Vec::new(),
        skill_mutex: None,
        working_dir: None,
        workspace_scope: Vec::new(),
        denial_observer: None,
    }
}

#[tokio::test]
async fn forked_read_supports_one_based_windows_without_changing_full_reads() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("text"), "first\n第二行\nthird\n").unwrap();
    let mut call = request(
        "read_file",
        json!({"file_path":"text","offset":2,"limit":1}),
    );
    call.working_dir = Some(dir.path().to_path_buf());
    assert_eq!(
        LocalForkToolExecutor.execute(call).await.unwrap(),
        "第二行\n"
    );
}

#[tokio::test]
async fn disallowed_tools_precede_policy_and_observer() {
    let mut call = request("read_file", json!({}));
    call.disallowed_tools = vec!["read_file".into(), "read_file".into()];
    call.can_use_tool = Arc::new(|_, _| panic!("disallowed tool must not reach policy"));
    call.denial_observer = Some(Arc::new(|_, _| {
        panic!("disallowed list has no denial event")
    }));
    assert_eq!(
        LocalForkToolExecutor.execute(call).await.unwrap_err().to_string(),
        "Tool execution error: Tool 'read_file' is not allowed in this agent. Disallowed tools: read_file, read_file"
    );
}

#[tokio::test]
async fn repeated_policy_denials_keep_each_event_and_original_message() {
    let events = Arc::new(Mutex::new(Vec::new()));
    let executor: blockcell_runtime_api::fork_tools::ForkToolExecutorHandle =
        Arc::new(LocalForkToolExecutor);
    for _ in 0..2 {
        let mut call = request("write_file", json!({}));
        call.can_use_tool = Arc::new(|_, _| ToolPermission::Deny {
            message: "blocked".into(),
        });
        let events = Arc::clone(&events);
        call.denial_observer = Some(Arc::new(move |name, reason| {
            events
                .lock()
                .unwrap()
                .push((name.to_owned(), reason.to_owned()));
        }));
        assert_eq!(
            executor.execute(call).await.unwrap_err().to_string(),
            "Tool execution error: Tool 'write_file' denied: blocked"
        );
    }
    assert_eq!(
        *events.lock().unwrap(),
        vec![
            ("write_file".into(), "blocked".into()),
            ("write_file".into(), "blocked".into()),
        ]
    );
}

#[tokio::test]
async fn owned_request_preserves_file_edit_scope_and_output() {
    let dir = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(dir.path()).unwrap();
    let target = root.join("allowed.txt");
    std::fs::write(&target, "before before").unwrap();
    let executor: blockcell_runtime_api::fork_tools::ForkToolExecutorHandle =
        Arc::new(LocalForkToolExecutor);
    let mut call = request(
        "edit_file",
        json!({
            "file_path": "allowed.txt", "old_string": "before", "new_string": "after"
        }),
    );
    call.working_dir = Some(root.clone());
    call.workspace_scope = vec![WorkspaceScopeEntry::file(target.clone())];
    assert_eq!(
        executor.execute(call).await.unwrap(),
        "Successfully edited allowed.txt"
    );
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "after before");

    let mut denied = request(
        "write_file",
        json!({"file_path": "other.txt", "content": "no"}),
    );
    denied.working_dir = Some(root.clone());
    denied.workspace_scope = vec![WorkspaceScopeEntry::file(target)];
    assert!(executor
        .execute(denied)
        .await
        .unwrap_err()
        .to_string()
        .contains("outside the assigned workspace_scope"));
    assert!(!root.join("other.txt").exists());
}

#[cfg(unix)]
#[tokio::test]
async fn symlink_ancestor_cannot_escape_working_directory() {
    let inside = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink(outside.path(), inside.path().join("escape")).unwrap();
    let mut call = request(
        "write_file",
        json!({"file_path": "escape/new/file", "content": "no"}),
    );
    call.working_dir = Some(inside.path().to_path_buf());
    assert!(LocalForkToolExecutor
        .execute(call)
        .await
        .unwrap_err()
        .to_string()
        .contains("outside isolated working directory"));
    assert!(!outside.path().join("new").exists());
}

struct RecordingShell {
    calls: Mutex<Vec<ShellRequest>>,
    exit_code: i32,
}

#[async_trait::async_trait]
impl ShellExecutor for RecordingShell {
    async fn execute(&self, call: ShellRequest) -> blockcell_core::Result<ShellResult> {
        self.calls.lock().unwrap().push(call);
        Ok(ShellResult {
            pipefail: false,
            exit_code: Some(self.exit_code),
            stdout: "界".repeat(4000).into_bytes(),
            stderr: b"diagnostic".to_vec(),
            truncated: false,
        })
    }
}

#[tokio::test]
async fn shell_helper_keeps_sandbox_request_limits_and_utf8_output() {
    let shell = Arc::new(RecordingShell {
        calls: Mutex::new(Vec::new()),
        exit_code: 0,
    });
    let dir = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(dir.path()).unwrap();
    let mut call = request("exec", json!({"command": "echo sample"}));
    call.working_dir = Some(root.clone());
    call.workspace_scope = vec![WorkspaceScopeEntry::directory(root.clone())];
    let output = with_forked_shell_executor(shell.clone(), LocalForkToolExecutor.execute(call))
        .await
        .unwrap();
    let output: serde_json::Value = serde_json::from_str(&output).unwrap();
    assert_eq!(output["exit_code"], 0);
    assert_eq!(output["stderr"], "diagnostic");
    assert!(output["stdout"]
        .as_str()
        .unwrap()
        .ends_with("...\n[Truncated, total 12000 chars]"));
    let calls = shell.calls.lock().unwrap();
    assert_eq!(calls.len(), 1);
    assert!(matches!(
        calls[0].policy,
        crate::sandbox::SandboxPolicy::WorkspaceWrite
    ));
    assert_eq!(calls[0].working_dir, root);
    assert_eq!(calls[0].writable_roots, vec![root]);
    assert!(calls[0].readonly_roots.is_empty());
    assert_eq!(calls[0].timeout, Duration::from_secs(60));
    assert_eq!(calls[0].max_output_bytes, 40_000);
}

#[tokio::test]
async fn dangerous_shell_is_blocked_before_executor_and_nonzero_is_error() {
    let shell = Arc::new(RecordingShell {
        calls: Mutex::new(Vec::new()),
        exit_code: 7,
    });
    let denied = request("shell", json!({"command": "rm -rf /"}));
    let error = with_forked_shell_executor(shell.clone(), LocalForkToolExecutor.execute(denied))
        .await
        .unwrap_err();
    assert!(error.to_string().contains("dangerous pattern"));
    assert!(shell.calls.lock().unwrap().is_empty());
    let failed = request("exec", json!({"command": "exit 7"}));
    let error = with_forked_shell_executor(shell.clone(), LocalForkToolExecutor.execute(failed))
        .await
        .unwrap_err();
    assert!(error.to_string().contains("7"));
    assert!(error.to_string().contains("diagnostic"));
    assert_eq!(shell.calls.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn missing_stores_and_unsupported_tools_keep_original_results() {
    for (name, expected) in [
        ("memory_upsert", "Memory store not available"),
        ("memory_query", "Memory store not available"),
        ("memory_manage", "Memory file store not available"),
    ] {
        assert_eq!(
            LocalForkToolExecutor
                .execute(request(name, json!({})))
                .await
                .unwrap(),
            expected
        );
    }
    assert_eq!(
        LocalForkToolExecutor.execute(request("unknown", json!({}))).await.unwrap(),
        "Tool 'unknown' is not supported in forked mode. Supported tools: read_file, file_edit, file_write, exec, grep, glob, memory_upsert, memory_query, memory_forget, skill_manage, list_skills"
    );
}

struct BusySkillMutex;

#[async_trait::async_trait]
impl blockcell_runtime_api::SkillMutexOps for BusySkillMutex {
    async fn can_modify(&self, _: &str) -> bool {
        panic!("writes must use atomic try_acquire rather than a separate precheck")
    }

    fn try_acquire(&self, _: &str) -> Option<blockcell_runtime_api::SkillMutexGuard> {
        None
    }
}

struct DeleteSkillStore;

impl blockcell_runtime_api::SkillFileStoreOps for DeleteSkillStore {
    fn delete_skill_json(&self, name: &str) -> blockcell_core::Result<serde_json::Value> {
        assert_eq!(name, "sample");
        Ok(json!({"success": true, "message": "deleted through guarded store"}))
    }

    fn view_skill_json(&self, _: &str) -> blockcell_core::Result<serde_json::Value> {
        unreachable!()
    }
    fn create_skill_json(
        &self,
        _: &str,
        _: &str,
        _: &str,
    ) -> blockcell_core::Result<serde_json::Value> {
        unreachable!()
    }
    fn edit_skill_json(&self, _: &str, _: &str) -> blockcell_core::Result<serde_json::Value> {
        unreachable!()
    }
    fn patch_skill_json(
        &self,
        _: &str,
        _: &str,
        _: &str,
    ) -> blockcell_core::Result<serde_json::Value> {
        unreachable!()
    }
    fn write_skill_file_json(
        &self,
        _: &str,
        _: &str,
        _: &str,
    ) -> blockcell_core::Result<serde_json::Value> {
        unreachable!()
    }
    fn remove_skill_file_json(
        &self,
        _: &str,
        _: &str,
    ) -> blockcell_core::Result<serde_json::Value> {
        unreachable!()
    }
    fn restore_latest_skill_json(&self, _: &str) -> blockcell_core::Result<serde_json::Value> {
        unreachable!()
    }
}

#[tokio::test]
async fn skill_store_avoids_duplicate_mutex_acquisition_but_fallback_still_denies() {
    let mut stored = request(
        "skill_manage",
        json!({"action": "delete", "name": "sample"}),
    );
    stored.skill_mutex = Some(Arc::new(BusySkillMutex));
    stored.skill_file_store = Some(Arc::new(DeleteSkillStore));
    let output = LocalForkToolExecutor.execute(stored).await.unwrap();
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&output).unwrap(),
        json!({
            "success": true, "message": "deleted through guarded store"
        })
    );

    let dir = tempfile::tempdir().unwrap();
    let skill = dir.path().join("sample");
    std::fs::create_dir(&skill).unwrap();
    std::fs::write(skill.join("SKILL.md"), "preserve this skill").unwrap();
    let mut fallback = request(
        "skill_manage",
        json!({"action": "delete", "name": "sample"}),
    );
    fallback.skill_mutex = Some(Arc::new(BusySkillMutex));
    fallback.skills_dir = Some(dir.path().to_path_buf());
    let output = LocalForkToolExecutor.execute(fallback).await.unwrap();
    let output: serde_json::Value = serde_json::from_str(&output).unwrap();
    assert_eq!(output["success"], false);
    assert!(output["message"]
        .as_str()
        .unwrap()
        .contains("currently being modified"));
    assert_eq!(
        std::fs::read_to_string(skill.join("SKILL.md")).unwrap(),
        "preserve this skill"
    );
}

#[tokio::test]
async fn nested_shell_override_restores_outer_executor() {
    let outer = Arc::new(RecordingShell {
        calls: Mutex::new(Vec::new()),
        exit_code: 0,
    });
    let inner = Arc::new(RecordingShell {
        calls: Mutex::new(Vec::new()),
        exit_code: 7,
    });
    with_forked_shell_executor(outer.clone(), async {
        let failed = request("exec", json!({"command": "inner"}));
        assert!(
            with_forked_shell_executor(inner.clone(), LocalForkToolExecutor.execute(failed))
                .await
                .is_err()
        );
        assert!(LocalForkToolExecutor
            .execute(request("exec", json!({"command": "outer"})))
            .await
            .is_ok());
    })
    .await;
    assert_eq!(outer.calls.lock().unwrap().len(), 1);
    assert_eq!(inner.calls.lock().unwrap().len(), 1);
}
