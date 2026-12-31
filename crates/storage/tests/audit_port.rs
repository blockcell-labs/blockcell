use blockcell_core::Paths;
use blockcell_runtime_api::audit::{AuditEvent, AuditSinkHandle, ToolCallAudit};
use blockcell_storage::audit::{AuditLogger, AuditRecord};
use std::sync::{Arc, Mutex};
use tempfile::TempDir;

#[test]
fn legacy_payloads_keep_defaults_and_storage_type_identity() {
    let legacy = serde_json::json!({
        "type": "tool_call",
        "tool_name": "read_file",
        "params": {},
        "result": {},
        "timestamp_ms": 123,
        "session_key": "cli:legacy",
        "trace_id": null,
        "duration_ms": null
    });
    let event: blockcell_storage::audit::AuditEvent =
        serde_json::from_value(legacy.clone()).unwrap();
    let event: AuditEvent = event;
    assert_eq!(serde_json::to_value(event).unwrap(), legacy);

    let legacy_provider = serde_json::json!({
        "type": "provider_call",
        "provider": "openai",
        "model": "model",
        "input_tokens": 10,
        "output_tokens": 5,
        "cost_cents": 1,
        "duration_ms": 20,
        "timestamp_ms": 123,
        "session_key": "cli:legacy"
    });
    let event: AuditEvent = serde_json::from_value(legacy_provider.clone()).unwrap();
    assert_eq!(serde_json::to_value(event).unwrap(), legacy_provider);
}

#[test]
fn sink_delegates_runtime_calls_and_keeps_fork_sessions_independent() {
    let temp = TempDir::new().unwrap();
    let paths = Paths::with_base(temp.path().to_path_buf());
    let parent: AuditSinkHandle = Arc::new(Mutex::new(Box::new(AuditLogger::new(paths.clone()))));
    let fork: AuditSinkHandle = Arc::new(Mutex::new(Box::new(AuditLogger::new(paths.clone()))));

    parent.lock().unwrap().set_session_id("parent");
    fork.lock().unwrap().set_session_id("fork");
    let call: blockcell_storage::audit::ToolCallAudit<'_> = ToolCallAudit {
        tool_name: "exec",
        params: serde_json::json!({"password": "secret"}),
        result: serde_json::json!({"api_token": "secret"}),
        session_key: "parent",
        trace_id: Some("turn-1".into()),
        duration_ms: Some(5),
        call_id: Some("call-1".into()),
        outcome: Some("succeeded"),
        environment: Some("in-process"),
    };
    parent.lock().unwrap().log_tool_call_audit(call).unwrap();
    fork.lock()
        .unwrap()
        .log_permission_decision("exec", "Deny".into(), None, None, false, "fork")
        .unwrap();
    parent
        .lock()
        .unwrap()
        .log_provider_call("parent", "openai", "model", 10, 5, 1, 20)
        .unwrap();
    fork.lock()
        .unwrap()
        .log_observed_event(
            "fork",
            AuditEvent::ProviderCall {
                provider: "openai".into(),
                model: "model".into(),
                input_tokens: 0,
                output_tokens: 0,
                cost_cents: 0,
                duration_ms: 10,
                timestamp_ms: 123,
                session_key: "fork".into(),
                outcome: Some("failed".into()),
                failure_kind: Some("timeout".into()),
                cost_known: Some(false),
                timing: None,
            },
        )
        .unwrap();
    parent
        .lock()
        .unwrap()
        .log_budget_event("parent", "warning", 0.8, 15, 1)
        .unwrap();

    let date = chrono::Utc::now().format("%Y-%m-%d").to_string();
    let log_file = paths.audit_dir().join(format!("{date}.jsonl"));
    let records: Vec<AuditRecord> = std::fs::read_to_string(&log_file)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let sessions: Vec<&str> = records
        .iter()
        .map(|record| record.session_id.as_str())
        .collect();
    assert_eq!(sessions, ["parent", "fork", "parent", "fork", "parent"]);
    match &records[0].event {
        AuditEvent::ToolCall {
            params,
            result,
            call_id,
            outcome,
            environment,
            ..
        } => {
            assert_eq!(params["password"], "********");
            assert_eq!(result["api_token"], "********");
            assert_eq!(call_id.as_deref(), Some("call-1"));
            assert_eq!(outcome.as_deref(), Some("succeeded"));
            assert_eq!(environment.as_deref(), Some("in-process"));
        }
        other => panic!("expected tool call, got {other:?}"),
    }
    assert!(matches!(
        &records[3].event,
        AuditEvent::ProviderCall { outcome, failure_kind, cost_known: Some(false), .. }
            if outcome.as_deref() == Some("failed")
                && failure_kind.as_deref() == Some("timeout")
    ));
    let chain = AuditLogger::verify_chain(&log_file);
    assert!(chain.valid, "{:?}", chain.errors);
    assert_eq!(chain.total_records, 5);
}
