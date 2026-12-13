use blockcell_agent::intent::IntentToolResolver;
use blockcell_channels::account::{channel_configured, listener_labels};
use blockcell_core::{Config, Paths};

use super::{agent_catalog::load_host_tools, plugin_plan::HostPluginPlan};
use std::process::Command;

use blockcell_channels::account::{enabled_account_ids, known_account_ids};

fn agent_owner_bindings(config: &Config, agent_id: &str) -> Vec<String> {
    let mut owners: Vec<String> = config
        .channel_owners
        .iter()
        .filter(|(_, owner)| owner.trim() == agent_id)
        .map(|(channel, _)| channel.clone())
        .collect();
    owners.extend(
        config
            .channel_account_owners
            .iter()
            .flat_map(|(channel, bindings)| {
                bindings
                    .iter()
                    .filter(|(_, owner)| owner.trim() == agent_id)
                    .map(move |(account_id, _)| format!("{}:{}", channel, account_id))
            }),
    );
    owners.sort();
    owners
}

/// Run full environment diagnostics.
pub async fn run() -> anyhow::Result<()> {
    let paths = Paths::new_configured();

    println!();
    println!("🩺 blockcell doctor — Environment Diagnostics");
    println!("================================");
    println!();

    let mut ok_count = 0u32;
    let mut warn_count = 0u32;
    let mut err_count = 0u32;

    if cfg!(target_os = "linux") {
        if blockcell_tools::sandbox::native_sandbox_available() {
            print_ok("Bubblewrap sandbox available", "");
            ok_count += 1;
        } else {
            print_warn(
                "Bubblewrap sandbox unavailable",
                "Install with `sudo apt install bubblewrap` (or use dnf/pacman)",
            );
            warn_count += 1;
        }
    } else if cfg!(target_os = "macos") {
        if blockcell_tools::sandbox::native_sandbox_available() {
            print_ok("sandbox-exec available", "");
            ok_count += 1;
        } else {
            // Fail closed: shell tools will refuse to run rather than silently
            // dropping isolation. The opt-in must be explicit.
            print_warn(
                "sandbox-exec unavailable",
                "Shell tools fail closed with SANDBOX_UNAVAILABLE. Only if you accept \
                 unsandboxed execution, set tools.exec.sandboxPolicy=\"full-access\" or \
                 tools.exec.allowUnsandboxedShell=true.",
            );
            warn_count += 1;
        }
    }

    // --- 1. Config ---
    println!("📋 Configuration");
    let config_exists = paths.config_file().exists();
    if config_exists {
        print_ok(
            "Config file exists",
            &paths.config_file().display().to_string(),
        );
        ok_count += 1;
    } else {
        print_err(
            "Config file not found",
            "Run `blockcell onboard` to initialize",
        );
        err_count += 1;
    }

    let config = Config::load_or_default(&paths)?;

    match provider_diagnostics(&config) {
        Ok(entries) => {
            print_ok(
                "Provider configuration",
                "Usable entries (connectivity not tested)",
            );
            print_provider_entries(&entries, "  ");
            ok_count += 1;
        }
        Err(error) => {
            print_err("No usable provider", &error.to_string());
            err_count += 1;
        }
    }
    println!();

    // --- 2. Workspace ---
    println!("📁 Workspace");
    let ws = paths.workspace();
    if ws.exists() {
        print_ok("Workspace directory exists", &ws.display().to_string());
        ok_count += 1;

        // Check writable
        let test_file = ws.join(".doctor_test");
        match std::fs::write(&test_file, "test") {
            Ok(_) => {
                let _ = std::fs::remove_file(&test_file);
                print_ok("Workspace writable", "");
                ok_count += 1;
            }
            Err(e) => {
                print_err("Workspace not writable", &e.to_string());
                err_count += 1;
            }
        }
    } else {
        print_err(
            "Workspace directory not found",
            "Run `blockcell onboard` to initialize",
        );
        err_count += 1;
    }

    // Memory DB
    let memory_db = ws.join("memory").join("memory.db");
    if memory_db.exists() {
        let size = std::fs::metadata(&memory_db).map(|m| m.len()).unwrap_or(0);
        print_ok(
            "Memory database",
            &format!("{} ({} KB)", memory_db.display(), size / 1024),
        );
        ok_count += 1;
    } else {
        print_warn(
            "Memory database not created yet",
            "Will be created on first agent run",
        );
        warn_count += 1;
    }
    println!();

    // --- 3. Tools ---
    println!("🔧 Tools");
    let host_plan = HostPluginPlan::from_config(&config)?;
    let (_mcp_manager, registry) = load_host_tools(&paths, &host_plan, &config).await?;
    let tool_count = registry.tool_names().len();
    print_ok(&format!("{} tools registered", tool_count), "");
    ok_count += 1;

    let exec_cfg = &config.tools.exec;
    let exec_policy = exec_cfg.sandbox_policy.clone().unwrap_or_else(|| {
        if exec_cfg.restrict_to_workspace {
            "workspace-write"
        } else {
            "full-access"
        }
        .to_string()
    });
    if exec_cfg.allow_unsandboxed_shell && exec_cfg.sandbox_policy.is_none() {
        print_warn(
            "Shell execution is unsandboxed (explicit opt-in)",
            "tools.exec.allowUnsandboxedShell=true; tool/path policy and dangerous-command checks still apply",
        );
        warn_count += 1;
    } else if !blockcell_tools::sandbox::native_sandbox_available() && exec_policy != "full-access"
    {
        print_warn(
            "Shell execution unavailable without a native sandbox",
            "exec/shell will return SANDBOX_UNAVAILABLE until a sandbox backend exists or full access is explicitly configured",
        );
        warn_count += 1;
    } else {
        print_ok("Shell sandbox policy", &exec_policy);
        ok_count += 1;
    }

    match config.intent_router.as_ref() {
        Some(router) if router.enabled => {
            print_ok(
                "Intent router enabled",
                &format!("default profile: {}", router.default_profile),
            );
            ok_count += 1;
            for agent in config.resolved_agents() {
                let profile = agent
                    .intent_profile
                    .clone()
                    .unwrap_or_else(|| router.default_profile.clone());
                println!("  Agent {} -> {}", agent.id, profile);
            }
            let mcp = blockcell_core::mcp_config::McpResolvedConfig::load_merged(&paths)?;
            match IntentToolResolver::new(&config).validate_with_mcp(&registry, Some(&mcp)) {
                Ok(_) => {
                    print_ok("Intent router validation", "tools and MCP config ok");
                    ok_count += 1;
                }
                Err(err) => {
                    print_err("Intent router validation failed", &err.to_string());
                    err_count += 1;
                }
            }
        }
        Some(_) => {
            print_warn(
                "Intent router disabled",
                "Using Unknown profile toolset from config",
            );
            warn_count += 1;
        }
        None => {
            print_ok(
                "Intent router defaulted",
                "Missing config will use built-in default router",
            );
            ok_count += 1;
        }
    }

    // Check toggles
    let toggles_path = ws.join("toggles.json");
    if toggles_path.exists() {
        if let Ok(content) = std::fs::read_to_string(&toggles_path) {
            if let Ok(val) = serde_json::from_str::<serde_json::Value>(&content) {
                let disabled: usize = val
                    .get("tools")
                    .and_then(|c| c.as_object())
                    .map(|obj| {
                        obj.values()
                            .filter(|v| v == &&serde_json::json!(false))
                            .count()
                    })
                    .unwrap_or(0);
                if disabled > 0 {
                    print_warn(
                        &format!("{} tools disabled", disabled),
                        "Use `blockcell tools toggle <name> --enable` to re-enable",
                    );
                    warn_count += 1;
                }
            }
        }
    }
    println!();

    // --- 4. Resolved agents ---
    println!("🤖 Resolved Agents");
    let resolved_agents = config.resolved_agents();
    print_ok(
        &format!("{} runtime specs resolved", resolved_agents.len()),
        "",
    );
    ok_count += 1;
    for agent in resolved_agents {
        let agent_paths = paths.for_agent(&agent.id);
        let mut agent_config = config.clone();
        agent_config.agents.defaults = agent.defaults.clone();
        let mut owners = agent_owner_bindings(&config, &agent.id);
        if agent.id == "default" {
            owners.insert(
                0,
                "internal(cli/ws/system/cron/subagent/ghost/heartbeat)".to_string(),
            );
        }
        println!("  Agent {}", agent.id);
        println!("    root: {}", agent_paths.base.display());
        println!(
            "    profile: {}",
            agent.intent_profile.as_deref().unwrap_or("-")
        );
        match provider_diagnostics(&agent_config) {
            Ok(entries) => print_provider_entries(&entries, "    "),
            Err(error) => {
                print_err(
                    &format!("Agent {} has no usable provider", agent.id),
                    &error.to_string(),
                );
                err_count += 1;
            }
        }
        println!(
            "    owners: {}",
            if owners.is_empty() {
                "-".to_string()
            } else {
                owners.join(", ")
            }
        );
    }
    println!();

    // --- 4. Skills ---
    println!("🧠 Skills");
    // Skills are extracted to workspace/skills/ on first run/onboard — only scan there.
    let skills_dir = paths.skills_dir();
    let mut skill_count = 0usize;
    if skills_dir.exists() {
        if let Ok(entries) = std::fs::read_dir(&skills_dir) {
            for entry in entries.flatten() {
                let p = entry.path();
                if p.is_dir() && (p.join("SKILL.rhai").exists() || p.join("SKILL.md").exists()) {
                    skill_count += 1;
                }
            }
        }
    }
    print_ok(&format!("{} skills loaded", skill_count), "");
    ok_count += 1;
    println!();

    // --- 5. External dependencies ---
    println!("🖥️  External Dependencies");

    // Rust compiler
    check_command(
        "rustc",
        &["--version"],
        "Rust compiler",
        "Required for tool evolution",
        &mut ok_count,
        &mut warn_count,
    );

    // Python
    check_command(
        "python3",
        &["--version"],
        "Python3",
        "Required for chart/office/ocr tools",
        &mut ok_count,
        &mut warn_count,
    );

    // Node
    check_command(
        "node",
        &["--version"],
        "Node.js",
        "Required for some script tools",
        &mut ok_count,
        &mut warn_count,
    );

    // Git
    check_command(
        "git",
        &["--version"],
        "Git",
        "Required for local Git workflows",
        &mut ok_count,
        &mut warn_count,
    );

    // ffmpeg
    check_command(
        "ffmpeg",
        &["-version"],
        "ffmpeg",
        "Required for audio/video processing",
        &mut ok_count,
        &mut warn_count,
    );

    // Chrome
    let chrome_paths: &[&str] = &[
        // macOS
        "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
        "/Applications/Chromium.app/Contents/MacOS/Chromium",
        // Windows
        "C:\\Program Files\\Google\\Chrome\\Application\\chrome.exe",
        "C:\\Program Files (x86)\\Google\\Chrome\\Application\\chrome.exe",
        // Linux
        "/usr/bin/google-chrome",
        "/usr/bin/chromium",
        "/usr/bin/chromium-browser",
    ];
    let chrome_found = chrome_paths
        .iter()
        .any(|p| std::path::Path::new(p).exists());
    if chrome_found {
        print_ok("Chrome/Chromium", "browse tool available");
        ok_count += 1;
    } else {
        print_warn("Chrome/Chromium not found", "browse tool features limited");
        warn_count += 1;
    }

    // Docker
    check_command(
        "docker",
        &["--version"],
        "Docker",
        "Required for containerized deployment",
        &mut ok_count,
        &mut warn_count,
    );

    println!();

    // --- 6. Channels ---
    println!("📡 Channels");
    for channel in host_plan.selected_channels() {
        check_channel(
            &config,
            channel,
            blockcell_channels::account::channel_enabled(&config, channel),
            channel_configured(&config, channel),
        );
        if let Some(bindings) = config.channel_account_owners.get(channel) {
            let known_accounts = known_account_ids(&config, channel);
            for (account_id, owner) in bindings {
                if !known_accounts.iter().any(|id| id == account_id) {
                    print_err(
                        &format!("{}:{} account owner invalid", channel, account_id),
                        "account_id not found under channels.<channel>.accounts",
                    );
                    err_count += 1;
                } else if !config.agent_exists(owner) {
                    print_err(
                        &format!("{}:{} account owner invalid", channel, account_id),
                        &format!("agent '{}' does not exist", owner),
                    );
                    err_count += 1;
                } else {
                    print_ok(
                        &format!("{}:{} account owner", channel, account_id),
                        &format!("agent: {}", owner),
                    );
                    ok_count += 1;
                }
            }
        }

        if blockcell_channels::account::channel_enabled(&config, channel) {
            match config.resolve_channel_owner(channel) {
                Some(owner) => {
                    print_ok(
                        &format!("{} owner binding", channel),
                        &format!("agent: {}", owner),
                    );
                    ok_count += 1;
                }
                None => {
                    let enabled_accounts = enabled_account_ids(&config, channel);
                    let missing_accounts = enabled_accounts
                        .iter()
                        .filter(|account_id| {
                            config
                                .resolve_channel_account_owner(channel, account_id)
                                .is_none()
                        })
                        .cloned()
                        .collect::<Vec<_>>();
                    if enabled_accounts.is_empty() || !missing_accounts.is_empty() {
                        let detail = if missing_accounts.is_empty() {
                            "enabled channel must be bound in channelOwners.<channel> or covered by channelAccountOwners".to_string()
                        } else {
                            format!(
                                "missing account owners for: {}",
                                missing_accounts.join(", ")
                            )
                        };
                        print_err(&format!("{} owner binding missing", channel), &detail);
                        err_count += 1;
                    } else {
                        print_ok(
                            &format!("{} account owner coverage", channel),
                            &format!("{} account override(s)", enabled_accounts.len()),
                        );
                        ok_count += 1;
                    }
                }
            }
        }
    }
    println!();

    // --- 7. Gateway ---
    println!("🌐 Gateway");
    println!(
        "  Bind address: {}:{}",
        config.gateway.host, config.gateway.port
    );
    if let Some(ref token) = config.gateway.api_token {
        if !token.is_empty() {
            print_ok("API token configured", "");
            ok_count += 1;
        } else {
            print_warn(
                "API token is empty",
                "Recommended for production: set gateway.apiToken",
            );
            warn_count += 1;
        }
    } else {
        print_warn(
            "API token not configured",
            "Recommended for production: set gateway.apiToken",
        );
        warn_count += 1;
    }
    println!();

    // --- Summary ---
    println!("━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━");
    println!(
        "  ✅ {} passed  ⚠️  {} warnings  ❌ {} errors",
        ok_count, warn_count, err_count
    );

    if err_count > 0 {
        println!();
        println!("  {} error(s) must be fixed before normal use.", err_count);
    } else if warn_count > 0 {
        println!();
        println!("  Core features OK. Some optional features not ready.");
    } else {
        println!();
        println!("  🎉 All good!");
    }
    println!();

    Ok(())
}

fn print_ok(label: &str, detail: &str) {
    if detail.is_empty() {
        println!("  ✅ {}", label);
    } else {
        println!("  ✅ {} — {}", label, detail);
    }
}

fn print_warn(label: &str, hint: &str) {
    if hint.is_empty() {
        println!("  ⚠️  {}", label);
    } else {
        println!("  ⚠️  {} — {}", label, hint);
    }
}

fn print_err(label: &str, hint: &str) {
    if hint.is_empty() {
        println!("  ❌ {}", label);
    } else {
        println!("  ❌ {} — {}", label, hint);
    }
}

fn check_command(
    cmd: &str,
    args: &[&str],
    label: &str,
    purpose: &str,
    ok: &mut u32,
    warn: &mut u32,
) {
    match Command::new(cmd).args(args).output() {
        Ok(output) if output.status.success() => {
            let version = String::from_utf8_lossy(&output.stdout);
            let ver_line = version.lines().next().unwrap_or("").trim().to_string();
            let short: String = ver_line.chars().take(40).collect();
            print_ok(label, &short);
            *ok += 1;
        }
        _ => {
            print_warn(&format!("{} not found", label), purpose);
            *warn += 1;
        }
    }
}

fn check_channel(config: &Config, name: &str, enabled: bool, configured: bool) {
    let listeners = listener_labels(config, name);
    let detail = if listeners.is_empty() {
        String::new()
    } else {
        format!(" — listeners: {}", listeners.join(", "))
    };

    if enabled && configured {
        println!("  ✅ {:<12} enabled{}", name, detail);
    } else if configured {
        println!("  ⚪ {:<12} configured (not enabled){}", name, detail);
    } else {
        println!("  ⚪ {:<12} not configured", name);
    }
}

#[cfg(test)]
mod provider_diagnostics_tests {
    use super::*;

    #[test]
    fn diagnostics_only_report_constructible_pool_entries() {
        let mut config = Config::default();
        config.agents.defaults.model_pool = serde_json::from_value(serde_json::json!([
            {"provider":"missing", "model":"invalid", "priority":1, "weight":1},
            {"provider":"", "model":"ollama/local-model", "priority":2, "weight":1}
        ]))
        .unwrap();
        let entries = provider_diagnostics(&config).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].provider, "ollama");
        assert_eq!(entries[0].model, "ollama/local-model");
        config.agents.defaults.model_pool.truncate(1);
        assert!(provider_diagnostics(&config).is_err());
    }
}

fn provider_diagnostics(
    config: &Config,
) -> anyhow::Result<Vec<blockcell_providers::PoolEntryStatus>> {
    Ok(blockcell_providers::create_provider_pool(config)?.status_summary())
}

fn print_provider_entries(entries: &[blockcell_providers::PoolEntryStatus], indent: &str) {
    for entry in entries {
        println!(
            "{indent}model: {} / provider: {} (priority: {}, weight: {})",
            entry.model, entry.provider, entry.priority, entry.weight
        );
    }
}
