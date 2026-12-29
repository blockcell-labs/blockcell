//! Injection regressions using real filesystem services. These tests do not call a model.

#[test]
fn ghost_backend_construction_error_is_not_silently_treated_as_disabled() {
    let root = tempfile::tempdir().unwrap();
    let paths = blockcell_core::Paths::with_base(root.path().to_path_buf());
    paths.ensure_dirs().unwrap();
    let calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let observed = calls.clone();
    let services = super::services::AgentServices::local_filesystem()
        .with_ghost_memory_provider_factory(std::sync::Arc::new(move |_, _, _| {
            observed.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Err(blockcell_core::Error::Tool(
                "injected Ghost backend unavailable".into(),
            ))
        }));
    let result = super::AgentRuntime::with_services(
        blockcell_core::Config::default(),
        paths,
        blockcell_model_api::ProviderPool::from_entries(Vec::new()),
        blockcell_tools::ToolRegistry::new(),
        services,
    );
    let error = result
        .err()
        .expect("backend construction error must stop runtime assembly");
    assert!(
        error
            .to_string()
            .contains("injected Ghost backend unavailable"),
        "{error}"
    );
    assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1);
}

use super::services::AgentServices;
use super::subagent::deliver_subagent_result_to_origin;
use super::AgentRuntime;
use crate::context::ContextBuilder;
use crate::steering::SteeringChannel;
use blockcell_core::{types::ChatMessage, Config, Paths};
use blockcell_model_api::ProviderPool;
use blockcell_runtime_api::audit::{AuditSinkHandle, ToolCallAudit};
use blockcell_runtime_api::session::{SessionStoreHandle, SessionStoreOps};
use blockcell_runtime_api::SessionSearchOps;
use blockcell_skills::SkillManager;
use blockcell_storage::{AuditLogger, AuditRecord, SessionStore};
use blockcell_tools::ToolRegistry;
use serde_json::json;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use tempfile::TempDir;

struct InjectedServices {
    _runtime_dir: TempDir,
    _external_dir: TempDir,
    runtime_paths: Paths,
    external_paths: Paths,
    services: AgentServices,
    session_calls: Arc<AtomicUsize>,
    audit_calls: Arc<AtomicUsize>,
    context_calls: Arc<AtomicUsize>,
}

impl InjectedServices {
    fn new() -> Self {
        let runtime_dir = TempDir::new().expect("runtime root");
        let external_dir = TempDir::new().expect("injected service root");
        let runtime_paths = Paths::with_base(runtime_dir.path().to_path_buf());
        let external_paths = Paths::with_base(external_dir.path().to_path_buf());
        runtime_paths.ensure_dirs().expect("runtime directories");
        external_paths.ensure_dirs().expect("external directories");
        assert_ne!(runtime_paths.base, external_paths.base);
        let session_calls = Arc::new(AtomicUsize::new(0));
        let audit_calls = Arc::new(AtomicUsize::new(0));
        let context_calls = Arc::new(AtomicUsize::new(0));
        let session_root = external_paths.clone();
        let audit_root = external_paths.clone();
        let session_count = session_calls.clone();
        let audit_count = audit_calls.clone();
        let context_count = context_calls.clone();
        let expected_paths = runtime_paths.clone();
        let services = AgentServices::new(
            Arc::new(move |_paths| -> SessionStoreHandle {
                session_count.fetch_add(1, Ordering::SeqCst);
                Arc::new(SessionStore::new(session_root.clone()))
            }),
            Arc::new(move |_paths| -> AuditSinkHandle {
                audit_count.fetch_add(1, Ordering::SeqCst);
                Arc::new(Mutex::new(Box::new(AuditLogger::new(audit_root.clone()))))
            }),
            Arc::new(move |paths, config| {
                assert_eq!(paths.base, expected_paths.base);
                context_count.fetch_add(1, Ordering::SeqCst);
                Ok(ContextBuilder::with_skill_manager(
                    paths.clone(),
                    config.clone(),
                    SkillManager::new(),
                ))
            }),
            super::services::AgentServiceBackends::local_filesystem(),
        );
        Self {
            _runtime_dir: runtime_dir,
            _external_dir: external_dir,
            runtime_paths,
            external_paths,
            services,
            session_calls,
            audit_calls,
            context_calls,
        }
    }

    fn runtime(&self) -> AgentRuntime {
        let mut config = Config::default();
        config.security.path_access.policy_file =
            self.runtime_paths.path_access_file().display().to_string();
        AgentRuntime::with_services(
            config,
            self.runtime_paths.clone(),
            ProviderPool::from_entries(Vec::new()),
            ToolRegistry::new(),
            self.services.clone(),
        )
        .expect("runtime with injected services")
    }

    fn assert_factory_calls(&self, sessions: usize, audits: usize, contexts: usize) {
        assert_eq!(self.session_calls.load(Ordering::SeqCst), sessions);
        assert_eq!(self.audit_calls.load(Ordering::SeqCst), audits);
        assert_eq!(self.context_calls.load(Ordering::SeqCst), contexts);
    }
}

#[test]
fn deployment_callback_releases_unrelated_runtime_factories() {
    let fixture = InjectedServices::new();
    let mut config = Config::default();
    config.agents.ghost.learning.capture_enabled = Some(true);
    let callback =
        super::create_evolution_deploy_callback(&config, &fixture.runtime_paths, fixture.services)
            .expect("capture enabled");
    assert_eq!(Arc::strong_count(&fixture.context_calls), 1);
    assert_eq!(Arc::strong_count(&fixture.session_calls), 1);
    assert_eq!(Arc::strong_count(&fixture.audit_calls), 1);
    callback("injected-skill");
    assert!(fixture.runtime_paths.ghost_ledger_db().exists());
}

#[test]
fn cloned_backend_override_does_not_change_parent() {
    let fixture = InjectedServices::new();
    let child = fixture
        .services
        .clone()
        .with_tool_results_factory(Arc::new(|_| {
            Err(blockcell_core::Error::Tool("child only".into()))
        }));
    assert!(child.tool_results(&fixture.runtime_paths).is_err());
    assert!(fixture
        .services
        .tool_results(&fixture.runtime_paths)
        .is_ok());
}

fn message_fork(parent: &AgentRuntime) -> AgentRuntime {
    let (steering, sender) = SteeringChannel::new(4);
    parent.fork_for_message_task(steering, sender, parent.abort_token.child())
}

#[test]
fn session_search_uses_selected_store_and_preserves_exact_keys_and_current_boost() {
    let fixture = InjectedServices::new();
    let runtime = fixture.runtime();
    let mut msg = blockcell_core::InboundMessage::cli("search");
    msg.chat_id = "selected_scope/原始".into();
    let current = msg.session_key();
    let selected = SessionStore::new(fixture.external_paths.clone());
    selected
        .save(
            &current,
            &[ChatMessage::assistant("canary rollout selected current")],
        )
        .unwrap();
    selected
        .save(
            "cli:another",
            &[ChatMessage::user("canary rollout selected other")],
        )
        .unwrap();
    let mut tool_only = ChatMessage::assistant("canary rollout private tool result");
    tool_only.role = "tool".into();
    selected.save("cli:tool-only", &[tool_only]).unwrap();
    SessionStore::new(fixture.runtime_paths.clone())
        .save(
            "cli:local-decoy",
            &[ChatMessage::user("canary rollout local private")],
        )
        .unwrap();

    let search = runtime
        .build_tool_context(&msg, None)
        .session_search
        .unwrap();
    let result = search.search_session_json("canary rollout", 20).unwrap();
    assert_eq!(result["count"], 2);
    assert_eq!(result["results"][0]["sessionKey"], current);
    assert!(!result.to_string().contains("local private"));
    assert!(!result.to_string().contains("private tool result"));
    assert!(result["results"]
        .as_array()
        .unwrap()
        .iter()
        .all(|row| row["text"].as_str().unwrap().contains("selected")));

    let fork = message_fork(&runtime);
    let fork_search = fork.build_tool_context(&msg, None).session_search.unwrap();
    assert_eq!(
        fork_search
            .search_session_json("canary rollout", 20)
            .unwrap(),
        result
    );
}

#[test]
fn session_search_zero_limit_skips_enumeration_and_selected_list_errors_propagate() {
    let directory = tempfile::tempdir().unwrap();
    let paths = Paths::with_base(directory.path().to_path_buf());
    std::fs::create_dir_all(paths.sessions_dir().parent().unwrap()).unwrap();
    std::fs::write(paths.sessions_dir(), b"not a sessions directory").unwrap();
    let store = Arc::new(SessionStore::new(paths));
    assert!(
        store.list_session_keys().is_err(),
        "fixture must reject enumeration"
    );
    let search = super::RuntimeSessionSearch::new(store, None);
    assert_eq!(search.search_session_json("canary", 0).unwrap()["count"], 0);
    assert_eq!(search.search_session_json(" ", 5).unwrap()["count"], 0);
    assert!(search.search_session_json("canary", 5).is_err());
}

#[test]
fn injected_session_root_is_used_by_runtime_and_message_fork() {
    let fixture = InjectedServices::new();
    let runtime = fixture.runtime();
    fixture.assert_factory_calls(1, 1, 1);
    assert_eq!(runtime.paths.base, fixture.runtime_paths.base);
    let key = "cli:injected-session";
    let external = SessionStore::new(fixture.external_paths.clone());
    external
        .save(key, &[ChatMessage::user("external seed")])
        .unwrap();
    assert_eq!(
        runtime.session_store.load(key).unwrap()[0].content,
        json!("external seed")
    );
    runtime
        .session_store
        .save_with_metadata(
            key,
            &[ChatMessage::user("runtime write")],
            &json!({"injected": true}),
        )
        .unwrap();

    let fork = message_fork(&runtime);
    fixture.assert_factory_calls(2, 2, 1);
    fork.session_store
        .append(key, &ChatMessage::assistant("fork write"))
        .unwrap();
    let loaded = external.load(key).unwrap();
    assert_eq!(loaded.len(), 2);
    assert_eq!(loaded[0].content, json!("runtime write"));
    assert_eq!(loaded[1].content, json!("fork write"));
    assert_eq!(
        runtime.session_store.load_metadata(key).unwrap(),
        json!({"injected": true})
    );
    assert_eq!(
        fork.session_store.load_metadata(key).unwrap(),
        json!({"injected": true})
    );
    assert!(fixture.external_paths.session_file(key).exists());
    assert!(!runtime.paths.session_file(key).exists());
    assert!(SessionStore::new(runtime.paths.clone())
        .load(key)
        .unwrap()
        .is_empty());
}

#[test]
fn injected_audit_handles_are_independent_while_only_message_forks_share_session_state() {
    let fixture = InjectedServices::new();
    let parent = fixture.runtime();
    let fork = message_fork(&parent);
    let child = fixture.runtime();
    fixture.assert_factory_calls(3, 3, 2);
    assert!(!Arc::ptr_eq(&parent.audit_logger, &fork.audit_logger));
    assert!(!Arc::ptr_eq(&parent.audit_logger, &child.audit_logger));
    assert!(!Arc::ptr_eq(&fork.audit_logger, &child.audit_logger));
    assert!(Arc::ptr_eq(&parent.session_state, &fork.session_state));
    assert!(!Arc::ptr_eq(&parent.session_state, &child.session_state));
    parent
        .session_state
        .consumed_text_confirmations
        .lock()
        .unwrap()
        .insert("parent confirmation".into());
    assert!(fork
        .session_state
        .consumed_text_confirmations
        .lock()
        .unwrap()
        .contains("parent confirmation"));
    assert!(child
        .session_state
        .consumed_text_confirmations
        .lock()
        .unwrap()
        .is_empty());

    // Set all identities before writing; a shared mutable logger would lose earlier identities.
    for (runtime, identity) in [(&parent, "parent"), (&fork, "fork"), (&child, "child")] {
        runtime
            .audit_logger
            .lock()
            .unwrap()
            .set_session_id(identity);
    }
    for (runtime, identity) in [(&parent, "parent"), (&fork, "fork"), (&child, "child")] {
        runtime
            .audit_logger
            .lock()
            .unwrap()
            .log_tool_call_audit(ToolCallAudit {
                tool_name: "injected-service-probe",
                params: json!({"identity": identity}),
                result: json!({"ok": true}),
                session_key: identity,
                trace_id: None,
                duration_ms: None,
                call_id: None,
                outcome: Some("success"),
                environment: None,
            })
            .unwrap();
    }
    // Read every date file so the assertion also works across midnight.
    let mut identities = Vec::new();
    for entry in std::fs::read_dir(fixture.external_paths.audit_dir()).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().and_then(|extension| extension.to_str()) != Some("jsonl") {
            continue;
        }
        for line in std::fs::read_to_string(path).unwrap().lines() {
            let record: AuditRecord = serde_json::from_str(line).unwrap();
            identities.push(record.session_id);
        }
    }
    identities.sort();
    assert_eq!(identities, vec!["child", "fork", "parent"]);
    assert!(std::fs::read_dir(fixture.runtime_paths.audit_dir())
        .unwrap()
        .next()
        .is_none());
}

#[tokio::test]
async fn subagent_delivery_through_dyn_session_port_writes_to_injected_origin_store() {
    let fixture = InjectedServices::new();
    let parent = fixture.runtime();
    let fork = message_fork(&parent);
    let key = "ws:injected-origin";
    parent
        .session_store
        .save(key, &[ChatMessage::user("origin")])
        .unwrap();
    let snapshot = parent.session_store.load(key).unwrap();
    let store: &dyn SessionStoreOps = fork.session_store.as_ref();
    deliver_subagent_result_to_origin(
        "ws",
        "injected-origin",
        None,
        "background result",
        "injected-task",
        Some("default"),
        None,
        None,
        Some(store),
        Some(key),
    )
    .await;

    // The turn snapshot predates delivery: the injected store must retain the tagged append.
    parent
        .session_store
        .save_with_metadata(key, &snapshot, &json!({"turn": "finished"}))
        .unwrap();
    let external = SessionStore::new(fixture.external_paths.clone());
    let messages = external.load(key).unwrap();
    assert_eq!(messages.len(), 2);
    assert_eq!(messages[1].role, "assistant");
    assert_eq!(messages[1].content, json!("background result"));
    assert_eq!(
        messages[1].id.as_deref(),
        Some("subagent-result:injected-task")
    );
    assert_eq!(
        external.load_metadata(key).unwrap(),
        json!({"turn": "finished"})
    );
    assert!(!parent.paths.session_file(key).exists());
    fixture.assert_factory_calls(2, 2, 1);
}
