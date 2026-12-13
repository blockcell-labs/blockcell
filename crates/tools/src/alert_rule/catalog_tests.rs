use crate::{ToolContext, ToolRegistry};
use blockcell_core::Result;
use serde_json::{json, Value};
use std::path::Path;

fn context(workspace: &Path) -> ToolContext {
    ToolContext {
        workspace: workspace.to_owned(),
        base: workspace.to_owned(),
        config: Default::default(),
        session_key: "cli:alert-test".into(),
        channel: "cli".into(),
        chat_id: "alert-test".into(),
        permissions: Default::default(),
        sandbox_writable_roots: None,
        builtin_skills_dir: None,
        active_skill_dir: None,
        account_id: None,
        sender_id: None,
        sender_role: None,
        task_manager: None,
        memory_store: None,
        memory_file_store: None,
        ghost_memory_lifecycle: None,
        skill_file_store: None,
        session_search: None,
        outbound_tx: None,
        capability_registry: None,
        core_evolution: None,
        event_emitter: None,
        channel_contacts_file: None,
        channel_contacts: None,
        response_cache: None,
        tool_results: None,
        runtime_handle: None,
        agent_identity: None,
        skill_mutex: None,
        agent_type_registry: None,
        evolution_workflow_store: None,
    }
}

#[test]
fn alert_source_and_callbacks_inherit_exec_policy_and_parent_catalog() {
    let workspace = tempfile::tempdir().unwrap();
    let mut ctx = context(workspace.path());
    ctx.config.tools.exec.sandbox_policy = Some("full-access".into());
    let catalog = crate::BuiltinToolCatalog::default().without_packages(&["tools.data"]);
    let registry = super::alert_tool_registry(&ctx, catalog);
    let params = json!({"path": "scripts/probe.py"});
    for name in ["exec", "exec_local", "exec_skill_script"] {
        assert_eq!(
            registry.get(name).unwrap().execution_environment(&params),
            crate::ExecutionEnvironment::FullAccess,
            "{name}"
        );
    }
    assert!(registry.get("data_process").is_none());
    let empty = crate::BuiltinToolCatalog::from_package_ids(&[]).unwrap();
    assert!(super::alert_tool_registry(&ctx, empty)
        .tool_names()
        .is_empty());
}

async fn evaluate_and_read_history(
    data: bool,
    workspace: &Path,
    source: Value,
    metric_path: &str,
    actions: Value,
) -> Result<(Value, Value)> {
    let registry = ToolRegistry::with_configured_exec_and_catalog(
        &Default::default(),
        crate::BuiltinToolCatalog::default().without_packages(if data {
            &[]
        } else {
            &["tools.data"]
        }),
    );
    let ctx = context(workspace);
    let alert = |params| registry.execute("alert_rule", ctx.clone(), params);
    let rule = alert(json!({
        "action": "create", "name": "one row", "source": source,
        "metric_path": metric_path, "operator": "gt", "threshold": 0, "on_trigger": actions
    }))
    .await?;
    let id = rule["rule_id"].as_str().unwrap();
    let result = alert(json!({"action": "evaluate", "rule_id": id})).await?;
    let history = alert(json!({"action": "history", "rule_id": id})).await?;
    Ok((result, history))
}

#[tokio::test]
async fn disabled_alert_source_is_not_dispatched() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    std::fs::write(
        workspace.path().join("toggles.json"),
        r#"{"tools":{"data_process":false}}"#,
    )?;
    let (result, _) = evaluate_and_read_history(
        true,
        workspace.path(),
        json!({"tool":"data_process","params":{"action":"query","data":[{"value":1}]}}),
        "total_rows",
        json!([]),
    )
    .await?;
    assert!(result["error"].as_str().unwrap().contains("disabled"));
    Ok(())
}

#[tokio::test]
async fn data_source_respects_catalog_and_persists_outcome() -> Result<()> {
    for data in [true, false] {
        let workspace = tempfile::tempdir()?;
        let (result, history) = evaluate_and_read_history(
            data,
            workspace.path(),
            json!({"tool": "data_process", "params": {"action": "query", "data": [{"value": 1}]}}),
            "total_rows",
            json!([]),
        )
        .await?;
        assert!(history["last_check_at"].is_i64());
        if data {
            assert_eq!(result["triggered"], true);
            assert_eq!(history["last_value"], 1.0);
            assert_eq!(history["trigger_count"], 1);
            assert!(history["last_triggered_at"].is_i64());
            assert!(history["last_error"].is_null());
        } else {
            assert_eq!(result["triggered"], false);
            let error = history["last_error"].as_str().unwrap();
            assert!(error.contains("Unknown tool: data_process"));
            assert_eq!(result["error"], format!("Source tool failed: {error}"));
            assert_eq!(history["trigger_count"], 0);
            assert!(history["last_triggered_at"].is_null());
            assert!(history["last_value"].is_null());
        }
    }
    Ok(())
}

#[tokio::test]
async fn action_catalog_controls_csv_write_without_affecting_other_actions() -> Result<()> {
    for data in [true, false] {
        let workspace = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR"))?;
        std::fs::write(workspace.path().join("input.txt"), "sample")?;
        let (result, history) = evaluate_and_read_history(
            data,
            workspace.path(),
            json!({"tool": "read_file", "params": {"path": "input.txt"}}),
            "total_lines",
            json!([
                {"tool": "data_process", "require_confirm": false, "params": {
                    "action": "write_csv", "path": "action.csv", "data": [{"value": "sample"}]
                }},
                {"tool": "write_file", "require_confirm": false,
                 "params": {"path": "action.txt", "content": "triggered"}}
            ]),
        )
        .await?;
        assert_eq!(result["triggered"], true);
        assert_eq!(history["trigger_count"], 1);
        assert!(history["last_triggered_at"].is_i64());
        assert!(history["last_error"].is_null());
        let actions = &result["action_results"];
        assert_eq!(actions[1]["status"], "executed");
        assert_eq!(
            std::fs::read_to_string(workspace.path().join("action.txt"))?,
            "triggered"
        );
        let csv = workspace.path().join("action.csv");
        if data {
            assert_eq!(actions[0]["status"], "executed");
            assert_eq!(
                std::fs::read_to_string(csv)?.lines().collect::<Vec<_>>(),
                ["value", "sample"]
            );
        } else {
            assert!(!csv.exists());
            assert_eq!(actions[0]["status"], "error");
            assert!(actions[0]["error"]
                .as_str()
                .unwrap()
                .contains("Unknown tool: data_process"));
        }
    }
    Ok(())
}
