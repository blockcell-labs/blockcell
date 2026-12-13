//! Runtime assembly regressions using only the existing AgentServices API.
//! The parent module enables these tests; Cargo execution is owned by the host.
#![cfg(unix)]

use super::services::AgentServices;
use super::AgentRuntime;
use crate::context::ContextBuilder;
use crate::hooks::{HookConfig, HookEvent, HooksFileConfig};
use crate::runtime_kernel::{AgentEvent, AgentEventContext, EventDecision};
use blockcell_core::{Config, Paths};
use blockcell_model_api::ProviderPool;
use blockcell_runtime_api::audit::{AuditEvent, AuditSinkHandle};
use blockcell_skills::SkillManager;
use blockcell_storage::{AuditLogger, AuditRecord, SessionStore};
use blockcell_tools::ToolRegistry;
use serde_json::json;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use tempfile::TempDir;

struct Fixture {
    _runtime_root: TempDir,
    _audit_root: TempDir,
    runtime_paths: Paths,
    audit_paths: Paths,
    audit_calls: Arc<AtomicUsize>,
    runtime: AgentRuntime,
}

impl Fixture {
    fn new(command: &str, timeout: f64) -> Self {
        let runtime_root = tempfile::tempdir().unwrap();
        let audit_root = tempfile::tempdir().unwrap();
        let runtime_paths = Paths::with_base(runtime_root.path().to_path_buf());
        let audit_paths = Paths::with_base(audit_root.path().to_path_buf());
        runtime_paths.ensure_dirs().unwrap();
        audit_paths.ensure_dirs().unwrap();
        let hooks = HooksFileConfig {
            version: 1,
            hooks: vec![HookConfig {
                event: HookEvent::PreToolUse,
                command: command.into(),
                matcher: Some("write_*".into()),
                timeout,
            }],
        };
        std::fs::write(
            runtime_paths.base.join("hooks.yaml"),
            serde_yaml::to_string(&hooks).unwrap(),
        )
        .unwrap();
        let audit_calls = Arc::new(AtomicUsize::new(0));
        let calls = audit_calls.clone();
        let target = audit_paths.clone();
        let expected = runtime_paths.base.clone();
        let services = AgentServices::new(
            Arc::new(|paths| Arc::new(SessionStore::new(paths.clone()))),
            Arc::new(move |paths| -> AuditSinkHandle {
                assert_eq!(paths.base, expected);
                calls.fetch_add(1, Ordering::SeqCst);
                Arc::new(Mutex::new(Box::new(AuditLogger::new(target.clone()))))
            }),
            Arc::new(|paths, config| {
                Ok(ContextBuilder::with_skill_manager(
                    paths.clone(),
                    config.clone(),
                    SkillManager::new(),
                ))
            }),
            super::services::AgentServiceBackends::local_filesystem(),
        );
        let mut config = Config::default();
        config.security.path_access.policy_file =
            runtime_paths.path_access_file().display().to_string();
        let runtime = AgentRuntime::with_services(
            config,
            runtime_paths.clone(),
            ProviderPool::from_entries(Vec::new()),
            ToolRegistry::new(),
            services,
        )
        .unwrap();
        // Only the runtime logger is constructed eagerly, never a Hook logger.
        assert_eq!(audit_calls.load(Ordering::SeqCst), 1);
        Self {
            _runtime_root: runtime_root,
            _audit_root: audit_root,
            runtime_paths,
            audit_paths,
            audit_calls,
            runtime,
        }
    }

    async fn fire(&self, tool: &str, session: &str) -> EventDecision {
        self.runtime
            .event_bus()
            .dispatch(
                &AgentEventContext {
                    session_id: session.into(),
                    ..AgentEventContext::default()
                },
                &mut AgentEvent::ToolPreExecute {
                    tool_name: tool.into(),
                    call_id: "hook-audit-call".into(),
                    arguments: json!({}),
                },
            )
            .await
    }

    fn assert_marker(&self) {
        assert_eq!(
            std::fs::read_to_string(self.runtime_paths.workspace().join("hook-ran")).unwrap(),
            "hook-ran"
        );
    }

    fn assert_original_audit_empty(&self) {
        assert!(
            records(&self.runtime_paths).is_empty(),
            "Hook audit must never bypass the injected sink and write to the runtime root"
        );
    }

    fn assert_event(&self, session: &str, success: bool, timed_out: bool) {
        let records = records(&self.audit_paths);
        assert_eq!(
            records.len(),
            1,
            "one HookExecution must reach the injected root"
        );
        assert_eq!(records[0].session_id, session);
        match &records[0].event {
            AuditEvent::HookExecution {
                session_key,
                hook_event,
                tool_name,
                success: actual_success,
                timed_out: actual_timeout,
                ..
            } => {
                assert_eq!(session_key, session);
                assert_eq!(hook_event, "pre_tool_use");
                assert_eq!(tool_name.as_deref(), Some("write_file"));
                assert_eq!(*actual_success, success);
                assert_eq!(*actual_timeout, timed_out);
            }
            other => panic!("expected HookExecution, got {other:?}"),
        }
        assert_eq!(self.audit_calls.load(Ordering::SeqCst), 2);
        self.assert_original_audit_empty();
    }
}

fn records(paths: &Paths) -> Vec<AuditRecord> {
    let mut records = Vec::new();
    for entry in std::fs::read_dir(paths.audit_dir()).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().and_then(|value| value.to_str()) == Some("jsonl") {
            for line in std::fs::read_to_string(path).unwrap().lines() {
                records.push(serde_json::from_str(line).unwrap());
            }
        }
    }
    records
}

#[tokio::test]
async fn runtime_hook_success_writes_only_to_injected_audit_root() {
    let fixture = Fixture::new("printf hook-ran > hook-ran", 5.0);
    assert_eq!(
        fixture.fire("write_file", "hook-success").await,
        EventDecision::Continue
    );
    fixture.assert_marker();
    fixture.assert_event("hook-success", true, false);
}

#[tokio::test]
async fn runtime_hook_failure_writes_only_to_injected_audit_root() {
    let fixture = Fixture::new("printf hook-ran > hook-ran; exit 3", 5.0);
    assert_eq!(
        fixture.fire("write_file", "hook-failure").await,
        EventDecision::Continue
    );
    fixture.assert_marker();
    fixture.assert_event("hook-failure", false, false);
}

#[tokio::test]
async fn runtime_hook_timeout_writes_only_to_injected_audit_root() {
    // exec avoids leaving a sleep grandchild when the timed-out shell is killed.
    let fixture = Fixture::new("exec sleep 2", 0.1);
    assert_eq!(
        fixture.fire("write_file", "hook-timeout").await,
        EventDecision::Continue
    );
    fixture.assert_event("hook-timeout", false, true);
}

#[tokio::test]
async fn unmatched_runtime_hook_does_not_create_a_sink_or_execute() {
    let fixture = Fixture::new("printf hook-ran > hook-ran", 5.0);
    assert_eq!(
        fixture.fire("read_file", "hook-unmatched").await,
        EventDecision::Continue
    );
    assert_eq!(fixture.audit_calls.load(Ordering::SeqCst), 1);
    assert!(!fixture.runtime_paths.workspace().join("hook-ran").exists());
    assert!(records(&fixture.audit_paths).is_empty());
    fixture.assert_original_audit_empty();
}

#[tokio::test]
async fn injected_hook_audit_write_failure_does_not_block_hook_execution() {
    let fixture = Fixture::new("printf hook-ran > hook-ran", 5.0);
    // Use a real filesystem error, without a new mock sink API.
    std::fs::remove_dir(fixture.audit_paths.audit_dir()).unwrap();
    std::fs::write(fixture.audit_paths.audit_dir(), "not a directory").unwrap();
    assert_eq!(
        fixture.fire("write_file", "hook-audit-failure").await,
        EventDecision::Continue
    );
    fixture.assert_marker();
    assert_eq!(fixture.audit_calls.load(Ordering::SeqCst), 2);
    assert_eq!(
        std::fs::read_to_string(fixture.audit_paths.audit_dir()).unwrap(),
        "not a directory"
    );
    fixture.assert_original_audit_empty();
}
