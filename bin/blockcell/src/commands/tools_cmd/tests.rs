use super::super::plugin_plan::{HostPluginPlan, Selection};
use super::HostTools;
use blockcell_core::Paths;
use serde_json::{json, Value};
use std::fs;

fn exclude_data() -> Selection<'static> {
    Selection {
        exclude: &["tools.data"],
        ..Selection::default()
    }
}

#[tokio::test]
async fn alert_source_uses_host_tools_selection() -> anyhow::Result<()> {
    use crate::commands::alerts_cmd::tests::{assert_data_alert_state, create_data_alert};
    for (host, defaults, allowed) in [
        (Selection::default(), exclude_data(), true),
        (exclude_data(), Selection::default(), false),
    ] {
        let temp = tempfile::tempdir()?;
        let paths = Paths::with_base(temp.path().to_owned());
        let params = create_data_alert(&paths).await?;
        let tools = HostTools::load(&paths, &HostPluginPlan::compile(host, defaults)?).await?;
        tools.test_tool(&paths, "alert_rule", &params).await?;
        assert_data_alert_state(&paths, allowed)?;
    }
    Ok(())
}

#[tokio::test]
async fn list_and_info_display_the_host_selection() -> anyhow::Result<()> {
    let temp = tempfile::tempdir()?;
    let paths = Paths::with_base(temp.path().to_owned());
    for (plan, visible) in [
        (HostPluginPlan::all_compiled()?, true),
        (
            HostPluginPlan::compile(Selection::default(), exclude_data())?,
            true,
        ),
        (
            HostPluginPlan::compile(exclude_data(), Selection::default())?,
            false,
        ),
    ] {
        let tools = HostTools::load(&paths, &plan).await?;
        let all = tools.list(None);
        let filtered = tools.list(Some("dOcUmEnTs"));
        assert!(all.contains("📂 Filesystem"));
        assert!(!filtered.contains("📂 Filesystem"));
        assert!(filtered.contains("📂 Data/Documents"));
        assert!(filtered.contains("office_write"));
        assert_eq!(all.contains("     data_process "), visible);
        assert_eq!(filtered.contains("     data_process "), visible);
        let info = tools.info("data_process");
        if visible {
            let text = info?;
            assert!(text.contains("🔧 data_process"));
            assert!(text.contains("  Parameters:"));
            assert!(text.contains("(required) [read_csv|write_csv|query|stats|transform]"));
        } else {
            assert_eq!(info.unwrap_err().to_string(), "Tool 'data_process' not found.\n\nUse `blockcell tools list` to see all available tools.");
        }
    }
    Ok(())
}

#[tokio::test]
async fn test_tool_writes_csv_only_when_host_allows_it() -> anyhow::Result<()> {
    for (plan, allowed) in [
        (HostPluginPlan::all_compiled()?, true),
        (
            HostPluginPlan::compile(Selection::default(), exclude_data())?,
            true,
        ),
        (
            HostPluginPlan::compile(exclude_data(), Selection::default())?,
            false,
        ),
    ] {
        let temp = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR"))?;
        let paths = Paths::with_base(temp.path().to_owned());
        let target = paths.workspace().join("probe.csv");
        let tools = HostTools::load(&paths, &plan).await?;
        let params = json!({"action":"write_csv", "path":"probe.csv", "data":[{"batch":14}]});
        let result = tools
            .test_tool(&paths, "data_process", &params.to_string())
            .await;
        let malformed = tools
            .test_tool(&paths, "data_process", "{")
            .await
            .unwrap_err();
        if allowed {
            result?;
            assert_eq!(fs::read_to_string(target)?, "batch\n14\n");
            assert!(malformed
                .to_string()
                .starts_with("Failed to parse JSON params: "));
        } else {
            assert_eq!(
                result.unwrap_err().to_string(),
                "Tool 'data_process' not found"
            );
            assert_eq!(malformed.to_string(), "Tool 'data_process' not found");
            assert!(!target.try_exists()?);
        }
    }
    Ok(())
}

#[tokio::test]
async fn host_catalog_displays_mcp_without_an_agent_grant() -> anyhow::Result<()> {
    let temp = tempfile::tempdir()?;
    let paths = Paths::with_base(temp.path().to_owned());
    let peer = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tests/fixtures/catalog_mcp.py"
    );
    fs::write(
        paths.mcp_config_file(),
        json!({"servers": {"sample": {
            "command": "python3", "args": [peer, temp.path().join("calls.jsonl")]
        }}})
        .to_string(),
    )?;
    let plan = HostPluginPlan::compile(exclude_data(), Selection::default())?;
    let tools = HostTools::load(&paths, &plan).await?;
    assert!(tools.list(None).contains("sample__host_only"));
    assert!(tools
        .info("sample__host_only")?
        .contains("fixture host_only"));
    Ok(())
}

#[cfg(unix)]
#[tokio::test]
async fn empty_mcp_peer_lives_until_host_tools_drop() -> anyhow::Result<()> {
    let temp = tempfile::tempdir()?;
    let paths = Paths::with_base(temp.path().to_owned());
    let lock_path = temp.path().join("empty-peer.lock");
    let peer = r#"import fcntl, json, sys
for line in sys.stdin:
    req = json.loads(line)
    if 'id' not in req:
        continue
    if req['method'] == 'initialize':
        result = {'protocolVersion': req['params']['protocolVersion'], 'capabilities': {'tools': {}}, 'serverInfo': {'name': 'empty', 'version': '1'}}
    elif req['method'] == 'tools/list':
        lock = open(sys.argv[1], 'a')
        fcntl.flock(lock, fcntl.LOCK_EX)
        result = {'tools': []}
    else:
        raise ValueError(req['method'])
    print(json.dumps({'jsonrpc': '2.0', 'id': req['id'], 'result': result}), flush=True)
"#;
    fs::write(
        paths.mcp_config_file(),
        json!({"servers": {"empty": {"command": "python3", "args": ["-c", peer, lock_path]}}})
            .to_string(),
    )?;
    let tools = HostTools::load(&paths, &HostPluginPlan::all_compiled()?).await?;
    let probe = fs::OpenOptions::new().write(true).open(lock_path)?;
    assert!(
        matches!(probe.try_lock(), Err(fs::TryLockError::WouldBlock)),
        "empty MCP peer must still hold the lock while HostTools is alive"
    );
    drop(tools);
    probe.try_lock()?;
    Ok(())
}

#[tokio::test]
async fn toggle_records_then_clears_a_host_excluded_tool() -> anyhow::Result<()> {
    let temp = tempfile::tempdir()?;
    let paths = Paths::with_base(temp.path().to_owned());
    paths.ensure_dirs()?;
    let toggles = paths.workspace().join("toggles.json");
    let original = json!({"skills":{"keep":false}, "tools":{"other":false}});
    fs::write(&toggles, original.to_string())?;
    let plan = HostPluginPlan::compile(exclude_data(), Selection::default())?;
    let tools = HostTools::load(&paths, &plan).await?;
    tools.toggle(&toggles, "data_process", false)?;
    let stored: Value = serde_json::from_slice(&fs::read(&toggles)?)?;
    assert_eq!(stored["tools"]["data_process"], false);
    tools.toggle(&toggles, "data_process", true)?;
    assert_eq!(
        serde_json::from_slice::<Value>(&fs::read(toggles)?)?,
        original
    );
    Ok(())
}
