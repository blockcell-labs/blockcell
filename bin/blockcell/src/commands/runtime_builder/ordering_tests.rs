use super::super::plugin_plan::{HostPluginPlan, Selection};
use super::RuntimeBuilder;
use blockcell_agent::hooks::{HookContext, HookEvent};
use blockcell_agent::runtime_kernel::{AgentEvent, AgentEventContext, EventDecision};
use blockcell_core::{Config, Paths};
use blockcell_providers::ProviderPool;
use blockcell_tools::mcp::manager::McpManager;
use serde_json::json;
use std::{fs, path::Path, sync::Arc};

const HOOKS: &str = r#"
version: 1
hooks:
  - event: user_prompt
    command: "printf '%s\\n' z-prompt >> hook-order.log"
    timeout: 5
  - event: pre_tool_use
    matcher: "write_*"
    command: "printf '%s\\n' unmatched-write >> hook-order.log"
    timeout: 5
  - event: agent_stop
    command: "printf '%s\\n' z-stop >> hook-order.log"
    timeout: 5
  - event: session_start
    command: "printf '%s\\n' z-session >> hook-order.log"
    timeout: 5
  - event: pre_tool_use
    matcher: "read_*|list_dir"
    command: "printf '%s\\n' z-pre >> hook-order.log"
    timeout: 5
  - event: user_prompt
    command: "printf '%s\\n' a-prompt-failed >> hook-order.log; exit 7"
    timeout: 5
  - event: session_start
    command: "printf '%s\\n' a-session >> hook-order.log"
    timeout: 5
  - event: post_tool_use
    matcher: "read_*"
    command: "printf '%s\\n' a-post >> hook-order.log"
    timeout: 5
  - event: pre_tool_use
    matcher: "read_file"
    command: "printf '%s\\n' a-pre >> hook-order.log"
    timeout: 5
  - event: agent_stop
    command: "printf '%s\\n' a-stop >> hook-order.log"
    timeout: 5
  - event: user_prompt
    command: "printf '%s\\n' m-prompt >> hook-order.log"
    timeout: 5
  - event: post_tool_use
    matcher: "read_file|list_dir"
    command: "printf '%s\\n' z-post >> hook-order.log"
    timeout: 5
"#;

fn marker_lines(directory: &Path) -> anyhow::Result<Vec<String>> {
    let file = directory.join("hook-order.log");
    if !file.exists() {
        return Ok(Vec::new());
    }
    Ok(fs::read_to_string(file)?
        .lines()
        .map(str::to_owned)
        .collect())
}

fn events() -> Vec<AgentEvent> {
    vec![
        AgentEvent::TurnStart {
            user_input: "first prompt".into(),
            is_new_session: true,
        },
        AgentEvent::ToolPreExecute {
            tool_name: "exec".into(),
            call_id: "unmatched".into(),
            arguments: json!({}),
        },
        AgentEvent::ToolPreExecute {
            tool_name: "read_file".into(),
            call_id: "read".into(),
            arguments: json!({"path": "sample.txt"}),
        },
        AgentEvent::ToolPostExecute {
            tool_name: "read_file".into(),
            call_id: "read".into(),
            arguments: json!({"path": "sample.txt"}),
            result: json!({"content": "sample"}),
            is_error: false,
            duration_ms: 1,
        },
        AgentEvent::StepStart { iteration: 1 },
        AgentEvent::TurnEnd {
            final_response: "first answer".into(),
            error: None,
        },
        AgentEvent::TurnStart {
            user_input: "second prompt".into(),
            is_new_session: false,
        },
        AgentEvent::TurnEnd {
            final_response: "second answer".into(),
            error: None,
        },
    ]
}

async fn legacy_snapshots(directory: &Path) -> anyhow::Result<Vec<Vec<String>>> {
    fs::create_dir_all(directory)?;
    let file = directory.join("hooks.yaml");
    fs::write(&file, HOOKS)?;
    let manager = blockcell_host_services::resources::load_hook_manager(&file);
    assert_eq!(manager.len(), 12);
    let mut snapshots = Vec::new();
    let sequence: &[&[(HookEvent, Option<&str>)]] = &[
        &[
            (HookEvent::SessionStart, None),
            (HookEvent::UserPrompt, None),
        ],
        &[(HookEvent::PreToolUse, Some("exec"))],
        &[(HookEvent::PreToolUse, Some("read_file"))],
        &[(HookEvent::PostToolUse, Some("read_file"))],
        &[],
        &[(HookEvent::AgentStop, None)],
        &[(HookEvent::UserPrompt, None)],
        &[(HookEvent::AgentStop, None)],
    ];
    for group in sequence {
        for (event, tool) in *group {
            let results = manager
                .fire(&HookContext {
                    event: *event,
                    tool_name: tool.map(str::to_owned),
                    session_id: "ordering-session".into(),
                    cwd: directory.display().to_string(),
                    ..Default::default()
                })
                .await;
            let successes: Vec<_> = results.iter().map(|result| result.success).collect();
            match event {
                HookEvent::UserPrompt => assert_eq!(successes, [true, false, true]),
                HookEvent::PreToolUse if *tool == Some("exec") => assert!(results.is_empty()),
                _ => assert_eq!(successes, [true, true]),
            }
        }
        snapshots.push(marker_lines(directory)?);
    }
    let expected = [
        "z-session",
        "a-session",
        "z-prompt",
        "a-prompt-failed",
        "m-prompt",
        "z-pre",
        "a-pre",
        "a-post",
        "z-post",
        "z-stop",
        "a-stop",
        "z-prompt",
        "a-prompt-failed",
        "m-prompt",
        "z-stop",
        "a-stop",
    ];
    assert_eq!(snapshots.last().unwrap(), &expected);
    assert_eq!(snapshots[0], snapshots[1]);
    assert_eq!(snapshots[3], snapshots[4]);
    Ok(snapshots)
}

#[cfg(unix)]
#[tokio::test]
async fn loaded_legacy_hooks_keep_file_order_across_host_default_and_local_selections(
) -> anyhow::Result<()> {
    let directory = tempfile::tempdir()?;
    let baseline = legacy_snapshots(&directory.path().join("legacy")).await?;
    let all = Selection::default();
    let empty = Selection {
        only: Some(&[]),
        ..Default::default()
    };
    for (name, host_selection, defaults, local) in [
        ("all", all, all, all),
        ("host-empty", empty, all, all),
        ("defaults-empty", all, empty, all),
        ("local-empty", all, all, empty),
    ] {
        let root = Paths::with_base(directory.path().join(name));
        root.ensure_dirs()?;
        let paths = root.for_agent("ordering");
        paths.ensure_dirs()?;
        fs::create_dir_all(paths.managed_builtin_skills_dir())?;
        fs::write(paths.base.join("hooks.yaml"), HOOKS)?;
        let host = HostPluginPlan::compile(host_selection, defaults)?;
        let plan = host.agent("ordering", local)?;
        let mut config = Config::default();
        config.agents.defaults.workspace = paths.workspace().display().to_string();
        config.security.path_access.policy_file = paths.path_access_file().display().to_string();
        config.agents.ghost.learning.enabled = false;
        let pool = ProviderPool::from_entries(Vec::new());
        let manager = Arc::new(McpManager::load(&root).await?);
        let mut runtime = RuntimeBuilder::Gateway
            .build(&plan, &config, &paths, &pool, &manager)
            .await?;
        runtime.set_agent_id(Some("ordering".into()));
        runtime.set_background_tasks_enabled(false);
        let context = AgentEventContext {
            agent_id: "ordering".into(),
            session_id: "ordering-session".into(),
            channel: "gateway".into(),
            chat_id: "ordering-chat".into(),
            ..Default::default()
        };
        for (index, mut event) in events().into_iter().enumerate() {
            assert_eq!(
                runtime.event_bus().dispatch(&context, &mut event).await,
                EventDecision::Continue,
                "selection={name}, event={index}"
            );
            assert_eq!(
                marker_lines(&paths.workspace())?,
                baseline[index],
                "selection={name}, event={index}"
            );
        }
    }
    Ok(())
}
