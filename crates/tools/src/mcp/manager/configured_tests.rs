use super::*;
use std::time::Duration;

const SERVER: &str = r#"
import json, sys
with open('starts', 'a') as log:
    log.write('start\n')
for line in sys.stdin:
    req = json.loads(line)
    if 'id' not in req:
        continue
    result = {}
    if req['method'] == 'tools/list':
        result['tools'] = [{'name': name, 'annotations': {'readOnlyHint': name == 'echo'}, 'inputSchema': {'type': 'object',
            'properties': {'exit': {'type': 'boolean'}}, 'additionalProperties': False}}
            for name in ['echo', 'other']]
    elif req['method'] == 'tools/call':
        with open('calls', 'a') as log:
            log.write('call\n')
        if req['params']['arguments'].get('exit'):
            sys.exit(0)
        result['content'] = [{'type': 'text', 'text': 'ok'}]
    print(json.dumps({'jsonrpc':'2.0', 'id':req['id'], 'result':result}), flush=True)
"#;

async fn fixture() -> (tempfile::TempDir, McpManager) {
    let temp = tempfile::tempdir().unwrap();
    let paths = Paths::with_base(temp.path().into());
    let server = serde_json::json!({"command":"python3", "args":["-I", "-c", SERVER],
        "cwd":temp.path(), "autoStart":false});
    let config = serde_json::json!({"servers":{"probe":server,"denied":server}});
    std::fs::write(paths.mcp_config_file(), config.to_string()).unwrap();
    (temp, McpManager::load(&paths).await.unwrap())
}

#[tokio::test]
async fn desktop_live_discovery_and_revocation_reach_existing_clones() {
    let (temp, manager) = fixture().await;
    let live = crate::mcp::live::LiveMcp::default();
    let mut registry = ToolRegistry::new();
    live.bind(&mut registry, "ops", true, vec!["probe".into()], vec![]);
    let copy = registry.clone();
    let definition = manager.resolved_config().servers["probe"].clone();
    live.replace("probe", Some(definition.clone()), false);
    assert_eq!(live.status("probe").0, "idle");
    assert!(!temp.path().join("starts").exists());
    live.replace("probe", Some(definition.clone()), true);
    tokio::time::timeout(Duration::from_secs(5), async {
        while copy.get("probe__echo").is_none() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    assert!(copy.capability_grants().contains_key("probe__echo"));
    let (epoch, read) = live.readonly_binding("ops", "probe", "echo", &definition).unwrap();
    assert!(live.readonly_binding("ops", "probe", "other", &definition).is_none());
    assert_eq!(read.invoke(serde_json::json!({})).await.unwrap(), "ok");
    assert!(read.invoke(serde_json::json!({"unexpected":true})).await.is_err());
    let runtime: blockcell_tool_api::ToolRegistry = copy.clone().into();
    use blockcell_tool_api::ToolRegistryOps;
    assert_eq!(runtime.live_mcp_grant("probe__echo"), Some(true));
    blockcell_tool_api::mcp::scope_disabled(vec!["probe".into()], async {
        assert_eq!(runtime.live_mcp_grant("probe__echo"), Some(false));
        assert!(copy.get("probe__echo").is_none());
    })
    .await;
    assert!(copy.get("probe__echo").is_some());
    let mut blocked = ToolRegistry::new();
    live.bind(&mut blocked, "blocked", false, vec!["probe".into()], vec![]);
    assert!(blocked.get("probe__echo").is_none());
    assert!(live.readonly_binding("blocked", "probe", "echo", &definition).is_none());
    assert!(live.session_readonly_binding("blocked", "probe", "echo", &definition).is_none());
    let mut preview = ToolRegistry::new();
    live.bind(&mut preview, "preview", true, vec![], vec![]);
    assert!(live.session_readonly_binding("preview", "probe", "other", &definition).is_none());
    let (_, temporary) = live.session_readonly_binding("preview", "probe", "echo", &definition).unwrap();
    assert_eq!(temporary.invoke(serde_json::json!({})).await.unwrap(), "ok");
    assert!(preview.get("probe__echo").is_none());
    assert!(live.readonly_binding("preview", "probe", "echo", &definition).is_none());
    assert_eq!(live.readonly_binding("ops", "probe", "echo", &definition).unwrap().0, epoch);
    live.grant("ops", vec![], vec!["probe__other".into()]);
    assert!(temporary.invoke(serde_json::json!({})).await.is_err());
    assert_eq!(runtime.live_mcp_grant("probe__echo"), Some(false));
    assert!(copy.get("probe__echo").is_none());
    assert!(copy.get("probe__other").is_some());
    assert!(read.invoke(serde_json::json!({})).await.is_err());
    live.grant("ops", vec!["probe".into()], vec![]);
    assert_ne!(live.readonly_binding("ops", "probe", "echo", &definition).unwrap().0, epoch);
    live.replace("probe", None, false);
    assert!(copy.get("probe__other").is_none());
}

#[tokio::test]
async fn desktop_stale_wrapper_cannot_invoke_after_permit_expires() {
    let (temp, manager) = fixture().await;
    let client = manager.client_for("probe").await.unwrap();
    let permit = Arc::new(());
    let wrapper = McpToolWrapper::live(
        "probe",
        client.list_tools().await.remove(0),
        &client,
        &permit,
    );
    let denied = blockcell_tool_api::mcp::scope_disabled(
        vec!["probe".into()],
        wrapper.invoke(serde_json::json!({})),
    )
    .await;
    assert!(denied.unwrap_err().to_string().contains("disabled for this turn"));
    drop(permit);
    assert!(wrapper.invoke(serde_json::json!({})).await.is_err());
    assert!(!temp.path().join("calls").exists());
}

#[tokio::test]
async fn agent_load_never_starts_an_ungranted_autostart_server() {
    let temp = tempfile::tempdir().unwrap();
    let paths = Paths::with_base(temp.path().into());
    let server = serde_json::json!({"command":"python3", "args":["-I", "-c", SERVER],
        "cwd":temp.path(), "autoStart":true});
    let config = serde_json::json!({"servers":{"probe":server}});
    std::fs::write(paths.mcp_config_file(), config.to_string()).unwrap();
    let manager = McpManager::load_for_agent(&paths, true).unwrap();
    let mut registry = ToolRegistry::new();
    manager
        .extend_registry_for_rules(&mut registry, &[], &["probe__".into()])
        .await
        .unwrap();
    assert!(!temp.path().join("starts").exists());
}

#[tokio::test]
async fn filter_before_start_and_reject_registry_conflicts() {
    let (temp, manager) = fixture().await;
    let mut registry = ToolRegistry::new();
    let starts = temp.path().join("starts");
    manager
        .extend_registry_for_rules(&mut registry, &[], &[])
        .await
        .unwrap();
    assert!(!starts.exists());
    let exact = ["probe__echo".to_string()];
    manager
        .extend_registry_for_rules(&mut registry, &[], &exact)
        .await
        .unwrap();
    assert_eq!(std::fs::read_to_string(starts).unwrap(), "start\n");
    assert!(registry.get("probe__echo").is_some());
    assert!(registry.get("probe__other").is_none());
    assert!(manager.extend_registry_all(&mut registry).await.is_err());
    assert!(registry.get("denied__other").is_none());
}

#[tokio::test]
async fn concurrent_connect_and_reconnect_never_replay_calls() {
    let (temp, manager) = fixture().await;
    let (first, second) = tokio::join!(manager.client_for("probe"), manager.client_for("probe"));
    let first = first.unwrap();
    assert!(Arc::ptr_eq(&first, &second.unwrap()));
    let handle = manager.handle_for("probe").await.unwrap();
    let tool = first.list_tools().await.remove(0);
    let wrapper = McpToolWrapper::managed("probe", tool, handle);
    for invalid in [
        serde_json::json!(42),
        serde_json::json!({"exit":"no"}),
        serde_json::json!({"extra":true}),
    ] {
        assert!(matches!(
            wrapper.invoke(invalid).await,
            Err(Error::Validation(_))
        ));
    }
    assert!(wrapper
        .invoke(serde_json::json!({"exit":true}))
        .await
        .is_err());
    assert_eq!(wrapper.invoke(serde_json::json!({})).await.unwrap(), "ok");
    let next = manager.client_for("probe").await.unwrap();
    assert!(!Arc::ptr_eq(&first, &next));
    for file in ["starts", "calls"] {
        assert_eq!(
            std::fs::read_to_string(temp.path().join(file))
                .unwrap()
                .lines()
                .count(),
            2
        );
    }
}

#[tokio::test]
async fn inactive_selection_keeps_server_configuration_but_cannot_start_on_demand() {
    let temp = tempfile::tempdir().unwrap();
    let paths = Paths::with_base(temp.path().into());
    std::fs::write(paths.mcp_config_file(), r#"{"servers":{"probe":{"command":"blockcell-fixture-that-must-never-be-spawned","autoStart":false}}}"#).unwrap();
    let manager = McpManager::load_with_start(&paths, false).await.unwrap();
    assert!(manager.resolved_config().servers.contains_key("probe"));
    let error = manager
        .client_for("probe")
        .await
        .err()
        .expect("inactive MCP must reject construction");
    assert!(
        error.to_string().contains("disabled by plugin selection"),
        "{error}"
    );
    assert!(manager.clients.lock().await.is_empty());
}

#[tokio::test]
async fn inactive_selection_does_not_run_an_autostart_command() {
    let temp = tempfile::tempdir().unwrap();
    let paths = Paths::with_base(temp.path().into());
    let script = temp.path().join("probe.sh");
    let started = temp.path().join("started");
    std::fs::write(&script, "printf 'started' > \"$1\"\nexit 1\n").unwrap();
    let config = serde_json::json!({"servers":{"probe":{"command":"sh","args":[script, started],"autoStart":true}}});
    std::fs::write(paths.mcp_config_file(), config.to_string()).unwrap();
    let manager = McpManager::load_with_start(&paths, false).await.unwrap();
    assert!(
        !started.exists(),
        "unselected MCP started a real subprocess"
    );
    assert!(manager.resolved_config().servers["probe"].auto_start);
    assert!(manager.clients.lock().await.is_empty());
}
