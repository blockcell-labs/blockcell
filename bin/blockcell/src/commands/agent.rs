use super::agent_catalog::ToolExecution;
use blockcell_agent::{ConfirmRequest, MessageBus, TaskManager};
use blockcell_channels::ChannelManager;
use blockcell_core::{Config, InboundMessage, Paths};
use blockcell_storage::checkpoint::CheckpointManager;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tokio::sync::{broadcast, mpsc};
use tracing::info;

#[cfg(all(test, unix))]
mod exit_probe;
pub(crate) mod oneshot;
mod setup;
mod shutdown;
#[cfg(all(test, unix))]
mod startup_probe;
mod tui;
mod workers;

use super::plugin_plan::{HostPluginPlan, Selection};
use super::runtime_builder::RuntimeBuilder;
use super::runtime_cron::prepare_agent_cron;
use super::slash_commands::{CommandContext, CommandResult, SLASH_COMMAND_HANDLER};
use setup::{build_pool_with_overrides, extract_media_from_input, resolve_agent_context};
use tui::{clear_prompt_line, read_line_with_command_picker, restore_prompt_line, short_task_id};

fn coding_team_summary(event: &serde_json::Value) -> Option<String> {
    let team = &event["coding_team"];
    let stage = match team["stage"].as_str()? {
        "reviewing" => "lead review",
        "incomplete" => "incomplete",
        _ => return None,
    };
    let members = team["members"].as_array()?.iter().map(|member| {
        format!("{} #{} {} ({} tokens, {} tools, {} files)",
            member["name"].as_str().unwrap_or_default(), member["round"],
            member["status"].as_str().unwrap_or_default(), member["tokens"], member["tools"], member["files"])
    }).collect::<Vec<_>>();
    Some(format!("Team {stage}: {}", members.join("; ")))
}

pub async fn run(
    message: Option<String>,
    agent: Option<String>,
    session: Option<String>,
    model: Option<String>,
    provider: Option<String>,
    background: bool,
    forced_interaction_mode: Option<blockcell_agent::InteractionMode>,
) -> anyhow::Result<()> {
    run_with_plan(
        message,
        agent,
        session,
        model,
        provider,
        background,
        forced_interaction_mode,
        HostPluginPlan::all_compiled()?,
    )
    .await
}

pub(super) async fn run_with_plan(
    message: Option<String>,
    agent: Option<String>,
    session: Option<String>,
    model: Option<String>,
    provider: Option<String>,
    background: bool,
    forced_interaction_mode: Option<blockcell_agent::InteractionMode>,
    host_plan: HostPluginPlan,
) -> anyhow::Result<()> {
    let mut root_paths = Paths::new();
    let _host_activity = blockcell_core::host_activity::HostActivityGuard::shared(&root_paths)?;
    super::env_file::ensure_and_load_blockcell_env(&root_paths)?;
    let root_config = Config::load_or_default(&root_paths)?;
    root_paths.apply_workspace_config(&root_config.agents.defaults.workspace);
    let host_plan = host_plan.restricted_by_config(&root_config)?;

    let resolved = resolve_agent_context(
        &root_config,
        &root_paths,
        agent.as_deref(),
        session.as_deref(),
    )?;
    let agent_id = resolved.agent_id.clone();
    let plan = host_plan.configured_agent(&agent_id, Selection::default())?;
    let session = resolved.session;
    let paths = resolved.paths;
    paths.ensure_dirs()?;

    let mut config = resolved.config;
    let sandbox_needed = config.tools.exec.sandbox_policy.as_deref() != Some("full-access");
    let sandbox_unavailable = cfg!(target_os = "linux")
        && sandbox_needed
        && !blockcell_tools::sandbox::native_sandbox_available();
    if sandbox_unavailable {
        eprintln!(
            "Warning: Linux sandbox unavailable; install bubblewrap with `sudo apt install bubblewrap` (or use dnf/pacman). Shell execution will require approval."
        );
    }
    let mcp_manager = ToolExecution::Agent(&plan).load_mcp(&root_paths).await?;
    let provider_pool = build_pool_with_overrides(&mut config, model, provider)?;

    // Ensure builtin skills are extracted outside the project (silent, skips existing)
    let _ = super::embedded_skills::extract_to_directory(&paths.managed_builtin_skills_dir());

    let profile = if message.is_some() {
        RuntimeBuilder::OneShot {
            background,
            shell_unavailable: sandbox_unavailable,
            mode: forced_interaction_mode,
        }
    } else {
        RuntimeBuilder::Interactive {
            shell_unavailable: sandbox_unavailable,
            mode: forced_interaction_mode,
        }
    };
    let mut prepared = profile
        .prepare(
            &agent_id,
            &plan,
            &config,
            &paths,
            &provider_pool,
            &mcp_manager,
        )
        .await?;
    if let Some(msg) = message {
        let mut runtime = prepared.runtime;
        runtime.set_task_manager(TaskManager::new());
        // Create event broadcast channel for streaming output
        // 容量 2048：避免长 streaming 响应（大量 token 事件）导致 receiver Lagged
        let (event_tx, mut event_rx) = broadcast::channel::<String>(2048);
        runtime.set_event_tx(event_tx.clone());
        if std::env::var("BLOCKCELL_CODING_DELEGATION").as_deref() != Ok("0") {
            runtime.init_runtime_handle();
        }

        // Spawn event handler for streaming token output
        let event_handler = oneshot::OutputTask::new(tokio::spawn(async move {
            use std::io::Write;
            let mut stdout = std::io::stdout();
            let mut emitted_text_delta = false;
            let mut emitted_thinking = false;
            loop {
                match event_rx.recv().await {
                    Ok(event_str) => {
                        if let Ok(event) = serde_json::from_str::<serde_json::Value>(&event_str) {
                            let event_type =
                                event.get("type").and_then(|v| v.as_str()).unwrap_or("");
                            match event_type {
                                "token" => {
                                    if let Some(delta) = event.get("delta").and_then(|v| v.as_str())
                                    {
                                        // 在 thinking 之后、第一个 token 之前插入换行
                                        if emitted_thinking {
                                            println!();
                                            emitted_thinking = false;
                                        }
                                        emitted_text_delta = true;
                                        print!("{}", delta);
                                        let _ = stdout.flush();
                                    }
                                }
                                "thinking" => {
                                    if let Some(content) =
                                        event.get("content").and_then(|v| v.as_str())
                                    {
                                        emitted_thinking = true;
                                        print!("{}", content);
                                        let _ = stdout.flush();
                                    }
                                }
                                "coding_team" => {
                                    if let Some(summary) = coding_team_summary(&event) {
                                        eprintln!("\n{summary}");
                                    }
                                }
                                "tool_call_start" => {
                                    if let Some(tool) = event.get("tool").and_then(|v| v.as_str()) {
                                        eprintln!("\n🔧 Calling tool: {}...", tool);
                                    }
                                }
                                "message_done" => {
                                    if !emitted_text_delta {
                                        if let Some(content) =
                                            event.get("content").and_then(|v| v.as_str())
                                        {
                                            if !content.is_empty() {
                                                println!("\n{}", content);
                                            }
                                        }
                                    }
                                    println!();
                                    emitted_text_delta = false;
                                    emitted_thinking = false;
                                }
                                _ => {}
                            }
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(n)) => {
                        // Receiver 落后于发送者，跳过 n 条消息，继续接收
                        tracing::warn!(skipped = n, "Event receiver lagged, skipping messages");
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                        // 所有 sender 已关闭，退出循环
                        break;
                    }
                }
            }
        }));

        let inbound = InboundMessage {
            channel: "cli".to_string(),
            account_id: None,
            sender_id: "user".to_string(),
            chat_id: session.split(':').nth(1).unwrap_or("default").to_string(),
            content: msg,
            media: vec![],
            metadata: serde_json::Value::Null,
            timestamp_ms: chrono::Utc::now().timestamp_millis(),
        };

        let result = async {
            let response = runtime.process_message(inbound).await;
            runtime.wait_for_background_tasks().await;
            let response = response?;
            if let Some(error) = runtime.take_last_turn_llm_failure() {
                return Err(oneshot::LlmFailure(error).into());
            }
            if config.agents.defaults.verification.mode
                != blockcell_core::config::VerificationMode::Off
            {
                if let Some(command) = runtime.last_verification_command() {
                    eprintln!(
                        "[blockcell] verification: check-passed ({command}, exit 0; {})",
                        runtime
                            .last_verification_reason()
                            .unwrap_or("evidence is limited to this command's scope")
                    );
                } else {
                    eprintln!(
                        "[blockcell] verification: unverified ({})",
                        runtime
                            .last_verification_reason()
                            .unwrap_or("no recognized completed check")
                    );
                }
            }
            // Event handler already printed streaming output, just print final newline if needed
            if !response.is_empty() {
                println!();
            }
            Ok(())
        }
        .await;
        event_handler.abort_and_join(result).await?;

        prepared.workflows.finish_one_shot(background).await;
    } else {
        // Interactive mode with CronService
        println!("blockcell interactive mode (Ctrl+C to exit)");
        println!("Agent: {}", agent_id);
        println!("Session: {}", session);
        println!("Type /help to see all available commands.");
        println!();

        // Create message bus
        let bus = MessageBus::new(100);
        let ((inbound_tx, inbound_rx), (outbound_tx, mut outbound_rx)) = bus.split();

        // Create shutdown channel
        let (shutdown_tx, _) = broadcast::channel::<()>(1);
        let mut workers = workers::AgentWorkers::new(shutdown_tx.clone());

        // Create confirmation channel for path safety checks
        let (confirm_tx, mut confirm_rx) = mpsc::channel::<ConfirmRequest>(8);

        // Create shared task manager with workspace and progress channel for persistence
        let (progress_tx, mut progress_rx) = mpsc::channel::<blockcell_agent::AgentProgress>(100);
        let (task_manager, cleanup_handle) = super::task_services::start_task_services(
            super::runtime_jobs::JobEntry::Interactive,
            &paths,
            progress_tx,
            &shutdown_tx,
        )
        .await;
        workers.track(cleanup_handle);

        // 启动进度事件监听：在控制台打印任务阶段进度
        let mut progress_shutdown = shutdown_tx.subscribe();
        let progress_handle = tokio::spawn(async move {
            use blockcell_agent::AgentProgress;
            loop {
                let progress = tokio::select! {
                    _ = progress_shutdown.recv() => break,
                    progress = progress_rx.recv() => match progress {
                        Some(progress) => progress,
                        None => break,
                    },
                };
                match progress {
                    AgentProgress::Stage {
                        task_id,
                        stage,
                        percent,
                    } => {
                        let short_id = short_task_id(&task_id, 8);
                        if percent > 0 {
                            eprintln!("[{}] {} ({}%)", short_id, stage, percent);
                        } else {
                            eprintln!("[{}] {}", short_id, stage);
                        }
                    }
                    AgentProgress::Delta { .. } => {
                        // Delta 事件在控制台不打印（太频繁）
                    }
                    AgentProgress::Notification(_) => {
                        // Notification 由其他机制处理
                    }
                    AgentProgress::ToolCallStart { .. } | AgentProgress::ToolCallEnd { .. } => {
                        // 工具调用事件通过 event_tx (broadcast) 处理，此处忽略
                    }
                }
            }
        });
        workers.track(progress_handle);

        let mut channel_manager = ChannelManager::assemble(
            config.clone(),
            paths.clone(),
            inbound_tx.clone(),
            &host_plan.selected_channels(),
        );
        for task in channel_manager.prepare_listeners(&shutdown_tx, Some(&agent_id)) {
            workers.track(tokio::spawn(async move {
                if let Err(error) = task.run.await {
                    tracing::error!(listener = %task.label, %error, "Channel listener failed");
                }
            }));
        }

        let (event_tx, mut event_rx) = broadcast::channel::<String>(2048);
        prepared
            .bind_resident(&task_manager, outbound_tx, confirm_tx, event_tx)
            .await;
        let response_cache = prepared.runtime.response_cache().clone();

        #[cfg(all(test, unix))]
        if let Err(error) = startup_probe::checkpoint().await {
            return workers.finish(Err(error)).await;
        }

        let cron = match prepare_agent_cron(
            &plan,
            &config,
            paths.clone(),
            Some(&agent_id),
            inbound_tx.clone(),
            Some(prepared.runtime.event_emitter_handle()),
        )
        .await
        {
            Ok(cron) => cron,
            Err(error) => return workers.finish(Err(error)).await,
        };

        if let Err(error) = super::runtime_jobs::start_process_jobs(
            super::runtime_jobs::ProcessJobContext {
                inbound: None,
                host: &host_plan,
                config: &config,
                paths: &paths,
                pool: Some(&provider_pool),
                shutdown: &shutdown_tx,
                entry: super::runtime_jobs::JobEntry::Interactive,
            },
            |job, handle| workers.track_job(job.worker_name, job.criticality, handle),
        ) {
            return workers.finish(Err(error)).await;
        }

        // 共享当前输入行和光标位置状态，用于事件处理器在打印后台结果/进度时
        // 先清除输入行和建议，打印完毕后重新渲染提示（含光标位置）
        let current_input: Arc<std::sync::Mutex<(String, usize)>> =
            Arc::new(std::sync::Mutex::new((String::new(), 0)));

        // Spawn event handler for streaming token output
        let event_handler_handle = {
            let current_input = current_input.clone();
            tokio::spawn(async move {
                use std::io::Write;
                let mut stdout = std::io::stdout();
                // Track whether streaming tokens were emitted for the current response.
                // If true, message_done should NOT reprint the content (avoid duplicate).
                // If false (non-streaming path like skill loops), message_done prints content.
                let mut emitted_text_delta = false;
                let mut emitted_thinking = false;
                loop {
                    match event_rx.recv().await {
                        Ok(event_str) => {
                            if let Ok(event) = serde_json::from_str::<serde_json::Value>(&event_str)
                            {
                                let event_type =
                                    event.get("type").and_then(|v| v.as_str()).unwrap_or("");
                                match event_type {
                                    "token" => {
                                        // Streaming text token - print immediately
                                        if let Some(delta) =
                                            event.get("delta").and_then(|v| v.as_str())
                                        {
                                            // 在 thinking 之后、第一个 token 之前插入换行
                                            if emitted_thinking {
                                                println!();
                                                emitted_thinking = false;
                                            }
                                            emitted_text_delta = true;
                                            print!("{}", delta);
                                            let _ = stdout.flush();
                                        }
                                    }
                                    "thinking" => {
                                        // Thinking/reasoning content
                                        if let Some(content) =
                                            event.get("content").and_then(|v| v.as_str())
                                        {
                                            emitted_thinking = true;
                                            print!("{}", content);
                                            let _ = stdout.flush();
                                        }
                                    }
                                    "coding_team" => {
                                        if let Some(summary) = coding_team_summary(&event) {
                                            clear_prompt_line(&current_input, &mut stdout);
                                            eprintln!("{summary}");
                                            restore_prompt_line(&current_input, &mut stdout);
                                        }
                                    }
                                    "tool_call_start" => {
                                        // Tool call started
                                        if let Some(tool) =
                                            event.get("tool").and_then(|v| v.as_str())
                                        {
                                            let summary = event
                                                .get("summary")
                                                .and_then(|v| v.as_str())
                                                .unwrap_or("");
                                            // 如果有 agent_type，说明是子agent的工具调用
                                            let agent_type = event
                                                .get("agent_type")
                                                .and_then(|v| v.as_str())
                                                .unwrap_or("");
                                            let task_id_short = event
                                                .get("task_id")
                                                .and_then(|v| v.as_str())
                                                .map(|s| short_task_id(s, 4))
                                                .unwrap_or_default();
                                            // 清除当前输入行，避免与提示重叠
                                            clear_prompt_line(&current_input, &mut stdout);
                                            if agent_type.is_empty() {
                                                if summary.is_empty() {
                                                    tracing::info!(
                                                        tool = tool,
                                                        "main agent tool call start"
                                                    );
                                                    eprintln!("\n🔧 {}", tool);
                                                } else {
                                                    tracing::info!(
                                                        tool = tool,
                                                        summary = summary,
                                                        "main agent tool call start"
                                                    );
                                                    eprintln!("\n🔧 {}({})", tool, summary);
                                                }
                                            } else if task_id_short.is_empty() {
                                                if summary.is_empty() {
                                                    tracing::info!(
                                                        agent_type = agent_type,
                                                        tool = tool,
                                                        "sub-agent tool call start"
                                                    );
                                                    eprintln!("  🔧 [{}] {}", agent_type, tool);
                                                } else {
                                                    tracing::info!(
                                                        agent_type = agent_type,
                                                        tool = tool,
                                                        summary = summary,
                                                        "sub-agent tool call start"
                                                    );
                                                    eprintln!(
                                                        "  🔧 [{}] {}({})",
                                                        agent_type, tool, summary
                                                    );
                                                }
                                            } else {
                                                if summary.is_empty() {
                                                    tracing::info!(agent_type = agent_type, task_id = %task_id_short, tool = tool, "sub-agent tool call start");
                                                    eprintln!(
                                                        "  🔧 [{}:{}] {}",
                                                        agent_type, task_id_short, tool
                                                    );
                                                } else {
                                                    tracing::info!(agent_type = agent_type, task_id = %task_id_short, tool = tool, summary = summary, "sub-agent tool call start");
                                                    eprintln!(
                                                        "  🔧 [{}:{}] {}({})",
                                                        agent_type, task_id_short, tool, summary
                                                    );
                                                }
                                            }
                                            // 恢复提示行
                                            restore_prompt_line(&current_input, &mut stdout);
                                        }
                                    }
                                    "tool_call_end" => {
                                        // 子 agent 工具调用完成
                                        let agent_type = event
                                            .get("agent_type")
                                            .and_then(|v| v.as_str())
                                            .unwrap_or("");
                                        let task_id_short = event
                                            .get("task_id")
                                            .and_then(|v| v.as_str())
                                            .map(|s| short_task_id(s, 4))
                                            .unwrap_or_default();
                                        let tool = event
                                            .get("tool")
                                            .and_then(|v| v.as_str())
                                            .unwrap_or("");
                                        let success = event
                                            .get("success")
                                            .and_then(|v| v.as_bool())
                                            .unwrap_or(true);
                                        if !agent_type.is_empty() && !tool.is_empty() && !success {
                                            clear_prompt_line(&current_input, &mut stdout);
                                            if task_id_short.is_empty() {
                                                tracing::info!(
                                                    agent_type = agent_type,
                                                    tool = tool,
                                                    "sub-agent tool call failed"
                                                );
                                                eprintln!("  ✗ [{}] {} failed", agent_type, tool);
                                            } else {
                                                tracing::info!(agent_type = agent_type, task_id = %task_id_short, tool = tool, "sub-agent tool call failed");
                                                eprintln!(
                                                    "  ✗ [{}:{}] {} failed",
                                                    agent_type, task_id_short, tool
                                                );
                                            }
                                            restore_prompt_line(&current_input, &mut stdout);
                                        }
                                    }
                                    "message_done" => {
                                        // Message complete
                                        // 检查是否是子agent汇总结果
                                        let is_summary = event
                                            .get("summary_for_subagents")
                                            .and_then(|v| v.as_bool())
                                            .unwrap_or(false);
                                        if is_summary {
                                            // 主agent汇总子agent结果，直接打印
                                            if let Some(content) =
                                                event.get("content").and_then(|v| v.as_str())
                                            {
                                                if !content.is_empty() {
                                                    clear_prompt_line(&current_input, &mut stdout);
                                                    tracing::info!("sub-agent summary delivered");
                                                    eprintln!("\n📋 **子agent结果汇总**");
                                                    println!("{}", content);
                                                    eprintln!("--- end ---");
                                                    println!();
                                                    restore_prompt_line(
                                                        &current_input,
                                                        &mut stdout,
                                                    );
                                                    // 标记已输出，防止后续 message_done 重复打印
                                                    emitted_text_delta = true;
                                                }
                                            }
                                        } else {
                                            // For subagent results (background_delivery=true), print the content
                                            // since it wasn't streamed via token events.
                                            // For normal streaming responses, just print a newline.
                                            let is_background = event
                                                .get("background_delivery")
                                                .and_then(|v| v.as_bool())
                                                .unwrap_or(false);
                                            if is_background {
                                                if let Some(content) =
                                                    event.get("content").and_then(|v| v.as_str())
                                                {
                                                    if !content.is_empty() {
                                                        // 获取 agent_type 用于标识来源
                                                        let agent_type = event
                                                            .get("agent_type")
                                                            .and_then(|v| v.as_str())
                                                            .unwrap_or("agent");
                                                        let task_id_short = event
                                                            .get("task_id")
                                                            .and_then(|v| v.as_str())
                                                            .map(|s| short_task_id(s, 8))
                                                            .unwrap_or_default();
                                                        // 清除当前输入行，打印结果，然后恢复提示
                                                        clear_prompt_line(
                                                            &current_input,
                                                            &mut stdout,
                                                        );
                                                        tracing::info!(
                                                            agent_type = agent_type,
                                                            task_id = %task_id_short,
                                                            "sub-agent background result delivered"
                                                        );
                                                        eprintln!(
                                                            "\n--- {} agent [{}] result ---",
                                                            agent_type, task_id_short
                                                        );
                                                        println!("{}", content);
                                                        eprintln!("--- end ---");
                                                        println!();
                                                        restore_prompt_line(
                                                            &current_input,
                                                            &mut stdout,
                                                        );
                                                    }
                                                }
                                            } else {
                                                // Non-streaming response: print content if not already emitted via tokens
                                                if !emitted_text_delta {
                                                    if let Some(content) = event
                                                        .get("content")
                                                        .and_then(|v| v.as_str())
                                                    {
                                                        if !content.is_empty() {
                                                            println!("\n{}", content);
                                                        }
                                                    }
                                                }
                                                println!();
                                                emitted_text_delta = false;
                                                emitted_thinking = false;
                                            }
                                        }
                                    }
                                    "agent_progress" => {
                                        // 子 agent 进度事件
                                        let agent_type = event
                                            .get("agent_type")
                                            .and_then(|v| v.as_str())
                                            .unwrap_or("agent");
                                        let task_id_short = event
                                            .get("task_id")
                                            .and_then(|v| v.as_str())
                                            .map(|s| short_task_id(s, 4))
                                            .unwrap_or_default();
                                        let stage = event
                                            .get("stage")
                                            .and_then(|v| v.as_str())
                                            .unwrap_or("");
                                        let percent = event
                                            .get("percent")
                                            .and_then(|v| v.as_u64())
                                            .unwrap_or(0);
                                        if !stage.is_empty() {
                                            clear_prompt_line(&current_input, &mut stdout);
                                            let label = if task_id_short.is_empty() {
                                                agent_type.to_string()
                                            } else {
                                                format!("{}:{}", agent_type, task_id_short)
                                            };
                                            // 同时输出到 tracing（写入日志文件）和 eprintln（终端显示）
                                            tracing::info!(
                                                label = %label,
                                                stage = %stage,
                                                percent = percent,
                                                "sub-agent progress"
                                            );
                                            if percent > 0 {
                                                eprintln!("  [{}] {} ({}%)", label, stage, percent);
                                            } else {
                                                eprintln!("  [{}] {}", label, stage);
                                            }
                                            restore_prompt_line(&current_input, &mut stdout);
                                        }
                                    }
                                    _ => {}
                                }
                            }
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(n)) => {
                            // Receiver 落后于发送者，跳过 n 条消息，继续接收
                            tracing::warn!(skipped = n, "Event receiver lagged, skipping messages");
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                            // 所有 sender 已关闭，退出循环
                            break;
                        }
                    }
                }
            })
        };

        workers.track(event_handler_handle);

        let command_tools = prepared.runtime.command_tools();
        prepared.start(inbound_rx, cron, &shutdown_tx, |name, role, handle| {
            workers.track_job(&name, role, handle)
        });

        // Split outbound: channel messages go to ChannelManager, CLI messages go to printer
        // Note: "cli" messages are already printed via streaming events (token + message_done),
        // so we skip them here to avoid duplicate output.
        let (printer_tx, mut printer_rx) = mpsc::channel(100);
        let outbound_dispatch_handle = tokio::spawn(async move {
            while let Some(msg) = outbound_rx.recv().await {
                match msg.channel.as_str() {
                    "cli" => {
                        // Print content if present (skill loops use non-streaming calls).
                        // skip_ws_echo: 对于ws渠道，流式token已通过event_tx输出，避免重复
                        // 对于CLI渠道，skip_ws_echo=true表示流式token已打印，跳过outbound重复输出
                        if !msg.content.is_empty() && !msg.skip_ws_echo {
                            let _ = printer_tx.send(msg).await;
                        }
                    }
                    "cron" => {
                        let _ = printer_tx.send(msg).await;
                    }
                    _ => {
                        // Dispatch to external channel (Telegram/Slack/Discord/etc.)
                        if let Err(e) = channel_manager.dispatch_outbound_msg(&msg).await {
                            tracing::error!(error = %e, channel = %msg.channel, "Failed to dispatch outbound message");
                        }
                    }
                }
            }
        });

        workers.track(outbound_dispatch_handle);

        // Spawn outbound printer — prints responses from CLI and cron jobs
        let printer_handle = {
            let current_input = current_input.clone();
            tokio::spawn(async move {
                let mut stdout = std::io::stdout();
                while let Some(msg) = printer_rx.recv().await {
                    clear_prompt_line(&current_input, &mut stdout);
                    if msg.channel == "cron" {
                        println!("\n[cron] {}", msg.content);
                    } else {
                        println!("\n{}", msg.content);
                    }
                    println!();
                    restore_prompt_line(&current_input, &mut stdout);
                }
            })
        };

        workers.track(printer_handle);

        // Channel for the confirm handler to send a oneshot::Sender to the stdin thread,
        // so the stdin thread can route the next line of input as a confirmation response.
        let (confirm_answer_tx, confirm_answer_rx) =
            std::sync::mpsc::channel::<tokio::sync::oneshot::Sender<bool>>();

        // Spawn confirmation handler — receives ConfirmRequest from runtime,
        // prints the prompt, and delegates the actual stdin read to the stdin thread.
        let confirm_handle = tokio::spawn(async move {
            while let Some(request) = confirm_rx.recv().await {
                // Print confirmation prompt
                eprintln!();
                eprintln!("⚠️  Security confirmation: tool `{}` requests access to paths outside workspace:", request.tool_name);
                for p in &request.paths {
                    eprintln!("   📁 {}", p);
                }
                eprint!("Allow? (y/n): ");
                let _ = std::io::Write::flush(&mut std::io::stderr());

                // Send the response channel to the stdin thread so it can answer
                if confirm_answer_tx.send(request.response_tx).is_err() {
                    break;
                }
            }
        });

        workers.track(confirm_handle);

        // Single stdin reader thread — routes input to either message or confirmation.
        // The confirm handler prints the prompt and sends a oneshot::Sender here.
        // After each read_line, we check if a confirmation is pending and route accordingly.
        // Clone paths for the stdin thread (needed for skill management commands)
        let stdin_paths = paths.clone();
        let stdin_agent_id = agent_id.clone();

        let stdin_tx = inbound_tx.clone();
        let session_clone = session.clone();
        let stdin_task_manager = task_manager.clone();
        let stdin_checkpoint_manager = CheckpointManager::new(&paths.workspace());

        // 创建会话清除标记（用于 /clear 命令）
        let session_clear_flag = Arc::new(AtomicBool::new(false));
        let session_clear_flag_clone = session_clear_flag.clone();
        let response_cache_for_stdin = response_cache.clone();
        let stdin_current_input = current_input.clone();
        // 创建关闭标志，用于 Ctrl+C 时优雅退出
        let stdin_shutdown_flag = workers.input_stop.clone();

        let stdin_handle = tokio::task::spawn_blocking(move || {
            let mut stdout = std::io::stdout();
            // 获取当前运行时句柄，用于在阻塞线程中执行异步命令
            let handle = tokio::runtime::Handle::current();

            loop {
                // 检查是否收到关闭信号
                if stdin_shutdown_flag.load(Ordering::SeqCst) {
                    break;
                }

                // Note: prompt is printed inside read_line_with_command_picker
                // to avoid double printing after raw mode is enabled

                // Read input character by character to detect "/" immediately
                let input = read_line_with_command_picker(
                    &stdin_paths,
                    &command_tools,
                    &mut stdout,
                    &session_clone,
                    &stdin_tx,
                    &stdin_current_input,
                    &stdin_shutdown_flag,
                );
                if stdin_shutdown_flag.load(Ordering::Acquire) {
                    break;
                }

                // Check if a confirmation request arrived
                if let Ok(response_tx) = confirm_answer_rx.try_recv() {
                    let answer = input.trim().to_lowercase();
                    let allowed = answer == "y" || answer == "yes";
                    if allowed {
                        eprintln!("✅ Access granted");
                    } else {
                        eprintln!("❌ Access denied");
                    }
                    eprintln!();
                    let _ = response_tx.send(allowed);
                    continue;
                }

                let input = input.trim().to_string();
                if input.is_empty() {
                    continue;
                }

                // 使用统一的斜杠命令处理器
                if input.starts_with('/') {
                    // 构造命令上下文
                    let ctx = CommandContext::for_cli(
                        stdin_paths.clone(),
                        stdin_task_manager.clone(),
                        stdin_checkpoint_manager.clone(),
                        session_clone
                            .split_once(':')
                            .map(|(_, chat_id)| chat_id)
                            .unwrap_or("default")
                            .to_string(),
                        stdin_agent_id.clone(),
                    )
                    .with_tools(command_tools.clone())
                    .with_clear_callback(Arc::new({
                        let flag = session_clear_flag_clone.clone();
                        move || {
                            flag.store(true, Ordering::SeqCst);
                            true
                        }
                    }));

                    // 同步执行命令处理器
                    let result = handle.block_on(SLASH_COMMAND_HANDLER.try_handle(&input, &ctx));

                    match result {
                        CommandResult::Handled(response) => {
                            print!("{}", response.content);
                            continue;
                        }
                        CommandResult::ExitRequested => {
                            println!("退出交互模式...");
                            break;
                        }
                        CommandResult::NotACommand => {
                            // 不是斜杠命令，继续正常消息处理流程
                        }
                        CommandResult::PermissionDenied(msg) => {
                            eprintln!("权限不足: {}", msg);
                            continue;
                        }
                        CommandResult::Error(e) => {
                            eprintln!("命令执行错误: {}", e);
                            continue;
                        }
                        CommandResult::ForwardToRuntime {
                            transformed_content,
                            original_command,
                        } => {
                            // 命令需要转发给 AgentRuntime（如 /learn, /cancel-task, /resume）
                            tracing::info!(
                                command = %original_command,
                                "Forwarding command to AgentRuntime"
                            );
                            let inbound = InboundMessage {
                                channel: "cli".to_string(),
                                account_id: None,
                                sender_id: "user".to_string(),
                                chat_id: session_clone
                                    .split(':')
                                    .nth(1)
                                    .unwrap_or("default")
                                    .to_string(),
                                content: transformed_content,
                                media: vec![],
                                // 标记来源为斜杠命令，runtime 据此验证授权
                                metadata: serde_json::json!({
                                    "source": "slash_command",
                                    "original_command": original_command
                                }),
                                timestamp_ms: chrono::Utc::now().timestamp_millis(),
                            };
                            if stdin_tx.blocking_send(inbound).is_err() {
                                break;
                            }
                            continue;
                        }
                    }
                }

                // 检查会话清除标记（由 /clear 命令设置）
                if session_clear_flag_clone.load(Ordering::SeqCst) {
                    // 标记已处理，重置
                    session_clear_flag_clone.store(false, Ordering::SeqCst);
                    // 清除内存中的 ResponseCache
                    response_cache_for_stdin.clear_session(&session_clone);
                    tracing::info!(session = %session_clone, "[/clear] ResponseCache cleared");
                }

                // Extract image paths from input for multimodal support
                let (text, media) = extract_media_from_input(&input);
                if !media.is_empty() {
                    eprintln!("  📎 Detected {} image(s)", media.len());
                }
                let inbound = InboundMessage {
                    channel: "cli".to_string(),
                    account_id: None,
                    sender_id: "user".to_string(),
                    chat_id: session_clone
                        .split(':')
                        .nth(1)
                        .unwrap_or("default")
                        .to_string(),
                    content: if media.is_empty() { input } else { text },
                    media,
                    metadata: serde_json::Value::Null,
                    timestamp_ms: chrono::Utc::now().timestamp_millis(),
                };

                if stdin_tx.blocking_send(inbound).is_err() {
                    break;
                }
            }
        });

        // Wait for stdin to finish (user typed /quit or Ctrl+D)
        let result = workers.wait_for_input(stdin_handle).await;

        info!("Shutting down agent...");

        drop(inbound_tx);
        workers.finish(result).await?;
    }

    Ok(())
}

#[cfg(test)]
#[path = "agent/dream_tests.rs"]
mod dream_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use blockcell_core::config::AgentProfileConfig;
    use std::path::PathBuf;

    #[test]
    fn coding_team_terminal_reports_review_not_approval() {
        let mut event = serde_json::json!({"coding_team":{"stage":"working","members":[{
            "name":"api","round":2,"status":"reported","tokens":60,"tools":3,"files":2,"task":"private"
        }]}});
        assert!(coding_team_summary(&event).is_none());
        event["coding_team"]["stage"] = "reviewing".into();
        assert_eq!(coding_team_summary(&event).unwrap(), "Team lead review: api #2 reported (60 tokens, 3 tools, 2 files)");
    }

    #[test]
    fn test_resolve_agent_context_defaults_to_default_agent() {
        let config = Config::default();
        let paths = Paths::with_base(PathBuf::from("/tmp/blockcell"));

        let resolved = resolve_agent_context(&config, &paths, None, None)
            .expect("default agent should resolve");

        assert_eq!(resolved.agent_id, "default");
        assert_eq!(resolved.session, "cli:default");
        assert_eq!(
            resolved.paths.workspace(),
            PathBuf::from("/tmp/blockcell/workspace")
        );
    }

    #[test]
    fn test_resolve_agent_context_uses_named_agent_paths_and_session() {
        let mut config = Config::default();
        config.agents.list.push(AgentProfileConfig {
            id: "ops".to_string(),
            enabled: true,
            model: Some("deepseek-chat".to_string()),
            provider: Some("deepseek".to_string()),
            ..AgentProfileConfig::default()
        });
        let paths = Paths::with_base(PathBuf::from("/tmp/blockcell"));

        let resolved = resolve_agent_context(&config, &paths, Some("ops"), None)
            .expect("named agent should resolve");

        assert_eq!(resolved.agent_id, "ops");
        assert_eq!(resolved.session, "cli:ops");
        assert_eq!(
            resolved.paths.workspace(),
            PathBuf::from("/tmp/blockcell/agents/ops/workspace")
        );
        assert_eq!(
            resolved.config.agents.defaults.provider.as_deref(),
            Some("deepseek")
        );
        assert_eq!(resolved.config.agents.defaults.model, "deepseek-chat");
    }

    #[test]
    fn test_resolve_agent_context_preserves_explicit_session() {
        let mut config = Config::default();
        config.agents.list.push(AgentProfileConfig {
            id: "ops".to_string(),
            enabled: true,
            ..AgentProfileConfig::default()
        });
        let paths = Paths::with_base(PathBuf::from("/tmp/blockcell"));

        let resolved = resolve_agent_context(&config, &paths, Some("ops"), Some("custom:thread"))
            .expect("named agent with explicit session should resolve");

        assert_eq!(resolved.session, "custom:thread");
    }

    #[test]
    fn test_resolve_agent_context_rejects_unknown_agent() {
        let config = Config::default();
        let paths = Paths::with_base(PathBuf::from("/tmp/blockcell"));

        let err = resolve_agent_context(&config, &paths, Some("ops"), None)
            .expect_err("unknown agent should fail");

        assert!(err.to_string().contains("Unknown agent 'ops'"));
    }
}
