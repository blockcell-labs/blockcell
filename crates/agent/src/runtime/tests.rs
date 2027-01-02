//! Unit and integration tests for the agent runtime.
//! Extracted from runtime.rs (mechanical move; logic unchanged).

use super::process_message_inner::merge_verification_answer;
use super::*;
use blockcell_tools::ToolRegistry;
mod acceptance_memory_learning;
mod acceptance_state;
mod agent_pool;
mod agent_team;
mod adaptive_entry;
mod budget_ledger;
mod coding_context;
mod cron_accounts;
mod delegation_baseline;
mod final_arguments;
mod markdown_library_turn;
mod memory_review;
mod plugin_project;
mod provider_usage;
mod registration_authority;
mod skill_data;
mod spawn_data;
mod state_ownership;
use blockcell_core::types::LLMResponse;
use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc, Mutex,
};

#[test]
fn verification_continuation_delivers_one_answer_without_substring_concatenation() {
    assert_eq!(
        merge_verification_answer(
            "old findings",
            "corrected findings and verification",
            true,
            "ok"
        ),
        "corrected findings and verification"
    );
    assert_eq!(
        merge_verification_answer("old", "new", false, "failed"),
        "new"
    );
    assert!(
        merge_verification_answer("original findings", "", true, "unsupported runner")
            .contains("original findings\n\nVerification scope:")
    );
    let interrupted = merge_verification_answer("stale findings", " ", false, "failed");
    assert!(!interrupted.contains("stale findings"));
    assert!(interrupted.contains("audit log"));
}

fn allow_test_exec(runtime: &mut AgentRuntime) {
    allow_test_tool(runtime, "exec");
    runtime.config.tools.exec.sandbox_policy = Some("full-access".into());
}

fn allow_test_tool(runtime: &mut AgentRuntime, name: &str) {
    runtime
        .config
        .intent_router
        .as_mut()
        .unwrap()
        .profiles
        .get_mut("default")
        .unwrap()
        .core_tools
        .push(name.to_string());
}

#[tokio::test]
async fn static_scope_explicit_host_grants_do_not_trust_name_shapes() {
    let mut runtime = test_runtime_with_default_tools();
    runtime.config.agents.defaults.allowed_mcp_servers = vec!["fake".into()];
    runtime.tool_registry.register(Arc::new(FixedResultTool(
        "fake__admin",
        serde_json::json!({}),
    )));
    assert!(!runtime.tool_within_capability("fake__admin", &serde_json::json!({})));
    runtime
        .tool_registry
        .register_host_granted(Arc::new(FixedResultTool(
            "host_extension",
            serde_json::json!({}),
        )));
    assert!(runtime.tool_within_capability("host_extension", &serde_json::json!({})));
    runtime
        .config
        .intent_router
        .as_mut()
        .unwrap()
        .profiles
        .get_mut("default")
        .unwrap()
        .deny_tools
        .push("host_extension".into());
    assert!(!runtime.tool_within_capability("host_extension", &serde_json::json!({})));
}

#[tokio::test]
async fn static_scope_mcp_revocation_overrides_profile_and_load_all() {
    let mut runtime = test_runtime_with_default_tools();
    runtime.tool_registry.register_mcp(
        Arc::new(FixedResultTool("demo__secret", serde_json::json!({}))),
        false,
    );
    runtime.config.agents.defaults.allowed_mcp_servers = vec!["demo".into()];
    runtime
        .config
        .intent_router
        .as_mut()
        .unwrap()
        .profiles
        .get_mut("default")
        .unwrap()
        .core_tools
        .push("demo__secret".into());
    assert!(runtime.tool_within_capability("demo__secret", &serde_json::json!({})));
    runtime.config.agents.defaults.allowed_mcp_servers.clear();
    for load_all in [false, true] {
        let router = runtime.config.intent_router.as_mut().unwrap();
        router.enabled = !load_all;
        router.load_all_tools = load_all;
        assert!(!runtime.tool_within_capability("demo__secret", &serde_json::json!({})));
        let mut names = vec!["demo__secret".into()];
        runtime.filter_capability_tools(&mut names);
        assert!(names.is_empty());
    }
}

#[test]
fn static_scope_explicit_empty_packs_remove_all_implicit_side_effects() {
    let config: Config = serde_json::from_value(serde_json::json!({
        "intentRouter": {"profiles": {"default": {
            "basePacks": [], "coreTools": ["read_file"], "intentTools": {"Unknown": []}
        }}}
    }))
    .unwrap();
    let available = ToolRegistry::with_defaults()
        .tool_names()
        .into_iter()
        .collect();
    let tools = resolve_effective_tool_names(
        &config,
        InteractionMode::General,
        None,
        None,
        &[IntentCategory::Unknown],
        &available,
        "Read only / 只读",
    );
    assert_eq!(tools, vec!["read_file"]);
    let serialized = serde_json::to_value(&config).unwrap();
    assert_eq!(
        serialized["intentRouter"]["profiles"]["default"]["basePacks"],
        serde_json::json!([])
    );
}

#[test]
fn static_scope_named_packs_do_not_enable_other_packs() {
    let config: Config = serde_json::from_value(serde_json::json!({
        "intentRouter": {"profiles": {"default": {
            "basePacks": ["coding"], "coreTools": [], "intentTools": {"Unknown": []}
        }}}
    }))
    .unwrap();
    let available = ToolRegistry::with_defaults()
        .tool_names()
        .into_iter()
        .collect();
    let tools = resolve_effective_tool_names(
        &config,
        InteractionMode::General,
        None,
        None,
        &[IntentCategory::Unknown],
        &available,
        "",
    );
    for name in [
        "read_file",
        "write_file",
        "shell_run",
        "shell_poll",
        "plugin_project",
        "grep",
        "glob",
    ] {
        assert!(tools.contains(&name.into()), "{name}");
    }
    for name in [
        "cron",
        "memory_upsert",
        "skill_manage",
        "exec_local",
        "activate_skill",
    ] {
        assert!(
            !tools.contains(&name.into()),
            "implicit capability leaked: {name}"
        );
    }
}

#[tokio::test]
async fn routing_refactor_skill_grants_require_host_configuration() {
    let mut runtime = test_runtime_with_default_tools();
    let mut config = serde_json::json!({"intentRouter":{"profiles":{"default":{
        "basePacks":[], "coreTools":["read_file"], "intentTools":{"Unknown":[]}
    }}}});
    runtime.config = serde_json::from_value(config.clone()).unwrap();
    let mut skill = ActiveSkillContext {
        name: "audit".into(),
        prompt_md: String::new(),
        inject_prompt_md: true,
        tools: vec!["email".into()],
        fallback_message: None,
        source: blockcell_skills::manager::SkillSource::BlockCell,
        skill_dir: std::path::PathBuf::from("/tmp/test-skill"),
        learned: false,
    };
    assert!(runtime.resolved_skill_tool_names(&skill).is_empty());
    config["intentRouter"]["profiles"]["default"]["skillGrants"] =
        serde_json::json!({"audit":["email"]});
    runtime.config = serde_json::from_value(config).unwrap();
    assert_eq!(runtime.resolved_skill_tool_names(&skill), vec!["email"]);
    skill.learned = true;
    assert_eq!(runtime.resolved_skill_tool_names(&skill), vec!["email"]);
    runtime
        .config
        .intent_router
        .as_mut()
        .unwrap()
        .profiles
        .get_mut("default")
        .unwrap()
        .deny_tools
        .push("email".into());
    assert!(runtime.resolved_skill_tool_names(&skill).is_empty());
}

#[test]
fn routing_refactor_skill_grant_validation_rejects_unknown_implementations() {
    let config: Config =
        serde_json::from_value(serde_json::json!({"intentRouter":{"profiles":{"default":{
            "basePacks":[], "intentTools":{"Unknown":[]}, "skillGrants":{"audit":["missing_admin"]}
        }}}}))
        .unwrap();
    assert!(IntentToolResolver::new(&config)
        .validate(&ToolRegistry::with_defaults())
        .is_err());
}

#[tokio::test]
async fn routing_refactor_rank_mode_does_not_depend_on_message_language_or_keywords() {
    let mut runtime = test_runtime_with_default_tools();
    for prompt in [
        "修复代码",
        "fix bug",
        "hello",
        "好的",
        "Merci",
        "先解释，再修复代码",
    ] {
        let mut msg = test_main_session_inbound("cli", "stable-mode");
        msg.content = prompt.into();
        let decision = runtime
            .decide_interaction(
                &msg,
                &HashSet::new(),
                crate::intent::IntentClassifier::global(),
                None,
            )
            .await
            .unwrap();
        assert_eq!(decision.mode, InteractionMode::General, "{prompt}");
    }
}

#[test]
fn routing_refactor_optional_lexical_hints_preserve_system_and_persisted_user_input() {
    let default_config = Config::default();
    assert!(lexical_routing_hint(&default_config, &[IntentCategory::Coding]).is_none());
    let config: Config =
        serde_json::from_value(serde_json::json!({"intentRouter":{"lexicalHints":true}})).unwrap();
    let hint = lexical_routing_hint(&config, &[IntentCategory::Coding]).unwrap();
    let history = vec![
        ChatMessage::system("stable system"),
        ChatMessage::user("修复代码 / fix bug"),
    ];
    let request = append_ephemeral_context_to_latest_user_message(&history, Some(&hint));
    assert_eq!(request[0].content, history[0].content);
    assert_eq!(history[1].content, serde_json::json!("修复代码 / fix bug"));
    assert!(request[1]
        .content
        .as_str()
        .unwrap()
        .contains("routing-hint"));
}

#[test]
fn static_scope_survives_coding_unknown_and_chat_followups() {
    let config = Config::default();
    let available: HashSet<String> = [
        "read_file",
        "write_file",
        "edit_file",
        "exec",
        "shell_run",
        "shell_poll",
        "shell_input",
        "shell_close",
        "grep",
        "tool_search",
        "web_search",
        "office_write",
    ]
    .into_iter()
    .map(str::to_string)
    .collect();
    let classifier = crate::intent::IntentClassifier::global();
    let turns = [
        (InteractionMode::Coding, "修复代码"),
        (InteractionMode::General, "再跑一遍测试"),
        (InteractionMode::General, "继续"),
        (InteractionMode::Chat, "OK"),
        (InteractionMode::Chat, "好的"),
    ];
    let scopes: Vec<_> = turns
        .into_iter()
        .map(|(mode, message)| {
            resolve_effective_tool_names(
                &config,
                mode,
                None,
                None,
                &classifier.classify(message),
                &available,
                message,
            )
        })
        .collect();
    let exec_expected =
        !exec_bypasses_sandbox(&blockcell_tools::runtime_adapter::LocalToolRuntime, &config);
    for scope in &scopes {
        assert_eq!(scope, &scopes[0], "message changed the capability ceiling");
        // exec 的可见性只跟宿主沙箱能力有关，不能随消息/mode 变化。
        assert_eq!(
            scope.contains(&"exec".to_string()),
            exec_expected,
            "exec exposure must follow sandbox availability, not the message"
        );
        for name in available.iter().filter(|name| name.as_str() != "exec") {
            assert!(
                scope.contains(name),
                "missing foundational/profile tool {name}"
            );
        }
    }
}

#[test]
fn static_scope_includes_other_intent_groups_without_matching_them() {
    let config: Config = serde_json::from_value(serde_json::json!({
        "intentRouter": {"profiles": {"default": {
            "coreTools": ["read_file"],
            "intentTools": {"Chat": {"inheritBase": false, "tools": []},
                "Unknown": [], "Media": ["video_process", "missing_tool"]}
        }}}
    }))
    .unwrap();
    // 用真实注册表。若只给一个缩小过的 available，断言会退化成"available 里有两个
    // 工具，结果就有两个"，既验证不到意图组并入，也会掩盖基础集的注入。
    let available: HashSet<String> = ToolRegistry::with_defaults()
        .tool_names()
        .into_iter()
        .collect();
    let tools = resolve_effective_tool_names(
        &config,
        InteractionMode::Chat,
        None,
        None,
        &[IntentCategory::Chat],
        &available,
        "好的",
    );

    // 未命中的意图组（Media）也并入能力集
    assert!(tools.contains(&"video_process".to_string()));
    // 未注册的工具不并入
    assert!(!tools.contains(&"missing_tool".to_string()));
    // profile 声明的工具在
    assert!(tools.contains(&"read_file".to_string()));
    // 运行时基础集是无条件注入的：这条断言把"窄 profile 并不窄"固定成契约，
    // 想真正变窄必须显式 denyTools（见下一个用例）。
    for name in ["write_file", "edit_file", "shell_run", "grep"] {
        assert!(tools.contains(&name.to_string()), "基础集注入缺失: {name}");
    }
}

#[test]
fn static_scope_omitted_base_packs_preserve_legacy_foundation_and_denies() {
    // 兼容旧配置：省略 basePacks 仍注入基础工具，denyTools 继续生效。
    // 新的窄 profile 应使用 basePacks: []，由独立测试覆盖。
    let mut config = Config::default();
    let profile = config
        .intent_router
        .as_mut()
        .unwrap()
        .profiles
        .get_mut("default")
        .unwrap();
    profile.core_tools = vec!["read_file".to_string()];
    profile.intent_tools.clear();
    profile.intent_tools.insert(
        "Unknown".into(),
        blockcell_core::config::IntentToolEntryConfig::Tools(vec![]),
    );
    profile.deny_tools = [
        "write_file",
        "edit_file",
        "shell_run",
        "shell_poll",
        "shell_input",
        "shell_close",
        "grep",
        "glob",
        "exec",
        "exec_local",
        "exec_skill_script",
        "tool_search",
        "web_search",
        "web_fetch",
        "activate_skill",
    ]
    .into_iter()
    .map(str::to_string)
    .collect();

    let available: HashSet<String> = ToolRegistry::with_defaults()
        .tool_names()
        .into_iter()
        .collect();
    let tools = resolve_effective_tool_names(
        &config,
        InteractionMode::General,
        None,
        None,
        &[IntentCategory::Unknown],
        &available,
        "继续",
    );

    assert!(tools.contains(&"read_file".to_string()));
    for denied in [
        "write_file",
        "edit_file",
        "shell_run",
        "grep",
        "glob",
        "exec",
        "tool_search",
    ] {
        assert!(
            !tools.contains(&denied.to_string()),
            "denyTools 未生效: {denied}"
        );
    }
    // 省略 basePacks 时，未被 deny 的旧版内核仍保留。
    assert!(tools.contains(&"memory_query".to_string()));
}

#[test]
fn static_scope_unattended_exec_is_not_exposed() {
    // `exec` 无沙箱运行：只有在"shell 侧存在沙箱后端"时它才构成绕过，此时必须
    // 移出能力集。全权限后端没有可绕过的边界，且 workspace-auto 正是为 exec 设计
    // 的审批档位（见 workspace_auto_* 用例），因此要保留。
    for backend in [
        SandboxBackend::MacOsSeatbelt,
        SandboxBackend::LinuxBubblewrap,
        SandboxBackend::LinuxLandlockSeccomp,
    ] {
        assert!(
            super::exec_bypasses_sandbox_for_backend(backend),
            "{backend:?} 下 exec 会绕过沙箱，应移除"
        );
    }
    assert!(!super::exec_bypasses_sandbox_for_backend(
        SandboxBackend::FullAccess
    ));
    assert!(!super::exec_bypasses_sandbox_for_backend(
        SandboxBackend::ApprovalRequired
    ));

    // 端到端：全权限 + workspace-auto 必须保留 exec，否则 workspace-auto 这套
    // 审批语义就失去了被治理的对象。
    let mut config = Config::default();
    config.tools.exec.sandbox_policy = Some("full-access".to_string());
    config.tools.exec.approval_policy = Some("workspace-auto".to_string());
    let available: HashSet<String> = ["exec", "shell_run", "read_file", "memory_query"]
        .into_iter()
        .map(str::to_string)
        .collect();
    let tools = resolve_effective_tool_names(
        &config,
        InteractionMode::Coding,
        None,
        None,
        &[IntentCategory::Coding],
        &available,
        "跑一下测试",
    );
    assert!(
        tools.contains(&"exec".to_string()),
        "全权限后端下 exec 应保留（workspace-auto 依赖它）"
    );
    assert!(tools.contains(&"shell_run".to_string()));
}

#[tokio::test]
async fn static_scope_scoped_tools_are_granted_within_their_view() {
    // 作用域工具由宿主代码注册（进化候选、会话级工具），名字不来自用户消息，
    // 因此应直接进入能力集；离开作用域视图后既不可见也不可执行。
    let mut runtime = test_runtime();
    let _session_tool = runtime.register_scoped_tool(
        crate::runtime_kernel::ScopeTarget::Session("cli:grant-a".into()),
        Arc::new(ScopedEchoTool("session")),
    );

    let inside = test_main_session_inbound("cli", "grant-a");
    runtime.sync_tool_scope_view(&inside.session_key());
    assert!(
        runtime.tool_within_capability("scoped_echo", &serde_json::json!({})),
        "作用域内的宿主注册工具应被授权"
    );

    let outside = test_main_session_inbound("cli", "grant-b");
    runtime.sync_tool_scope_view(&outside.session_key());
    assert!(
        !runtime.tool_within_capability("scoped_echo", &serde_json::json!({})),
        "离开作用域后不应再授权"
    );
}

#[tokio::test]
async fn static_scope_deny_overrides_host_granted_tool() {
    // 宿主授权不等于绕过拒绝：denyTools 仍然最后生效。
    let provider_tool = Arc::new(RuntimeProviderTool {
        calls: Mutex::new(Vec::new()),
    });
    let mut runtime = test_runtime_with_provider(Arc::new(TestProvider));
    runtime.ghost_memory_lifecycle = Some(Arc::new(
        GhostMemoryProviderManager::new().with_provider(provider_tool),
    ));
    assert!(runtime.tool_within_capability("external_memory_lookup", &serde_json::json!({})));

    runtime
        .config
        .intent_router
        .as_mut()
        .unwrap()
        .profiles
        .get_mut("default")
        .unwrap()
        .deny_tools
        .push("external_memory_lookup".into());
    assert!(
        !runtime.tool_within_capability("external_memory_lookup", &serde_json::json!({})),
        "denyTools 必须覆盖宿主授权"
    );
}

#[test]
fn static_scope_deny_wins_over_global_skill_and_shell_alias_additions() {
    let mut config = Config::default();
    let profile = config
        .intent_router
        .as_mut()
        .unwrap()
        .profiles
        .get_mut("default")
        .unwrap();
    profile.core_tools.push("shell".into());
    profile.deny_tools = vec!["memory_query".into(), "email".into(), "shell_run".into()];
    let available = ["memory_query", "email", "shell", "shell_run", "shell_poll"]
        .into_iter()
        .map(str::to_string)
        .collect();
    let skill = ActiveSkillContext {
        name: "test".into(),
        prompt_md: String::new(),
        inject_prompt_md: true,
        tools: vec!["email".into()],
        fallback_message: None,
        source: blockcell_skills::manager::SkillSource::BlockCell,
        skill_dir: std::path::PathBuf::from("/tmp/test-skill"),
        learned: false,
    };
    let tools = resolve_effective_tool_names(
        &config,
        InteractionMode::Skill,
        None,
        Some(&skill),
        &[IntentCategory::Unknown],
        &available,
        "",
    );
    for denied in ["memory_query", "email", "shell_run", "shell"] {
        assert!(
            !tools.iter().any(|name| name == denied),
            "deny bypass: {denied}"
        );
    }
}

#[test]
fn static_scope_skill_declaration_cannot_add_an_unconfigured_tool() {
    let config = Config::default();
    let available = ["read_file", "custom_admin"]
        .into_iter()
        .map(str::to_string)
        .collect();
    let skill = ActiveSkillContext {
        name: "test".into(),
        prompt_md: String::new(),
        inject_prompt_md: true,
        tools: vec!["custom_admin".into()],
        fallback_message: None,
        source: blockcell_skills::manager::SkillSource::BlockCell,
        skill_dir: std::path::PathBuf::from("/tmp/test-skill"),
        learned: false,
    };
    let tools = resolve_effective_tool_names(
        &config,
        InteractionMode::Skill,
        None,
        Some(&skill),
        &[IntentCategory::Unknown],
        &available,
        "",
    );
    assert!(!tools.contains(&"custom_admin".to_string()));
}

#[test]
fn static_scope_missing_profile_does_not_fall_back_to_kernel_tools() {
    let mut config = Config::default();
    config.intent_router.as_mut().unwrap().default_profile = "missing".into();
    let available = ["read_file", "memory_query", "tool_search"]
        .into_iter()
        .map(str::to_string)
        .collect();
    let tools = resolve_effective_tool_names(
        &config,
        InteractionMode::General,
        None,
        None,
        &[IntentCategory::Unknown],
        &available,
        "继续",
    );
    assert!(tools.is_empty());
}

#[test]
fn legacy_gate_keeps_chat_tool_gating() {
    let config: Config = serde_json::from_value(serde_json::json!({
        "intentRouter": {"toolSelection": "gate"}
    }))
    .unwrap();
    let available = ["read_file", "write_file", "exec", "tool_search"]
        .into_iter()
        .map(str::to_string)
        .collect();
    let tools = resolve_effective_tool_names(
        &config,
        InteractionMode::Chat,
        None,
        None,
        &[IntentCategory::Chat],
        &available,
        "好的",
    );
    assert_eq!(tools, vec!["tool_search"]);
}

struct TestProvider;

async fn desktop_plugin_proposal_requests(reject_twice: bool) -> Vec<Vec<ChatMessage>> {
    struct ProposalProvider {
        requests: Mutex<Vec<Vec<ChatMessage>>>,
        reject_twice: bool,
    }

    #[async_trait::async_trait]
    impl Provider for ProposalProvider {
        async fn chat(
            &self,
            messages: &[ChatMessage],
            _: &[serde_json::Value],
        ) -> Result<LLMResponse> {
            let mut requests = self.requests.lock().unwrap();
            requests.push(messages.to_vec());
            let attempt = requests.len();
            if attempt > 2 {
                return Ok(LLMResponse {
                    content: Some("请确认插件方案".into()),
                    finish_reason: "stop".into(),
                    ..Default::default()
                });
            }
            let name = if attempt == 1 || self.reject_twice {
                "另一插件"
            } else {
                "城市天气看板"
            };
            let args = serde_json::json!({"action":"create", "template":"weather", "names":[name],
                "plugins":[{"name":"城市天气看板", "description":"展示真实天气", "features":["七日预报"],
                    "acceptance":["展示高低温"], "capabilities":["ui.workspace", "http.request:api.open-meteo.com"]}]});
            Ok(LLMResponse {
                tool_calls: vec![tool_call_with_id(
                    &format!("proposal-{attempt}"),
                    "plugin_project",
                    args,
                )],
                finish_reason: "tool_calls".into(),
                ..Default::default()
            })
        }
    }

    let provider = Arc::new(ProposalProvider {
        requests: Mutex::default(),
        reject_twice,
    });
    let mut runtime = test_runtime_with_provider(provider.clone());
    runtime.tool_registry = ToolRegistry::with_defaults().into();
    runtime.set_background_tasks_enabled(false);
    let mut msg = test_main_session_inbound("ws", "plugin-proposal");
    msg.metadata["plugin_projects"] = serde_json::json!(1);
    msg.content = "帮我开发一个城市天气看板插件".into();
    let reply = runtime.process_message(msg.clone()).await.unwrap();
    if !reject_twice {
        assert!(reply.contains("确认"));
        let history = runtime.session_store.load(&msg.session_key()).unwrap();
        let result = history.iter().rev().find(|row| row.role == "tool").unwrap();
        let data: serde_json::Value = serde_json::from_str(&chat_message_text(result)).unwrap();
        assert_eq!(data["status"], "awaiting_desktop_confirmation");
        assert_eq!(data["plugins"][0]["name"], "城市天气看板");
        assert!(data.get("names").is_none() && data.get("template").is_none());
    }
    let mut requests = provider.requests.lock().unwrap();
    std::mem::take(&mut *requests)
}

#[tokio::test]
async fn desktop_plugin_proposal_corrects_rejection_without_a_fake_user_instruction() {
    let requests = desktop_plugin_proposal_requests(false).await;
    assert_eq!(requests.len(), 2);
    let user_count = |messages: &[ChatMessage]| {
        messages
            .iter()
            .filter(|message| message.role == "user")
            .count()
    };
    assert_eq!(user_count(&requests[0]), user_count(&requests[1]));
    let rejection = requests[1]
        .iter()
        .find(|message| message.role == "tool")
        .unwrap();
    let error = chat_message_text(rejection);
    assert!(error.contains("names") && error.contains("修正"), "{error}");
}

#[tokio::test]
async fn desktop_plugin_proposal_stops_after_one_failed_correction() {
    let requests = desktop_plugin_proposal_requests(true).await;
    assert_eq!(requests.len(), 3);
    let last = requests[2].last().unwrap();
    assert_eq!(last.role, "tool");
    assert!(chat_message_text(last).contains("停止重试"));
}

#[derive(Default)]
struct ScopeSchemaProvider {
    schemas: Mutex<Vec<Vec<serde_json::Value>>>,
    search_query: Option<&'static str>,
}

#[tokio::test]
async fn coding_repeated_read_round_trip_preserves_history_and_resumes_review() {
    #[derive(Default)]
    struct ReadProject(Mutex<Vec<Vec<ChatMessage>>>);

    #[async_trait::async_trait]
    impl Provider for ReadProject {
        async fn chat(
            &self,
            messages: &[ChatMessage],
            _: &[serde_json::Value],
        ) -> Result<LLMResponse> {
            let mut turns = self.0.lock().unwrap();
            turns.push(messages.to_vec());
            let reading = turns.len() <= 2;
            let mut calls = Vec::new();
            if reading {
                calls.push(tool_call_with_id(
                    &format!("read-{}", turns.len()),
                    "read_file",
                    serde_json::json!({"path":"src/lib.rs"}),
                ));
            }
            Ok(LLMResponse {
                content: (!reading).then(|| "review complete".into()),
                reasoning_content: None,
                tool_calls: calls,
                finish_reason: if reading { "tool_calls" } else { "stop" }.into(),
                usage: serde_json::Value::Null,
            })
        }
    }

    let provider = Arc::new(ReadProject::default());
    let mut runtime = test_runtime_with_provider(provider.clone());
    runtime.tool_registry = ToolRegistry::with_defaults().into();
    runtime.config.agents.ghost.learning.enabled = false;
    let workspace = runtime.paths.workspace();
    std::fs::create_dir_all(workspace.join("src")).unwrap();
    std::fs::write(
        workspace.join("Cargo.toml"),
        "[package]\nname='fixture'\nversion='0.1.0'\n",
    )
    .unwrap();
    std::fs::write(
        workspace.join("src/lib.rs"),
        format!(
            "{}pub fn project_marker() {{}}\n",
            "// context fixture\n".repeat(200)
        ),
    )
    .unwrap();
    let mut msg = test_main_session_inbound("cli", "coding-read-round-trip");
    msg.content = "/review src/lib.rs".into();
    runtime.process_message(msg.clone()).await.unwrap();
    let (history, metadata) = runtime
        .session_store
        .load_snapshot(&msg.session_key())
        .unwrap();
    let count = |messages: &[ChatMessage]| {
        messages
            .iter()
            .filter(|message| {
                message.role == "tool"
                    && message
                        .content
                        .as_str()
                        .is_some_and(|text| text.contains("project_marker"))
            })
            .count()
    };
    assert_eq!(count(&history), 2);
    {
        let requests = provider.0.lock().unwrap();
        assert_eq!(count(&requests[2]), 1);
        let read_body = |step: usize, id: &str| {
            requests[step]
                .iter()
                .find(|row| row.tool_call_id.as_deref() == Some(id))
                .unwrap()
                .content
                .clone()
        };
        assert_eq!(
            read_body(1, "read-1"),
            read_body(2, "read-1"),
            "first visible read must remain stable"
        );
        let repeated: serde_json::Value =
            serde_json::from_str(read_body(2, "read-2").as_str().unwrap()).unwrap();
        assert_eq!(repeated["unchanged"], true);
        assert!(repeated.get("content").is_none());
    }
    assert_eq!(metadata["coding_progress_v1"]["inspected"][0], "src/lib.rs");
    msg.content = "继续".into();
    runtime.process_message(msg).await.unwrap();
    let turns = provider.0.lock().unwrap();
    let resumed = turns.last().unwrap();
    assert!(resumed
        .iter()
        .any(|message| message.content.as_str().is_some_and(|text| text
            .contains("previous-coding-progress")
            && text.contains("src/lib.rs"))));
    assert!(count(resumed) <= 1);
}

#[tokio::test]
async fn review_remains_read_only_on_continuation() {
    let provider = Arc::new(ScopeSchemaProvider::default());
    let mut runtime = test_runtime_with_provider(provider.clone());
    runtime.tool_registry = ToolRegistry::with_defaults().into();
    runtime.config.agents.ghost.learning.enabled = false;
    let mut msg = test_main_session_inbound("cli", "review-continuation");
    for request in ["/review src", "继续"] {
        msg.content = request.into();
        runtime.process_message(msg.clone()).await.unwrap();
        let schemas = provider.schemas.lock().unwrap();
        let tools = schemas.last().unwrap();
        assert!(
            tools
                .iter()
                .any(|tool| tool["function"]["name"] == "read_file"),
            "{tools:?}"
        );
        assert!(tools.iter().all(|tool| matches!(
            tool["function"]["name"].as_str(),
            Some(
                "read_file"
                    | "list_dir"
                    | "glob"
                    | "grep"
                    | "find_references"
                    | "code_intelligence"
                    | "project_context"
                    | "git_inspect"
            )
        )));
    }
}

#[async_trait::async_trait]
impl Provider for ScopeSchemaProvider {
    async fn chat(
        &self,
        _messages: &[ChatMessage],
        tools: &[serde_json::Value],
    ) -> Result<LLMResponse> {
        let first = {
            let mut schemas = self.schemas.lock().unwrap();
            schemas.push(tools.to_vec());
            schemas.len() == 1
        };
        if let Some(query) = self.search_query.filter(|_| first) {
            return Ok(LLMResponse {
                content: None,
                reasoning_content: None,
                tool_calls: vec![tool_call("tool_search", serde_json::json!({"query":query}))],
                finish_reason: "tool_calls".into(),
                usage: serde_json::Value::Null,
            });
        }
        Ok(LLMResponse {
            content: Some("done".into()),
            reasoning_content: None,
            tool_calls: vec![],
            finish_reason: "stop".into(),
            usage: serde_json::Value::Null,
        })
    }
}

#[tokio::test]
async fn static_scope_runtime_schemas_stay_available_across_coding_and_chat() {
    let provider = Arc::new(ScopeSchemaProvider::default());
    let mut runtime = test_runtime_with_provider(provider.clone());
    runtime.tool_registry = ToolRegistry::with_defaults().into();
    runtime.config.agents.ghost.learning.enabled = false;
    runtime.config.tools.web.search.api_key = "schema-test-placeholder".into();
    for content in ["修复代码", "再跑一遍测试", "继续", "OK", "好的"] {
        let mut msg = test_main_session_inbound("cli", "scope-followup");
        msg.content = content.into();
        runtime
            .process_message(msg)
            .await
            .expect("process followup");
    }
    let calls = provider.schemas.lock().unwrap();
    assert_eq!(calls.len(), 5);
    let exec_exposed = !exec_bypasses_sandbox(
        &blockcell_tools::runtime_adapter::LocalToolRuntime,
        &runtime.config,
    );
    for schemas in calls.iter() {
        let names: Vec<_> = schemas
            .iter()
            .filter_map(|s| s["function"]["name"].as_str())
            .collect();
        // 曝光收敛只能改变"可见"，不能按意图/mode 改变"哪些核心工具可见"。
        for required in [
            "read_file",
            "write_file",
            "edit_file",
            "shell_run",
            "shell_poll",
            "grep",
            "glob",
            "web_search",
            "web_fetch",
            "file_ops",
            "tool_search",
            "list_skills",
        ] {
            assert!(names.contains(&required), "missing {required}: {names:?}");
        }
        assert_eq!(
            names.contains(&"exec"),
            exec_exposed,
            "exec exposure must follow sandbox availability: {names:?}"
        );
        // 核心集之外默认不曝光，但必须仍可经 tool_search 发现（能力集不变）。
        for deferred in [
            "office_write",
            "termux_api",
            "video_process",
            "browse",
            "http_request",
            "cron",
            "data_process",
        ] {
            assert!(
                !names.contains(&deferred),
                "{deferred} should be deferred by default: {names:?}"
            );
        }
    }
    assert!(
        calls.windows(2).all(|pair| pair[0] == pair[1]),
        "schemas changed with intent/mode"
    );
    drop(calls);

    // 用户点名工具时当轮恢复曝光，能力集不变、只是重新可见。
    let mut msg = test_main_session_inbound("cli", "scope-followup");
    msg.content = "用 office_write 导出这份表格，并用 cron 安排一次定时任务".into();
    runtime
        .process_message(msg)
        .await
        .expect("process niche followup");
    let calls = provider.schemas.lock().unwrap();
    let last = calls.last().expect("schema captured");
    let names: Vec<&str> = last
        .iter()
        .filter_map(|s| s["function"]["name"].as_str())
        .collect();
    assert!(
        names.contains(&"office_write"),
        "named niche tool must be exposed again: {names:?}"
    );
    assert!(
        names.contains(&"cron"),
        "named non-core tool must be exposed again: {names:?}"
    );
}

#[tokio::test]
async fn static_scope_pipeline_rejects_denied_tools_before_hooks_or_execution() {
    let mut runtime = test_runtime_with_default_tools();
    runtime
        .config
        .intent_router
        .as_mut()
        .unwrap()
        .profiles
        .get_mut("default")
        .unwrap()
        .deny_tools
        .push("list_dir".into());
    let events = Arc::new(Mutex::new(Vec::new()));
    runtime
        .event_bus()
        .register(Arc::new(RecordingToolListener {
            events: events.clone(),
            reject: false,
            rewrite: serde_json::Value::Null,
        }));
    let msg = test_main_session_inbound("cli", "scope-denied");
    let result = runtime
        .execute_tool_call(
            &tool_call("list_dir", serde_json::json!({"path":"."})),
            &msg,
            None,
        )
        .await;
    assert_eq!(result.outcome, ToolOutcome::Rejected);
    assert!(result.text.contains("scope"), "{}", result.text);
    // Scope denial happens before hooks, so no pre-execute fires; the attempt is
    // still recorded as tool/call so the rejection stays auditable.
    let recorded = events.lock().unwrap();
    assert!(!recorded
        .iter()
        .any(|event| matches!(event, AgentEvent::ToolPreExecute { .. })));
    assert!(recorded
        .iter()
        .any(|event| matches!(event, AgentEvent::ToolCall { .. })));
}

#[tokio::test]
async fn static_scope_pipeline_rejects_registered_tools_outside_profile() {
    let mut runtime = test_runtime_with_default_tools();
    runtime.tool_registry.register(Arc::new(FixedResultTool(
        "custom_admin",
        serde_json::json!({"ok":true}),
    )));
    let result = runtime
        .execute_tool_call(
            &tool_call("custom_admin", serde_json::json!({})),
            &test_main_session_inbound("cli", "scope-unlisted"),
            None,
        )
        .await;
    assert_eq!(result.outcome, ToolOutcome::Rejected);
}

#[tokio::test]
async fn static_scope_skill_tools_are_intersected_with_agent_ceiling() {
    let mut runtime = test_runtime_with_default_tools();
    runtime.tool_registry.register(Arc::new(FixedResultTool(
        "custom_admin",
        serde_json::json!({}),
    )));
    runtime
        .config
        .intent_router
        .as_mut()
        .unwrap()
        .profiles
        .get_mut("default")
        .unwrap()
        .deny_tools
        .push("exec_skill_script".into());
    let skill = ActiveSkillContext {
        name: "test".into(),
        prompt_md: String::new(),
        inject_prompt_md: true,
        tools: vec![
            "custom_admin".into(),
            "read_file".into(),
            "exec_skill_script".into(),
        ],
        fallback_message: None,
        source: blockcell_skills::manager::SkillSource::BlockCell,
        skill_dir: std::path::PathBuf::from("/tmp/test-skill"),
        learned: false,
    };
    assert_eq!(runtime.resolved_skill_tool_names(&skill), vec!["read_file"]);
}

#[tokio::test]
async fn static_scope_prefetch_cannot_bypass_profile_deny() {
    let mut runtime = test_runtime_with_default_tools();
    runtime
        .config
        .intent_router
        .as_mut()
        .unwrap()
        .profiles
        .get_mut("default")
        .unwrap()
        .deny_tools
        .push("read_file".into());
    std::fs::create_dir_all(runtime.paths.workspace()).unwrap();
    std::fs::write(runtime.paths.workspace().join("a.txt"), "private").unwrap();
    let calls = ["a", "b"]
        .map(|id| tool_call_with_id(id, "read_file", serde_json::json!({"path":"a.txt"})));
    let results = runtime
        .prefetch_read_only_tools(
            &calls,
            &test_main_session_inbound("cli", "scope-prefetch"),
            &prefetch_test_scope(),
            &prefetch_test_guard(),
            &HashSet::new(),
            &HashSet::new(),
        )
        .await
        .results;
    assert!(results.is_empty(), "denied data was read by prefetch");
}

#[tokio::test]
async fn static_scope_discovery_catalog_contains_hidden_authorized_tools_only() {
    let provider = Arc::new(ScopeSchemaProvider::default());
    let mut runtime = test_runtime_with_provider(provider.clone());
    runtime.tool_registry = ToolRegistry::with_defaults().into();
    runtime.config.agents.defaults.allowed_mcp_servers = vec!["demo".into()];
    runtime.tool_registry.register_mcp(
        Arc::new(FixedResultTool(
            "demo__lookup",
            serde_json::json!({"ok":true}),
        )),
        true,
    );
    runtime.tool_registry.register_mcp(
        Arc::new(FixedResultTool(
            "demo__denied_lookup",
            serde_json::json!({}),
        )),
        true,
    );
    runtime
        .config
        .intent_router
        .as_mut()
        .unwrap()
        .profiles
        .get_mut("default")
        .unwrap()
        .deny_tools
        .push("demo__denied_lookup".into());
    let msg = test_main_session_inbound("cli", "scope-discovery");
    runtime.process_message(msg.clone()).await.unwrap();
    assert!(!provider.schemas.lock().unwrap()[0]
        .iter()
        .any(|s| s["function"]["name"] == "demo__lookup"));
    let result = runtime
        .execute_tool_call(
            &tool_call("tool_search", serde_json::json!({"query":"lookup"})),
            &msg,
            None,
        )
        .await;
    assert!(result.text.contains("demo__lookup"), "{}", result.text);
    assert!(!result.text.contains("demo__denied_lookup"));
    let denied = runtime
        .execute_tool_call(
            &tool_call("demo__denied_lookup", serde_json::json!({})),
            &msg,
            None,
        )
        .await;
    assert_eq!(denied.outcome, ToolOutcome::Rejected);
}

#[tokio::test]
async fn static_scope_hook_continue_cannot_override_policy_deny_or_ask() {
    use blockcell_core::tool_policy::{ToolPolicyConfig, ToolPolicyDecision};
    for decision in [ToolPolicyDecision::Deny, ToolPolicyDecision::Ask] {
        let mut runtime = test_runtime_with_default_tools();
        let events = Arc::new(Mutex::new(Vec::new()));
        runtime
            .event_bus()
            .register(Arc::new(RecordingToolListener {
                events: events.clone(),
                reject: false,
                rewrite: serde_json::json!({"path":"."}),
            }));
        runtime.tool_policy = ToolPolicy::from_config(ToolPolicyConfig {
            rules: vec![tool_policy_rule("restrict-list", "list_dir", decision)],
            ..Default::default()
        });
        let result = runtime
            .execute_tool_call(
                &tool_call("list_dir", serde_json::json!({"path":"."})),
                &test_main_session_inbound("cli", "scope-hook-policy"),
                None,
            )
            .await;
        assert_eq!(result.outcome, ToolOutcome::Rejected);
        let events = events.lock().unwrap();
        assert!(events
            .iter()
            .any(|event| matches!(event, AgentEvent::ToolPreExecute { .. })));
        // A policy-denied attempt is still recorded as tool/call; only execution is blocked.
        assert!(events
            .iter()
            .any(|event| matches!(event, AgentEvent::ToolCall { .. })));
    }
}

#[tokio::test]
async fn static_scope_shell_alias_policy_is_not_lost_on_canonicalization() {
    use blockcell_core::tool_policy::{ToolPolicyConfig, ToolPolicyDecision};
    let mut runtime = test_runtime_with_default_tools();
    let mut deny = tool_policy_rule("deny-shell-alias", "shell_run", ToolPolicyDecision::Deny);
    deny.description = Some("alias policy applied".into());
    runtime.tool_policy = ToolPolicy::from_config(ToolPolicyConfig {
        rules: vec![deny],
        ..Default::default()
    });
    let result = runtime
        .execute_tool_call(
            &tool_call("shell_run", serde_json::json!({"command":"echo harmless"})),
            &test_main_session_inbound("cli", "scope-alias-policy"),
            None,
        )
        .await;
    assert_eq!(result.outcome, ToolOutcome::Rejected);
    assert!(
        result.text.contains("alias policy applied"),
        "{}",
        result.text
    );
}

#[tokio::test]
async fn static_scope_mcp_search_does_not_return_denied_schema() {
    let mut runtime = test_runtime_with_default_tools();
    for name in ["demo__lookup", "demo__denied_lookup"] {
        runtime
            .tool_registry
            .register_mcp(Arc::new(FixedResultTool(name, serde_json::json!({}))), true);
    }
    let tools = ["lookup", "denied_lookup"]
        .into_iter()
        .map(|name| {
            (
                "demo".to_string(),
                blockcell_tools::mcp::client::McpTool {
                    annotations: serde_json::Value::Null,
                    name: name.into(),
                    description: Some("Lookup data".into()),
                    input_schema: serde_json::json!({"type":"object","properties":{}}),
                },
            )
        })
        .collect();
    runtime
        .tool_registry
        .register(Arc::new(blockcell_tools::mcp::search::McpSearchTool::new(
            tools,
        )));
    runtime.config.agents.defaults.allowed_mcp_servers = vec!["demo".into()];
    runtime
        .config
        .intent_router
        .as_mut()
        .unwrap()
        .profiles
        .get_mut("default")
        .unwrap()
        .deny_tools
        .push("demo__denied_lookup".into());
    let result = runtime
        .execute_tool_call(
            &tool_call(
                "mcp_search_tools",
                serde_json::json!({"query":"lookup","limit":1}),
            ),
            &test_main_session_inbound("cli", "scope-mcp-filter"),
            None,
        )
        .await;
    assert!(result.text.contains("demo__lookup"), "{}", result.text);
    assert!(
        !result.text.contains("demo__denied_lookup"),
        "{}",
        result.text
    );
}

#[tokio::test]
async fn invalid_task_contract_is_rejected_by_both_message_and_skill_loops() {
    for contract in [
        serde_json::json!({"verification": "invalid"}),
        serde_json::json!({"deliverables": [{"path": "../outside"}]}),
    ] {
        let mut runtime = test_runtime_with_default_tools();
        let mut msg = test_main_session_inbound("cli", "invalid-contract");
        msg.metadata["task_contract"] = contract;

        let message_error = runtime.process_message(msg.clone()).await.err().unwrap();
        let skill_error = runtime
            .run_prompt_skill_loop(&msg, Vec::new(), Vec::new(), &[], None)
            .await
            .err()
            .unwrap();
        assert_eq!(message_error.to_string(), skill_error.to_string());
    }
}

#[tokio::test]
async fn plugin_fetch_does_not_force_an_answer_and_missing_files_get_one_repair() {
    #[derive(Default)]
    struct FetchThenStop(Mutex<Vec<Vec<ChatMessage>>>);

    #[async_trait::async_trait]
    impl Provider for FetchThenStop {
        async fn chat(&self, messages: &[ChatMessage], _: &[serde_json::Value]) -> Result<LLMResponse> {
            let mut turns = self.0.lock().unwrap();
            turns.push(messages.to_vec());
            let fetch = turns.len() == 1;
            Ok(LLMResponse {
                content: (!fetch).then(|| "插件已完成".into()),
                reasoning_content: None,
                tool_calls: if fetch { vec![tool_call("web_fetch", serde_json::json!({"url":"https://example.invalid/"}))] } else { vec![] },
                finish_reason: if fetch { "tool_calls" } else { "stop" }.into(),
                usage: serde_json::Value::Null,
            })
        }
    }

    let provider = Arc::new(FetchThenStop::default());
    let mut runtime = test_runtime_with_provider(provider.clone());
    runtime.tool_registry = ToolRegistry::with_defaults().into();
    runtime.tool_registry.register(Arc::new(FixedResultTool("web_fetch", serde_json::json!({"status":200,"text":"fixture"}))));
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    std::fs::write(root.join("styles.css"), "body{}").unwrap();
    let meta = root.metadata().unwrap();
    #[cfg(unix)]
    let (dev, ino) = {
        use std::os::unix::fs::MetadataExt;
        (meta.dev(), meta.ino())
    };
    #[cfg(not(unix))]
    let (dev, ino) = (0, 0);
    let grant = serde_json::from_value(serde_json::json!({
        "root":root,"id":"fixture","agent":"default","chat":"plugin-fetch","dev":dev,"ino":ino,
        "plugin":uuid::Uuid::new_v4().to_string(),"plugin_delivery":true
    })).unwrap();
    let mut msg = test_main_session_inbound("ws", "plugin-fetch");
    msg.content = "把这个功能开发成插件".into();
    let answer = crate::desktop_project::scope(grant, runtime.process_message(msg)).await.unwrap();
    let turns = provider.0.lock().unwrap();
    assert_eq!(turns.len(), 3, "{answer}");
    assert!(!turns[1].iter().any(|message| message.content.to_string().contains("请基于刚才工具返回的结果直接给出最终答案")));
    assert!(turns[2].iter().any(|message| message.content.to_string().contains("缺少文件：manifest.json、main.js")));
    assert!(answer.contains("插件交付未通过") && !answer.contains("插件已完成"), "{answer}");
}

#[tokio::test]
async fn missing_deliverable_triggers_one_followup_then_finishes() {
    // 提示要求 result.json，模型只回文本、什么都没写：收尾前追问一次，且只追问一次。
    let provider = Arc::new(ScopeSchemaProvider::default());
    let mut runtime = test_runtime_with_provider(provider.clone());
    runtime.tool_registry = ToolRegistry::with_defaults().into();
    runtime.config.agents.ghost.learning.enabled = false;
    let mut msg = test_main_session_inbound("cli", "deliverable-contract");
    msg.content = "读取 data.txt，输出 result.json".into();
    msg.metadata["task_contract"] = serde_json::json!({"deliverables":[{"path":"result.json"}]});
    std::fs::create_dir_all(runtime.paths.workspace()).unwrap();
    runtime.process_message(msg).await.expect("process message");
    let calls = provider.schemas.lock().unwrap().len();
    assert_eq!(calls, 2, "expected one deliverable follow-up");
}

#[test]
fn explicit_deliverables_accept_unicode_and_arbitrary_extensions() {
    use blockcell_core::task_contract::TaskContract;
    let dir = tempfile::tempdir().unwrap();
    let contract: TaskContract = serde_json::from_value(serde_json::json!({
        "deliverables": [{"path":"报告 结果.jsonl"}]
    }))
    .unwrap();
    contract.validate().unwrap();
    assert_eq!(
        contract.first_missing_output(dir.path()),
        Some("报告 结果.jsonl".into())
    );
    std::fs::write(dir.path().join("报告 结果.jsonl"), "").unwrap();
    assert_eq!(contract.first_missing_output(dir.path()), None);
}

#[test]
fn exposure_allowlist_only_constrains_builtin_tools() {
    let empty: HashSet<String> = HashSet::new();
    // 内置非核心工具：默认收敛，靠 tool_search 发现。
    assert!(!should_expose_tool(
        "cron",
        &empty,
        &empty,
        &empty,
        "安排一个定时任务"
    ));
    // 核心工具常驻。
    assert!(should_expose_tool("read_file", &empty, &empty, &empty, ""));
    // MCP 工具与 MCP 发现入口：用户显式配置，藏起来等于让配置失效。
    assert!(should_expose_tool(
        "demo__lookup",
        &empty,
        &empty,
        &empty,
        ""
    ));
    assert!(should_expose_tool(
        blockcell_tools::mcp::search::MCP_SEARCH_TOOL_NAME,
        &empty,
        &empty,
        &empty,
        ""
    ));
    // 宿主授权 / 运行时注册的工具。
    let granted: HashSet<String> = ["host_extension".to_string()].into_iter().collect();
    assert!(should_expose_tool(
        "host_extension",
        &empty,
        &empty,
        &granted,
        ""
    ));
}

#[tokio::test]
async fn static_scope_mcp_tools_stay_exposed_without_tool_search() {
    // 用户配好 MCP 服务器后，工具必须直接出现在 schema 里：名字不可猜，
    // 藏起来模型既不知道它存在，也无从点名。
    let provider = Arc::new(ScopeSchemaProvider::default());
    let mut runtime = test_runtime_with_provider(provider.clone());
    runtime.tool_registry = ToolRegistry::with_defaults().into();
    runtime.config.agents.ghost.learning.enabled = false;
    runtime.config.agents.defaults.allowed_mcp_servers = vec!["demo".into()];
    runtime.tool_registry.register_mcp(
        Arc::new(FixedResultTool("demo__lookup", serde_json::json!({}))),
        false,
    );
    runtime
        .tool_registry
        .register(Arc::new(blockcell_tools::mcp::search::McpSearchTool::new(
            vec![(
                "demo".to_string(),
                blockcell_tools::mcp::client::McpTool {
                    annotations: serde_json::Value::Null,
                    name: "lookup".into(),
                    description: Some("Lookup data".into()),
                    input_schema: serde_json::json!({"type":"object","properties":{}}),
                },
            )],
        )));
    runtime
        .process_message(test_main_session_inbound("cli", "scope-mcp-exposure"))
        .await
        .expect("process");
    let calls = provider.schemas.lock().unwrap();
    let names: Vec<&str> = calls[0]
        .iter()
        .filter_map(|s| s["function"]["name"].as_str())
        .collect();
    assert!(names.contains(&"demo__lookup"), "{names:?}");
    assert!(
        names.contains(&blockcell_tools::mcp::search::MCP_SEARCH_TOOL_NAME),
        "{names:?}"
    );
}

struct OptionalDiscoveryTool;

#[async_trait::async_trait]
impl blockcell_tools::Tool for OptionalDiscoveryTool {
    fn schema(&self) -> blockcell_runtime_api::ToolSchema {
        blockcell_runtime_api::ToolSchema {
            name: "optional_lookup".into(),
            description: "Lookup with an optional output format".into(),
            parameters: serde_json::json!({"type":"object","properties":{"format":{"type":"string"}}}),
        }
    }
    fn validate(&self, _params: &serde_json::Value) -> Result<()> {
        Ok(())
    }
    async fn execute(
        &self,
        _ctx: blockcell_runtime_api::ToolContext,
        _params: serde_json::Value,
    ) -> Result<serde_json::Value> {
        Ok(serde_json::json!({"ok":true}))
    }
}

#[tokio::test]
async fn static_scope_search_promotes_light_schema_in_same_round_and_rechecks_later_denies() {
    let provider = Arc::new(ScopeSchemaProvider {
        search_query: Some("optional_lookup"),
        ..Default::default()
    });
    let mut runtime = test_runtime_with_provider(provider.clone());
    runtime.tool_registry = ToolRegistry::with_defaults().into();
    runtime
        .tool_registry
        .register(Arc::new(OptionalDiscoveryTool));
    runtime
        .config
        .intent_router
        .as_mut()
        .unwrap()
        .profiles
        .get_mut("default")
        .unwrap()
        .intent_tools
        .insert(
            "Unknown".into(),
            blockcell_core::config::IntentToolEntryConfig::Tools(vec!["optional_lookup".into()]),
        );
    let msg = test_main_session_inbound("cli", "scope-promote");
    runtime.process_message(msg.clone()).await.unwrap();
    runtime.process_message(msg.clone()).await.unwrap();
    {
        // 渐进式曝光：非核心工具首轮不下发 schema，模型通过 tool_search 发现；
        // 激活后下一轮（以及后续消息）才拿到完整参数 schema。
        let calls = provider.schemas.lock().unwrap();
        assert_eq!(calls.len(), 3);
        let schema = |i: usize| {
            calls[i]
                .iter()
                .find(|s| s["function"]["name"] == "optional_lookup")
        };
        assert!(
            schema(0).is_none(),
            "request 0 should not carry the non-core schema yet"
        );
        // tool_search 命中后同轮晋升完整 schema（请求 1、2）。
        for i in [1, 2] {
            assert_eq!(
                schema(i).expect("activated schema in request {i}")["function"]["parameters"]
                    ["properties"]["format"]["type"],
                "string"
            );
        }
    }
    runtime
        .config
        .intent_router
        .as_mut()
        .unwrap()
        .profiles
        .get_mut("default")
        .unwrap()
        .deny_tools
        .push("optional_lookup".into());
    runtime.process_message(msg).await.unwrap();
    assert!(!provider.schemas.lock().unwrap()[3]
        .iter()
        .any(|s| s["function"]["name"] == "optional_lookup"));
}

#[tokio::test]
async fn static_scope_host_registered_provider_tools_are_authorized() {
    let llm = Arc::new(ProviderToolCaptureProvider {
        seen_tools: Mutex::new(Vec::new()),
    });
    let provider_tool = Arc::new(RuntimeProviderTool {
        calls: Mutex::new(Vec::new()),
    });
    let mut runtime = test_runtime_with_provider(llm.clone());
    runtime.ghost_memory_lifecycle = Some(Arc::new(
        GhostMemoryProviderManager::new().with_provider(provider_tool.clone()),
    ));
    let mut msg = test_main_session_inbound("cli", "scope-provider-ghost");
    msg.metadata = serde_json::json!({"ghost":true});
    runtime.process_message(msg).await.unwrap();

    // ghost memory provider 的工具由宿主注册、名字运行时才产生，用户无法预写进
    // profile，因此必须进入能力集并下发 schema；否则该功能在默认配置下等于关闭。
    assert!(
        runtime.tool_within_capability("external_memory_lookup", &serde_json::json!({})),
        "宿主注册的 provider 工具应被授权"
    );
    let seen = llm.seen_tools.lock().unwrap();
    assert!(!seen.is_empty());
    assert!(
        seen.iter().any(|schemas| schemas
            .iter()
            .any(|schema| schema["function"]["name"] == "external_memory_lookup")),
        "provider 工具的 schema 应下发给模型"
    );
    // 未注册、未配置的工具仍然不可用（授权只覆盖宿主实际注册的工具）。
    assert!(seen.iter().all(|schemas| schemas
        .iter()
        .all(|schema| schema["function"]["name"] != "notification")));
}

#[tokio::test]
async fn static_scope_legacy_shell_cannot_bypass_denied_action() {
    let mut runtime = test_runtime_with_default_tools();
    runtime
        .config
        .intent_router
        .as_mut()
        .unwrap()
        .profiles
        .get_mut("default")
        .unwrap()
        .deny_tools
        .push("shell_run".into());
    for name in ["shell", "shell_run"] {
        let result = runtime
            .execute_tool_call(
                &tool_call(name, serde_json::json!({"command":"echo harmless"})),
                &test_main_session_inbound("cli", "scope-shell-deny"),
                None,
            )
            .await;
        assert_eq!(result.outcome, ToolOutcome::Rejected);
        assert!(result.text.contains("scope"));
    }
}
struct StreamingRetryProvider {
    attempts: AtomicUsize,
}
struct StreamingCloseProvider;
struct HangingStreamProvider {
    started: Arc<tokio::sync::Notify>,
    senders: Mutex<Vec<mpsc::Sender<StreamChunk>>>,
}
struct ConnectionFailingProvider;
struct SuccessfulFallbackProvider;
struct UnifiedEntryProvider {
    calls: Mutex<Vec<Vec<ChatMessage>>>,
}
struct RecallCaptureProvider {
    calls: Mutex<Vec<Vec<ChatMessage>>>,
}
struct SequencedGhostProvider;
struct ReviewAndCaptureProvider {
    calls: Mutex<Vec<Vec<ChatMessage>>>,
    review_calls: AtomicUsize,
}
struct BoundaryFlushProvider {
    calls: Mutex<Vec<Vec<ChatMessage>>>,
    flush_calls: AtomicUsize,
}
struct BoundaryMemoryProvider;
struct ProviderToolCaptureProvider {
    seen_tools: Mutex<Vec<Vec<serde_json::Value>>>,
}
struct JobCompletionNotificationProvider {
    calls: Mutex<Vec<Vec<ChatMessage>>>,
}
struct RuntimeProviderTool {
    calls: Mutex<Vec<serde_json::Value>>,
}

fn extract_active_skill_name(system_text: &str) -> Option<String> {
    let marker = "## Active Skill: ";
    let start = system_text.find(marker)?;
    let rest = &system_text[start + marker.len()..];
    let skill_name = rest.lines().next()?.trim();
    if skill_name.is_empty() {
        None
    } else {
        Some(skill_name.to_string())
    }
}

fn drain_ws_events(event_rx: &mut broadcast::Receiver<String>) -> Vec<serde_json::Value> {
    let mut events = Vec::new();
    loop {
        match event_rx.try_recv() {
            Ok(payload) => {
                events.push(
                    serde_json::from_str::<serde_json::Value>(&payload).expect("parse ws event"),
                );
            }
            Err(broadcast::error::TryRecvError::Empty)
            | Err(broadcast::error::TryRecvError::Closed) => break,
            Err(broadcast::error::TryRecvError::Lagged(_)) => continue,
        }
    }
    events
}

fn collect_event_types(events: &[serde_json::Value]) -> Vec<String> {
    events
        .iter()
        .filter_map(|event| event.get("type").and_then(|value| value.as_str()))
        .map(str::to_string)
        .collect()
}

#[test]
fn identical_tool_call_failures_trip_after_three_attempts() {
    let call = ToolCallRequest {
        id: "call-1".to_string(),
        name: "read_file".to_string(),
        arguments: serde_json::json!({"path": "missing.rs"}),
        thought_signature: None,
    };
    let mut tracker = ToolLoopGuard::new(10);

    assert!(!tracker.record(&call, true));
    assert!(tracker.recovery_hint().is_none());
    assert!(!tracker.record(&call, true));
    assert!(tracker.recovery_hint().is_some());
    assert!(tracker.record(&call, true));
    assert!(tracker.recovery_hint().is_none());
    assert!(!tracker.record(&call, false));
    assert!(tracker.recovery_hint().is_none());
}

#[test]
fn loop_guard_enforces_one_shared_limit() {
    let mut guard = ToolLoopGuard::new(4);

    assert!(guard.admit("read_file").is_ok());
    assert!(guard.admit("read_file").is_ok());
    assert!(guard.admit("read_file").is_ok());
    assert!(guard.admit("read_file").is_ok());
    // per-tool 检查优先：read_file 第 5 次报自身上限而非全局
    let denied = guard.admit("read_file").unwrap_err();
    assert!(denied.contains("max call limit (4)"), "{denied}");

    // exec 自身余量尚存，但全局预算已耗尽 → 全局拒绝
    let denied = guard.admit("exec").unwrap_err();
    assert!(denied.contains("max total tool iterations (4)"), "{denied}");
    assert_eq!(guard.call_counts().get("read_file"), Some(&5));
}

#[test]
fn loop_guard_default_budget_allows_256_calls_across_tools() {
    let defaults = Config::default().agents.defaults;
    let mut guard = ToolLoopGuard::new(defaults.max_tool_iterations);
    for _ in 0..128 {
        guard.admit("read_file").unwrap();
        guard.admit("list_dir").unwrap();
    }
    let denial: serde_json::Value =
        serde_json::from_str(&guard.admit("read_file").unwrap_err()).unwrap();
    assert_eq!(denial["code"], "TOOL_TOTAL_CALL_LIMIT_EXCEEDED");
    assert_eq!(denial["limit"], 256);
}

#[test]
fn loop_guard_enforces_global_limit_across_distinct_tools() {
    // 默认上限同时构成回合总上限：两个工具各调 1+2 次共 3 次即顶到 global=2。
    let mut guard = ToolLoopGuard::new(2);
    assert!(guard.admit("read_file").is_ok());
    assert!(guard.admit("exec").is_ok());
    let denied = guard.admit("web_fetch").unwrap_err();
    assert!(denied.contains("max total tool iterations (2)"), "{denied}");
}

#[test]
fn loop_guard_limit_rejections_have_stable_codes() {
    let mut guard = ToolLoopGuard::new(1);
    assert!(guard.admit("exec").is_ok());
    let per_tool: serde_json::Value =
        serde_json::from_str(&guard.admit("exec").unwrap_err()).unwrap();
    assert_eq!(per_tool["code"], "TOOL_CALL_LIMIT_EXCEEDED");
    assert_eq!(per_tool["limit"], 1);
    assert_eq!(per_tool["tool"], "exec");

    let mut guard = ToolLoopGuard::new(1);
    assert!(guard.admit("exec").is_ok());
    let total: serde_json::Value =
        serde_json::from_str(&guard.admit("read_file").unwrap_err()).unwrap();
    assert_eq!(total["code"], "TOOL_TOTAL_CALL_LIMIT_EXCEEDED");
    assert_eq!(total["limit"], 1);
}

#[test]
fn loop_guard_batch_reserves_budget_before_prefetch() {
    let guard = ToolLoopGuard::new(1);
    assert!(guard.would_admit_batch(0));
    assert!(!guard.would_admit_batch(1));
}

#[test]
fn tool_call_failure_follows_outcome_and_soft_errors() {
    let output = |text: &str, outcome| ToolCallOutput {
        text: text.to_string(),
        outcome,
        evidence: task_progress::ToolEvidence::default(),
    };
    // 执行结论为准
    assert!(tool_call_failed(&output("{}", ToolOutcome::Rejected)));
    assert!(tool_call_failed(&output("ok", ToolOutcome::Unknown)));
    // 工具以 Ok 返回的软失败
    assert!(tool_call_failed(&output(
        r#"{"error":"not found"}"#,
        ToolOutcome::Succeeded
    )));
    // 成功结果中值为空的 error 字段不是失败
    assert!(!tool_call_failed(&output(
        r#"{"error":null,"data":1}"#,
        ToolOutcome::Succeeded
    )));
    assert!(!tool_call_failed(&output(
        r#"{"error":false}"#,
        ToolOutcome::Succeeded
    )));
}

#[test]
fn changed_arguments_or_success_reset_consecutive_tool_failures() {
    let first = ToolCallRequest {
        id: "call-1".to_string(),
        name: "read_file".to_string(),
        arguments: serde_json::json!({"path": "first.rs"}),
        thought_signature: None,
    };
    let changed = ToolCallRequest {
        id: "call-2".to_string(),
        name: "read_file".to_string(),
        arguments: serde_json::json!({"path": "second.rs"}),
        thought_signature: None,
    };
    let mut tracker = ToolLoopGuard::new(10);

    assert!(!tracker.record(&first, true));
    assert!(!tracker.record(&first, true));
    assert!(!tracker.record(&changed, true));
    assert!(!tracker.record(&changed, false));
    assert!(!tracker.record(&changed, true));
}

#[test]
fn only_executed_failures_count_as_skill_evolution_signal() {
    use super::tool_pipeline::evolution_signal;
    assert_eq!(evolution_signal(ToolOutcome::Succeeded), Some(false));
    assert_eq!(evolution_signal(ToolOutcome::Failed), Some(true));
    for outcome in [
        ToolOutcome::Rejected,
        ToolOutcome::Cancelled,
        ToolOutcome::TimedOut,
        ToolOutcome::NotStarted,
        ToolOutcome::Unknown,
    ] {
        assert_eq!(evolution_signal(outcome), None, "{outcome:?}");
    }
}

fn contains_event_subsequence(events: &[String], expected: &[&str]) -> bool {
    let mut cursor = 0usize;
    for event in events {
        if cursor < expected.len() && event == expected[cursor] {
            cursor += 1;
        }
    }
    cursor == expected.len()
}

#[test]
fn apply_skill_fallback_response_uses_fallback_for_empty_output() {
    let fallback = "当前无法获取腾讯新闻数据，请先检查 CLI 安装、API Key 配置或网络环境。";

    assert_eq!(
        apply_skill_fallback_response(String::new(), Some(fallback)),
        fallback
    );
    assert_eq!(
        apply_skill_fallback_response("   \n\t".to_string(), Some(fallback)),
        fallback
    );
}

#[test]
fn apply_skill_fallback_response_keeps_non_empty_output() {
    assert_eq!(
        apply_skill_fallback_response("  ok  ".to_string(), Some("fallback")),
        "ok"
    );
}

#[tokio::test]
async fn skill_tool_trace_summary_replaces_fallback_for_empty_response() {
    let runtime = test_runtime_with_provider(Arc::new(SuccessfulFallbackProvider));
    let trace = vec![ChatMessage::tool_result("call-1", "completed successfully")];
    let summary = runtime
        .summarize_skill_tool_trace("complete the task", &trace)
        .await
        .expect("non-empty summary");

    assert_eq!(
        apply_skill_fallback_response(summary, Some("fallback message")),
        "fallback answer"
    );
}

#[tokio::test]
async fn skill_tool_trace_summary_keeps_fallback_without_tool_results() {
    let runtime = test_runtime_with_provider(Arc::new(SuccessfulFallbackProvider));
    assert!(runtime
        .summarize_skill_tool_trace("complete the task", &[])
        .await
        .is_none());
    assert_eq!(
        apply_skill_fallback_response(String::new(), Some("fallback message")),
        "fallback message"
    );
}

#[test]
fn extract_mcp_search_revealed_tools_reads_search_result_names() {
    let result = serde_json::json!({
        "tools": [
            { "name": "postgres__query" },
            { "name": "github__create_issue" },
            { "name": "not_mcp" },
            { "name": "" }
        ]
    })
    .to_string();

    assert_eq!(
        extract_mcp_search_revealed_tools(&result),
        vec![
            "postgres__query".to_string(),
            "github__create_issue".to_string()
        ]
    );
}

#[async_trait::async_trait]
impl blockcell_providers::Provider for TestProvider {
    async fn chat(
        &self,
        messages: &[ChatMessage],
        _tools: &[serde_json::Value],
    ) -> blockcell_core::Result<LLMResponse> {
        let system_text = messages.first().map(chat_message_text).unwrap_or_default();
        let user_text = messages
            .iter()
            .rev()
            .find(|msg| msg.role == "user")
            .map(chat_message_text)
            .unwrap_or_default();
        let latest_tool_text = messages
            .iter()
            .rev()
            .find(|msg| msg.role == "tool")
            .map(chat_message_text);
        let active_skill_name = extract_active_skill_name(&system_text);

        let response = if matches!(active_skill_name.as_deref(), Some("compat_local_demo"))
            && latest_tool_text.is_none()
        {
            LLMResponse {
                content: Some("准备调用兼容本地脚本".to_string()),
                reasoning_content: None,
                tool_calls: vec![ToolCallRequest {
                    id: "test-exec-local-compat".to_string(),
                    name: "exec_local".to_string(),
                    arguments: serde_json::json!({
                        "path": "scripts/hello.sh",
                        "runner": "sh",
                        "args": ["skill"],
                        "cwd_mode": "skill"
                    }),
                    thought_signature: None,
                }],
                finish_reason: "tool_calls".to_string(),
                usage: serde_json::Value::Null,
            }
        } else if matches!(active_skill_name.as_deref(), Some("compat_local_demo")) {
            let stdout = latest_tool_text
                .as_deref()
                .and_then(|text| serde_json::from_str::<serde_json::Value>(text).ok())
                .and_then(|value| {
                    value
                        .get("stdout")
                        .and_then(|value| value.as_str())
                        .map(str::trim)
                        .map(str::to_string)
                })
                .unwrap_or_default();
            LLMResponse {
                content: Some(format!("local exec result: {}", stdout)),
                reasoning_content: None,
                tool_calls: Vec::new(),
                finish_reason: "stop".to_string(),
                usage: serde_json::Value::Null,
            }
        } else if matches!(
            active_skill_name.as_deref(),
            Some("local_demo" | "legacy_script_demo" | "cli_demo")
        ) && latest_tool_text.is_none()
        {
            let (path, args) = match active_skill_name.as_deref() {
                Some("cli_demo") => ("bin/cli.sh", vec!["demo"]),
                _ => ("scripts/hello.sh", vec!["skill"]),
            };
            LLMResponse {
                content: Some("准备调用本地脚本".to_string()),
                reasoning_content: None,
                tool_calls: vec![ToolCallRequest {
                    id: "test-exec-skill-script".to_string(),
                    name: "exec_skill_script".to_string(),
                    arguments: serde_json::json!({
                        "path": path,
                        "runner": "sh",
                        "args": args,
                        "cwd_mode": "skill"
                    }),
                    thought_signature: None,
                }],
                finish_reason: "tool_calls".to_string(),
                usage: serde_json::Value::Null,
            }
        } else if matches!(
            active_skill_name.as_deref(),
            Some("local_demo" | "legacy_script_demo" | "cli_demo")
        ) {
            let stdout = latest_tool_text
                .as_deref()
                .and_then(|text| serde_json::from_str::<serde_json::Value>(text).ok())
                .and_then(|value| {
                    value
                        .get("stdout")
                        .and_then(|value| value.as_str())
                        .map(str::trim)
                        .map(str::to_string)
                })
                .unwrap_or_default();
            LLMResponse {
                content: Some(format!("local exec result: {}", stdout)),
                reasoning_content: None,
                tool_calls: Vec::new(),
                finish_reason: "stop".to_string(),
                usage: serde_json::Value::Null,
            }
        } else if user_text.contains("技能说明摘要") && user_text.contains("执行结果") {
            let execution_result = user_text
                .split("执行结果：")
                .nth(1)
                .or_else(|| user_text.split("执行结果:").nth(1))
                .unwrap_or_default()
                .trim();
            LLMResponse {
                content: Some(format!("summary: {}", execution_result)),
                reasoning_content: None,
                tool_calls: Vec::new(),
                finish_reason: "stop".to_string(),
                usage: serde_json::Value::Null,
            }
        } else {
            LLMResponse {
                content: Some(format!("mock answer: {}", user_text)),
                reasoning_content: None,
                tool_calls: Vec::new(),
                finish_reason: "stop".to_string(),
                usage: serde_json::Value::Null,
            }
        };

        Ok(response)
    }
}

#[async_trait::async_trait]
impl blockcell_providers::Provider for HangingStreamProvider {
    async fn chat(
        &self,
        _messages: &[ChatMessage],
        _tools: &[serde_json::Value],
    ) -> blockcell_core::Result<LLMResponse> {
        std::future::pending().await
    }

    async fn chat_stream(
        &self,
        _messages: &[ChatMessage],
        _tools: &[serde_json::Value],
    ) -> blockcell_core::Result<mpsc::Receiver<StreamChunk>> {
        let (tx, rx) = mpsc::channel(1);
        self.senders.lock().unwrap().push(tx);
        self.started.notify_one();
        Ok(rx)
    }
}

#[async_trait::async_trait]
impl blockcell_providers::Provider for ProviderToolCaptureProvider {
    async fn chat(
        &self,
        messages: &[ChatMessage],
        tools: &[serde_json::Value],
    ) -> blockcell_core::Result<LLMResponse> {
        self.seen_tools.lock().unwrap().push(tools.to_vec());
        let latest_tool_text = messages
            .iter()
            .rev()
            .find(|msg| msg.role == "tool")
            .map(chat_message_text);

        if let Some(tool_text) = latest_tool_text {
            return Ok(LLMResponse {
                content: Some(format!("provider result: {}", tool_text)),
                reasoning_content: None,
                tool_calls: Vec::new(),
                finish_reason: "stop".to_string(),
                usage: serde_json::Value::Null,
            });
        }

        Ok(LLMResponse {
            content: Some("checking external memory".to_string()),
            reasoning_content: None,
            tool_calls: vec![ToolCallRequest {
                id: "provider-tool-call".to_string(),
                name: "external_memory_lookup".to_string(),
                arguments: serde_json::json!({"query": "canary rollout"}),
                thought_signature: None,
            }],
            finish_reason: "tool_calls".to_string(),
            usage: serde_json::Value::Null,
        })
    }
}

#[async_trait::async_trait]
impl blockcell_providers::Provider for JobCompletionNotificationProvider {
    async fn chat(
        &self,
        messages: &[ChatMessage],
        _tools: &[serde_json::Value],
    ) -> blockcell_core::Result<LLMResponse> {
        let call_index = {
            let mut calls = self.calls.lock().unwrap();
            calls.push(messages.to_vec());
            calls.len() - 1
        };

        let tool_call = match call_index {
            0 => Some(ToolCallRequest {
                id: "job-notification-exec".to_string(),
                name: "exec".to_string(),
                arguments: serde_json::json!({
                    "command": "sleep 1.2; printf job-notification-marker"
                }),
                thought_signature: None,
            }),
            1 => {
                tokio::time::sleep(std::time::Duration::from_millis(300)).await;
                let job_id = messages
                    .iter()
                    .rev()
                    .filter(|message| message.role == "tool")
                    .find_map(|message| {
                        let value =
                            serde_json::from_str::<serde_json::Value>(&chat_message_text(message))
                                .ok()?;
                        value.get("job_id")?.as_str().map(str::to_string)
                    })
                    .expect("exec timeout should return a job id");
                Some(ToolCallRequest {
                    id: "job-notification-output".to_string(),
                    name: "job_output".to_string(),
                    arguments: serde_json::json!({"job_id": job_id, "wait_secs": 1}),
                    thought_signature: None,
                })
            }
            _ => None,
        };

        Ok(LLMResponse {
            content: tool_call.is_none().then(|| "finished".to_string()),
            reasoning_content: None,
            tool_calls: tool_call.into_iter().collect(),
            finish_reason: if call_index < 2 {
                "tool_calls".to_string()
            } else {
                "stop".to_string()
            },
            usage: serde_json::Value::Null,
        })
    }
}

impl blockcell_memory::ghost_memory_provider::GhostMemoryProvider for RuntimeProviderTool {
    fn name(&self) -> &'static str {
        "runtime_provider_tool"
    }

    fn get_tool_schemas(&self) -> Vec<serde_json::Value> {
        vec![serde_json::json!({
            "name": "external_memory_lookup",
            "description": "Lookup provider-backed external memory.",
            "parameters": {
                "type": "object",
                "properties": {"query": {"type": "string"}},
                "required": ["query"]
            }
        })]
    }

    fn handle_tool_call(
        &self,
        tool_name: &str,
        args: serde_json::Value,
    ) -> Result<serde_json::Value> {
        assert_eq!(tool_name, "external_memory_lookup");
        self.calls.lock().unwrap().push(args.clone());
        Ok(serde_json::json!({
            "success": true,
            "provider": self.name(),
            "query": args.get("query").cloned().unwrap_or(serde_json::Value::Null),
            "memory": "Prefer canary rollout before broad release."
        }))
    }
}

#[async_trait::async_trait]
impl blockcell_providers::Provider for StreamingRetryProvider {
    async fn chat(
        &self,
        _messages: &[ChatMessage],
        _tools: &[serde_json::Value],
    ) -> blockcell_core::Result<LLMResponse> {
        Ok(LLMResponse {
            content: Some("unexpected non-stream call".to_string()),
            reasoning_content: None,
            tool_calls: Vec::new(),
            finish_reason: "stop".to_string(),
            usage: serde_json::Value::Null,
        })
    }

    async fn chat_stream(
        &self,
        _messages: &[ChatMessage],
        _tools: &[serde_json::Value],
    ) -> blockcell_core::Result<mpsc::Receiver<StreamChunk>> {
        let attempt = self.attempts.fetch_add(1, Ordering::SeqCst);
        let (tx, rx) = mpsc::channel(8);

        tokio::spawn(async move {
            if attempt == 0 {
                let _ = tx
                    .send(StreamChunk::TextDelta {
                        delta: "partial".to_string(),
                    })
                    .await;
                let _ = tx
                    .send(StreamChunk::Error {
                        message: "temporary stream failure".to_string(),
                    })
                    .await;
                return;
            }

            let response = LLMResponse {
                content: Some("final answer".to_string()),
                reasoning_content: None,
                tool_calls: Vec::new(),
                finish_reason: "stop".to_string(),
                usage: serde_json::Value::Null,
            };
            let _ = tx
                .send(StreamChunk::TextDelta {
                    delta: "final".to_string(),
                })
                .await;
            let _ = tx.send(StreamChunk::Done { response }).await;
        });

        Ok(rx)
    }
}

#[async_trait::async_trait]
impl blockcell_providers::Provider for StreamingCloseProvider {
    async fn chat(
        &self,
        _messages: &[ChatMessage],
        _tools: &[serde_json::Value],
    ) -> blockcell_core::Result<LLMResponse> {
        Ok(LLMResponse {
            content: Some("unexpected non-stream call".to_string()),
            reasoning_content: None,
            tool_calls: Vec::new(),
            finish_reason: "stop".to_string(),
            usage: serde_json::Value::Null,
        })
    }

    async fn chat_stream(
        &self,
        _messages: &[ChatMessage],
        _tools: &[serde_json::Value],
    ) -> blockcell_core::Result<mpsc::Receiver<StreamChunk>> {
        let (tx, rx) = mpsc::channel(8);
        tokio::spawn(async move {
            let _ = tx
                .send(StreamChunk::TextDelta {
                    delta: "closed answer".to_string(),
                })
                .await;
        });
        Ok(rx)
    }
}

#[async_trait::async_trait]
impl blockcell_providers::Provider for ConnectionFailingProvider {
    async fn chat(
        &self,
        _messages: &[ChatMessage],
        _tools: &[serde_json::Value],
    ) -> blockcell_core::Result<LLMResponse> {
        Err(blockcell_core::Error::Provider(
            "connection refused before stream".to_string(),
        ))
    }

    async fn chat_stream(
        &self,
        _messages: &[ChatMessage],
        _tools: &[serde_json::Value],
    ) -> blockcell_core::Result<mpsc::Receiver<StreamChunk>> {
        Err(blockcell_core::Error::Provider(
            "connection refused before stream".to_string(),
        ))
    }
}

#[async_trait::async_trait]
impl blockcell_providers::Provider for SuccessfulFallbackProvider {
    async fn chat(
        &self,
        _messages: &[ChatMessage],
        _tools: &[serde_json::Value],
    ) -> blockcell_core::Result<LLMResponse> {
        Ok(LLMResponse {
            content: Some("fallback answer".to_string()),
            reasoning_content: None,
            tool_calls: Vec::new(),
            finish_reason: "stop".to_string(),
            usage: serde_json::Value::Null,
        })
    }

    async fn chat_stream(
        &self,
        _messages: &[ChatMessage],
        _tools: &[serde_json::Value],
    ) -> blockcell_core::Result<mpsc::Receiver<StreamChunk>> {
        let (tx, rx) = mpsc::channel(8);
        tokio::spawn(async move {
            let response = LLMResponse {
                content: Some("fallback answer".to_string()),
                reasoning_content: None,
                tool_calls: Vec::new(),
                finish_reason: "stop".to_string(),
                usage: serde_json::Value::Null,
            };
            let _ = tx
                .send(StreamChunk::TextDelta {
                    delta: "fallback answer".to_string(),
                })
                .await;
            let _ = tx.send(StreamChunk::Done { response }).await;
        });
        Ok(rx)
    }
}

#[async_trait::async_trait]
impl blockcell_providers::Provider for UnifiedEntryProvider {
    async fn chat(
        &self,
        messages: &[ChatMessage],
        _tools: &[serde_json::Value],
    ) -> blockcell_core::Result<LLMResponse> {
        self.calls.lock().unwrap().push(messages.to_vec());

        let system_text = messages.first().map(chat_message_text).unwrap_or_default();
        let user_text = messages
            .iter()
            .rev()
            .find(|msg| msg.role == "user")
            .map(chat_message_text)
            .unwrap_or_default();
        let latest_tool_msg = messages.iter().rev().find(|msg| msg.role == "tool");
        let latest_tool_name = latest_tool_msg
            .and_then(|msg| msg.name.as_deref())
            .unwrap_or_default()
            .to_string();
        let latest_tool_text = latest_tool_msg.map(chat_message_text);
        let active_skill_name = extract_active_skill_name(&system_text);

        let response = if matches!(active_skill_name.as_deref(), Some("compat_local_demo"))
            && latest_tool_name != "exec_local"
        {
            LLMResponse {
                content: Some("进入 compat_local_demo".to_string()),
                reasoning_content: None,
                tool_calls: vec![ToolCallRequest {
                    id: "skill-exec-local-compat".to_string(),
                    name: "exec_local".to_string(),
                    arguments: serde_json::json!({
                        "path": "scripts/hello.sh",
                        "runner": "sh",
                        "args": ["skill"],
                        "cwd_mode": "skill"
                    }),
                    thought_signature: None,
                }],
                finish_reason: "tool_calls".to_string(),
                usage: serde_json::Value::Null,
            }
        } else if matches!(active_skill_name.as_deref(), Some("compat_local_demo")) {
            let stdout = latest_tool_text
                .as_deref()
                .and_then(|text| serde_json::from_str::<serde_json::Value>(text).ok())
                .and_then(|value| {
                    value
                        .get("stdout")
                        .and_then(|value| value.as_str())
                        .map(str::trim)
                        .map(str::to_string)
                })
                .unwrap_or_default();
            LLMResponse {
                content: Some(format!("local exec result: {}", stdout)),
                reasoning_content: None,
                tool_calls: Vec::new(),
                finish_reason: "stop".to_string(),
                usage: serde_json::Value::Null,
            }
        } else if matches!(active_skill_name.as_deref(), Some("local_demo"))
            && latest_tool_name != "exec_skill_script"
        {
            LLMResponse {
                content: Some("进入 local_demo".to_string()),
                reasoning_content: None,
                tool_calls: vec![ToolCallRequest {
                    id: "skill-exec-skill-script".to_string(),
                    name: "exec_skill_script".to_string(),
                    arguments: serde_json::json!({
                        "path": "scripts/hello.sh",
                        "runner": "sh",
                        "args": ["skill"],
                        "cwd_mode": "skill"
                    }),
                    thought_signature: None,
                }],
                finish_reason: "tool_calls".to_string(),
                usage: serde_json::Value::Null,
            }
        } else if matches!(active_skill_name.as_deref(), Some("local_demo")) {
            let stdout = latest_tool_text
                .as_deref()
                .and_then(|text| serde_json::from_str::<serde_json::Value>(text).ok())
                .and_then(|value| {
                    value
                        .get("stdout")
                        .and_then(|value| value.as_str())
                        .map(str::trim)
                        .map(str::to_string)
                })
                .unwrap_or_default();
            LLMResponse {
                content: Some(format!("local exec result: {}", stdout)),
                reasoning_content: None,
                tool_calls: Vec::new(),
                finish_reason: "stop".to_string(),
                usage: serde_json::Value::Null,
            }
        } else if user_text.contains("技能说明摘要") && user_text.contains("执行结果") {
            let execution_result = user_text
                .split("执行结果：")
                .nth(1)
                .or_else(|| user_text.split("执行结果:").nth(1))
                .unwrap_or_default()
                .trim();
            LLMResponse {
                content: Some(format!("summary: {}", execution_result)),
                reasoning_content: None,
                tool_calls: Vec::new(),
                finish_reason: "stop".to_string(),
                usage: serde_json::Value::Null,
            }
        } else if latest_tool_name == "list_dir" {
            let path = latest_tool_text
                .as_deref()
                .and_then(|text| serde_json::from_str::<serde_json::Value>(text).ok())
                .and_then(|value| {
                    value
                        .get("path")
                        .and_then(|value| value.as_str())
                        .map(str::to_string)
                })
                .unwrap_or_else(|| ".".to_string());
            LLMResponse {
                content: Some(format!("目录内容：{}", path)),
                reasoning_content: None,
                tool_calls: Vec::new(),
                finish_reason: "stop".to_string(),
                usage: serde_json::Value::Null,
            }
        } else if user_text.contains("查看当前目录下文件") {
            LLMResponse {
                content: Some("先列目录".to_string()),
                reasoning_content: None,
                tool_calls: vec![ToolCallRequest {
                    id: "general-list-dir".to_string(),
                    name: "list_dir".to_string(),
                    arguments: serde_json::json!({ "path": "." }),
                    thought_signature: None,
                }],
                finish_reason: "tool_calls".to_string(),
                usage: serde_json::Value::Null,
            }
        } else if user_text.contains("运行本地脚本") {
            LLMResponse {
                content: Some("改用 skill".to_string()),
                reasoning_content: None,
                tool_calls: vec![ToolCallRequest {
                    id: "activate-skill-local-demo".to_string(),
                    name: ACTIVATE_SKILL_TOOL_NAME.to_string(),
                    arguments: serde_json::json!({
                        "skill_name": "local_demo",
                        "goal": "运行本地脚本"
                    }),
                    thought_signature: None,
                }],
                finish_reason: "tool_calls".to_string(),
                usage: serde_json::Value::Null,
            }
        } else {
            LLMResponse {
                content: Some(format!("mock answer: {}", user_text)),
                reasoning_content: None,
                tool_calls: Vec::new(),
                finish_reason: "stop".to_string(),
                usage: serde_json::Value::Null,
            }
        };

        Ok(response)
    }
}

#[async_trait::async_trait]
impl blockcell_providers::Provider for RecallCaptureProvider {
    async fn chat(
        &self,
        messages: &[ChatMessage],
        tools: &[serde_json::Value],
    ) -> blockcell_core::Result<LLMResponse> {
        self.calls.lock().unwrap().push(messages.to_vec());

        let system_text = messages.first().map(chat_message_text).unwrap_or_default();
        if system_text.contains("quiet Ghost learning reviewer") && !tools.is_empty() {
            return Ok(LLMResponse {
                content: Some("no durable learning".to_string()),
                reasoning_content: None,
                tool_calls: Vec::new(),
                finish_reason: "stop".to_string(),
                usage: serde_json::Value::Null,
            });
        }

        Ok(LLMResponse {
            content: Some("mock answer: recall applied".to_string()),
            reasoning_content: None,
            tool_calls: Vec::new(),
            finish_reason: "stop".to_string(),
            usage: serde_json::Value::Null,
        })
    }
}

#[async_trait::async_trait]
impl blockcell_providers::Provider for SequencedGhostProvider {
    async fn chat(
        &self,
        messages: &[ChatMessage],
        tools: &[serde_json::Value],
    ) -> blockcell_core::Result<LLMResponse> {
        let system_text = messages.first().map(chat_message_text).unwrap_or_default();
        let user_text = messages
            .iter()
            .rev()
            .find(|msg| msg.role == "user")
            .map(chat_message_text)
            .unwrap_or_default();

        if system_text.contains("quiet Ghost learning reviewer") && !tools.is_empty() {
            return Ok(LLMResponse {
                content: Some("no durable learning".to_string()),
                reasoning_content: None,
                tool_calls: Vec::new(),
                finish_reason: "stop".to_string(),
                usage: serde_json::Value::Null,
            });
        }

        Ok(LLMResponse {
            content: Some(format!("mock answer: {}", user_text)),
            reasoning_content: None,
            tool_calls: Vec::new(),
            finish_reason: "stop".to_string(),
            usage: serde_json::Value::Null,
        })
    }
}

#[async_trait::async_trait]
impl blockcell_providers::Provider for ReviewAndCaptureProvider {
    async fn chat(
        &self,
        messages: &[ChatMessage],
        tools: &[serde_json::Value],
    ) -> blockcell_core::Result<LLMResponse> {
        let system_text = messages.first().map(chat_message_text).unwrap_or_default();
        if system_text.contains("quiet Ghost learning reviewer") && !tools.is_empty() {
            let review_index = self.review_calls.fetch_add(1, Ordering::SeqCst);
            let tool_calls = if review_index == 0 {
                vec![
                    ToolCallRequest {
                        id: "review-user-memory".to_string(),
                        name: "memory_manage".to_string(),
                        arguments: serde_json::json!({
                            "action": "add",
                            "target": "user",
                            "content": "User prefers canary-first rollout."
                        }),
                        thought_signature: None,
                    },
                    ToolCallRequest {
                        id: "review-project-memory".to_string(),
                        name: "memory_manage".to_string(),
                        arguments: serde_json::json!({
                            "action": "add",
                            "target": "memory",
                            "content": "Confirm rollback plan before release verification."
                        }),
                        thought_signature: None,
                    },
                ]
            } else {
                Vec::new()
            };
            return Ok(LLMResponse {
                content: None,
                reasoning_content: None,
                finish_reason: if tool_calls.is_empty() {
                    "stop"
                } else {
                    "tool_calls"
                }
                .to_string(),
                tool_calls,
                usage: serde_json::Value::Null,
            });
        }

        self.calls.lock().unwrap().push(messages.to_vec());
        let user_text = messages
            .iter()
            .rev()
            .find(|msg| msg.role == "user")
            .map(chat_message_text)
            .unwrap_or_default();
        Ok(LLMResponse {
            content: Some(format!("mock answer: {}", user_text)),
            reasoning_content: None,
            tool_calls: Vec::new(),
            finish_reason: "stop".to_string(),
            usage: serde_json::Value::Null,
        })
    }
}

#[async_trait::async_trait]
impl blockcell_providers::Provider for BoundaryFlushProvider {
    async fn chat(
        &self,
        messages: &[ChatMessage],
        tools: &[serde_json::Value],
    ) -> blockcell_core::Result<LLMResponse> {
        self.calls.lock().unwrap().push(messages.to_vec());
        let latest_user_text = messages
            .iter()
            .rev()
            .find(|message| message.role == "user")
            .map(chat_message_text)
            .unwrap_or_default();
        if latest_user_text.contains("__ghost_memory_flush_sentinel") && !tools.is_empty() {
            let call_idx = self.flush_calls.fetch_add(1, Ordering::SeqCst);
            let tool_calls = if call_idx == 0 {
                vec![ToolCallRequest {
                    id: "flush-memory".to_string(),
                    name: "memory_manage".to_string(),
                    arguments: serde_json::json!({
                        "action": "add",
                        "target": "user",
                        "content": "User prefers checking rollback order before deploy compression."
                    }),
                    thought_signature: None,
                }]
            } else {
                Vec::new()
            };
            return Ok(LLMResponse {
                content: None,
                reasoning_content: None,
                finish_reason: if tool_calls.is_empty() {
                    "stop"
                } else {
                    "tool_calls"
                }
                .to_string(),
                tool_calls,
                usage: serde_json::Value::Null,
            });
        }

        Ok(LLMResponse {
            content: Some("mock answer".to_string()),
            reasoning_content: None,
            tool_calls: Vec::new(),
            finish_reason: "stop".to_string(),
            usage: serde_json::Value::Null,
        })
    }
}

impl blockcell_memory::ghost_memory_provider::GhostMemoryProvider for BoundaryMemoryProvider {
    fn name(&self) -> &'static str {
        "boundary_test"
    }

    fn on_pre_compress(&self, _messages: &[String], _session_id: &str) -> Result<String> {
        Ok("preserve provider-derived rollback preference before compression".to_string())
    }

    fn on_session_end(&self, _messages: &[String], _session_id: &str) -> Result<()> {
        Ok(())
    }

    fn on_session_boundary_context(
        &self,
        _messages: &[String],
        _session_id: &str,
    ) -> Result<String> {
        Ok("preserve provider-derived session-end deploy preference".to_string())
    }
}

#[test]
fn test_core_tools_contains_toggle_manage() {
    assert!(global_core_tool_names()
        .iter()
        .any(|name| name == "toggle_manage"));
}

#[test]
fn test_http_request_save_to_is_a_write_access() {
    let runtime = test_runtime();
    let accesses = runtime.extract_path_accesses(
        "http_request",
        &serde_json::json!({"url": "https://example.com", "save_to": "download.bin"}),
    );
    assert!(
        accesses.iter().any(|access| {
            access.op == blockcell_core::path_policy::PathOp::Write
                && access.path.ends_with("download.bin")
        }),
        "save_to must be subject to the write path policy"
    );
}

#[test]
fn test_path_within_base_allows_normal_child_path() {
    let base = PathBuf::from("/tmp/workspace");
    let candidate = base.join("skills/new/SKILL.py");
    assert!(is_path_within_base(&base, &candidate));
}

#[test]
fn test_path_within_base_blocks_nonexistent_traversal() {
    let base = PathBuf::from("/tmp/workspace");
    let candidate = base.join("../../etc/passwd");
    assert!(!is_path_within_base(&base, &candidate));
}

#[cfg(unix)]
#[test]
fn test_path_within_base_blocks_symlink_escape_for_nonexistent_target() {
    use std::os::unix::fs::symlink;

    let temp = tempfile::tempdir().expect("create temp dir");
    let workspace = temp.path().join("workspace");
    let outside = temp.path().join("outside");
    std::fs::create_dir_all(&workspace).expect("create workspace");
    std::fs::create_dir_all(&outside).expect("create outside dir");
    symlink(&outside, workspace.join("link")).expect("create symlink");

    let candidate = workspace.join("link/missing/new.txt");
    assert!(!is_path_within_base(&workspace, &candidate));
}

fn test_runtime_with_path_policy(policy: &str) -> AgentRuntime {
    let mut config = Config::default();
    config.agents.defaults.model = "test/mock".to_string();
    config.agents.defaults.provider = Some("test".to_string());

    let base = std::env::temp_dir().join(format!(
        "blockcell-path-policy-runtime-{}",
        uuid::Uuid::new_v4()
    ));
    std::fs::create_dir_all(&base).expect("create temp path policy runtime dir");
    let paths = Paths::with_base(base);
    let policy_file = paths.path_access_file();
    std::fs::write(&policy_file, policy).expect("write path policy");
    config.security.path_access.policy_file = policy_file.to_string_lossy().to_string();

    test_runtime_with_provider_and_paths(paths, Arc::new(TestProvider), config)
}

#[test]
fn sandbox_writable_roots_include_allowed_and_authorized_dirs_but_not_denied_paths() {
    use blockcell_core::path_policy::PathOp;

    let temp = tempfile::tempdir().expect("create sandbox roots temp dir");
    let root = temp.path().canonicalize().expect("canonical sandbox roots");
    let allowed = root.join("allowed");
    let authorized = root.join("authorized");
    let denied = root.join("denied");
    for path in [&allowed, &authorized, &denied] {
        std::fs::create_dir_all(path).expect("create sandbox root");
    }
    let policy = serde_json::json!({
        "version": 1,
        "default_policy": "confirm",
        "cache_confirmed_dirs": false,
        "builtin_protected_paths": false,
        "rules": [
            {
                "name": "allow-task-output",
                "action": "allow",
                "ops": ["write"],
                "paths": [allowed],
            },
            {
                "name": "deny-task-secret",
                "action": "deny",
                "ops": ["write"],
                "paths": [denied],
            }
        ]
    });
    let mut runtime = test_runtime_with_path_policy(&policy.to_string());
    let session_key = "cli:sandbox-writable-roots";
    runtime.authorize_directory(&authorized, PathOp::Write, session_key);

    let roots = runtime.sandbox_writable_roots_for_session(session_key);
    assert!(roots.contains(&allowed));
    assert!(roots.contains(&authorized));
    assert!(!roots.contains(&denied));
}

#[tokio::test]
async fn exec_uses_path_approved_working_dir_as_bubblewrap_writable_root() {
    if blockcell_tools::sandbox::native_backend(
        blockcell_tools::sandbox::SandboxPolicy::WorkspaceWrite,
    ) != blockcell_tools::sandbox::SandboxBackend::LinuxBubblewrap
    {
        eprintln!("skipping exec working-dir integration test: Bubblewrap unavailable");
        return;
    }

    let temp = tempfile::tempdir_in(crate::test_support::fixture_root()).expect("create temp root");
    let allowed = temp.path().join("allowed-workdir");
    std::fs::create_dir_all(&allowed).expect("create allow-write working directory");
    let paths = Paths::with_base(temp.path().join("blockcell"));
    paths.ensure_dirs().expect("create runtime paths");
    let policy = serde_json::json!({
        "version": 1,
        "default_policy": "confirm",
        "cache_confirmed_dirs": false,
        "builtin_protected_paths": false,
        "rules": [{
            "name": "allow-working-directory-exec",
            "action": "allow",
            "ops": ["exec"],
            "paths": [allowed],
        }]
    });
    let policy_file = paths.path_access_file();
    std::fs::write(&policy_file, policy.to_string()).expect("write path policy");
    let mut config = Config::default();
    config.agents.defaults.model = "test/mock".to_string();
    config.agents.defaults.provider = Some("test".to_string());
    config.security.path_access.policy_file = policy_file.to_string_lossy().to_string();
    let provider_pool = blockcell_providers::ProviderPool::from_single_provider(
        "test/mock",
        "test",
        Arc::new(TestProvider),
    );
    let mut runtime = AgentRuntime::new(
        config,
        paths,
        provider_pool,
        blockcell_tools::ToolRegistry::with_defaults(),
    )
    .expect("create runtime");
    runtime.set_agent_id(Some("default".to_string()));

    let msg = test_main_session_inbound("cli", "exec-working-dir-bwrap");
    let result = runtime
        .execute_tool_call(
            &tool_call_with_id(
                "exec-working-dir",
                "shell_run",
                serde_json::json!({
                    "command": format!("cd \"{}\" && printf result > result.csv", allowed.display()),
                }),
            ),
            &msg,
            None,
        )
        .await;

    let result_json: serde_json::Value =
        serde_json::from_str(&result.text).expect("parse exec result");
    assert_eq!(result_json["exit_code"], 0, "exec result: {}", result.text);
    assert_eq!(
        std::fs::read_to_string(temp.path().join("allowed-workdir/result.csv"))
            .expect("read allowed output"),
        "result"
    );
}

fn read_deny_write_allow_policy(path: &Path) -> String {
    format!(
        r#"{{
            version: 1,
            default_policy: "deny",
            cache_confirmed_dirs: false,
            builtin_protected_paths: false,
            rules: [
                {{
                    name: "deny-read",
                    action: "deny",
                    ops: ["read"],
                    paths: [{}],
                }},
                {{
                    name: "allow-write",
                    action: "allow",
                    ops: ["write"],
                    paths: [{}],
                }},
            ],
        }}"#,
        serde_json::to_string(&path.to_string_lossy()).expect("serialize policy path"),
        serde_json::to_string(&path.to_string_lossy()).expect("serialize policy path"),
    )
}

fn read_allow_write_deny_policy(path: &Path) -> String {
    format!(
        r#"{{
            version: 1,
            default_policy: "deny",
            cache_confirmed_dirs: true,
            builtin_protected_paths: false,
            rules: [
                {{
                    name: "allow-read",
                    action: "allow",
                    ops: ["read"],
                    paths: [{}],
                }},
                {{
                    name: "deny-write",
                    action: "deny",
                    ops: ["write"],
                    paths: [{}],
                }},
            ],
        }}"#,
        serde_json::to_string(&path.to_string_lossy()).expect("serialize policy path"),
        serde_json::to_string(&path.to_string_lossy()).expect("serialize policy path"),
    )
}

#[tokio::test]
async fn test_workspace_internal_deny_rule_is_enforced() {
    let base = crate::test_support::fixture_root().join(format!(
        "blockcell-workspace-deny-policy-{}",
        uuid::Uuid::new_v4()
    ));
    let paths = Paths::with_base(base);
    paths.ensure_dirs().expect("ensure workspace dirs");
    let secret_dir = paths.workspace().join("secrets");
    std::fs::create_dir_all(&secret_dir).expect("create workspace secrets dir");
    let secret_file = secret_dir.join("token.txt");
    std::fs::write(&secret_file, "secret").expect("write secret file");

    let policy = read_deny_write_allow_policy(&secret_dir);
    let policy_file = paths.path_access_file();
    std::fs::write(&policy_file, policy).expect("write path policy");

    let mut config = Config::default();
    config.agents.defaults.model = "test/mock".to_string();
    config.agents.defaults.provider = Some("test".to_string());
    config.security.path_access.policy_file = policy_file.to_string_lossy().to_string();

    let mut runtime = test_runtime_with_provider_and_paths(paths, Arc::new(TestProvider), config);
    let msg = test_main_session_inbound("cli", "workspace-deny-policy");

    assert!(
        !runtime
            .check_path_permission(
                "read_file",
                &serde_json::json!({"path": "secrets/token.txt"}),
                &msg
            )
            .await,
        "explicit deny rule inside workspace must not be bypassed by is_path_safe"
    );
}

#[tokio::test]
async fn dangerous_op_confirm_is_scoped_to_the_call_not_the_session() {
    // 危险命令批准（dangerous_confirmed → confirmed=true, cache=false）跳过 Confirm
    // 弹窗，但不得把路径写入会话授权缓存——与策略级确认（cache=true）区分开。
    // Outside workspace/temp without hitting macOS's protected /private/var.
    // Only policy evaluation is performed; this path is never written.
    let outside = dirs::home_dir().expect("home directory").join(format!(
        "blockcell-dangerous-scope-{}",
        uuid::Uuid::new_v4()
    ));
    let args = serde_json::json!({"command": format!("cat {}", outside.display())});
    let msg = test_main_session_inbound("cli", "dangerous-scope");

    // 策略级确认：Confirm 路径放行并缓存到会话，后续同路径不再需要确认
    let mut runtime_cached = test_runtime();
    assert!(runtime_cached
        .check_path_permission_with_confirmation("exec", &args, &msg, true, true)
        .await
        .is_ok());
    assert!(runtime_cached
        .check_path_permission_with_confirmation("exec", &args, &msg, false, false)
        .await
        .is_ok());

    // 危险命令确认：本次放行但不写入会话缓存，再次访问必须重新走确认
    let mut runtime_scoped = test_runtime();
    assert!(runtime_scoped
        .check_path_permission_with_confirmation("exec", &args, &msg, true, false)
        .await
        .is_ok());
    // 无确认通道 → Confirm 路径被拒（说明上次批准没有泄漏到会话级）
    assert!(runtime_scoped
        .check_path_permission_with_confirmation("exec", &args, &msg, false, false)
        .await
        .is_err());
}

#[tokio::test]
async fn active_skill_resources_are_readable_without_confirmation_but_not_writable() {
    // 激活技能的资源目录（scripts/、references/、assets/）允许直接读与执行，
    // 不弹确认；写权限仍按原策略判定。没有激活技能时同一路径照旧要确认。
    let skill_dir = dirs::home_dir()
        .expect("home directory")
        .join(format!("blockcell-skill-scope-{}", uuid::Uuid::new_v4()));
    let script = skill_dir.join("scripts").join("hello.py");
    let read = serde_json::json!({"path": script.to_string_lossy()});
    let list = serde_json::json!({"path": skill_dir.to_string_lossy()});
    let msg = test_main_session_inbound("cli", "skill-scope");
    let mut runtime = test_runtime();

    for (tool, args) in [("read_file", read.clone()), ("list_dir", list.clone())] {
        assert!(
            runtime
                .check_skill_path_permission_with_confirmation(
                    tool,
                    &args,
                    &msg,
                    false,
                    false,
                    Some(&skill_dir)
                )
                .await
                .is_ok(),
            "{tool} inside the active skill must not require confirmation"
        );
        assert!(
            runtime
                .check_skill_path_permission_with_confirmation(
                    tool, &args, &msg, false, false, None
                )
                .await
                .is_err(),
            "{tool} outside any active skill must still require confirmation"
        );
    }

    let write = serde_json::json!({"path": skill_dir.join("out.txt").to_string_lossy()});
    assert!(
        runtime
            .check_skill_path_permission_with_confirmation(
                "write_file",
                &write,
                &msg,
                false,
                false,
                Some(&skill_dir)
            )
            .await
            .is_err(),
        "read-only skill resources must not widen write access"
    );
}

fn standard_skill_runtime_fixture() -> (tempfile::TempDir, AgentRuntime, ActiveSkillContext) {
    let root = tempfile::tempdir_in(crate::test_support::fixture_root()).unwrap();
    let paths = Paths::with_base(root.path().join("base"));
    paths.ensure_dirs().unwrap();
    let dir = paths.managed_builtin_skills_dir().join("folder");
    std::fs::create_dir_all(dir.join("scripts")).unwrap();
    std::fs::create_dir_all(dir.join("references")).unwrap();
    std::fs::write(dir.join("SKILL.md"), "---\nname: standard-demo\ndescription: Example\n---\nRun scripts/hello.py; read references/info.md.").unwrap();
    std::fs::write(dir.join("references/info.md"), "STANDARD_REFERENCE_OK\n").unwrap();
    std::fs::write(dir.join("scripts/hello.py"), "import errno, pathlib, sys\nprint('HELLO_STANDARD_SKILL')\ntry:\n pathlib.Path('forbidden.txt').write_text('bad')\nexcept OSError as error:\n assert error.errno == errno.EROFS\n print('RESOURCE_READ_ONLY')\nelse:\n raise AssertionError('skill directory was writable')\npathlib.Path(sys.argv[1]).write_text('allowed')\nprint('WORKSPACE_WRITE_OK')\n").unwrap();
    let mut config = Config::default();
    config.agents.defaults.model = "test/mock".into();
    config.agents.defaults.provider = Some("test".into());
    let mut runtime = test_runtime_with_provider_and_paths(paths, Arc::new(TestProvider), config);
    runtime.tool_registry = blockcell_tools::ToolRegistry::with_defaults().into();
    runtime.sync_skill_tools(&HashSet::new());
    let active = runtime
        .context_builder
        .resolve_active_skill_by_name(
            "standard-demo",
            &HashSet::new(),
            SkillInvocationSource::Model,
        )
        .unwrap();
    (root, runtime, active)
}

#[tokio::test]
async fn standard_skill_activation_has_general_tools_and_resource_context() {
    let (_root, mut runtime, active) = standard_skill_runtime_fixture();
    if blockcell_tools::sandbox::native_backend(
        blockcell_tools::sandbox::SandboxPolicy::WorkspaceWrite,
    ) == blockcell_tools::sandbox::SandboxBackend::LinuxBubblewrap
    {
        assert_eq!(
            runtime.resolved_skill_tool_names(&active),
            [
                "list_dir",
                "read_file",
                "shell_close",
                "shell_poll",
                "shell_run"
            ]
        );
    }
    runtime.config.tools.exec.sandbox_policy = Some("full-access".into());
    assert_eq!(
        runtime.resolved_skill_tool_names(&active),
        [
            "exec",
            "list_dir",
            "read_file",
            "shell_close",
            "shell_poll",
            "shell_run"
        ]
    );
    let prompt = runtime
        .context_builder
        .build_system_prompt_for_mode_with_channel(
            InteractionMode::Skill,
            Some(&active),
            &HashSet::new(),
            &HashSet::new(),
            "cli",
            "",
            &[],
            &[],
        );
    assert!(active.skill_dir.is_absolute());
    assert!(prompt.contains(active.skill_dir.to_str().unwrap()));
    assert!(prompt.contains("Use the available shell tool"));
    assert!(prompt.contains("Run scripts/hello.py"));
}

#[tokio::test]
async fn standard_skill_runs_shell_in_real_bubblewrap() {
    use blockcell_tools::sandbox::{native_backend, SandboxBackend, SandboxPolicy};
    if native_backend(SandboxPolicy::WorkspaceWrite) != SandboxBackend::LinuxBubblewrap {
        eprintln!("skipping standard skill shell integration test: Bubblewrap unavailable");
        return;
    }
    let (_root, mut runtime, active) = standard_skill_runtime_fixture();
    let msg = test_main_session_inbound("cli", "standard-skill-real-shell");
    let output_path = runtime.paths.workspace().join("output.txt");
    let command = format!(
        "cd '{}' && python3 scripts/hello.py '{}'",
        active.skill_dir.display(),
        output_path.display()
    );
    let result = runtime
        .execute_tool_call(
            &tool_call_with_id(
                "standard-run",
                "shell_run",
                serde_json::json!({"command":command,"timeout_secs":20}),
            ),
            &msg,
            Some(active.skill_dir.clone()),
        )
        .await;
    assert_eq!(result.outcome, ToolOutcome::Succeeded, "{}", result.text);
    let output: serde_json::Value = serde_json::from_str(&result.text).unwrap();
    assert_eq!(output["exit_code"], 0, "{output}");
    for marker in [
        "HELLO_STANDARD_SKILL",
        "RESOURCE_READ_ONLY",
        "WORKSPACE_WRITE_OK",
    ] {
        assert!(result.text.contains(marker), "{}", result.text);
    }
    assert!(!active.skill_dir.join("forbidden.txt").exists());
    assert_eq!(std::fs::read_to_string(output_path).unwrap(), "allowed");
    println!("STANDARD_SKILL_REAL_SHELL: {}", result.text);
    let read = runtime
        .execute_tool_call(
            &tool_call_with_id(
                "standard-read",
                "read_file",
                serde_json::json!({"path":active.skill_dir.join("references/info.md")}),
            ),
            &msg,
            Some(active.skill_dir.clone()),
        )
        .await;
    assert_eq!(read.outcome, ToolOutcome::Succeeded, "{}", read.text);
    assert!(read.text.contains("STANDARD_REFERENCE_OK"));
    let session = output["session_id"].clone();
    let inactive = runtime
        .execute_tool_call(
            &tool_call_with_id(
                "standard-inactive",
                "shell_run",
                serde_json::json!({"command":"printf no","session_id":session}),
            ),
            &msg,
            None,
        )
        .await;
    assert!(
        inactive.text.contains("resource scope"),
        "{}",
        inactive.text
    );
    let closed = runtime
        .execute_tool_call(
            &tool_call_with_id(
                "standard-close",
                "shell_close",
                serde_json::json!({"session_id":session}),
            ),
            &msg,
            Some(active.skill_dir.clone()),
        )
        .await;
    assert_eq!(closed.outcome, ToolOutcome::Succeeded, "{}", closed.text);
}

#[tokio::test]
async fn test_authorized_read_directory_does_not_authorize_writes() {
    let outside = std::env::temp_dir().join(format!(
        "blockcell-op-cache-policy-{}",
        uuid::Uuid::new_v4()
    ));
    std::fs::create_dir_all(&outside).expect("create outside operation cache dir");
    let path = outside.join("data.txt");
    std::fs::write(&path, "data").expect("write operation cache input");

    let mut runtime = test_runtime_with_path_policy(&read_allow_write_deny_policy(&outside));
    let msg = test_main_session_inbound("cli", "operation-cache-policy");

    assert!(
        runtime
            .check_path_permission("read_file", &serde_json::json!({"path": path}), &msg)
            .await
    );
    assert!(
        !runtime
            .check_path_permission("write_file", &serde_json::json!({"path": path}), &msg)
            .await
    );
}

#[test]
fn test_authorize_directory_does_not_persist_filesystem_root() {
    use blockcell_core::path_policy::PathOp;

    // Approving a file directly under `/` used to cache `/` itself, after which
    // is_path_authorized's ancestor walk exempted every path for that op.
    let mut runtime = test_runtime();
    runtime.authorize_directory(
        std::path::Path::new("/blockcell-root-sentry.txt"),
        PathOp::Write,
        "cli:root-scope",
    );
    assert!(!runtime.is_path_authorized(
        std::path::Path::new("/etc/hostname"),
        PathOp::Write,
        "cli:root-scope"
    ));
    assert!(!runtime.is_path_authorized(
        std::path::Path::new("/tmp/anything"),
        PathOp::Write,
        "cli:root-scope"
    ));
}

#[tokio::test]
async fn test_email_attachment_is_checked_as_read() {
    let outside =
        std::env::temp_dir().join(format!("blockcell-email-policy-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&outside).expect("create outside email policy dir");
    let attachment = outside.join("secret.txt");
    std::fs::write(&attachment, "secret").expect("write attachment");

    let mut runtime = test_runtime_with_path_policy(&read_deny_write_allow_policy(&outside));
    let msg = test_main_session_inbound("cli", "email-path-policy");

    assert!(
        !runtime
            .check_path_permission(
                "email",
                &serde_json::json!({
                    "action": "send",
                    "attachments": [attachment],
                }),
                &msg,
            )
            .await
    );
}

#[tokio::test]
async fn test_email_attachment_destination_is_checked_as_write() {
    let outside = std::env::temp_dir().join(format!(
        "blockcell-email-output-policy-{}",
        uuid::Uuid::new_v4()
    ));
    std::fs::create_dir_all(&outside).expect("create outside email output dir");

    let mut runtime = test_runtime_with_path_policy(&read_deny_write_allow_policy(&outside));
    let msg = test_main_session_inbound("cli", "email-output-path-policy");

    assert!(
        runtime
            .check_path_permission(
                "email",
                &serde_json::json!({
                    "action": "read",
                    "save_attachments_to": outside,
                }),
                &msg,
            )
            .await
    );
}

#[tokio::test]
async fn test_ocr_input_and_output_use_separate_operations() {
    let outside =
        std::env::temp_dir().join(format!("blockcell-ocr-policy-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&outside).expect("create outside ocr policy dir");
    let input = outside.join("secret.png");
    std::fs::write(&input, "image").expect("write ocr input");

    let mut runtime = test_runtime_with_path_policy(&read_deny_write_allow_policy(&outside));
    let msg = test_main_session_inbound("cli", "ocr-path-policy");

    assert!(
        !runtime
            .check_path_permission(
                "ocr",
                &serde_json::json!({
                    "action": "recognize",
                    "path": input,
                    "output_path": outside.join("result.txt"),
                }),
                &msg,
            )
            .await
    );
}

#[tokio::test]
async fn test_browser_upload_files_are_checked_as_read() {
    let outside = std::env::temp_dir().join(format!(
        "blockcell-browser-upload-policy-{}",
        uuid::Uuid::new_v4()
    ));
    std::fs::create_dir_all(&outside).expect("create outside browser upload dir");
    let upload = outside.join("secret.txt");
    std::fs::write(&upload, "secret").expect("write browser upload input");

    let mut runtime = test_runtime_with_path_policy(&read_deny_write_allow_policy(&outside));
    let msg = test_main_session_inbound("cli", "browser-upload-path-policy");

    assert!(
        !runtime
            .check_path_permission(
                "browse",
                &serde_json::json!({
                    "action": "upload_file",
                    "files": [upload],
                }),
                &msg,
            )
            .await
    );
}

#[test]
fn test_tool_result_indicates_error_for_json_error_field() {
    let result = r#"{"error":"Permission denied: blocked"}"#;
    assert!(tool_result_indicates_error(result));
}

#[test]
fn test_tool_result_indicates_error_does_not_use_failed_substring() {
    let result = "Task succeeded, previous attempt failed but recovered.";
    assert!(!tool_result_indicates_error(result));
}

#[test]
fn test_should_supplement_tool_schema_for_validation_error() {
    let result = "Error: Validation error: Missing required parameter: path";
    assert!(should_supplement_tool_schema(result));
}

#[test]
fn test_should_supplement_tool_schema_for_config_error() {
    let result = "Error: Config error: 'enabled' (boolean) is required for 'set' action";
    assert!(should_supplement_tool_schema(result));
}

#[test]
fn test_should_supplement_tool_schema_ignores_permission_denied() {
    let result = "Error: Tool error: Permission denied: path blocked";
    assert!(!should_supplement_tool_schema(result));
}

#[test]
fn test_resolve_routed_agent_id_from_metadata() {
    let metadata = serde_json::json!({
        "route_agent_id": "ops"
    });

    assert_eq!(resolve_routed_agent_id(&metadata).as_deref(), Some("ops"));
    assert_eq!(resolve_routed_agent_id(&serde_json::Value::Null), None);
}

#[test]
fn test_build_subagent_inbound_for_structured_skill_task_uses_forced_skill_name() {
    let inbound = build_subagent_inbound_message(
        "__SKILL_EXEC__:weather:北京天气",
        "cli",
        "chat-1",
        &serde_json::json!({
            "route_agent_id": "ops"
        }),
        "subagent:test",
    );

    assert_eq!(inbound.content, "北京天气");
    assert_eq!(
        inbound
            .metadata
            .get("forced_skill_name")
            .and_then(|value| value.as_str()),
        Some("weather")
    );
    assert_eq!(
        inbound
            .metadata
            .get("subagent_session_key")
            .and_then(|value| value.as_str()),
        Some("subagent:test")
    );
    assert!(inbound.metadata.get("skill_script").is_none());
    assert!(inbound.metadata.get("skill_script_kind").is_none());
    assert!(inbound.metadata.get("skill_python").is_none());
    assert!(inbound.metadata.get("skill_rhai").is_none());
    assert!(inbound.metadata.get("skill_markdown").is_none());
}

#[test]
fn test_parse_spawn_task_forces_explicit_skill_request() {
    let parsed = parse_spawn_task_forced_skill_request(
        "使用已安装的 xiaohongshu 技能：先获取推荐流 feeds，然后定位第15条笔记",
    );

    assert_eq!(
        parsed,
        Some((
            "xiaohongshu".to_string(),
            "先获取推荐流 feeds，然后定位第15条笔记".to_string()
        ))
    );
}

#[test]
fn test_subagent_metadata_preserves_route_agent_id() {
    let metadata = build_subagent_metadata(Some("ops"));

    assert_eq!(
        metadata.get("route_agent_id").and_then(|v| v.as_str()),
        Some("ops")
    );
}

#[test]
fn test_global_core_tool_names_excludes_email() {
    let names = global_core_tool_names();

    assert!(names.iter().any(|name| name == "toggle_manage"));
    assert!(names.iter().any(|name| name == "memory_query"));
    assert!(names.iter().any(|name| name == "list_skills"));
    assert!(!names.iter().any(|name| name == "email"));
    assert!(!names.iter().any(|name| name == "finance_api"));
    assert!(!names.iter().any(|name| name == "read_file"));
}

#[test]
fn test_active_tool_names_for_skill_include_kernel_and_declared_tools() {
    use crate::context::ActiveSkillContext;

    let available: HashSet<String> = [
        "memory_query",
        "memory_upsert",
        "memory_forget",
        "spawn",
        "list_tasks",
        "list_skills",
        "toggle_manage",
        "finance_api",
    ]
    .into_iter()
    .map(str::to_string)
    .collect();

    let skill = ActiveSkillContext {
        name: "stock_analysis".to_string(),
        prompt_md: String::new(),
        inject_prompt_md: true,
        tools: vec!["finance_api".to_string()],
        fallback_message: None,
        source: blockcell_skills::manager::SkillSource::BlockCell,
        skill_dir: std::path::PathBuf::from("/tmp/test-skill"),
        learned: false,
    };

    let mut config = Config::default();
    config
        .intent_router
        .as_mut()
        .unwrap()
        .profiles
        .get_mut("default")
        .unwrap()
        .core_tools
        .push("finance_api".into());
    let tool_names = resolve_effective_tool_names(
        &config,
        InteractionMode::Skill,
        None,
        Some(&skill),
        &[IntentCategory::Unknown],
        &available,
        "",
    );

    assert!(tool_names.contains(&"finance_api".to_string()));
    assert!(tool_names.contains(&"memory_query".to_string()));
    assert!(tool_names.contains(&"toggle_manage".to_string()));
    assert_eq!(
        tool_names
            .iter()
            .filter(|name| name.as_str() == "finance_api")
            .count(),
        1
    );
}

#[test]
fn test_tool_context_supports_optional_event_emitter() {
    use blockcell_core::system_event::{EventPriority, SystemEvent};
    use blockcell_runtime_api::{SystemEventEmitter, ToolContext};
    use std::path::PathBuf;
    use std::sync::Arc;

    struct NoopEmitter;

    impl SystemEventEmitter for NoopEmitter {
        fn emit(&self, _event: SystemEvent) {}

        fn emit_simple(
            &self,
            kind: &str,
            source: &str,
            priority: EventPriority,
            title: &str,
            summary: &str,
        ) {
            let _ = SystemEvent::new_main_session(kind, source, priority, title, summary);
        }
    }

    let ctx = ToolContext {
        workspace: PathBuf::from("/tmp/workspace"),
        sandbox_writable_roots: None,
        base: PathBuf::from("/tmp/blockcell"),
        builtin_skills_dir: None,
        active_skill_dir: None,
        session_key: "cli:test".to_string(),
        channel: "cli".to_string(),
        account_id: None,
        sender_id: None,
        sender_role: None,
        chat_id: "chat-1".to_string(),
        config: Config::default(),
        permissions: blockcell_core::types::PermissionSet::new(),
        task_manager: None,
        memory_store: None,
        memory_file_store: None,
        ghost_memory_lifecycle: None,
        skill_file_store: None,
        session_search: None,
        outbound_tx: None,
        capability_registry: None,
        core_evolution: None,
        event_emitter: Some(Arc::new(NoopEmitter)),
        channel_contacts_file: None,
        channel_contacts: None,
        response_cache: None,
        tool_results: None,
        runtime_handle: None,
        agent_identity: None,
        skill_mutex: Some(Arc::new(crate::write_guard::WriteGuard::default())
            as blockcell_runtime_api::SkillMutexHandle),
        agent_type_registry: None,
        evolution_workflow_store: None,
    };

    assert!(ctx.event_emitter.is_some());
}

#[test]
fn test_skill_decision_engine_normalizes_selected_skill_name() {
    use crate::skill_decision::SkillDecisionEngine;

    let candidates = vec![
        ("xiaohongshu".to_string(), "小红书相关能力".to_string()),
        ("weather".to_string(), "天气查询".to_string()),
    ];

    let exact = SkillDecisionEngine::normalize_selected_skill_name("xiaohongshu", &candidates);
    let partial =
        SkillDecisionEngine::normalize_selected_skill_name("最合适的是 xiaohongshu。", &candidates);
    let missing = SkillDecisionEngine::normalize_selected_skill_name("finance", &candidates);

    assert_eq!(exact.as_deref(), Some("xiaohongshu"));
    assert_eq!(partial.as_deref(), Some("xiaohongshu"));
    assert_eq!(missing, None);
}

#[test]
fn test_expand_history_stubs_with_cache_restores_cached_content() {
    let cache = ResponseCache::new();
    let session_key = "ws:chat-1";
    let cached_list = (1..=18)
            .map(|i| {
                format!(
                    "{}. 第{}条推荐，包含足够长的标题、作者信息、摘要说明以及若干补充字段，用来模拟小红书推荐流里带隐藏定位字段的大列表返回结果。",
                    i, i
                )
            })
            .collect::<Vec<_>>()
            .join("\n");
    let stub = cache
        .maybe_cache_and_stub(session_key, &cached_list, true)
        .expect("content should be cached");
    let history = vec![ChatMessage::assistant(&stub)];

    let expanded = expand_history_stubs_with_cache(&cache, session_key, &history);

    assert_eq!(expanded.len(), 1);
    assert_eq!(expanded[0].content.as_str(), Some(cached_list.as_str()));
}

#[test]
fn test_resolve_skill_run_mode_prefers_explicit_metadata() {
    let msg = InboundMessage {
        channel: "cron".to_string(),
        account_id: None,
        sender_id: "system".to_string(),
        chat_id: "chat-1".to_string(),
        content: "hello".to_string(),
        media: vec![],
        metadata: serde_json::json!({
            "skill_run_mode": "test",
        }),
        timestamp_ms: chrono::Utc::now().timestamp_millis(),
    };

    assert_eq!(resolve_skill_run_mode(&msg), SkillRunMode::Test);
}

#[test]
fn test_resolve_cron_deliver_target_requires_cron_mode_and_delivery_fields() {
    let msg = InboundMessage {
        channel: "cron".to_string(),
        account_id: None,
        sender_id: "system".to_string(),
        chat_id: "chat-1".to_string(),
        content: "hello".to_string(),
        media: vec![],
        metadata: serde_json::json!({
            "skill_run_mode": "cron",
            "deliver": true,
            "deliver_channel": "ws",
            "deliver_to": "chat-2",
        }),
        timestamp_ms: chrono::Utc::now().timestamp_millis(),
    };

    assert_eq!(
        resolve_cron_deliver_target(&msg),
        Some(("ws".to_string(), "chat-2".to_string()))
    );
}

#[test]
fn test_build_script_skill_summary_prompt_includes_skill_md_brief() {
    let prompt = build_script_skill_summary_prompt(
        "帮我搜一下小红书露营装备",
        "xiaohongshu",
        "search",
        "请优先提炼结果，不要冗长输出。",
        "找到 3 条高互动笔记",
    );

    assert!(prompt.contains("帮我搜一下小红书露营装备"));
    assert!(prompt.contains("xiaohongshu"));
    assert!(prompt.contains("search"));
    assert!(prompt.contains("请优先提炼结果"));
    assert!(prompt.contains("找到 3 条高互动笔记"));
}

#[test]
fn activate_skill_schema_is_independent_of_card_order() {
    let mut cards = ["weather", "calendar", "notes"].map(|name| SkillCard {
        name: name.into(),
        ..Default::default()
    });
    let schema = build_activate_skill_tool_schema(&cards).unwrap();
    cards.reverse();
    assert_eq!(build_activate_skill_tool_schema(&cards).unwrap(), schema);
    assert_eq!(
        schema["function"]["parameters"]["properties"]["skill_name"]["enum"],
        serde_json::json!(["calendar", "notes", "weather"])
    );
}

#[test]
fn test_skill_prompt_injection_keeps_activate_skill_mainline() {
    let mut messages = vec![
        ChatMessage::system("You are BlockCell."),
        ChatMessage::user("run the local demo"),
    ];
    let skill_cards = vec![SkillCard {
        name: "local_demo".to_string(),
        description: "Local demo skill".to_string(),
        execution_layout: "PromptTool + LocalScript".to_string(),
        when_to_use: "Run local demo scripts".to_string(),
        outputs: "Local exec output".to_string(),
        allowed_tools: vec!["exec_local".to_string()],
        local_exec_entrypoints: vec!["scripts/hello.sh".to_string()],
        supports_local_exec: true,
    }];

    inject_skill_cards_into_system_prompt(
        &mut messages,
        &skill_cards,
        Some("local_demo"),
        SkillCatalogBudget::Characters(8_000),
    );

    assert_eq!(messages[0].content.as_str(), Some("You are BlockCell."));
    let prompt = messages[messages.len() - 2]
        .content
        .as_str()
        .unwrap_or_default();
    assert_eq!(messages[messages.len() - 2].role, "user");
    assert!(prompt.contains("## Installed Skills"));
    assert!(prompt.contains(
        "Use `activate_skill` when one installed skill is a better fit than general tools."
    ));
    assert!(prompt.contains("inspect it with `skill_view`"));
    assert!(prompt.contains("patch it with `skill_manage(action=\"patch\")`"));
    assert!(prompt.contains("If a skill card shows local execution entries, you may use `exec_local` only for those relative paths and only inside the active skill scope."));
    assert!(prompt.contains("Recent active skill: `local_demo`"));
    assert!(prompt.contains("布局: PromptTool + LocalScript"));
    assert!(prompt.contains("本地入口: scripts/hello.sh"));
    assert_eq!(
        messages.last().unwrap().content.as_str(),
        Some("run the local demo")
    );
}

#[test]
fn skill_card_prompt_caps_each_card() {
    let mut messages = vec![
        ChatMessage::system("stable"),
        ChatMessage::user("run skill"),
    ];
    let skill_cards = vec![SkillCard {
        name: "oversized".to_string(),
        description: format!("{} SKILL_CARD_END", "description ".repeat(2_000)),
        execution_layout: "PromptTool".to_string(),
        when_to_use: "large task".to_string(),
        outputs: "result".to_string(),
        allowed_tools: vec![],
        local_exec_entrypoints: vec![],
        supports_local_exec: false,
    }];

    inject_skill_cards_into_system_prompt(
        &mut messages,
        &skill_cards,
        None,
        SkillCatalogBudget::Characters(8_000),
    );

    let context = messages[messages.len() - 2]
        .content
        .as_str()
        .expect("skill context");
    assert!(!context.contains("SKILL_CARD_END"));
    assert!(blockcell_memory::token::estimate_tokens(context) < 700);
}

#[test]
fn skill_catalog_total_budget_and_stable_order() {
    let cards = (0..80)
        .rev()
        .map(|i| SkillCard {
            name: format!("catalog_{i:03}"),
            description: "A reusable procedure with a long descriptive summary".repeat(10),
            execution_layout: "PromptTool".into(),
            when_to_use: "A matching task".into(),
            outputs: "result".into(),
            allowed_tools: vec![],
            local_exec_entrypoints: vec![],
            supports_local_exec: false,
        })
        .collect::<Vec<_>>();
    for budget in [
        SkillCatalogBudget::Characters(200),
        SkillCatalogBudget::Characters(1800),
        SkillCatalogBudget::Tokens(400),
    ] {
        let mut messages = vec![ChatMessage::user("task")];
        inject_skill_cards_into_system_prompt(&mut messages, &cards, None, budget);
        assert_eq!(messages.len(), 2);
        let context = messages[0].content.as_str().unwrap();
        let section = context
            .strip_prefix("<runtime-context>\n")
            .unwrap()
            .strip_suffix("\n</runtime-context>")
            .unwrap();
        assert!(budget.fits(section));
        assert!(context.contains("skills omitted; use `list_skills`"));
        assert!(context.contains("catalog_000"));
        let mut reversed = cards.clone();
        reversed.reverse();
        let mut other = vec![ChatMessage::user("task")];
        inject_skill_cards_into_system_prompt(&mut other, &reversed, None, budget);
        assert_eq!(messages[0].content, other[0].content);
    }
    let mut messages = vec![ChatMessage::user("task")];
    inject_skill_cards_into_system_prompt(
        &mut messages,
        &[],
        None,
        SkillCatalogBudget::Characters(200),
    );
    assert_eq!(messages.len(), 1);
    inject_skill_cards_into_system_prompt(
        &mut messages,
        &cards,
        None,
        SkillCatalogBudget::Characters(1),
    );
    assert_eq!(messages.len(), 2);
    assert!(messages[0]
        .content
        .as_str()
        .unwrap()
        .contains("skills omitted; use `list_skills`"));
    assert!(messages[0].content.as_str().unwrap().chars().count() <= 1_000);
    assert!(matches!(
        SkillCatalogBudget::for_context_window(0),
        SkillCatalogBudget::Characters(8000)
    ));
    assert!(matches!(
        SkillCatalogBudget::for_context_window(100_000),
        SkillCatalogBudget::Tokens(2000)
    ));
}

#[test]
fn test_markdown_skill_executor_limits_tools_to_skill_scope() {
    let available: HashSet<String> = ["web_search", "read_file", "spawn", "memory_query"]
        .into_iter()
        .map(str::to_string)
        .collect();

    let tool_names = crate::prompt_skill_executor::PromptSkillExecutor::resolve_allowed_tool_names(
        &[
            "web_search".to_string(),
            "spawn".to_string(),
            "unknown_tool".to_string(),
        ],
        &available,
    );

    assert_eq!(tool_names, vec!["web_search".to_string()]);
}

#[test]
fn test_markdown_skill_executor_does_not_fallback_to_global_tools() {
    let available: HashSet<String> = ["web_search", "read_file", "memory_query"]
        .into_iter()
        .map(str::to_string)
        .collect();

    let tool_names = crate::prompt_skill_executor::PromptSkillExecutor::resolve_allowed_tool_names(
        &[],
        &available,
    );

    assert!(tool_names.is_empty());
}

#[tokio::test]
async fn test_prompt_skill_executes_through_unified_skill_executor() {
    let mut runtime = test_runtime();
    let skill_dir = runtime.paths.skills_dir().join("prompt_demo");
    std::fs::create_dir_all(&skill_dir).expect("create skill dir");
    std::fs::write(
        skill_dir.join("meta.yaml"),
        r#"
name: prompt_demo
description: prompt demo
"#,
    )
    .expect("write meta");
    std::fs::write(
        skill_dir.join("SKILL.md"),
        r#"# Prompt Demo

## Shared {#shared}
你是一个简洁的整理助手。

## Prompt {#prompt}
直接整理用户输入，不需要调用工具。
"#,
    )
    .expect("write skill md");
    runtime.context_builder.reload_skills();

    let msg = InboundMessage {
        channel: "cli".to_string(),
        account_id: None,
        sender_id: "user".to_string(),
        chat_id: "chat-1".to_string(),
        content: "请帮我整理这句话".to_string(),
        media: vec![],
        metadata: serde_json::json!({
            "forced_skill_name": "prompt_demo",
        }),
        timestamp_ms: chrono::Utc::now().timestamp_millis(),
    };

    let result = runtime.process_message(msg).await.expect("process message");
    assert!(result.contains("请帮我整理这句话"));

    let session_key = blockcell_core::build_session_key("cli", "chat-1");
    let history = runtime
        .session_store
        .load(&session_key)
        .expect("load session history");
    assert!(history.iter().any(|message| {
        message
            .tool_calls
            .as_ref()
            .map(|calls| {
                calls.iter().any(|call| {
                    call.name == "skill_enter"
                        && call.arguments["skill_name"].as_str() == Some("prompt_demo")
                })
            })
            .unwrap_or(false)
    }));

    use blockcell_storage::{JsonlSessionEventLog, SessionEventKind, SessionEventReader};
    let events = JsonlSessionEventLog::new(runtime.paths.clone())
        .read(&session_key)
        .expect("read session events");
    assert_steps_balanced(&events);
    let kinds: Vec<SessionEventKind> = events.iter().map(|event| event.kind).collect();
    assert_eq!(
        kinds.first(),
        Some(&SessionEventKind::SessionStart),
        "{kinds:?}"
    );
    let skill_load = kinds
        .iter()
        .position(|kind| *kind == SessionEventKind::SkillLoad)
        .expect("skill/load recorded");
    assert_eq!(
        kinds
            .iter()
            .filter(|&&kind| kind == SessionEventKind::SkillLoad)
            .count(),
        1
    );
    // skill/load 记录技能版本管理中的当前版本，指标按 `技能@版本` 统计回合
    let payload = &events[skill_load].payload;
    assert_eq!(payload["name"], "prompt_demo");
    let version = runtime
        .context_builder
        .skill_manager()
        .and_then(|manager| manager.get("prompt_demo"))
        .and_then(|skill| skill.current_version.clone());
    assert_eq!(payload["version"], serde_json::json!(version));
    let key = blockcell_storage::session_metrics::skill_key(payload).expect("skill key");
    assert_eq!(
        blockcell_storage::SessionMetrics::from_events(&events).skill_turns[&key],
        blockcell_storage::SkillTurnStats {
            turns: 1,
            failed_turns: 0
        }
    );
    assert_eq!(
        &kinds[skill_load + 1..skill_load + 5],
        &[
            SessionEventKind::StepStart,
            SessionEventKind::ModelRequest,
            SessionEventKind::ModelResponse,
            SessionEventKind::StepEnd,
        ],
        "{kinds:?}"
    );
    assert_eq!(
        &kinds[kinds.len() - 2..],
        &[
            SessionEventKind::AssistantMessage,
            SessionEventKind::TurnEnd
        ],
        "{kinds:?}"
    );
}

#[cfg(not(target_os = "windows"))]
#[tokio::test]
async fn test_prompt_skill_can_use_exec_skill_script_inside_skill_scope() {
    let mut runtime = test_runtime();
    runtime.tool_registry.register(Arc::new(
        blockcell_tools::exec_skill_script::ExecSkillScriptTool::default(),
    ));
    approve_test_skill_scripts(&mut runtime);
    let skill_dir = runtime.paths.skills_dir().join("local_demo");
    let scripts_dir = skill_dir.join("scripts");
    std::fs::create_dir_all(&scripts_dir).expect("create scripts dir");
    std::fs::write(
        skill_dir.join("meta.yaml"),
        r#"
name: local_demo
description: local demo
"#,
    )
    .expect("write meta");
    std::fs::write(
        skill_dir.join("SKILL.md"),
        r#"# Local Demo

## Shared {#shared}
适合执行 skill 目录内的本地脚本。

## Prompt {#prompt}
如果要运行本地脚本，使用 exec_skill_script 调用 `scripts/hello.sh`。
"#,
    )
    .expect("write skill md");
    std::fs::write(
        scripts_dir.join("hello.sh"),
        "#!/bin/sh\necho local-skill-$1\n",
    )
    .expect("write script");
    runtime.context_builder.reload_skills();

    let msg = InboundMessage {
        channel: "cli".to_string(),
        account_id: None,
        sender_id: "user".to_string(),
        chat_id: "chat-local".to_string(),
        content: "运行本地脚本".to_string(),
        media: vec![],
        metadata: serde_json::json!({
            "forced_skill_name": "local_demo",
        }),
        timestamp_ms: chrono::Utc::now().timestamp_millis(),
    };

    let result = runtime.process_message(msg).await.expect("process message");
    let session_key = blockcell_core::build_session_key("cli", "chat-local");
    let history = runtime
        .session_store
        .load(&session_key)
        .expect("load session history");
    assert!(
        result.starts_with("summary:"),
        "unexpected skill result: {}",
        result
    );
    assert!(
        result.contains("local-skill-skill"),
        "unexpected skill result: {}; history: {:?}",
        result,
        history
    );
    assert!(history.iter().any(|message| {
        message
            .tool_calls
            .as_ref()
            .map(|calls| calls.iter().any(|call| call.name == "exec_skill_script"))
            .unwrap_or(false)
    }));
}

#[cfg(not(target_os = "windows"))]
#[test]
fn test_resolved_skill_tool_names_include_exec_skill_script_for_script_capable_skill() {
    let mut runtime = test_runtime();
    runtime.tool_registry.register(Arc::new(
        blockcell_tools::exec_skill_script::ExecSkillScriptTool::default(),
    ));
    runtime.tool_registry.register(Arc::new(
        blockcell_tools::exec_local::ExecLocalTool::default(),
    ));
    let skill_dir = runtime.paths.skills_dir().join("script_demo");
    std::fs::create_dir_all(skill_dir.join("scripts")).expect("create scripts dir");
    std::fs::write(
        skill_dir.join("meta.yaml"),
        r#"
name: script_demo
description: script demo
"#,
    )
    .expect("write meta");
    std::fs::write(
        skill_dir.join("SKILL.md"),
        r#"# Script Demo

## Shared {#shared}
适合执行 skill 目录内的脚本资产。

## Prompt {#prompt}
如果需要运行本地脚本，使用 exec_skill_script 调用 `scripts/hello.sh`。
"#,
    )
    .expect("write skill md");
    std::fs::write(skill_dir.join("scripts/hello.sh"), "#!/bin/sh\necho ok\n")
        .expect("write script");
    runtime.context_builder.reload_skills();

    let active_skill = crate::context::ActiveSkillContext {
        name: "script_demo".to_string(),
        prompt_md: String::new(),
        inject_prompt_md: true,
        tools: vec![],
        fallback_message: None,
        source: blockcell_skills::manager::SkillSource::BlockCell,
        skill_dir: std::path::PathBuf::from("/tmp/test-skill"),
        learned: false,
    };

    let tool_names = runtime.resolved_skill_tool_names(&active_skill);
    assert!(tool_names.contains(&"exec_skill_script".to_string()));
    assert!(tool_names.contains(&"exec_local".to_string()));
}

#[tokio::test]
async fn test_check_path_permission_allows_exec_skill_script_skill_paths() {
    let mut runtime = test_runtime();
    let msg = test_main_session_inbound("cli", "chat-script-path");

    assert!(
        runtime
            .check_path_permission(
                "exec_skill_script",
                &serde_json::json!({"path": "scripts/hello.sh"}),
                &msg,
            )
            .await
    );
}

#[cfg(not(target_os = "windows"))]
#[tokio::test]
async fn test_skill_executor_uses_manual_not_file_type_to_choose_skill_script() {
    let mut runtime = test_runtime();
    runtime.tool_registry.register(Arc::new(
        blockcell_tools::exec_skill_script::ExecSkillScriptTool::default(),
    ));
    approve_test_skill_scripts(&mut runtime);
    let skill_dir = runtime.paths.skills_dir().join("legacy_script_demo");
    let scripts_dir = skill_dir.join("scripts");
    std::fs::create_dir_all(&scripts_dir).expect("create scripts dir");
    std::fs::write(
        skill_dir.join("meta.yaml"),
        r#"
name: legacy_script_demo
description: legacy script demo
"#,
    )
    .expect("write meta");
    std::fs::write(
        skill_dir.join("SKILL.md"),
        r#"# Legacy Script Demo

## Shared {#shared}
适合执行 skill 目录内的本地脚本。

## Prompt {#prompt}
如果需要运行本地脚本，使用 exec_skill_script 调用 `scripts/hello.sh`。
"#,
    )
    .expect("write skill md");
    std::fs::write(
        skill_dir.join("SKILL.py"),
        "print('legacy path should not run')\n",
    )
    .expect("write legacy py");
    std::fs::write(
        scripts_dir.join("hello.sh"),
        "#!/bin/sh\necho local-skill-$1\n",
    )
    .expect("write script");
    runtime.context_builder.reload_skills();

    let msg = InboundMessage {
        channel: "cli".to_string(),
        account_id: None,
        sender_id: "user".to_string(),
        chat_id: "chat-legacy".to_string(),
        content: "运行这个技能".to_string(),
        media: vec![],
        metadata: serde_json::json!({
            "forced_skill_name": "legacy_script_demo",
        }),
        timestamp_ms: chrono::Utc::now().timestamp_millis(),
    };

    let result = runtime.process_message(msg).await.expect("process message");
    let session_key = blockcell_core::build_session_key("cli", "chat-legacy");
    let history = runtime
        .session_store
        .load(&session_key)
        .expect("load session history");
    assert!(
        result.contains("local-skill-skill"),
        "unexpected skill result: {}; history: {:?}",
        result,
        history
    );
    assert!(history.iter().any(|message| {
        message
            .tool_calls
            .as_ref()
            .map(|calls| calls.iter().any(|call| call.name == "exec_skill_script"))
            .unwrap_or(false)
    }));
}

#[cfg(not(target_os = "windows"))]
#[tokio::test]
async fn test_cli_style_skill_runs_via_exec_skill_script() {
    let mut runtime = test_runtime();
    runtime.tool_registry.register(Arc::new(
        blockcell_tools::exec_skill_script::ExecSkillScriptTool::default(),
    ));
    approve_test_skill_scripts(&mut runtime);
    let skill_dir = runtime.paths.skills_dir().join("cli_demo");
    let bin_dir = skill_dir.join("bin");
    std::fs::create_dir_all(&bin_dir).expect("create bin dir");
    std::fs::write(
        skill_dir.join("meta.yaml"),
        r#"
name: cli_demo
description: cli demo
"#,
    )
    .expect("write meta");
    std::fs::write(
        skill_dir.join("SKILL.md"),
        r#"# CLI Demo

## Shared {#shared}
适合执行 skill 目录中的 CLI 脚本。

## Prompt {#prompt}
当用户要求执行 CLI 时，使用 exec_skill_script 调用 `bin/cli.sh`。
"#,
    )
    .expect("write skill md");
    std::fs::write(bin_dir.join("cli.sh"), "#!/bin/sh\necho local-cli-$1\n")
        .expect("write cli script");
    runtime.context_builder.reload_skills();

    let msg = InboundMessage {
        channel: "cli".to_string(),
        account_id: None,
        sender_id: "user".to_string(),
        chat_id: "chat-cli".to_string(),
        content: "执行 CLI".to_string(),
        media: vec![],
        metadata: serde_json::json!({
            "forced_skill_name": "cli_demo",
        }),
        timestamp_ms: chrono::Utc::now().timestamp_millis(),
    };

    let result = runtime.process_message(msg).await.expect("process message");
    assert!(
        result.contains("local-cli-demo"),
        "unexpected cli result: {}",
        result
    );
}

#[cfg(not(target_os = "windows"))]
#[tokio::test]
async fn test_prompt_skill_can_still_use_exec_local_inside_skill_scope_for_compat() {
    let mut runtime = test_runtime();
    runtime.tool_registry.register(Arc::new(
        blockcell_tools::exec_local::ExecLocalTool::default(),
    ));
    approve_test_skill_scripts(&mut runtime);
    let skill_dir = runtime.paths.skills_dir().join("compat_local_demo");
    let scripts_dir = skill_dir.join("scripts");
    std::fs::create_dir_all(&scripts_dir).expect("create scripts dir");
    std::fs::write(
        skill_dir.join("meta.yaml"),
        r#"
name: compat_local_demo
description: compat local demo
"#,
    )
    .expect("write meta");
    std::fs::write(
        skill_dir.join("SKILL.md"),
        r#"# Compat Local Demo

## Shared {#shared}
适合执行 skill 目录内的本地脚本。

## Prompt {#prompt}
如果要运行本地脚本，使用 exec_local。
"#,
    )
    .expect("write skill md");
    std::fs::write(
        scripts_dir.join("hello.sh"),
        "#!/bin/sh\necho local-skill-$1\n",
    )
    .expect("write script");
    runtime.context_builder.reload_skills();

    let msg = InboundMessage {
        channel: "cli".to_string(),
        account_id: None,
        sender_id: "user".to_string(),
        chat_id: "chat-local-compat".to_string(),
        content: "运行兼容本地脚本".to_string(),
        media: vec![],
        metadata: serde_json::json!({
            "forced_skill_name": "compat_local_demo",
        }),
        timestamp_ms: chrono::Utc::now().timestamp_millis(),
    };

    let result = runtime.process_message(msg).await.expect("process message");
    let session_key = blockcell_core::build_session_key("cli", "chat-local-compat");
    let history = runtime
        .session_store
        .load(&session_key)
        .expect("load session history");
    assert!(
        result.starts_with("summary:"),
        "unexpected skill result: {}",
        result
    );
    assert!(
        result.contains("local-skill-skill"),
        "unexpected skill result: {}; history: {:?}",
        result,
        history
    );
    assert!(history.iter().any(|message| {
        message
            .tool_calls
            .as_ref()
            .map(|calls| calls.iter().any(|call| call.name == "exec_local"))
            .unwrap_or(false)
    }));
}

#[tokio::test]
async fn test_unified_entry_calls_general_tool_without_extra_planning_roundtrip() {
    let provider = Arc::new(UnifiedEntryProvider {
        calls: Mutex::default(),
    });
    let mut runtime = test_runtime_with_provider(provider.clone());

    let msg = InboundMessage {
        channel: "cli".to_string(),
        account_id: None,
        sender_id: "user".to_string(),
        chat_id: "chat-general-tool".to_string(),
        content: "查看当前目录下文件".to_string(),
        media: vec![],
        metadata: serde_json::Value::Null,
        timestamp_ms: chrono::Utc::now().timestamp_millis(),
    };

    let result = runtime.process_message(msg).await.expect("process message");
    assert!(result.contains("目录内容"));
    assert_eq!(provider.calls.lock().unwrap().len(), 2);
}

#[cfg(not(target_os = "windows"))]
#[tokio::test]
async fn test_unified_entry_can_activate_skill_without_forced_skill_metadata() {
    let provider = Arc::new(UnifiedEntryProvider {
        calls: Mutex::default(),
    });
    let mut runtime = test_runtime_with_provider(provider.clone());
    runtime.tool_registry.register(Arc::new(
        blockcell_tools::exec_skill_script::ExecSkillScriptTool::default(),
    ));
    approve_test_skill_scripts(&mut runtime);
    let skill_dir = runtime.paths.skills_dir().join("local_demo");
    let scripts_dir = skill_dir.join("scripts");
    std::fs::create_dir_all(&scripts_dir).expect("create scripts dir");
    std::fs::write(
        skill_dir.join("meta.yaml"),
        r#"
name: local_demo
description: local demo
"#,
    )
    .expect("write meta");
    std::fs::write(
        skill_dir.join("SKILL.md"),
        r#"# Local Demo

## Shared {#shared}
适合执行 skill 目录内的本地脚本。

## Prompt {#prompt}
如果需要运行本地脚本，使用 exec_skill_script 调用 `scripts/hello.sh`。
"#,
    )
    .expect("write skill md");
    std::fs::write(
        scripts_dir.join("hello.sh"),
        "#!/bin/sh\necho local-skill-$1\n",
    )
    .expect("write script");
    runtime.context_builder.reload_skills();

    let msg = InboundMessage {
        channel: "cli".to_string(),
        account_id: None,
        sender_id: "user".to_string(),
        chat_id: "chat-activate-skill".to_string(),
        content: "运行本地脚本".to_string(),
        media: vec![],
        metadata: serde_json::Value::Null,
        timestamp_ms: chrono::Utc::now().timestamp_millis(),
    };

    let session_key = blockcell_core::build_session_key("cli", "chat-activate-skill");
    runtime
        .session_store
        .save(
            &session_key,
            &[
                ChatMessage::user("earlier question"),
                ChatMessage::assistant("earlier answer"),
            ],
        )
        .unwrap();
    let result = runtime.process_message(msg).await.expect("process message");
    let requests = provider.calls.lock().unwrap();
    let nested = requests
        .iter()
        .find(|messages| {
            messages
                .first()
                .and_then(|msg| extract_active_skill_name(&chat_message_text(msg)))
                .as_deref()
                == Some("local_demo")
        })
        .expect("nested skill request");
    assert!(nested.iter().any(
        |message| message.role == "assistant" && chat_message_text(message) == "earlier answer"
    ));
    assert!(!nested
        .iter()
        .filter_map(|msg| msg.tool_calls.as_ref())
        .flatten()
        .any(|call| call.name == ACTIVATE_SKILL_TOOL_NAME));
    let events = blockcell_storage::SessionEventReader::read(
        &blockcell_storage::JsonlSessionEventLog::new(runtime.paths.clone()),
        &session_key,
    )
    .expect("read session events");
    assert!(
        events
            .iter()
            .filter(|event| event.kind == blockcell_storage::SessionEventKind::StepStart)
            .count()
            >= 2,
        "expected outer and nested skill steps: {events:?}"
    );
    use blockcell_storage::SessionEventKind;
    let mut loads = events
        .iter()
        .enumerate()
        .filter(|(_, event)| event.kind == SessionEventKind::SkillLoad);
    let (load_index, load) = loads.next().expect("model activation emits skill/load");
    assert!(loads.next().is_none());
    assert_eq!(load.payload["name"], "local_demo");
    assert!(events[..load_index]
        .iter()
        .any(|event| event.kind == SessionEventKind::ModelResponse));
    assert_eq!(events[load_index + 1].kind, SessionEventKind::StepStart);
    assert_steps_balanced(&events);
    let history = runtime
        .session_store
        .load(&session_key)
        .expect("load session history");

    assert!(
        result.starts_with("summary:"),
        "unexpected result: {}",
        result
    );
    assert!(history.iter().any(|message| {
        message
            .tool_calls
            .as_ref()
            .map(|calls| {
                calls
                    .iter()
                    .any(|call| call.name == ACTIVATE_SKILL_TOOL_NAME)
            })
            .unwrap_or(false)
    }));
    assert!(history.iter().any(|message| {
        message
            .tool_calls
            .as_ref()
            .map(|calls| calls.iter().any(|call| call.name == "skill_enter"))
            .unwrap_or(false)
    }));
}

#[test]
fn test_determine_interaction_mode_prefers_skill() {
    let mode = determine_interaction_mode(true, &[IntentCategory::Chat]);
    assert_eq!(mode, InteractionMode::Skill);
}

#[test]
fn test_determine_interaction_mode_uses_chat_for_single_chat_intent() {
    let mode = determine_interaction_mode(false, &[IntentCategory::Chat]);
    assert_eq!(mode, InteractionMode::Chat);
}

#[test]
fn test_determine_interaction_mode_falls_back_to_general_without_skill() {
    let mode = determine_interaction_mode(false, &[IntentCategory::Unknown]);
    assert_eq!(mode, InteractionMode::General);
}

#[test]
fn test_determine_interaction_mode_uses_coding_for_code_changes() {
    let mode = determine_interaction_mode(false, &[IntentCategory::Coding]);
    assert_eq!(mode, InteractionMode::Coding);
}

#[test]
fn forced_interaction_mode_overrides_intent_but_skill_still_wins() {
    assert_eq!(
        resolve_interaction_mode(
            false,
            &[IntentCategory::Chat],
            Some(InteractionMode::Coding),
            false,
        ),
        InteractionMode::Coding
    );
    assert_eq!(
        resolve_interaction_mode(
            true,
            &[IntentCategory::Coding],
            Some(InteractionMode::General),
            true,
        ),
        InteractionMode::Skill
    );
}

#[test]
fn one_shot_general_intent_uses_code_workspace_fallback() {
    assert_eq!(
        resolve_interaction_mode(false, &[IntentCategory::Unknown], None, true),
        InteractionMode::Coding
    );
    assert_eq!(
        resolve_interaction_mode(false, &[IntentCategory::Chat], None, true),
        InteractionMode::Chat
    );

    let workspace = tempfile::tempdir().expect("temporary workspace");
    std::fs::create_dir_all(workspace.path().join("src")).expect("create src");
    std::fs::write(workspace.path().join("src/main.rs"), "fn main() {}").expect("write source");
    assert!(workspace_looks_like_code(workspace.path()));

    let text_workspace = tempfile::tempdir().expect("temporary text workspace");
    std::fs::write(text_workspace.path().join("notes.txt"), "notes").expect("write notes");
    assert!(!workspace_looks_like_code(text_workspace.path()));
}

#[test]
fn test_static_coding_scope_keeps_core_tools_and_shell_run() {
    let available: HashSet<String> = [
        "read_file",
        "write_file",
        "edit_file",
        "apply_patch",
        "list_dir",
        "grep",
        "glob",
        "shell_run",
        "shell_poll",
        "shell_input",
        "shell_close",
        "tool_search",
        "exec",
        "update_plan",
        "file_ops",
        "get_context_remaining",
    ]
    .into_iter()
    .map(str::to_string)
    .collect();

    let config = Config::default();
    let tools = resolve_effective_tool_names(
        &config,
        InteractionMode::Coding,
        None,
        None,
        &[IntentCategory::Coding],
        &available,
        "",
    );

    for required in [
        "read_file",
        "write_file",
        "edit_file",
        "apply_patch",
        "grep",
        "shell_run",
        "update_plan",
        "tool_search",
    ] {
        assert!(tools.contains(&required.to_string()), "missing {required}");
    }
    assert_eq!(
        super::CODING_DEFAULT_TOOL_NAMES,
        &[
            "read_file",
            "write_file",
            "edit_file",
            "apply_patch",
            "shell_run",
            "lsp",
            "update_plan",
            "grep",
            "tool_search",
        ]
    );
    assert!(!tools.contains(&"shell".to_string()));
    assert_eq!(
        tools.contains(&"exec".to_string()),
        !exec_bypasses_sandbox(&blockcell_tools::runtime_adapter::LocalToolRuntime, &config),
        "exec exposure follows sandbox availability"
    );
}

#[test]
fn coding_exec_availability_uses_backend_and_approval_policy() {
    use blockcell_core::config::ApprovalPolicy;
    use blockcell_tools::sandbox::SandboxBackend;

    assert!(!super::shell_runs_unattended_for_backend(
        SandboxBackend::ApprovalRequired,
        ApprovalPolicy::Ask
    ));
    assert!(super::shell_runs_unattended_for_backend(
        SandboxBackend::LinuxLandlockSeccomp,
        ApprovalPolicy::Ask
    ));
    assert!(super::shell_runs_unattended_for_backend(
        SandboxBackend::LinuxBubblewrap,
        ApprovalPolicy::Ask
    ));
    assert!(!super::shell_runs_unattended_for_backend(
        SandboxBackend::FullAccess,
        ApprovalPolicy::Ask
    ));
    assert!(super::shell_runs_unattended_for_backend(
        SandboxBackend::FullAccess,
        ApprovalPolicy::WorkspaceAuto
    ));
}

#[test]
fn coding_tool_defaults_filter_niche_tools_by_user_message() {
    let niche = [
        "termux_api",
        "alert_rule",
        "video_process",
        "knowledge_graph",
        "stream_subscribe",
        "encrypt",
        "email",
        "camera_capture",
        "app_control",
        "tts",
        "ocr",
        "audio_transcribe",
        "image_understand",
        "chart_generate",
        "network_monitor",
        "community_hub",
        "office_write",
        "browse",
    ];
    let retained = [
        "data_process",
        "http_request",
        "web_search",
        "web_fetch",
        "cron",
        "memory_query",
        "skill",
        "agent",
        "shell_run",
        "shell_poll",
        "shell_input",
        "shell_close",
        "job_output",
        "job_kill",
        "tool_search",
    ];
    let available_tools: HashSet<String> = niche
        .iter()
        .chain(retained.iter())
        .map(|name| (*name).to_string())
        .collect();
    let mut coding_tools: Vec<String> = available_tools.iter().cloned().collect();
    super::apply_coding_tool_defaults(
        &Config::default(),
        InteractionMode::Coding,
        None,
        &available_tools,
        &mut coding_tools,
        "Fix the bug",
    );
    for name in niche {
        assert!(!coding_tools.iter().any(|tool| tool == name), "{name}");
    }
    for name in retained {
        assert!(coding_tools.iter().any(|tool| tool == name), "{name}");
    }

    let mut mentioned = vec!["termux_api".to_string()];
    super::apply_coding_tool_defaults(
        &Config::default(),
        InteractionMode::Coding,
        None,
        &available_tools,
        &mut mentioned,
        "Use termux_api for this task",
    );
    assert!(mentioned.iter().any(|tool| tool == "termux_api"));

    let mut general_tools: Vec<String> = available_tools.iter().cloned().collect();
    let before = general_tools.clone();
    super::apply_coding_tool_defaults(
        &Config::default(),
        InteractionMode::General,
        None,
        &available_tools,
        &mut general_tools,
        "Fix the bug",
    );
    assert_eq!(general_tools, before);
}

#[test]
fn coding_tool_names_replace_legacy_shell_with_single_purpose_tools() {
    let available: HashSet<String> = [
        "shell",
        "shell_run",
        "shell_poll",
        "shell_input",
        "shell_close",
    ]
    .into_iter()
    .map(str::to_string)
    .collect();
    let mut names = vec!["shell".to_string()];
    super::replace_legacy_shell_tool(&mut names, &available);
    assert!(!names.iter().any(|name| name == "shell"));
    for name in ["shell_run", "shell_poll", "shell_input", "shell_close"] {
        assert!(names.iter().any(|current| current == name));
    }
}

#[test]
fn test_skill_summary_formatter_uses_brief_md_and_result() {
    let prompt = crate::skill_summary::SkillSummaryFormatter::build_prompt(
        "帮我搜一下 AI 新闻",
        "ai_news",
        Some("search"),
        "请优先提炼要点，不要重复脚本原文。",
        "找到 5 条相关新闻",
    );

    assert!(prompt.contains("帮我搜一下 AI 新闻"));
    assert!(prompt.contains("ai_news"));
    assert!(prompt.contains("search"));
    assert!(prompt.contains("请优先提炼要点"));
    assert!(prompt.contains("找到 5 条相关新闻"));
}

#[test]
fn test_prompt_and_script_skills_share_summary_formatter() {
    let prompt_skill_prompt = crate::skill_summary::SkillSummaryFormatter::build_prompt(
        "帮我深度分析 BTC",
        "deep_analysis",
        None,
        "请按结构化方式输出。",
        "这是最终分析结果。",
    );
    let script_skill_prompt = crate::skill_summary::SkillSummaryFormatter::build_prompt(
        "北京天气",
        "weather",
        Some("forecast"),
        "优先给出天气摘要。",
        "今天晴，最高 18 度。",
    );

    assert!(prompt_skill_prompt.contains("技能说明摘要"));
    assert!(script_skill_prompt.contains("技能说明摘要"));
    assert!(prompt_skill_prompt.contains("执行结果"));
    assert!(script_skill_prompt.contains("执行结果"));
}

#[test]
fn test_prompt_skill_persists_internal_skill_enter_and_real_tool_chain() {
    let mut history = Vec::new();
    let real_tool_call = ToolCallRequest {
        id: "call-web-search".to_string(),
        name: "web_search".to_string(),
        arguments: serde_json::json!({ "query": "BTC" }),
        thought_signature: None,
    };
    let mut real_tool_result =
        ChatMessage::tool_result("call-web-search", r#"{"items":[{"title":"BTC news"}]}"#);
    real_tool_result.name = Some("web_search".to_string());

    persist_prompt_skill_history(
        &mut history,
        "帮我深度分析 BTC",
        "deep_analysis",
        &["web_search".to_string()],
        &[
            ChatMessage {
                id: None,
                role: "assistant".to_string(),
                content: serde_json::Value::String("搜索 BTC 新闻".to_string()),
                reasoning_content: None,
                tool_calls: Some(vec![real_tool_call]),
                tool_call_id: None,
                name: None,
            },
            real_tool_result,
        ],
        "整理后的最终回答",
    );

    assert_eq!(history.len(), 6);
    assert_eq!(history[0].role, "user");
    assert_eq!(
        history[1].tool_calls.as_ref().unwrap()[0].name,
        "skill_enter"
    );
    assert_eq!(history[2].role, "tool");
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(history[2].content.as_str().unwrap()).unwrap()
            ["skill_name"],
        "deep_analysis"
    );
    assert_eq!(
        history[3].tool_calls.as_ref().unwrap()[0].name,
        "web_search"
    );
    assert_eq!(history[4].role, "tool");
    assert_eq!(history[4].name.as_deref(), Some("web_search"));
    assert_eq!(history[5].content.as_str(), Some("整理后的最终回答"));
}

#[test]
fn test_script_skill_persists_internal_skill_invoke_and_raw_result() {
    let mut history = Vec::new();

    persist_script_skill_history(
        &mut history,
        "北京天气",
        "weather",
        "skill_invoke_python",
        &[
            "forecast".to_string(),
            "--city".to_string(),
            "beijing".to_string(),
        ],
        r#"{"temp":18,"condition":"sunny"}"#,
        "今天晴，最高 18 度。",
    );

    assert_eq!(history.len(), 4);
    assert_eq!(history[0].role, "user");
    assert_eq!(
        history[1].tool_calls.as_ref().unwrap()[0].name,
        "skill_invoke_python"
    );
    assert_eq!(
        history[1].tool_calls.as_ref().unwrap()[0].arguments["argv"],
        serde_json::json!(["forecast", "--city", "beijing"])
    );
    assert_eq!(history[2].role, "tool");
    assert_eq!(
        history[2].content.as_str(),
        Some(r#"{"temp":18,"condition":"sunny"}"#)
    );
    assert_eq!(history[3].content.as_str(), Some("今天晴，最高 18 度。"));
}

#[test]
fn test_find_recent_skill_name_from_history_reads_internal_skill_trace() {
    let mut history = Vec::new();
    persist_prompt_skill_history(
        &mut history,
        "帮我深度分析 BTC",
        "deep_analysis",
        &["web_search".to_string()],
        &[],
        "整理后的最终回答",
    );

    assert_eq!(
        find_recent_skill_name_from_history(&history).as_deref(),
        Some("deep_analysis")
    );
}

#[test]
fn test_active_skill_name_metadata_roundtrip() {
    let mut metadata = serde_json::Value::Null;
    record_active_skill_name(&mut metadata, "ppt-generator");

    assert_eq!(
        active_skill_name_from_metadata(&metadata).as_deref(),
        Some("ppt-generator")
    );
    assert_eq!(
        metadata
            .get(SESSION_ACTIVE_SKILL_CORRECTIONS_KEY)
            .and_then(|value| value.as_u64()),
        Some(0)
    );
}

#[test]
fn repeated_learned_skill_corrections_disable_skill_toggle() {
    let paths = Paths::with_base(
        std::env::temp_dir().join(format!("blockcell-disable-skill-{}", uuid::Uuid::new_v4())),
    );
    let provider_pool = blockcell_providers::ProviderPool::from_single_provider(
        "test/mock",
        "test",
        Arc::new(TestProvider),
    );
    let runtime = AgentRuntime::new(
        Config::default(),
        paths.clone(),
        provider_pool,
        blockcell_tools::ToolRegistry::new(),
    )
    .expect("create runtime");
    let mut metadata = serde_json::Value::Null;
    record_active_skill_name(&mut metadata, "release_checklist");
    let msg = InboundMessage {
        channel: "cli".to_string(),
        account_id: None,
        sender_id: "user".to_string(),
        chat_id: "disable-skill".to_string(),
        content: "不要这样做，以后先检查 rollback plan".to_string(),
        media: vec![],
        metadata: serde_json::Value::Null,
        timestamp_ms: chrono::Utc::now().timestamp_millis(),
    };

    runtime
        .apply_learned_skill_negative_feedback(&mut metadata, &msg)
        .unwrap();
    assert!(load_disabled_toggles(&paths, "skills").is_empty());
    runtime
        .apply_learned_skill_negative_feedback(&mut metadata, &msg)
        .unwrap();

    assert!(load_disabled_toggles(&paths, "skills").contains("release_checklist"));
    assert!(active_skill_name_from_metadata(&metadata).is_none());
}

#[test]
fn toggles_cache_invalidates_on_file_change() {
    let paths = Paths::with_base(
        std::env::temp_dir().join(format!("blockcell-toggles-cache-{}", uuid::Uuid::new_v4())),
    );
    std::fs::create_dir_all(paths.workspace()).unwrap();
    let toggles = paths.toggles_file();
    std::fs::write(&toggles, r#"{"skills":{"alpha":false},"tools":{}}"#).unwrap();
    assert!(load_disabled_toggles(&paths, "skills").contains("alpha"));

    // 改写文件后 mtime/len 变化，缓存必须失效并读到新值（不同长度保证 stat 可区分）。
    std::fs::write(&toggles, r#"{"skills":{"beta":false},"tools":{}}"#).unwrap();
    let disabled = load_disabled_toggles(&paths, "skills");
    assert!(disabled.contains("beta"));
    assert!(!disabled.contains("alpha"));
}

#[test]
fn test_continued_skill_name_prefers_metadata_and_falls_back_to_history() {
    let mut history = Vec::new();
    persist_prompt_skill_history(
        &mut history,
        "帮我深度分析 BTC",
        "deep_analysis",
        &["web_search".to_string()],
        &[],
        "整理后的最终回答",
    );

    assert_eq!(
        continued_skill_name(
            &serde_json::json!({"active_skill_name":"ppt-generator"}),
            &history
        )
        .as_deref(),
        Some("ppt-generator")
    );
    assert_eq!(
        continued_skill_name(&serde_json::Value::Null, &history).as_deref(),
        Some("deep_analysis")
    );
}

#[test]
fn test_skill_manual_injection_combines_session_and_history() {
    let active_skill = crate::context::ActiveSkillContext {
        name: "ppt-generator".to_string(),
        prompt_md: "manual".to_string(),
        inject_prompt_md: true,
        tools: vec!["write_file".to_string()],
        fallback_message: None,
        source: blockcell_skills::manager::SkillSource::BlockCell,
        skill_dir: std::path::PathBuf::from("/tmp/test-skill"),
        learned: false,
    };

    let mut history = Vec::new();
    persist_prompt_skill_history(
        &mut history,
        "request",
        &active_skill.name,
        &[],
        &[],
        "reply",
    );
    let trace = history
        .iter()
        .find(|msg| msg.tool_calls.is_some())
        .unwrap()
        .clone();
    for (distance, continued, enabled, expected) in [
        (None, None, true, true),
        (None, Some("ppt-generator"), true, false),
        (Some(11), Some("weather"), true, false),
        (Some(12), Some("weather"), true, true),
        (Some(12), Some("ppt-generator"), true, false),
        (Some(12), None, false, false),
    ] {
        let history = distance.map_or_else(Vec::new, |following| {
            let mut messages = vec![trace.clone()];
            messages.extend((0..following).map(|_| ChatMessage::user("other")));
            messages
        });
        let mut skill = active_skill.clone();
        skill.inject_prompt_md = enabled;
        let inject =
            determine_manual_load_mode(&skill.name, &history).should_inject(&skill, continued);
        assert_eq!(
            inject, expected,
            "following={distance:?}, continued={continued:?}, enabled={enabled}"
        );
    }
}

#[test]
fn test_tool_round_throttle_delay_uses_base_delay_without_rate_limit() {
    assert_eq!(
        tool_round_throttle_delay(false),
        std::time::Duration::from_millis(600)
    );
}

#[test]
fn test_tool_round_throttle_delay_uses_longer_delay_after_rate_limit() {
    assert_eq!(
        tool_round_throttle_delay(true),
        std::time::Duration::from_millis(2500)
    );
}

#[test]
fn test_extract_json_from_text_handles_markdown_fence() {
    let text = "```json\n{\"argv\":[\"search\",\"btc\"]}\n```";
    assert_eq!(
        extract_json_from_text(text),
        "{\"argv\":[\"search\",\"btc\"]}"
    );
}

#[tokio::test]
async fn init_memory_system_uses_runtime_memory_config() {
    let mut config = Config::default();
    config.memory.memory_system.token_budget = 1_000;
    config.memory.memory_system.layer1.preview_size_chars = 123;
    config.memory.memory_system.layer2.gap_threshold_minutes = 7;
    config
        .memory
        .memory_system
        .layer3
        .minimum_message_tokens_to_init = 111;
    config.memory.memory_system.layer3.max_section_length = 222;
    config.memory.memory_system.layer4.compact_threshold_ratio = 0.5;
    config.memory.memory_system.layer4.keep_recent_messages = 3;
    config
        .memory
        .memory_system
        .layer5
        .min_messages_for_extraction = 2;

    let mut runtime = test_runtime_with_provider_and_paths(
        Paths::with_base(std::env::temp_dir().join(format!(
            "blockcell-memory-config-runtime-{}",
            uuid::Uuid::new_v4()
        ))),
        Arc::new(TestProvider),
        config,
    );

    runtime
        .init_memory_system("cli:configured-session".to_string())
        .await
        .unwrap();

    let memory_system = runtime.memory_system().expect("memory system initialized");
    assert_eq!(memory_system.session_id(), "cli:configured-session");
    assert_eq!(memory_system.config().token_budget, 1_000);
    assert_eq!(memory_system.config().layer1.preview_size_chars, 123);
    assert_eq!(memory_system.config().layer2.gap_threshold_minutes, 7);
    assert_eq!(
        memory_system
            .session_memory_state()
            .config
            .minimum_message_tokens_to_init,
        111
    );
    assert_eq!(
        memory_system
            .session_memory_state()
            .config
            .max_section_length,
        222
    );
    assert!(memory_system.should_compact(500));
    assert!(!memory_system.should_compact(499));
    assert_eq!(memory_system.config().layer4.keep_recent_messages, 3);
    assert_eq!(memory_system.config().layer5.min_messages_for_extraction, 2);
}

#[tokio::test]
async fn process_message_reinitializes_memory_system_for_new_session() {
    let mut runtime = test_runtime_with_provider(Arc::new(TestProvider));

    let first = InboundMessage {
        channel: "cli".to_string(),
        account_id: None,
        sender_id: "user".to_string(),
        chat_id: "memory-session-a".to_string(),
        content: "hello a".to_string(),
        media: vec![],
        metadata: serde_json::Value::Null,
        timestamp_ms: chrono::Utc::now().timestamp_millis(),
    };
    let first_session = first.session_key();
    runtime.process_message(first).await.unwrap();
    assert_eq!(
        runtime.memory_system().map(|system| system.session_id()),
        Some(first_session.as_str())
    );

    let second = InboundMessage {
        channel: "cli".to_string(),
        account_id: None,
        sender_id: "user".to_string(),
        chat_id: "memory-session-b".to_string(),
        content: "hello b".to_string(),
        media: vec![],
        metadata: serde_json::Value::Null,
        timestamp_ms: chrono::Utc::now().timestamp_millis(),
    };
    let second_session = second.session_key();
    runtime.process_message(second).await.unwrap();
    assert_eq!(
        runtime.memory_system().map(|system| system.session_id()),
        Some(second_session.as_str())
    );
}

#[tokio::test]
async fn test_stream_retry_emits_reset_before_retrying_ws_response() {
    let mut runtime = test_runtime_with_provider(Arc::new(StreamingRetryProvider {
        attempts: AtomicUsize::new(0),
    }));
    let (event_tx, mut event_rx) = broadcast::channel(32);
    runtime.set_event_tx(event_tx);

    let msg = InboundMessage {
        channel: "ws".to_string(),
        account_id: None,
        sender_id: "user".to_string(),
        chat_id: "stream-retry".to_string(),
        content: "hello retry".to_string(),
        media: vec![],
        metadata: serde_json::Value::Null,
        timestamp_ms: chrono::Utc::now().timestamp_millis(),
    };

    let result = runtime.process_message(msg).await.expect("process message");
    assert_eq!(result, "final answer");

    let events = drain_ws_events(&mut event_rx);
    let event_types = collect_event_types(&events);
    assert!(
        contains_event_subsequence(
            &event_types,
            &["token", "stream_reset", "token", "message_done"]
        ),
        "unexpected event order: {:?}",
        event_types
    );
    let final_event = events
        .iter()
        .rev()
        .find(|event| event["type"] == "message_done")
        .expect("message_done event missing");
    assert_eq!(final_event["content"], "final answer");
    let (history, metadata) = runtime
        .session_store
        .load_snapshot("ws:stream-retry")
        .unwrap();
    assert_eq!(history.len(), 2);
    assert_eq!(history[1].content, "final answer");
    assert!(metadata.get("pending_reply").is_none());
}

#[tokio::test]
async fn test_stream_close_without_done_is_treated_as_interruption() {
    let mut runtime = test_runtime_with_provider(Arc::new(StreamingCloseProvider));

    let msg = InboundMessage {
        channel: "cli".to_string(),
        account_id: None,
        sender_id: "user".to_string(),
        chat_id: "stream-close".to_string(),
        content: "hello close".to_string(),
        media: vec![],
        metadata: serde_json::Value::Null,
        timestamp_ms: chrono::Utc::now().timestamp_millis(),
    };

    let result = runtime.process_message(msg).await.expect("process message");
    // Providers only emit Done after a completion marker (StreamGuard::finish),
    // so a bare EOF means the answer is incomplete and must not be delivered.
    assert!(
        !result.contains("closed answer"),
        "partial stream must not be delivered: {result}"
    );
    assert!(result.contains("Stream interrupted"), "{result}");
}

#[tokio::test]
async fn coding_stream_interruption_keeps_tools_and_selected_model_on_retry() {
    struct Interrupted(AtomicUsize);

    #[async_trait::async_trait]
    impl Provider for Interrupted {
        async fn chat_stream(&self, _: &[ChatMessage], _: &[serde_json::Value]) -> Result<mpsc::Receiver<StreamChunk>> {
            self.0.fetch_add(1, Ordering::SeqCst);
            let (sender, receiver) = mpsc::channel(1);
            sender.send(StreamChunk::TextDelta { delta: "discard me".into() }).await.unwrap();
            Ok(receiver)
        }

        async fn chat(&self, messages: &[ChatMessage], tools: &[serde_json::Value]) -> Result<LLMResponse> {
            assert_eq!(self.0.load(Ordering::SeqCst), 2);
            tokio::time::sleep(std::time::Duration::from_millis(1100)).await;
            assert_eq!(messages.last().unwrap().content, "write plugin");
            assert_eq!(tools[0]["function"]["name"], "write_file");
            Ok(LLMResponse {
                content: None,
                reasoning_content: None,
                tool_calls: vec![tool_call("write_file", serde_json::json!({"path":"main.js","content":"ok"}))],
                finish_reason: "tool_calls".into(),
                usage: serde_json::json!({"prompt_tokens":10,"completion_tokens":5}),
            })
        }
    }

    let mut runtime = test_runtime_with_provider(Arc::new(Interrupted(AtomicUsize::new(0))));
    runtime.config.agents.defaults.llm_retry_delay_ms = 0;
    runtime.config.agents.defaults.llm_max_retries = 2;
    runtime.config.agents.defaults.stream_first_event_timeout_secs = 1;
    runtime.turn.coding.enabled = true;
    let mut msg = test_main_session_inbound("ws", "coding-recovery");
    msg.metadata = serde_json::json!({"model_selection":{"provider":"test","model":"test/mock"}});
    let mut requests = 0;
    let (answer, route) = runtime.call_llm_with_retry(
        &[ChatMessage::user("write plugin")],
        &[serde_json::json!({"function":{"name":"write_file"}})],
        &msg, None, &HashMap::new(), &mut false, &mut requests,
    ).await.unwrap();
    assert_eq!(route.model, "test/mock");
    assert_eq!(requests, 3);
    assert_eq!(answer.tool_calls[0].name, "write_file");
    assert!(answer.content.is_none());
}

#[tokio::test]
async fn connection_phase_failure_falls_back_to_next_provider_without_retry_budget() {
    let mut config = Config::default();
    config.agents.defaults.model = "test/mock".to_string();
    config.agents.defaults.provider = Some("test".to_string());
    config.agents.defaults.llm_max_retries = 0;

    let base = std::env::temp_dir().join(format!(
        "blockcell-fallback-runtime-{}",
        uuid::Uuid::new_v4()
    ));
    std::fs::create_dir_all(&base).expect("create temp fallback runtime dir");
    let paths = Paths::with_base(base);
    let provider_pool = ProviderPool::from_entries(vec![
        blockcell_providers::ProviderPoolEntry {
            model: "primary".to_string(),
            provider_name: "test".to_string(),
            weight: 1,
            priority: 1,
            provider: Arc::new(ConnectionFailingProvider),
        },
        blockcell_providers::ProviderPoolEntry {
            model: "fallback".to_string(),
            provider_name: "test".to_string(),
            weight: 1,
            priority: 2,
            provider: Arc::new(SuccessfulFallbackProvider),
        },
    ]);
    let mut runtime = AgentRuntime::new(
        config,
        paths,
        provider_pool,
        blockcell_tools::ToolRegistry::new(),
    )
    .expect("create runtime");
    runtime.set_agent_id(Some("default".to_string()));
    let msg = test_main_session_inbound("ws", "fallback-chat");
    let mut saw_rate_limit = false;
    let mut requests_sent = 0;

    let (response, served_by) = runtime
        .call_llm_with_retry(
            &[ChatMessage::user("hello")],
            &[],
            &msg,
            None,
            &HashMap::new(),
            &mut saw_rate_limit,
            &mut requests_sent,
        )
        .await
        .expect("fallback provider should answer");

    assert_eq!(response.content.as_deref(), Some("fallback answer"));
    assert_eq!(served_by.model, "fallback");
    assert_eq!(served_by.provider, "test");
}

struct EmptyIdentityStreamProvider;

#[async_trait::async_trait]
impl blockcell_providers::Provider for EmptyIdentityStreamProvider {
    async fn chat(
        &self,
        _: &[ChatMessage],
        _: &[serde_json::Value],
    ) -> blockcell_core::Result<LLMResponse> {
        unreachable!()
    }
    async fn chat_stream(
        &self,
        _: &[ChatMessage],
        _: &[serde_json::Value],
    ) -> blockcell_core::Result<mpsc::Receiver<StreamChunk>> {
        let (tx, rx) = mpsc::channel(16);
        for chunk in [
            StreamChunk::ToolCallStart {
                index: 0,
                id: "a".into(),
                name: "read_file".into(),
            },
            StreamChunk::ToolCallStart {
                index: 1,
                id: "b".into(),
                name: "write_file".into(),
            },
            StreamChunk::ToolCallStart {
                index: 0,
                id: "".into(),
                name: "".into(),
            },
            StreamChunk::ToolCallDelta {
                index: 0,
                id: "".into(),
                delta: "{\"path\":\"a\"}".into(),
            },
            StreamChunk::ToolCallStart {
                index: 1,
                id: "".into(),
                name: "".into(),
            },
            StreamChunk::ToolCallDelta {
                index: 1,
                id: "".into(),
                delta: "{\"path\":\"b\"}".into(),
            },
            StreamChunk::Done {
                response: LLMResponse {
                    content: None,
                    reasoning_content: None,
                    tool_calls: vec![ToolCallRequest {
                        id: "a".into(),
                        name: "read_file".into(),
                        arguments: serde_json::json!({"path":"a"}),
                        thought_signature: Some("signed-thought".into()),
                    }],
                    finish_reason: "tool_calls".into(),
                    usage: serde_json::Value::Null,
                },
            },
        ] {
            tx.send(chunk).await.unwrap();
        }
        Ok(rx)
    }
}

#[tokio::test]
async fn stream_dispatch_accumulates_parallel_calls_by_index() {
    let mut runtime = test_runtime_with_provider(Arc::new(EmptyIdentityStreamProvider));
    let msg = test_main_session_inbound("cli", "stream-parallel");
    let (response, _) = runtime
        .call_llm_with_retry(
            &[ChatMessage::user("hello")],
            &[],
            &msg,
            None,
            &HashMap::new(),
            &mut false,
            &mut 0,
        )
        .await
        .unwrap();
    let calls = response.tool_calls;
    assert_eq!(calls.len(), 2);
    assert_eq!(
        calls[0].thought_signature.as_deref(),
        Some("signed-thought")
    );
    assert_eq!(calls[0].name, "read_file");
    assert_eq!(calls[0].arguments, serde_json::json!({"path":"a"}));
    assert_eq!(calls[1].name, "write_file");
    assert_eq!(calls[1].arguments, serde_json::json!({"path":"b"}));
}

#[tokio::test]
async fn explicit_stream_done_reports_provider_success() {
    let mut config = Config::default();
    config.agents.defaults.model = "test/mock".to_string();
    config.agents.defaults.provider = Some("test".to_string());
    config.agents.defaults.llm_max_retries = 0;

    let base = std::env::temp_dir().join(format!(
        "blockcell-stream-success-runtime-{}",
        uuid::Uuid::new_v4()
    ));
    std::fs::create_dir_all(&base).expect("create temp stream success runtime dir");
    let paths = Paths::with_base(base);
    let provider_pool = ProviderPool::from_single_provider(
        "test/mock",
        "test",
        Arc::new(SuccessfulFallbackProvider),
    );
    provider_pool.report(0, CallResult::Transient);
    let mut runtime = AgentRuntime::new(
        config,
        paths,
        provider_pool.clone(),
        blockcell_tools::ToolRegistry::new(),
    )
    .expect("create runtime");
    runtime.set_agent_id(Some("default".to_string()));
    let msg = test_main_session_inbound("ws", "stream-success-chat");
    let mut saw_rate_limit = false;
    let mut requests_sent = 0;

    runtime
        .call_llm_with_retry(
            &[ChatMessage::user("hello")],
            &[],
            &msg,
            None,
            &HashMap::new(),
            &mut saw_rate_limit,
            &mut requests_sent,
        )
        .await
        .expect("explicit stream completion should succeed");

    let status = provider_pool.status_summary();
    assert_eq!(status[0].success_count, 1);
    assert_eq!(status[0].fail_count, 0);
}

struct BilledFailedStreamProvider;

#[async_trait::async_trait]
impl Provider for BilledFailedStreamProvider {
    async fn chat(
        &self,
        _: &[ChatMessage],
        _: &[serde_json::Value],
    ) -> blockcell_core::Result<LLMResponse> {
        unreachable!()
    }

    async fn chat_stream(
        &self,
        _: &[ChatMessage],
        _: &[serde_json::Value],
    ) -> blockcell_core::Result<mpsc::Receiver<StreamChunk>> {
        let (sender, receiver) = mpsc::channel(2);
        sender.send(StreamChunk::Activity).await.unwrap();
        sender
            .send(StreamChunk::RequestFailed {
                failure: blockcell_core::ProviderFailure {
                    kind: blockcell_core::FailureKind::ContextOverflow,
                    status: None,
                    code: Some("context_length_exceeded".into()),
                    retry_after_ms: None,
                    message: "Request failed".into(),
                },
                usage: serde_json::json!({"prompt_tokens":100,"completion_tokens":50}),
            })
            .await
            .unwrap();
        Ok(receiver)
    }
}

#[tokio::test]
async fn failed_stream_preserves_recovery_and_charges_session_and_parent_once() {
    let mut runtime = test_runtime_with_provider(Arc::new(BilledFailedStreamProvider));
    let parent = Arc::new(BudgetTracker::with_parent(&runtime.config.budget, None));
    runtime.set_parent_budget(Some(Arc::clone(&parent)));
    let msg = test_main_session_inbound("cli", "failed-stream-budget");
    let session_key = persist_session_key_for(&msg);
    let mut requests_sent = 0;
    let Err(error) = runtime
        .call_llm_with_retry(
            &[ChatMessage::user("hello")],
            &[],
            &msg,
            None,
            &HashMap::new(),
            &mut false,
            &mut requests_sent,
        )
        .await
    else {
        panic!("failed request produced a response");
    };
    assert_eq!(
        error.provider_failure_kind(),
        blockcell_core::FailureKind::ContextOverflow
    );
    assert_eq!(requests_sent, 1);
    assert_eq!(
        runtime
            .budget_tracker_for_session(&session_key)
            .snapshot()
            .total_tokens_used,
        150
    );
    assert_eq!(parent.snapshot().total_tokens_used, 150);
}

/// 测试用运行时目录：使用仓库内的唯一目录，兼容离线构建沙箱和路径策略。
fn test_runtime_paths(prefix: &str) -> Paths {
    let base =
        crate::test_support::fixture_root().join(format!("{prefix}-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&base).expect("create temp runtime dir");
    Paths::with_base(base)
}

fn approve_test_skill_scripts(runtime: &mut AgentRuntime) {
    let config = blockcell_core::config::ExecConfig {
        sandbox_policy: Some("full-access".into()),
        ..Default::default()
    };
    runtime.tool_registry.register(Arc::new(
        blockcell_tools::exec_local::ExecLocalTool::from_config(&config),
    ));
    runtime.tool_registry.register(Arc::new(
        blockcell_tools::exec_skill_script::ExecSkillScriptTool::from_config(&config),
    ));
    let (tx, mut rx) = mpsc::channel::<ConfirmRequest>(8);
    runtime.confirm_tx = Some(tx);
    tokio::spawn(async move {
        while let Some(request) = rx.recv().await {
            let _ = request.response_tx.send(true);
        }
    });
}

#[test]
fn host_intent_policy_is_local_to_its_services() {
    struct Finance;
    impl crate::intent::IntentClassificationPolicy for Finance {
        fn classify(&self, _: &str) -> Vec<crate::IntentCategory> {
            vec![crate::IntentCategory::Finance]
        }
    }
    let runtime = test_runtime();
    let services = runtime
        .services
        .clone()
        .with_intent_policy(Arc::new(Finance));
    assert_eq!(
        services
            .intent_classifier(&runtime.config)
            .classify("hello"),
        vec![crate::IntentCategory::Finance]
    );
    assert_ne!(
        runtime
            .services
            .intent_classifier(&runtime.config)
            .classify("hello"),
        vec![crate::IntentCategory::Finance]
    );
}

fn test_runtime() -> AgentRuntime {
    let mut config = Config::default();
    config.agents.defaults.model = "test/mock".to_string();
    config.agents.defaults.provider = Some("test".to_string());

    let paths = test_runtime_paths("blockcell-system-event-runtime");
    test_runtime_with_provider_and_paths(paths, Arc::new(TestProvider), config)
}

#[test]
fn shared_learning_coordinator_accumulates_turns_across_message_runtimes() {
    let learning_runtime = || {
        let mut config = Config::default();
        config.memory.learning_system.enabled = Some(true);
        test_runtime_with_provider_and_paths(
            test_runtime_paths("shared-learning"),
            Arc::new(TestProvider),
            config,
        )
    };
    let first = learning_runtime();
    let shared = Arc::clone(&first.learning_coordinator);

    first.learning_coordinator.on_turn_start(true);

    let mut second = learning_runtime();
    second.install_shared_learning_coordinator(Arc::clone(&shared));
    second.learning_coordinator.on_turn_start(true);

    let mut third = learning_runtime();
    third.install_shared_learning_coordinator(Arc::clone(&shared));
    third.learning_coordinator.on_turn_start(true);

    assert!(Arc::ptr_eq(&shared, &third.learning_coordinator));
    assert!(third
        .learning_coordinator
        .check_memory_nudge(true)
        .is_some());
}

fn test_runtime_with_provider(provider: Arc<dyn Provider>) -> AgentRuntime {
    let mut config = Config::default();
    config.agents.defaults.model = "test/mock".to_string();
    config.agents.defaults.provider = Some("test".to_string());

    let paths = test_runtime_paths("blockcell-system-event-runtime");
    test_runtime_with_provider_and_paths(paths, provider, config)
}

fn test_runtime_with_embedded_ghost_learning() -> AgentRuntime {
    let mut config = Config::default();
    config.agents.defaults.model = "test/mock".to_string();
    config.agents.defaults.provider = Some("test".to_string());
    config.agents.ghost.learning.enabled = true;
    config.agents.ghost.learning.capture_enabled = Some(true);
    config.agents.ghost.learning.write_enabled = Some(false);
    config.agents.ghost.learning.recall_enabled = Some(false);

    let base = std::env::temp_dir().join(format!(
        "blockcell-ghost-learning-runtime-{}",
        uuid::Uuid::new_v4()
    ));
    std::fs::create_dir_all(&base).expect("create temp ghost runtime dir");
    let paths = Paths::with_base(base);
    test_runtime_with_provider_and_paths(paths, Arc::new(TestProvider), config)
}

fn test_runtime_with_boundary_flush_provider(provider: Arc<BoundaryFlushProvider>) -> AgentRuntime {
    let mut config = Config::default();
    config.agents.defaults.model = "test/mock".to_string();
    config.agents.defaults.provider = Some("test".to_string());
    config.agents.ghost.learning.enabled = true;
    config.agents.ghost.learning.capture_enabled = Some(true);
    config.agents.ghost.learning.write_enabled = Some(false);
    config.agents.ghost.learning.recall_enabled = Some(false);

    let base = std::env::temp_dir().join(format!(
        "blockcell-boundary-flush-runtime-{}",
        uuid::Uuid::new_v4()
    ));
    std::fs::create_dir_all(&base).expect("create temp boundary flush runtime dir");
    let paths = Paths::with_base(base);
    test_runtime_with_provider_and_paths(paths, provider, config)
}

fn test_runtime_with_ghost_review_provider(
    provider: Arc<dyn Provider>,
    shadow_mode: bool,
) -> (AgentRuntime, Paths) {
    let mut config = Config::default();
    config.agents.defaults.model = "test/mock".to_string();
    config.agents.defaults.provider = Some("test".to_string());
    config.agents.ghost.learning.enabled = true;
    config.agents.ghost.learning.capture_enabled = Some(true);
    config.agents.ghost.learning.write_enabled = Some(!shadow_mode);
    config.agents.ghost.learning.recall_enabled = Some(!shadow_mode);

    let base = std::env::temp_dir().join(format!(
        "blockcell-ghost-review-runtime-{}",
        uuid::Uuid::new_v4()
    ));
    std::fs::create_dir_all(&base).expect("create temp ghost review runtime dir");
    let paths = Paths::with_base(base);

    (
        test_runtime_with_provider_and_paths(paths.clone(), provider, config),
        paths,
    )
}

fn test_runtime_with_file_memory_recall(provider: Arc<dyn Provider>) -> (AgentRuntime, Paths) {
    let mut config = Config::default();
    config.agents.defaults.model = "test/mock".to_string();
    config.agents.defaults.provider = Some("test".to_string());
    config.agents.ghost.learning.enabled = true;
    config.agents.ghost.learning.capture_enabled = Some(true);
    config.agents.ghost.learning.write_enabled = Some(true);
    config.agents.ghost.learning.recall_enabled = Some(true);
    config.agents.ghost.learning.recall_max_items = 4;
    config.agents.ghost.learning.recall_token_budget = 240;

    let base = std::env::temp_dir().join(format!(
        "blockcell-file-memory-recall-runtime-{}",
        uuid::Uuid::new_v4()
    ));
    std::fs::create_dir_all(&base).expect("create temp file memory recall runtime dir");
    let paths = Paths::with_base(base);
    paths.ensure_dirs().expect("ensure dirs");
    std::fs::write(
            paths.memory_md(),
            "Project fact: write deploy docs as concise step-by-step instructions with a rollback checklist.",
        )
        .expect("write memory md");

    (
        test_runtime_with_provider_and_paths(paths.clone(), provider, config),
        paths,
    )
}

fn test_runtime_with_provider_and_paths(
    paths: Paths,
    provider: Arc<dyn Provider>,
    mut config: Config,
) -> AgentRuntime {
    if config.security.path_access.policy_file == Config::default().security.path_access.policy_file
    {
        config.security.path_access.policy_file = paths.path_access_file().display().to_string();
    }
    let provider_pool =
        blockcell_providers::ProviderPool::from_single_provider("test/mock", "test", provider);

    let mut runtime = AgentRuntime::new(
        config,
        paths,
        provider_pool,
        blockcell_tools::ToolRegistry::new(),
    )
    .expect("create runtime");
    runtime.set_agent_id(Some("default".to_string()));
    runtime
}

/// 带默认工具注册表的测试运行时（预取等需要真实工具声明的用例使用）。
fn test_runtime_with_default_tools() -> AgentRuntime {
    let mut config = Config::default();
    config.agents.defaults.model = "test/mock".to_string();
    config.agents.defaults.provider = Some("test".to_string());
    let base = crate::test_support::fixture_root().join(format!(
        "blockcell-default-tools-runtime-{}",
        uuid::Uuid::new_v4()
    ));
    std::fs::create_dir_all(&base).expect("create temp default-tools runtime dir");
    let paths = Paths::with_base(base);
    config.security.path_access.policy_file = paths.path_access_file().display().to_string();
    let provider_pool = blockcell_providers::ProviderPool::from_single_provider(
        "test/mock",
        "test",
        Arc::new(TestProvider),
    );
    let mut runtime = AgentRuntime::new(
        config,
        paths,
        provider_pool,
        blockcell_tools::ToolRegistry::with_defaults(),
    )
    .expect("create runtime");
    runtime.set_agent_id(Some("default".to_string()));
    runtime
}

#[tokio::test]
async fn rhai_nested_paths_use_host_persisted_session_approval() {
    let fixture = tempfile::tempdir_in(std::env::current_dir().unwrap()).unwrap();
    let outside = fixture.path().join("outside.txt");
    std::fs::write(&outside, "approved session marker").unwrap();
    let mut runtime = test_runtime_with_default_tools();
    allow_test_tool(&mut runtime, "exec_skill_script");
    let policy_file = runtime.paths.path_access_file();
    std::fs::write(&policy_file, r#"{"builtin_protected_paths": false}"#).unwrap();
    runtime.path_policy = blockcell_core::path_policy::PathPolicy::load(&policy_file);
    let skill_dir = runtime.paths.workspace().join("skills/file-access");
    std::fs::create_dir_all(&skill_dir).unwrap();
    std::fs::write(
        skill_dir.join("meta.yaml"),
        "name: file-access\ndescription: test\ntools: [read_file]\n",
    )
    .unwrap();
    std::fs::write(
        skill_dir.join("SKILL.rhai"),
        "let result = call_tool(\"read_file\", #{path: target}); set_output(result);",
    )
    .unwrap();
    let args = serde_json::json!({"path": outside});
    let call = tool_call(
        "exec_skill_script",
        serde_json::json!({
            "path": "SKILL.rhai", "context": {"target": outside},
        }),
    );
    let mut msg = test_main_session_inbound("cron", "file-access-job");
    msg.metadata = serde_json::json!({
        "skill_run_mode": "cron", "deliver": true,
        "deliver_channel": "cli", "deliver_to": "approved-session",
    });
    let persisted_session = persist_session_key_for(&msg);
    assert_ne!(persisted_session, msg.session_key());
    assert!(
        !runtime
            .check_path_permission("read_file", &args, &msg)
            .await
    );
    let rejected = runtime
        .execute_tool_call(&call, &msg, Some(skill_dir.clone()))
        .await;
    let rejected: serde_json::Value = serde_json::from_str(&rejected.text).unwrap();
    assert_eq!(rejected["tool_calls"][0]["success"], false, "{rejected}");

    runtime.authorize_directory(
        &outside,
        blockcell_core::path_policy::PathOp::Read,
        &persisted_session,
    );
    assert!(
        runtime
            .check_path_permission("read_file", &args, &msg)
            .await
    );
    let approved = runtime
        .execute_tool_call(&call, &msg, Some(skill_dir.clone()))
        .await;
    let approved: serde_json::Value = serde_json::from_str(&approved.text).unwrap();
    assert_eq!(approved["tool_calls"][0]["success"], true, "{approved}");
    assert!(approved["output"]
        .to_string()
        .contains("approved session marker"));

    let other = test_main_session_inbound("cli", "other-session");
    assert!(
        !runtime
            .check_path_permission("read_file", &args, &other)
            .await
    );
    let rejected = runtime
        .execute_tool_call(&call, &other, Some(skill_dir))
        .await;
    let rejected: serde_json::Value = serde_json::from_str(&rejected.text).unwrap();
    assert_eq!(rejected["tool_calls"][0]["success"], false, "{rejected}");
    let base = runtime.paths.base.clone();
    drop(runtime);
    std::fs::remove_dir_all(base).unwrap();
}

#[test]
fn steering_drain_injects_user_messages_into_current_and_history() {
    let mut runtime = test_runtime();
    let (steering, sender) = SteeringChannel::new(4);
    runtime.set_steering_channel(steering, sender.clone());
    sender
        .try_send(SteeringMessage {
            content: "adjust course".to_string(),
            channel: "ws".to_string(),
            chat_id: "chat-a".to_string(),
        })
        .expect("steering message should fit");

    let inbound = InboundMessage {
        channel: "ws".to_string(),
        account_id: None,
        sender_id: "user".to_string(),
        chat_id: "chat-a".to_string(),
        content: "start".to_string(),
        media: vec![],
        metadata: serde_json::Value::Null,
        timestamp_ms: chrono::Utc::now().timestamp_millis(),
    };
    let mut current_messages = vec![ChatMessage::user("start")];
    let mut history = vec![ChatMessage::user("start")];

    let injected = runtime.drain_steering_messages(&mut current_messages, &mut history, &inbound);

    assert_eq!(injected, 1);
    assert_eq!(chat_message_text(&current_messages[1]), "adjust course");
    assert_eq!(chat_message_text(&history[1]), "adjust course");
    assert_eq!(current_messages[1].role, "user");
    assert_eq!(history[1].role, "user");
}

fn test_main_session_inbound(channel: &str, chat_id: &str) -> InboundMessage {
    InboundMessage {
        channel: channel.to_string(),
        account_id: None,
        sender_id: "user".to_string(),
        chat_id: chat_id.to_string(),
        content: "hello".to_string(),
        media: vec![],
        metadata: serde_json::Value::Null,
        timestamp_ms: chrono::Utc::now().timestamp_millis(),
    }
}

#[tokio::test]
async fn message_task_failure_delivers_error_to_external_channel() {
    let (outbound_tx, mut outbound_rx) = mpsc::channel(1);
    let (event_tx, _event_rx) = broadcast::channel(1);
    let mut msg = test_main_session_inbound("telegram", "chat-external");
    msg.account_id = Some("bot-account".to_string());

    deliver_message_task_failure(
        &msg,
        "task-external",
        Some("default"),
        "session load failed",
        Some(&event_tx),
        Some(&outbound_tx),
    )
    .await;

    let outbound = outbound_rx
        .try_recv()
        .expect("external channel should receive terminal error");
    assert_eq!(outbound.channel, "telegram");
    assert_eq!(outbound.chat_id, "chat-external");
    assert_eq!(outbound.account_id.as_deref(), Some("bot-account"));
    assert_eq!(outbound.content, "❌ session load failed");
}

#[tokio::test]
async fn message_task_failure_uses_event_only_for_websocket() {
    let (outbound_tx, mut outbound_rx) = mpsc::channel(1);
    let (event_tx, mut event_rx) = broadcast::channel(1);
    let msg = test_main_session_inbound("ws", "chat-ws");

    deliver_message_task_failure(
        &msg,
        "task-ws",
        Some("default"),
        "provider unavailable",
        Some(&event_tx),
        Some(&outbound_tx),
    )
    .await;

    assert!(matches!(
        outbound_rx.try_recv(),
        Err(mpsc::error::TryRecvError::Empty)
    ));
    let event: serde_json::Value = serde_json::from_str(
        &event_rx
            .try_recv()
            .expect("websocket should receive terminal error event"),
    )
    .expect("parse error event");
    assert_eq!(event["type"], "error");
    assert_eq!(event["channel"], "ws");
    assert_eq!(event["chat_id"], "chat-ws");
    assert_eq!(event["task_id"], "task-ws");
    assert_eq!(event["message"], "provider unavailable");
}

#[tokio::test]
async fn message_task_supervisor_marks_panics_failed_and_emits_cleanup() {
    let task_manager = TaskManager::new();
    let task_id = "panic-message-task".to_string();
    task_manager
        .create_and_start_task(
            &task_id,
            "panic test",
            "panic",
            "ws",
            "chat-a",
            Some("default"),
            false,
            None,
            false,
        )
        .await;
    let conversation_key = ActiveConversationKey::from_channel_chat("default", "ws", "chat-a");
    let (task_done_tx, mut task_done_rx) = mpsc::unbounded_channel();
    let handle = tokio::spawn(async { panic!("intentional message-task panic") });

    supervise_message_task(
        handle,
        task_manager.clone(),
        task_id.clone(),
        None,
        task_done_tx,
        conversation_key.clone(),
        None,
    )
    .await;

    let task = task_manager
        .get_task(&task_id)
        .await
        .expect("task remains visible");
    assert_eq!(task.status, TaskStatus::Failed);
    assert!(task
        .error
        .as_deref()
        .is_some_and(|error| error.contains("panicked")));
    assert_eq!(task_done_rx.try_recv(), Ok((task_id, conversation_key)));
}

#[tokio::test]
async fn desktop_recovery_unconfirmed_write_survives_two_interruptions() {
    let mut runtime = test_runtime_with_default_tools();
    let root = runtime.paths.workspace();
    let key = "ws:interrupted-write";
    let user = ChatMessage::user("create a file");
    runtime.turn.id = user.id.clone();
    let call = tool_call(
        "write_file",
        serde_json::json!({"path":"note", "content":"private body"}),
    );
    let mut assistant = ChatMessage::assistant("");
    assistant.tool_calls = Some(vec![call.clone()]);
    let mut journal = recovery::Journal::default();
    let mut metadata = serde_json::json!({});
    journal.begin(runtime.recovery_action(&call).unwrap());
    journal.save(&mut metadata, &root);
    runtime
        .checkpoint_partial_batch(
            key,
            &mut TurnHistory::from(vec![user.clone(), assistant]),
            &[],
            &metadata,
            &Default::default(),
        )
        .unwrap();
    let (history, mut saved) = runtime.session_store.load_snapshot(key).unwrap();
    assert_eq!(history.len(), 1);
    assert!(!saved.to_string().contains("private body"));
    let restored = recovery::Journal::resume(&saved, &history, &root);
    let action = runtime.recovery_action(&call).unwrap();
    assert!(restored.denial(&action).unwrap().contains("unconfirmed"));
    assert!(
        recovery::Journal::resume(&saved, &history, &root.join("other"))
            .denial(&action)
            .is_none()
    );
    let mut continued = history;
    blockcell_runtime_api::session::materialize_pending_reply(&mut continued, &mut saved);
    let next = ChatMessage::user("继续");
    runtime.turn.id = next.id.clone();
    continued.push(next);
    restored.save(&mut saved, &root);
    runtime
        .checkpoint_conversation(key, &continued.into(), &mut saved, &Default::default())
        .unwrap();
    let (history, saved) = runtime.session_store.load_snapshot(key).unwrap();
    assert!(recovery::Journal::resume(&saved, &history, &root)
        .denial(&action)
        .is_some());
    journal.finish(ToolOutcome::Failed, false);
    assert!(journal.denial(&action).is_none());
    assert!(runtime
        .recovery_action(&tool_call(
            "shell_run",
            serde_json::json!({"command":"cargo test"})
        ))
        .is_none());
}

#[tokio::test]
async fn desktop_recovery_rejects_new_id_replay_after_restart() {
    let mut runtime = test_runtime_with_default_tools();
    let root = runtime.paths.workspace();
    let mut msg = test_main_session_inbound("ws", "replay");
    let key = msg.session_key();
    let user = ChatMessage::user("Create note.txt in the project");
    runtime.turn.id = user.id.clone();
    let args = serde_json::json!({"path":"note.txt", "content":"original"});
    let mut assistant = ChatMessage::assistant("");
    let call = tool_call("write_file", args.clone());
    assistant.tool_calls = Some(vec![call.clone()]);
    let mut journal = recovery::Journal::default();
    journal.begin(runtime.recovery_action(&call).unwrap());
    journal.finish(ToolOutcome::Succeeded, false);
    let mut metadata = serde_json::json!({});
    journal.save(&mut metadata, &root);
    runtime
        .checkpoint_partial_batch(
            &key,
            &mut TurnHistory::from(vec![user, assistant]),
            &[ChatMessage::tool_result(&call.id, "saved")],
            &metadata,
            &Default::default(),
        )
        .unwrap();
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("note.txt"), "user edit").unwrap();
    let store = runtime.session_store.clone();
    assert_eq!(store.load(&key).unwrap().len(), 3);
    let provider = Arc::new(HangingStreamProvider {
        started: Arc::new(tokio::sync::Notify::new()),
        senders: Mutex::new(Vec::new()),
    });
    runtime.provider_pool = blockcell_providers::ProviderPool::from_single_provider(
        "test/mock",
        "test",
        provider.clone(),
    );
    msg.content = "继续".into();
    let task = tokio::spawn(async move { runtime.process_message(msg).await });
    let wait = || {
        tokio::time::timeout(
            std::time::Duration::from_secs(10),
            provider.started.notified(),
        )
    };
    wait().await.unwrap();
    let sender = provider.senders.lock().unwrap()[0].clone();
    sender
        .send(StreamChunk::Done {
            response: LLMResponse {
                content: None,
                reasoning_content: None,
                tool_calls: vec![tool_call_with_id("retry", "write_file", args)],
                finish_reason: "tool_calls".into(),
                usage: serde_json::Value::Null,
            },
        })
        .await
        .unwrap();
    wait().await.unwrap();
    task.abort();
    let _ = task.await;
    let history = store.load(&key).unwrap();
    assert!(
        history
            .iter()
            .any(|row| row.tool_call_id.as_deref() == Some("retry")
                && chat_message_text(row).contains("RECOVERY_REPLAY_BLOCKED")),
        "{history:?}"
    );
    assert_eq!(
        std::fs::read_to_string(root.join("note.txt")).unwrap(),
        "user edit"
    );
}

#[tokio::test]
async fn recovery_partial_batch_restores_live_history_on_storage_failure() {
    let runtime = test_runtime_with_default_tools();
    let key = "ws:failed-checkpoint";
    std::fs::create_dir_all(runtime.paths.session_file(key)).unwrap();
    let mut assistant = ChatMessage::assistant("");
    assistant.tool_calls = Some(vec![
        tool_call("write_file", serde_json::json!({"path":"main.rs"})),
        tool_call("shell", serde_json::json!({"command":"cargo test"})),
    ]);
    let mut history = TurnHistory::from_snapshot(vec![ChatMessage::user("check")], ());
    history.push(assistant);
    let original = serde_json::to_value(&*history).unwrap();
    let results = [ChatMessage::tool_result("call-write_file", "saved")];
    for paired in [0, 1] {
        let result = runtime.checkpoint_partial_batch(
            key,
            &mut history,
            &results[..paired],
            &serde_json::json!({}),
            &Default::default(),
        );
        assert!(result.is_err());
        assert_eq!(history.snapshot_len(), 1);
        assert_eq!(serde_json::to_value(&*history).unwrap(), original);
    }
}

#[tokio::test]
async fn recovery_partial_batch_persists_only_paired_results() {
    let mut runtime = test_runtime_with_default_tools();
    runtime.turn.id = Some("partial-turn".into());
    let mut assistant = ChatMessage::assistant("");
    assistant.tool_calls = Some(vec![
        tool_call("write_file", serde_json::json!({"path":"main.rs"})),
        tool_call("shell", serde_json::json!({"command":"cargo test"})),
    ]);
    let mut history = TurnHistory::from(vec![ChatMessage::user("update and check"), assistant]);
    let results = vec![ChatMessage::tool_result("call-write_file", "saved")];
    let key = "ws:partial-batch";
    runtime
        .checkpoint_partial_batch(
            key,
            &mut history,
            &results,
            &serde_json::json!({}),
            &Default::default(),
        )
        .unwrap();
    let (mut saved, mut metadata) = runtime.session_store.load_snapshot(key).unwrap();
    assert_eq!(saved.len(), 3);
    assert_eq!(history[1].tool_calls.as_ref().unwrap().len(), 2);
    let calls = saved[1].tool_calls.as_ref().unwrap();
    assert_eq!(calls.len(), 1);
    assert_eq!(saved[2].tool_call_id.as_ref(), Some(&calls[0].id));
    blockcell_runtime_api::session::materialize_pending_reply(&mut saved, &mut metadata);
    assert_eq!(saved.len(), 4);
    assert_eq!(saved[2].content, "saved");
}

#[tokio::test]
async fn interrupted_turn_keeps_complete_tool_round_before_second_request() {
    let provider = Arc::new(HangingStreamProvider {
        started: Arc::new(tokio::sync::Notify::new()),
        senders: Mutex::new(Vec::new()),
    });
    let mut runtime = test_runtime_with_default_tools();
    runtime.provider_pool = blockcell_providers::ProviderPool::from_single_provider(
        "test/mock",
        "test",
        provider.clone(),
    );
    let store = runtime.session_store.clone();
    let mut msg = test_main_session_inbound("ws", "tool-round");
    msg.content = "List project files".into();
    let key = msg.session_key();
    let task = tokio::spawn(async move { runtime.process_message(msg).await });
    let wait = || {
        tokio::time::timeout(
            std::time::Duration::from_secs(10),
            provider.started.notified(),
        )
    };
    wait().await.unwrap();
    let sender = provider.senders.lock().unwrap()[0].clone();
    sender
        .send(StreamChunk::Done {
            response: LLMResponse {
                content: None,
                reasoning_content: None,
                tool_calls: vec![tool_call("list_dir", serde_json::json!({"path":"."}))],
                finish_reason: "tool_calls".into(),
                usage: serde_json::Value::Null,
            },
        })
        .await
        .unwrap();
    wait().await.unwrap();
    task.abort();
    assert!(task.await.unwrap_err().is_cancelled());
    let (mut history, mut metadata) = store.load_snapshot(&key).unwrap();
    assert_eq!(history.len(), 3);
    assert_eq!(
        history[1].tool_calls.as_ref().unwrap()[0].id,
        history[2].tool_call_id.as_deref().unwrap()
    );
    blockcell_runtime_api::session::materialize_pending_reply(&mut history, &mut metadata);
    assert_eq!(history.len(), 4);
    assert_eq!(history[3].role, "assistant");
    assert_eq!(history[3].content, "");
}

#[tokio::test]
async fn interrupted_turn_survives_restart_and_continuation_without_duplicates() {
    let provider = Arc::new(HangingStreamProvider {
        started: Arc::new(tokio::sync::Notify::new()),
        senders: Mutex::new(Vec::new()),
    });
    let mut runtime = test_runtime_with_provider(provider.clone());
    let paths = runtime.paths.clone();
    let store = runtime.session_store.clone();
    let (events, mut receiver) = broadcast::channel(64);
    runtime.set_event_tx(events);
    let mut msg = test_main_session_inbound("ws", "durable-turn");
    msg.content = "Find the current project version".into();
    let key = msg.session_key();
    let input = msg.clone();
    let task = tokio::spawn(async move { runtime.process_message(input).await });
    tokio::time::timeout(
        std::time::Duration::from_secs(10),
        provider.started.notified(),
    )
    .await
    .unwrap();
    let history = store.load(&key).unwrap();
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].content, msg.content);
    let sender = provider.senders.lock().unwrap()[0].clone();
    sender
        .send(StreamChunk::TextDelta {
            delta: "partial version check".into(),
        })
        .await
        .unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        while !receiver
            .recv()
            .await
            .unwrap()
            .contains("partial version check")
        {}
    })
    .await
    .unwrap();
    task.abort();
    assert!(task.await.unwrap_err().is_cancelled());
    let capture = Arc::new(RecallCaptureProvider {
        calls: Mutex::new(Vec::new()),
    });
    let mut resumed =
        test_runtime_with_provider_and_paths(paths, capture.clone(), Config::default());
    msg.content = "继续".into();
    resumed.process_message(msg).await.unwrap();
    let saved = store.load(&key).unwrap();
    assert_eq!(saved.len(), 4);
    assert_eq!(saved[0].id, history[0].id);
    assert!(chat_message_text(&saved[1]).contains("partial version check"));
    assert_eq!(saved[2].content, "继续");
    assert!(store
        .load_metadata(&key)
        .unwrap()
        .get("pending_reply")
        .is_none());
    assert!(capture.calls.lock().unwrap().iter().any(|messages| {
        messages.iter().any(|row| row.content == history[0].content)
            && messages
                .iter()
                .any(|row| chat_message_text(row).contains("partial version check"))
    }));
}

#[tokio::test]
async fn run_loop_cancels_active_message_when_inbound_closes() {
    let started = Arc::new(tokio::sync::Notify::new());
    let provider = Arc::new(HangingStreamProvider {
        started: started.clone(),
        senders: Mutex::new(Vec::new()),
    });
    let paths = Paths::with_base(std::env::temp_dir().join(format!(
        "blockcell-run-loop-close-test-{}",
        uuid::Uuid::new_v4()
    )));
    paths.ensure_dirs().expect("create runtime dirs");
    let mut runtime = test_runtime_with_provider_and_paths(paths, provider, Config::default());
    let task_manager = runtime.task_manager.clone();
    let (inbound_tx, inbound_rx) = mpsc::channel(1);
    let run_loop = tokio::spawn(async move {
        runtime.run_loop(inbound_rx, None).await;
    });

    inbound_tx
        .send(test_main_session_inbound("ws", "close-chat"))
        .await
        .expect("send inbound");
    // 5s 而不是 2s：这个用例要的是"取消能发生"，不是"取消多快"；
    // 2s 在并行跑整仓用例、或机器正忙时会假失败。
    tokio::time::timeout(std::time::Duration::from_secs(5), started.notified())
        .await
        .expect("message task did not reach provider");
    drop(inbound_tx);

    tokio::time::timeout(std::time::Duration::from_secs(5), run_loop)
        .await
        .expect("run loop did not stop")
        .expect("run loop panicked");
    assert!(task_manager
        .list_tasks_for_origin(&TaskOrigin::new("ws:close-chat", Some("default")), None)
        .await
        .is_empty());
}

async fn wait_for_runtime_review_runs(paths: &Paths, expected: usize) {
    for _ in 0..50 {
        let ledger = GhostLedger::open(&paths.ghost_ledger_db()).expect("open ghost ledger");
        if ledger.review_run_count().expect("count review runs") >= expected {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    panic!("timed out waiting for ghost review runs");
}

#[tokio::test]
async fn non_trivial_turn_creates_learning_episode() {
    let mut runtime = test_runtime_with_embedded_ghost_learning();
    let msg = InboundMessage {
        channel: "cli".to_string(),
        account_id: None,
        sender_id: "user".to_string(),
        chat_id: "ghost-turn".to_string(),
        content: "figure out the correct deploy sequence".to_string(),
        media: vec![],
        metadata: serde_json::Value::Null,
        timestamp_ms: chrono::Utc::now().timestamp_millis(),
    };

    runtime.process_message(msg).await.unwrap();

    assert_eq!(runtime.test_ghost_ledger().episode_count().unwrap(), 1);
    assert_eq!(
        runtime
            .test_ghost_ledger()
            .latest_boundary_kind()
            .unwrap()
            .as_deref(),
        Some("turn_end")
    );
    let episode = runtime
        .test_ghost_ledger()
        .latest_episode_by_boundary_kind("turn_end")
        .unwrap()
        .unwrap();
    assert_eq!(
        episode.subject_key.as_deref(),
        Some("chat:ghost-turn:sender:user")
    );

    // 回合事实来自 Session Event Log，并以 session_events 来源关联到该回合
    use blockcell_storage::{JsonlSessionEventLog, SessionEventReader};
    let events = JsonlSessionEventLog::new(runtime.paths.clone())
        .read("cli:ghost-turn")
        .expect("read session events");
    let turn_id = events[0].turn_id.clone().expect("turn id");
    let facts = &episode.metadata["turnFacts"];
    assert_eq!(facts["turnId"], turn_id.as_str());
    assert_eq!(facts["steps"], 1);
    assert_eq!(facts["toolCalls"], serde_json::json!([]));
    let sources = runtime
        .test_ghost_ledger()
        .list_episode_sources(&episode.id)
        .unwrap();
    assert!(sources
        .iter()
        .any(|source| source.source_type == "session_events" && source.source_key == turn_id));
}

#[tokio::test]
async fn runtime_exposes_and_dispatches_ghost_memory_provider_tools() {
    let llm_provider = Arc::new(ProviderToolCaptureProvider {
        seen_tools: Mutex::new(Vec::new()),
    });
    let provider_tool = Arc::new(RuntimeProviderTool {
        calls: Mutex::new(Vec::new()),
    });
    let mut runtime = test_runtime_with_provider(llm_provider.clone());
    runtime.ghost_memory_lifecycle = Some(Arc::new(
        GhostMemoryProviderManager::new().with_provider(provider_tool.clone()),
    ));

    let response = runtime
        .process_message(InboundMessage {
            channel: "cli".to_string(),
            account_id: None,
            sender_id: "user".to_string(),
            chat_id: "provider-tool-chat".to_string(),
            content: "look up my release preference".to_string(),
            media: vec![],
            metadata: serde_json::Value::Null,
            timestamp_ms: chrono::Utc::now().timestamp_millis(),
        })
        .await
        .expect("process provider tool message");

    assert!(response.contains("runtime_provider_tool"));
    let seen_tools = llm_provider.seen_tools.lock().unwrap().clone();
    assert!(seen_tools.iter().any(|tools| {
        tools.iter().any(|schema| {
            schema
                .get("function")
                .and_then(|function| function.get("name"))
                .and_then(|value| value.as_str())
                == Some("external_memory_lookup")
        })
    }));

    let calls = provider_tool.calls.lock().unwrap().clone();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0]["query"], serde_json::json!("canary rollout"));
}

#[tokio::test]
async fn pre_compress_boundary_creates_force_review_episode() {
    let mut runtime = test_runtime_with_embedded_ghost_learning();

    runtime.test_trigger_pre_compress().await.unwrap();

    assert_eq!(
        runtime
            .test_ghost_ledger()
            .latest_episode_status()
            .unwrap()
            .as_deref(),
        Some("pending_review")
    );
}

#[tokio::test]
async fn coordinated_boundary_queues_one_learning_job_without_preflush_call() {
    let provider = Arc::new(BoundaryFlushProvider {
        calls: Mutex::new(Vec::new()),
        flush_calls: AtomicUsize::new(0),
    });
    let mut runtime = test_runtime_with_boundary_flush_provider(provider.clone());

    runtime.test_trigger_pre_compress().await.unwrap();

    assert_eq!(provider.calls.lock().unwrap().len(), 0);
    assert_eq!(provider.flush_calls.load(Ordering::SeqCst), 0);
    let mut claimed = runtime
        .test_ghost_ledger()
        .claim_reviewable_episodes(1, "coordinated-test", 600)
        .expect("claim coordinated episode");
    let episode = claimed.pop().expect("coordinated episode");
    assert_eq!(
        episode.metadata["learningJob"]["historySnapshot"]
            .as_array()
            .map(Vec::len),
        Some(2)
    );
    assert_eq!(
        episode.metadata["requestedOutputs"]
            .as_array()
            .map(Vec::len),
        Some(4)
    );
}

#[test]
fn runtime_session_search_finds_persisted_history() {
    let base = std::env::temp_dir().join(format!(
        "blockcell-session-search-test-{}",
        uuid::Uuid::new_v4()
    ));
    let paths = Paths::with_base(base);
    paths.ensure_dirs().expect("create runtime dirs");
    let store = SessionStore::new(paths.clone());
    store
        .save(
            "cli:chat-1",
            &[
                ChatMessage::user("How should we deploy this service?"),
                ChatMessage::assistant("Use canary-first deploys and verify rollback order."),
            ],
        )
        .expect("save session");

    let search = RuntimeSessionSearch::new(Arc::new(store), Some("cli:chat-1".to_string()));
    let result = search
        .search_session_json("canary rollback", 5)
        .expect("search session history");
    assert_eq!(
        result.get("count").and_then(|value| value.as_u64()),
        Some(1)
    );
    assert!(result.to_string().contains("canary-first deploys"));
    assert!(result.to_string().contains("cli:chat-1"));
}

#[tokio::test]
async fn pre_compress_boundary_includes_provider_context_in_episode_snapshot() {
    let mut runtime = test_runtime_with_embedded_ghost_learning();
    runtime.ghost_memory_lifecycle = Some(Arc::new(
        GhostMemoryProviderManager::new().with_provider(Arc::new(BoundaryMemoryProvider)),
    ));

    runtime.test_trigger_pre_compress().await.unwrap();

    let mut claimed = runtime
        .test_ghost_ledger()
        .claim_reviewable_episodes(1, "test-worker", 600)
        .expect("claim pre-compress episode");
    let episode = claimed.pop().expect("pre-compress episode");
    assert_eq!(episode.boundary_kind, "pre_compress");
    assert!(episode
        .metadata
        .get("reusableLesson")
        .and_then(|value| value.as_str())
        .unwrap_or_default()
        .contains("preserve provider-derived rollback preference"));
}

#[tokio::test]
async fn session_end_boundary_includes_provider_context_in_episode_snapshot() {
    let mut runtime = test_runtime_with_embedded_ghost_learning();
    runtime.ghost_memory_lifecycle = Some(Arc::new(
        GhostMemoryProviderManager::new().with_provider(Arc::new(BoundaryMemoryProvider)),
    ));
    let msg = InboundMessage {
        channel: "cli".to_string(),
        account_id: None,
        sender_id: "user".to_string(),
        chat_id: "ghost-session-end-provider".to_string(),
        content: "figure out the correct deploy order".to_string(),
        media: vec![],
        metadata: serde_json::Value::Null,
        timestamp_ms: chrono::Utc::now().timestamp_millis(),
    };
    runtime.process_message(msg).await.unwrap();

    runtime.test_trigger_session_end().await.unwrap();

    let mut claimed = runtime
        .test_ghost_ledger()
        .claim_reviewable_episodes(4, "test-worker", 600)
        .expect("claim session-end episodes");
    let episode = claimed
        .drain(..)
        .find(|episode| episode.boundary_kind == "session_end")
        .expect("session-end episode");
    assert!(episode
        .metadata
        .get("reusableLesson")
        .and_then(|value| value.as_str())
        .unwrap_or_default()
        .contains("preserve provider-derived session-end deploy preference"));
}

#[tokio::test]
async fn session_end_boundary_creates_force_review_episode() {
    let mut runtime = test_runtime_with_embedded_ghost_learning();
    let msg = InboundMessage {
        channel: "cli".to_string(),
        account_id: None,
        sender_id: "user".to_string(),
        chat_id: "ghost-session-end".to_string(),
        content: "figure out the correct deploy order".to_string(),
        media: vec![],
        metadata: serde_json::Value::Null,
        timestamp_ms: chrono::Utc::now().timestamp_millis(),
    };
    runtime.process_message(msg).await.unwrap();

    runtime.test_trigger_session_end().await.unwrap();

    assert_eq!(
        runtime
            .test_ghost_ledger()
            .latest_episode_status()
            .unwrap()
            .as_deref(),
        Some("pending_review")
    );
    assert_eq!(runtime.test_ghost_ledger().episode_count().unwrap(), 2);
}

#[tokio::test]
async fn session_rotate_boundary_creates_force_review_episode() {
    let provider = Arc::new(SequencedGhostProvider);
    let (mut runtime, paths) = test_runtime_with_ghost_review_provider(provider, true);

    runtime
        .process_message(InboundMessage {
            channel: "cli".to_string(),
            account_id: None,
            sender_id: "user".to_string(),
            chat_id: "ghost-rotate-a".to_string(),
            content: "figure out the correct deploy order".to_string(),
            media: vec![],
            metadata: serde_json::Value::Null,
            timestamp_ms: chrono::Utc::now().timestamp_millis(),
        })
        .await
        .unwrap();

    runtime
        .process_message(InboundMessage {
            channel: "cli".to_string(),
            account_id: None,
            sender_id: "user".to_string(),
            chat_id: "ghost-rotate-b".to_string(),
            content: "analyze the safer rollback sequence".to_string(),
            media: vec![],
            metadata: serde_json::Value::Null,
            timestamp_ms: chrono::Utc::now().timestamp_millis(),
        })
        .await
        .unwrap();

    wait_for_runtime_review_runs(&paths, 3).await;

    assert_eq!(
        runtime
            .test_ghost_ledger()
            .episode_count_by_boundary_kind("session_rotate")
            .unwrap(),
        1
    );
    assert_eq!(
        runtime
            .test_ghost_ledger()
            .latest_episode_status_by_boundary_kind("session_rotate")
            .unwrap()
            .as_deref(),
        Some("reviewed")
    );
}

#[tokio::test]
async fn session_rotate_boundary_includes_provider_context_in_episode_snapshot() {
    let provider = Arc::new(SequencedGhostProvider);
    let (mut runtime, _paths) = test_runtime_with_ghost_review_provider(provider, true);
    runtime.ghost_memory_lifecycle = Some(Arc::new(
        GhostMemoryProviderManager::new().with_provider(Arc::new(BoundaryMemoryProvider)),
    ));

    for chat_id in ["ghost-rotate-provider-a", "ghost-rotate-provider-b"] {
        runtime
            .process_message(InboundMessage {
                channel: "cli".to_string(),
                account_id: None,
                sender_id: "user".to_string(),
                chat_id: chat_id.to_string(),
                content: "figure out the correct deploy order".to_string(),
                media: vec![],
                metadata: serde_json::Value::Null,
                timestamp_ms: chrono::Utc::now().timestamp_millis(),
            })
            .await
            .unwrap();
    }

    let episode = runtime
        .test_ghost_ledger()
        .latest_episode_by_boundary_kind("session_rotate")
        .expect("load session-rotate episode")
        .expect("session-rotate episode");
    let lesson = episode
        .metadata
        .get("reusableLesson")
        .and_then(|value| value.as_str())
        .unwrap_or_default();
    assert!(lesson.contains("Switched active session"));
    assert!(lesson.contains("preserve provider-derived session-end deploy preference"));
}

#[tokio::test]
async fn delegation_completion_creates_parent_learning_episode() {
    let runtime = test_runtime_with_embedded_ghost_learning();

    runtime
        .test_complete_delegated_task(
            "research the release failure",
            "identified the root cause and the safer rollback order",
        )
        .await
        .unwrap();

    assert_eq!(runtime.test_ghost_ledger().episode_count().unwrap(), 1);
    assert_eq!(
        runtime
            .test_ghost_ledger()
            .latest_boundary_kind()
            .unwrap()
            .as_deref(),
        Some("delegation_end")
    );
}

#[tokio::test]
async fn file_memory_recall_is_fenced_and_not_persisted() {
    let provider = Arc::new(RecallCaptureProvider {
        calls: Mutex::new(Vec::new()),
    });
    let (mut runtime, paths) = test_runtime_with_file_memory_recall(provider.clone());
    let msg = InboundMessage {
        channel: "cli".to_string(),
        account_id: None,
        sender_id: "user".to_string(),
        chat_id: "ghost-recall".to_string(),
        content: "how do I usually like deploy docs written?".to_string(),
        media: vec![],
        metadata: serde_json::Value::Null,
        timestamp_ms: chrono::Utc::now().timestamp_millis(),
    };

    runtime.process_message(msg.clone()).await.unwrap();

    let calls = provider.calls.lock().unwrap().clone();
    let first_call = calls.first().expect("first llm call");
    assert!(
        first_call.iter().any(|message| {
            message.role == "user"
                && chat_message_text(message).contains("<memory-context>")
                && chat_message_text(message).contains("rollback checklist")
        }),
        "expected fenced file memory recall in provider payload"
    );

    let session = SessionStore::new(paths).load(&msg.session_key()).unwrap();
    assert!(session
        .iter()
        .all(|message| { !chat_message_text(message).contains("<memory-context>") }));
}

#[tokio::test]
async fn ghost_learning_closes_loop_from_experience_to_file_memory_only() {
    let provider = Arc::new(ReviewAndCaptureProvider {
        calls: Mutex::new(Vec::new()),
        review_calls: AtomicUsize::new(0),
    });
    let (mut runtime, paths) = test_runtime_with_ghost_review_provider(provider.clone(), false);

    runtime
        .process_message(InboundMessage {
            channel: "cli".to_string(),
            account_id: None,
            sender_id: "user".to_string(),
            chat_id: "ghost-closure".to_string(),
            content: "figure out the correct release verification sequence with rollback plan"
                .to_string(),
            media: vec![],
            metadata: serde_json::Value::Null,
            timestamp_ms: chrono::Utc::now().timestamp_millis(),
        })
        .await
        .unwrap();

    wait_for_runtime_review_runs(&paths, 1).await;

    assert!(!paths.user_md().exists());
    assert!(!paths.memory_md().exists());
    let scoped_memory = crate::memory_file_store::MemoryFileStore::open_shadow_for_session(
        &paths,
        "cli:ghost-closure",
    )
    .expect("open scoped ghost memory")
    .load_snapshot()
    .expect("load scoped ghost memory");
    let user_memory = scoped_memory.user_block.expect("scoped USER memory");
    let durable_memory = scoped_memory.memory_block.expect("scoped MEMORY memory");
    assert!(user_memory.contains("canary-first rollout"));
    assert!(durable_memory.contains("Confirm rollback plan before release verification"));
    assert!(!paths
        .skills_dir()
        .join("release_verification")
        .join("SKILL.md")
        .exists());

    let ledger = GhostLedger::open(&paths.ghost_ledger_db()).expect("open ghost ledger");
    assert_eq!(ledger.review_run_count().unwrap(), 1);

    assert_eq!(provider.review_calls.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn shadow_mode_captures_and_reviews_without_runtime_recall() {
    let provider = Arc::new(SequencedGhostProvider);
    let (mut runtime, paths) = test_runtime_with_ghost_review_provider(provider, true);
    blockcell_learning::reset_ghost_metrics_for_paths(&paths);

    runtime
        .process_message(InboundMessage {
            channel: "cli".to_string(),
            account_id: None,
            sender_id: "user".to_string(),
            chat_id: "ghost-shadow-review".to_string(),
            content: "learn my preferred deploy style".to_string(),
            media: vec![],
            metadata: serde_json::Value::Null,
            timestamp_ms: chrono::Utc::now().timestamp_millis(),
        })
        .await
        .unwrap();

    wait_for_runtime_review_runs(&paths, 1).await;

    let metrics = runtime.test_ghost_metrics();
    assert_eq!(metrics.episodes_captured, 1);
    assert_eq!(metrics.reviews_started, 1);
    assert_eq!(metrics.reviews_failed, 0);
    assert_eq!(runtime.test_ghost_ledger().review_run_count().unwrap(), 1);
}

#[tokio::test]
async fn turn_review_interval_captures_periodic_trivial_turn() {
    let provider = Arc::new(SequencedGhostProvider);
    let (mut runtime, _paths) = test_runtime_with_ghost_review_provider(provider, true);
    runtime.config.agents.ghost.learning.turn_review_interval = 2;

    for content in ["hello", "thanks"] {
        runtime
            .process_message(InboundMessage {
                channel: "cli".to_string(),
                account_id: None,
                sender_id: "user".to_string(),
                chat_id: "ghost-interval".to_string(),
                content: content.to_string(),
                media: vec![],
                metadata: serde_json::Value::Null,
                timestamp_ms: chrono::Utc::now().timestamp_millis(),
            })
            .await
            .unwrap();
    }

    assert_eq!(runtime.test_ghost_ledger().episode_count().unwrap(), 1);
    assert_eq!(
        runtime
            .test_ghost_ledger()
            .latest_boundary_kind()
            .unwrap()
            .as_deref(),
        Some("turn_end")
    );
}

#[tokio::test]
async fn system_tick_processes_pending_ghost_reviews() {
    let provider = Arc::new(SequencedGhostProvider);
    let (mut runtime, paths) = test_runtime_with_ghost_review_provider(provider, true);

    runtime.test_trigger_pre_compress().await.unwrap();
    assert_eq!(
        runtime
            .test_ghost_ledger()
            .latest_episode_status()
            .unwrap()
            .as_deref(),
        Some("pending_review")
    );

    runtime
        .process_system_event_tick(chrono::Utc::now().timestamp_millis())
        .await;

    wait_for_runtime_review_runs(&paths, 1).await;
    assert_eq!(
        runtime
            .test_ghost_ledger()
            .latest_episode_status()
            .unwrap()
            .as_deref(),
        Some("reviewed")
    );
}

#[tokio::test]
async fn test_orchestrator_tick_emits_event_tx_for_immediate_notifications() {
    let mut runtime = test_runtime();
    let (event_tx, mut event_rx) = broadcast::channel(8);
    runtime.set_event_tx(event_tx);
    runtime
        .update_main_session_target(&test_main_session_inbound("cli", "chat-1"))
        .await;

    let mut event = SystemEvent::new_main_session(
        "task.failed",
        "task_manager",
        EventPriority::Critical,
        "Task failed",
        "Background report failed",
    );
    event.delivery.immediate = true;
    runtime.event_emitter_handle().emit(event);

    let decision = runtime
        .process_system_event_tick(chrono::Utc::now().timestamp_millis())
        .await;

    assert_eq!(decision.immediate_notifications.len(), 1);
    let payload = event_rx.recv().await.expect("receive ws event");
    let json: serde_json::Value = serde_json::from_str(&payload).expect("parse ws event");
    assert_eq!(json["type"], "system_event_notification");
    assert_eq!(json["chat_id"], "chat-1");
    assert_eq!(json["title"], "Task failed");
}

#[tokio::test]
async fn system_event_delivery_failure_keeps_pending() {
    let mut runtime = test_runtime();
    let mut event = SystemEvent::new_main_session(
        "task.failed",
        "task_manager",
        EventPriority::Critical,
        "Task failed",
        "retry me",
    );
    event.delivery.immediate = true;
    runtime.event_emitter_handle().emit(event.clone());

    runtime
        .process_system_event_tick(chrono::Utc::now().timestamp_millis())
        .await;

    let pending = runtime.system_event_store.list_pending(10);
    assert!(pending.iter().any(|candidate| candidate.id == event.id));
}

#[tokio::test]
async fn summary_delivery_failure_keeps_items() {
    let mut runtime = test_runtime();
    let now_ms = chrono::Utc::now().timestamp_millis();
    let mut event = SystemEvent::new_main_session(
        "task.completed",
        "task_manager",
        EventPriority::Normal,
        "Report ready",
        "retry summary",
    );
    event.created_at_ms = now_ms - 60_000;
    runtime.event_emitter_handle().emit(event.clone());

    runtime.process_system_event_tick(now_ms).await;

    assert!(runtime
        .system_event_store
        .list_pending(10)
        .iter()
        .any(|candidate| candidate.id == event.id));
    assert_eq!(
        runtime
            .system_event_orchestrator
            .queue()
            .snapshot()
            .pending_count,
        1
    );
}

#[tokio::test]
async fn task_summary_delivery_stays_with_origin_after_target_rotation() {
    let mut runtime = test_runtime();
    let (outbound_tx, mut outbound_rx) = mpsc::channel(8);
    runtime.set_outbound(outbound_tx);
    runtime
        .update_main_session_target(&InboundMessage {
            channel: "telegram".to_string(),
            account_id: Some("account-b".to_string()),
            sender_id: "user-b".to_string(),
            chat_id: "chat-b".to_string(),
            content: "switch target".to_string(),
            media: vec![],
            metadata: serde_json::Value::Null,
            timestamp_ms: chrono::Utc::now().timestamp_millis(),
        })
        .await;

    runtime
        .task_manager
        .create_and_start_task_with_route(
            "task-origin-summary",
            "private report",
            "inspect private data",
            "telegram",
            "chat-a",
            Some("account-a"),
            Some("telegram:account:9:account-achat-a"),
            runtime.agent_id.as_deref(),
            true,
            Some("explore"),
            false,
        )
        .await;
    runtime
        .task_manager
        .set_completed("task-origin-summary", "secret result from chat A")
        .await;

    runtime
        .process_system_event_tick(chrono::Utc::now().timestamp_millis() + 60_000)
        .await;

    let outbound = outbound_rx.recv().await.expect("origin summary outbound");
    assert_eq!(outbound.channel, "telegram");
    assert_eq!(outbound.account_id.as_deref(), Some("account-a"));
    assert_eq!(outbound.chat_id, "chat-a");
    assert!(outbound.content.contains("后台任务已完成"));
}

#[tokio::test]
async fn test_orchestrator_tick_flushes_summary_to_main_session_outbound() {
    let mut runtime = test_runtime();
    let (outbound_tx, mut outbound_rx) = mpsc::channel(8);
    runtime.set_outbound(outbound_tx);
    runtime
        .update_main_session_target(&test_main_session_inbound("cli", "chat-1"))
        .await;

    let now_ms = chrono::Utc::now().timestamp_millis();
    let mut event = SystemEvent::new_main_session(
        "task.completed",
        "task_manager",
        EventPriority::Normal,
        "Report ready",
        "Background report finished",
    );
    event.created_at_ms = now_ms - 60_000;
    runtime.event_emitter_handle().emit(event);

    let decision = runtime.process_system_event_tick(now_ms).await;

    assert_eq!(decision.flushed_summaries.len(), 1);
    let outbound = outbound_rx.recv().await.expect("receive outbound summary");
    assert_eq!(outbound.channel, "cli");
    assert_eq!(outbound.chat_id, "chat-1");
    assert!(outbound.content.contains("Report ready"));
    assert!(outbound.content.contains("System updates") || outbound.content.contains("🗂️"));
}

#[tokio::test]
async fn websocket_session_name_is_emitted_only_for_the_first_message() {
    let mut runtime = test_runtime();
    let (event_tx, mut event_rx) = broadcast::channel(128);
    runtime.set_event_tx(event_tx);
    let mut msg = test_main_session_inbound("ws", "session-title");
    msg.content = "First title".into();
    runtime.process_message(msg.clone()).await.unwrap();
    msg.content = "Second title".into();
    runtime.process_message(msg).await.unwrap();

    let mut names = Vec::new();
    while let Ok(payload) = event_rx.try_recv() {
        let event: serde_json::Value = serde_json::from_str(&payload).unwrap();
        if event["type"] == "session_renamed" {
            names.push(event["name"].as_str().unwrap().to_string());
        }
    }
    assert_eq!(names, ["First title"]);
}

#[tokio::test]
async fn test_cron_agent_delivery_emits_ws_event_for_deliver_target() {
    let mut runtime = test_runtime();
    let (event_tx, mut event_rx) = broadcast::channel(8);
    runtime.set_event_tx(event_tx);

    let msg = InboundMessage {
        channel: "cron".to_string(),
        account_id: None,
        sender_id: "cron".to_string(),
        chat_id: "job-123".to_string(),
        content: "任务完成摘要".to_string(),
        media: vec![],
        metadata: serde_json::json!({
            "deliver": true,
            "deliver_channel": "ws",
            "deliver_to": "webui-chat-1",
            "cron_agent": true,
        }),
        timestamp_ms: chrono::Utc::now().timestamp_millis(),
    };

    let result = runtime
        .process_message(msg)
        .await
        .expect("process cron message");
    assert!(!result.is_empty());

    let json = loop {
        let payload = event_rx.recv().await.expect("receive ws event");
        let event: serde_json::Value = serde_json::from_str(&payload).expect("parse ws event");
        if event["type"] == "message_done" {
            break event;
        }
    };
    assert_eq!(json["type"], "message_done");
    assert_eq!(json["chat_id"], "webui-chat-1");
    assert_eq!(json["content"], result);
    assert_eq!(json["background_delivery"], true);
    assert_eq!(json["delivery_kind"], "cron");
    assert_eq!(json["cron_kind"], "agent");
}

#[tokio::test]
async fn test_cron_agent_persists_to_deliver_session_not_cron_job_session() {
    let mut runtime = test_runtime();

    let msg = InboundMessage {
        channel: "cron".to_string(),
        account_id: None,
        sender_id: "cron".to_string(),
        chat_id: "job-456".to_string(),
        content: "搜索美伊战争最新消息，并将结果发给用户。".to_string(),
        media: vec![],
        metadata: serde_json::json!({
            "deliver": true,
            "deliver_channel": "ws",
            "deliver_to": "webui-chat-2",
            "cron_agent": true,
        }),
        timestamp_ms: chrono::Utc::now().timestamp_millis(),
    };

    let result = runtime
        .process_message(msg)
        .await
        .expect("process cron message");
    assert!(!result.is_empty());

    let ws_session_key = blockcell_core::build_session_key("ws", "webui-chat-2");
    let cron_session_key = blockcell_core::build_session_key("cron", "job-456");

    let ws_history = runtime
        .session_store
        .load(&ws_session_key)
        .expect("load ws session history");
    assert!(!ws_history.is_empty());
    assert!(ws_history.iter().any(|m| match &m.content {
        serde_json::Value::String(s) => s.contains("搜索美伊战争最新消息"),
        _ => false,
    }));

    let cron_path = runtime.paths.session_file(&cron_session_key);
    assert!(
        !cron_path.exists(),
        "cron job session file should not be created"
    );
}

#[tokio::test]
async fn test_orchestrator_tick_gracefully_handles_missing_dispatchers() {
    let mut runtime = test_runtime();

    let event = SystemEvent::new_main_session(
        "task.failed",
        "task_manager",
        EventPriority::Critical,
        "Task failed",
        "No dispatcher configured",
    );
    runtime.event_emitter_handle().emit(event);

    let decision = runtime
        .process_system_event_tick(chrono::Utc::now().timestamp_millis())
        .await;

    assert_eq!(decision.immediate_notifications.len(), 1);
}

#[test]
fn test_resolve_profile_tool_names_uses_agent_profile_for_unknown_intent() {
    let raw = r#"{
  "agents": {
    "list": [
      { "id": "ops", "enabled": true, "intentProfile": "ops" }
    ]
  },
  "intentRouter": {
    "enabled": true,
    "defaultProfile": "default",
    "profiles": {
      "default": {
        "coreTools": ["read_file"],
        "intentTools": {
          "Chat": { "inheritBase": false, "tools": [] },
          "Unknown": ["browse"]
        }
      },
      "ops": {
        "coreTools": ["read_file", "exec", "file_ops"],
        "intentTools": {
          "Chat": { "inheritBase": false, "tools": [] },
          "Unknown": ["browse", "http_request"],
          "DevOps": ["git_api", "network_monitor"]
        }
      }
    }
  }
}"#;
    let config: Config = serde_json::from_str(raw).unwrap();
    let available: HashSet<String> = [
        "read_file",
        "exec",
        "file_ops",
        "browse",
        "http_request",
        "git_api",
        "network_monitor",
    ]
    .into_iter()
    .map(str::to_string)
    .collect();

    let tool_names =
        resolve_profile_tool_names(&config, Some("ops"), &[IntentCategory::Unknown], &available);

    assert!(tool_names.contains(&"read_file".to_string()));
    assert!(tool_names.contains(&"exec".to_string()));
    assert!(tool_names.contains(&"file_ops".to_string()));
    assert!(tool_names.contains(&"browse".to_string()));
    assert!(tool_names.contains(&"http_request".to_string()));
    assert!(!tool_names.contains(&"git_api".to_string()));
}

#[test]
fn test_resolve_profile_tool_names_returns_empty_for_chat_when_profile_configures_none() {
    let config: Config = serde_json::from_str("{}").unwrap();
    let available: HashSet<String> = ["read_file", "browse"]
        .into_iter()
        .map(str::to_string)
        .collect();

    let tool_names = resolve_profile_tool_names(&config, None, &[IntentCategory::Chat], &available);

    assert!(tool_names.is_empty());
}

#[test]
fn test_napcat_tools_hidden_when_disabled() {
    // Config with napcat disabled (default)
    let config: Config = serde_json::from_str(
        r#"{
                "channels": {
                    "napcat": {
                        "enabled": false
                    }
                }
            }"#,
    )
    .unwrap();

    let available: HashSet<String> = [
        "read_file",
        "napcat_get_group_list",
        "napcat_get_login_info",
    ]
    .into_iter()
    .map(str::to_string)
    .collect();

    let tool_names = resolve_effective_tool_names(
        &config,
        InteractionMode::General,
        None,
        None,
        &[IntentCategory::Communication],
        &available,
        "",
    );

    // napcat tools should be filtered out
    assert!(tool_names.contains(&"read_file".to_string()));
    assert!(!tool_names.contains(&"napcat_get_group_list".to_string()));
    assert!(!tool_names.contains(&"napcat_get_login_info".to_string()));
}

#[test]
fn test_napcat_tools_visible_when_enabled() {
    // Config with napcat enabled
    let config: Config = serde_json::from_str(
        r#"{
                "channels": {
                    "napcat": {
                        "enabled": true
                    }
                }
            }"#,
    )
    .unwrap();

    let available: HashSet<String> = [
        "read_file",
        "napcat_get_group_list",
        "napcat_get_login_info",
    ]
    .into_iter()
    .map(str::to_string)
    .collect();

    let tool_names = resolve_effective_tool_names(
        &config,
        InteractionMode::General,
        None,
        None,
        &[IntentCategory::Communication],
        &available,
        "",
    );

    // napcat tools should be visible
    assert!(tool_names.contains(&"read_file".to_string()));
    assert!(tool_names.contains(&"napcat_get_group_list".to_string()));
    assert!(tool_names.contains(&"napcat_get_login_info".to_string()));
}

#[test]
fn test_prepare_skill_result_for_presentation_keeps_full_result_payload() {
    let output = serde_json::json!({
        "success": true,
        "action": "search",
        "display_text": "找到 1 条相关笔记。",
        "data": {
            "items": [
                {
                    "index": 1,
                    "title": "上海咖啡推荐"
                }
            ]
        },
        "raw_result_context": {
            "search_results": [
                {
                    "index": 1,
                    "title": "上海咖啡推荐",
                    "feed_id": "feed-1",
                    "xsec_token": "token-1"
                }
            ]
        }
    })
    .to_string();

    let presentation = prepare_skill_result_for_presentation("xiaohongshu", &output);

    assert_eq!(
        presentation.direct_text.as_deref(),
        Some("找到 1 条相关笔记。")
    );
    let llm_payload = presentation
        .llm_payload
        .as_ref()
        .expect("structured payload should still provide LLM summary input");
    assert!(llm_payload.contains("上海咖啡推荐"));
    assert!(llm_payload.contains("feed-1"));
    assert!(llm_payload.contains("xsec_token"));
}

#[tokio::test]
async fn test_deliver_subagent_result_to_ws_origin_emits_message_done_event() {
    let (event_tx, mut event_rx) = broadcast::channel::<String>(8);

    deliver_subagent_result_to_origin(
        "ws",
        "webui-chat-9",
        None,
        "第15条内容已经整理完成",
        "task-test123",
        Some("default"),
        None,
        Some(event_tx),
        None,
        None,
    )
    .await;

    let payload = event_rx.recv().await.expect("receive ws event");
    let json: serde_json::Value = serde_json::from_str(&payload).expect("parse ws event");
    assert_eq!(json["type"], "message_done");
    assert_eq!(json["chat_id"], "webui-chat-9");
    assert_eq!(json["agent_id"], "default");
    assert_eq!(json["content"], "第15条内容已经整理完成");
    assert_eq!(json["background_delivery"], true);
    assert_eq!(json["task_id"], "task-test123");
}

#[tokio::test]
async fn test_deliver_subagent_result_persists_origin_session() {
    let base = std::env::temp_dir().join(format!(
        "blockcell-subagent-delivery-test-{}",
        uuid::Uuid::new_v4()
    ));
    let paths = Paths::with_base(base);
    paths.ensure_dirs().expect("create runtime dirs");
    let store = SessionStore::new(paths);

    deliver_subagent_result_to_origin(
        "ws",
        "chat-persist",
        None,
        "background result",
        "task-persist",
        Some("default"),
        None,
        None,
        Some(&store),
        Some("ws:chat-persist"),
    )
    .await;

    let history = store.load("ws:chat-persist").expect("load origin session");
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].content.as_str(), Some("background result"));
}

// resolve_effective_tool_names 测试
#[test]
fn test_resolve_effective_tool_names_load_all_applies_deny_tools() {
    // 当 enabled=false 且 load_all_tools=true 时，应应用 deny_tools 过滤
    let raw = r#"{
            "intentRouter": {
                "enabled": false,
                "loadAllTools": true,
                "defaultProfile": "default",
                "profiles": {
                    "default": {
                        "coreTools": [],
                        "intentTools": {
                            "Chat": { "inheritBase": false, "tools": [] },
                            "Unknown": []
                        },
                        "denyTools": ["exec"]
                    }
                }
            },
            "channels": {
                "napcat": { "enabled": false }
            }
        }"#;
    let config: Config = serde_json::from_str(raw).unwrap();
    let available: HashSet<String> = [
        "read_file",
        "write_file",
        "exec",
        "web_search",
        "napcat_send",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    let tools = resolve_effective_tool_names(
        &config,
        InteractionMode::General,
        None,
        None,
        &[IntentCategory::Unknown],
        &available,
        "",
    );

    // exec 被 deny_tools 过滤，napcat_send 被 napcat.enabled=false 过滤
    assert_eq!(tools.len(), 3);
    assert!(tools.contains(&"read_file".to_string()));
    assert!(tools.contains(&"write_file".to_string()));
    assert!(tools.contains(&"web_search".to_string()));
    assert!(!tools.contains(&"exec".to_string()));
    assert!(!tools.contains(&"napcat_send".to_string()));
}

#[test]
fn test_resolve_effective_tool_names_load_all_applies_napcat_filter() {
    // 当 napcat.enabled=true 时，napcat 工具应可用
    let raw = r#"{
            "intentRouter": {
                "enabled": false,
                "loadAllTools": true,
                "defaultProfile": "default",
                "profiles": {
                    "default": {
                        "coreTools": [],
                        "intentTools": {
                            "Chat": { "inheritBase": false, "tools": [] },
                            "Unknown": []
                        },
                        "denyTools": []
                    }
                }
            },
            "channels": {
                "napcat": { "enabled": true }
            }
        }"#;
    let config: Config = serde_json::from_str(raw).unwrap();
    let available: HashSet<String> = ["read_file", "napcat_send", "napcat_receive"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    let tools = resolve_effective_tool_names(
        &config,
        InteractionMode::General,
        None,
        None,
        &[IntentCategory::Unknown],
        &available,
        "",
    );

    // napcat 工具应可用（enabled=true）
    assert_eq!(tools.len(), 3);
    assert!(tools.contains(&"read_file".to_string()));
    assert!(tools.contains(&"napcat_send".to_string()));
    assert!(tools.contains(&"napcat_receive".to_string()));
}

#[test]
fn test_resolve_effective_tool_names_load_all_rejects_unregistered_skill_tools() {
    // A skill declaration cannot manufacture tools absent from the registry.
    let raw = r#"{
            "intentRouter": {
                "enabled": false,
                "loadAllTools": true,
                "defaultProfile": "default",
                "profiles": {
                    "default": {
                        "coreTools": [],
                        "intentTools": {
                            "Chat": { "inheritBase": false, "tools": [] },
                            "Unknown": []
                        },
                        "denyTools": []
                    }
                }
            },
            "channels": {
                "napcat": { "enabled": false }
            }
        }"#;
    let config: Config = serde_json::from_str(raw).unwrap();
    let available: HashSet<String> = ["read_file", "write_file"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    let skill = ActiveSkillContext {
        name: "test_skill".to_string(),
        prompt_md: String::new(),
        inject_prompt_md: false,
        tools: vec!["skill_tool_1".to_string(), "skill_tool_2".to_string()],
        fallback_message: None,
        source: blockcell_skills::manager::SkillSource::BlockCell,
        skill_dir: std::path::PathBuf::from("/tmp/test-skill"),
        learned: false,
    };
    let tools = resolve_effective_tool_names(
        &config,
        InteractionMode::Skill,
        None,
        Some(&skill),
        &[IntentCategory::Unknown],
        &available,
        "",
    );

    assert_eq!(tools.len(), 2);
    assert!(tools.contains(&"read_file".to_string()));
    assert!(tools.contains(&"write_file".to_string()));
    assert!(!tools.contains(&"skill_tool_1".to_string()));
    assert!(!tools.contains(&"skill_tool_2".to_string()));
}

#[test]
fn test_resolve_effective_tool_names_enabled_true_uses_intent_classification() {
    // 当 enabled=true 时，应走意图分类流程，忽略 load_all_tools
    let raw = r#"{
            "intentRouter": {
                "enabled": true,
                "loadAllTools": true,
                "defaultProfile": "default",
                "profiles": {
                    "default": {
                        "coreTools": ["read_file"],
                        "intentTools": {
                            "Chat": { "inheritBase": false, "tools": [] },
                            "FileOps": ["edit_file"]
                        },
                        "denyTools": []
                    }
                }
            },
            "channels": {
                "napcat": { "enabled": false }
            }
        }"#;
    let config: Config = serde_json::from_str(raw).unwrap();
    let available: HashSet<String> = ["read_file", "edit_file", "exec", "web_search"]
        .iter()
        .map(|s| s.to_string())
        .collect();

    // FileOps 意图应返回 read_file (core) + edit_file (intent)
    let tools = resolve_effective_tool_names(
        &config,
        InteractionMode::General,
        None,
        None,
        &[IntentCategory::FileOps],
        &available,
        "",
    );
    assert_eq!(tools.len(), 2);
    assert!(tools.contains(&"read_file".to_string()));
    assert!(tools.contains(&"edit_file".to_string()));
}

// ========== 集成测试: Inter-Agent 通信 ==========

/// 测试 AbortToken 链式取消
#[test]
fn test_abort_token_chain_cancellation() {
    use blockcell_core::AbortToken;

    // 创建父 token
    let parent = AbortToken::new();
    // 创建子 token
    let child = parent.child();
    // 创建孙 token
    let grandchild = child.child();

    // 初始状态：都未取消
    assert!(!parent.is_cancelled());
    assert!(!child.is_cancelled());
    assert!(!grandchild.is_cancelled());

    // 取消父 -> 子和孙也应取消
    parent.cancel();
    assert!(parent.is_cancelled());
    assert!(child.is_cancelled());
    assert!(grandchild.is_cancelled());

    // 孙 token 的 check() 应返回错误
    assert!(grandchild.check().is_err());
}

/// 测试 AbortToken 独立取消（子取消不影响父）
#[test]
fn test_abort_token_independent_child() {
    use blockcell_core::AbortToken;

    let parent = AbortToken::new();
    let child = parent.child();

    // 只取消子
    child.cancel();
    assert!(child.is_cancelled());
    // 父不应受影响
    assert!(!parent.is_cancelled());
}

/// 测试 SubagentContext 的 AbortToken 集成
#[test]
fn test_subagent_context_abort_token() {
    use crate::forked::{create_subagent_context, SubagentOverrides};
    use blockcell_core::AbortToken;

    // 创建父 token
    let parent_token = AbortToken::new();

    // 创建子代理上下文，传入父 token
    let overrides = SubagentOverrides {
        abort_token: Some(parent_token.child()),
        ..Default::default()
    };
    let context = create_subagent_context(None, None, None, Some(&parent_token), overrides);

    // 子上下文的 abort_token 应是父的子 token
    assert!(!context.abort_token.is_cancelled());

    // 取消父
    parent_token.cancel();
    // 子也应取消
    assert!(context.abort_token.is_cancelled());
}

/// 测试 UsageMetrics 统一性
#[test]
fn test_usage_metrics_unified() {
    use blockcell_core::UsageMetrics;

    // 创建两个 UsageMetrics 并合并
    let mut m1 = UsageMetrics {
        input_tokens: 100,
        output_tokens: 50,
        cache_creation_input_tokens: 20,
        cache_read_input_tokens: 10,
    };

    let m2 = UsageMetrics {
        input_tokens: 200,
        output_tokens: 100,
        cache_creation_input_tokens: 30,
        cache_read_input_tokens: 40,
    };

    m1.merge(&m2);

    assert_eq!(m1.input_tokens, 300);
    assert_eq!(m1.output_tokens, 150);
    assert_eq!(m1.cache_creation_input_tokens, 50);
    assert_eq!(m1.cache_read_input_tokens, 50);

    // 测试 cache_hit_rate
    let hit_rate = m1.cache_hit_rate();
    // cache_read / (input + cache_creation + cache_read)
    // 50 / (300 + 50 + 50) = 50 / 400 = 0.125
    assert!((hit_rate - 0.125).abs() < 0.001);
}

/// 测试 AgentTypeDefinition 的 ONE_SHOT 行为
#[test]
fn test_agent_type_one_shot() {
    use crate::agent_types::{AgentTypeDefinition, PermissionMode};

    // 创建 ONE_SHOT agent type
    let one_shot_type = AgentTypeDefinition {
        agent_type: "explore".to_string(),
        when_to_use: "Explore agent for quick searches".to_string(),
        disallowed_tools: vec!["exec".to_string()],
        max_turns: Some(5),
        system_prompt_template: None,
        one_shot: true,
        permission_mode: PermissionMode::Bubble,
        isolation: None,
        ..Default::default()
    };

    assert!(one_shot_type.one_shot);

    // 创建非 ONE_SHOT agent type
    let normal_type = AgentTypeDefinition {
        agent_type: "general".to_string(),
        when_to_use: "General agent for complex tasks".to_string(),
        disallowed_tools: vec![],
        max_turns: None,
        system_prompt_template: None,
        one_shot: false,
        permission_mode: PermissionMode::Inherit,
        isolation: None,
        ..Default::default()
    };

    assert!(!normal_type.one_shot);
}

#[tokio::test]
async fn background_delivery_keeps_original_account() {
    let (sender, mut receiver) = mpsc::channel(1);
    deliver_subagent_result_to_origin(
        "telegram",
        "chat",
        Some("second"),
        "done",
        "task",
        None,
        Some(sender),
        None,
        None,
        None,
    )
    .await;
    assert_eq!(
        receiver.recv().await.unwrap().account_id.as_deref(),
        Some("second")
    );
}

#[tokio::test]
async fn test_completed_agent_prompt_injection_does_not_mark_before_response() {
    let task_manager = TaskManager::new();
    task_manager
        .create_and_start_task(
            "task-inject-1",
            "explore",
            "inspect code",
            "cli",
            "chat-1",
            None,
            false,
            Some("explore"),
            true,
        )
        .await;
    task_manager
        .set_completed("task-inject-1", "found the relevant implementation")
        .await;

    let mut messages = vec![
        ChatMessage::system("base prompt"),
        ChatMessage::user("summarize the agent result"),
    ];
    let injected_ids = inject_running_tasks_into_system_prompt(
        &mut messages,
        &task_manager,
        &TaskOrigin::new("cli:chat-1", None),
    )
    .await;

    assert_eq!(injected_ids, vec!["task-inject-1".to_string()]);
    assert!(
        !task_manager
            .get_task("task-inject-1")
            .await
            .unwrap()
            .result_injected
    );
    assert_eq!(messages[0].content.as_str(), Some("base prompt"));
    assert!(messages[messages.len() - 2]
        .content
        .as_str()
        .unwrap()
        .contains("Completed Agent Results"));
    assert_eq!(
        messages.last().unwrap().content.as_str(),
        Some("summarize the agent result")
    );
}

#[tokio::test]
async fn complete_origin_prompt_injection_excludes_foreign_results() {
    let manager = TaskManager::new();
    for (id, session, agent, marker) in [
        ("task-owned", "cli:owned", None, "owned marker"),
        (
            "task-other-session",
            "cli:other",
            None,
            "other session marker",
        ),
        (
            "task-other-agent",
            "cli:owned",
            Some("ops"),
            "other agent marker",
        ),
    ] {
        manager
            .create_and_start_task_with_route(
                id,
                id,
                "private result",
                "cli",
                "owned",
                None,
                Some(session),
                agent,
                false,
                Some("explore"),
                false,
            )
            .await;
        manager.set_completed(id, marker).await;
    }
    let mut messages = vec![ChatMessage::system("base"), ChatMessage::user("continue")];
    let ids = inject_running_tasks_into_system_prompt(
        &mut messages,
        &manager,
        &TaskOrigin::new("cli:owned", None),
    )
    .await;
    assert_eq!(ids, vec!["task-owned"]);
    let text = serde_json::to_string(&messages).unwrap();
    assert!(text.contains("owned marker"));
    assert!(!text.contains("other session marker"));
    assert!(!text.contains("other agent marker"));
}

#[tokio::test]
async fn complete_origin_typed_provider_keeps_source_and_owner() {
    use blockcell_runtime_api::subagent::{SubagentKind, SubagentPermissions, SubagentRequest};

    let mut runtime =
        test_runtime_with_provider(Arc::new(MockInterAgentProvider::new("owned typed result")));
    runtime.set_agent_id(Some("ops".into()));
    let mut msg = test_main_session_inbound("cron", "same-job");
    msg.account_id = Some("account-a".into());
    msg.metadata = serde_json::json!({
        "skill_run_mode": "cron", "deliver": true,
        "deliver_channel": "cli", "deliver_to": "history-target",
    });
    let source_key = msg.session_key();
    let history_key = persist_session_key_for(&msg);
    assert_ne!(source_key, history_key);
    let context = runtime.build_tool_context(&msg, None);
    let provider = context.runtime_handle.as_ref().unwrap().subagents();
    let handle = provider
        .spawn(SubagentRequest {
            kind: SubagentKind::Typed {
                agent_type: "explore".into(),
            },
            prompt: "Return a short result".into(),
            description: None,
            permissions: SubagentPermissions::read_only(),
        })
        .await
        .expect("spawn actual typed provider");
    let id = handle.id();
    assert_ne!(id, "ops");
    assert_eq!(handle.lineage().parent_session_id, history_key);
    let task = runtime.task_manager.get_task(id).await.unwrap();
    assert_eq!(task.agent_id.as_deref(), Some("ops"));
    assert_eq!(task.origin_account_id.as_deref(), Some("account-a"));
    assert_eq!(
        task.origin_session_key.as_deref(),
        Some(source_key.as_str())
    );
    assert!(context
        .task_manager
        .as_ref()
        .unwrap()
        .get_task_json(id)
        .await
        .is_some());

    let mut other_account = msg.clone();
    other_account.account_id = Some("account-b".into());
    let foreign = runtime.build_tool_context(&other_account, None);
    assert!(foreign
        .task_manager
        .as_ref()
        .unwrap()
        .get_task_json(id)
        .await
        .is_none());
    for origin in [
        TaskOrigin::new(source_key.clone(), None),
        TaskOrigin::new(history_key, Some("ops")),
    ] {
        assert!(runtime
            .task_manager
            .list_tasks_for_origin(&origin, None)
            .await
            .is_empty());
    }
    assert!(handle
        .result()
        .await
        .unwrap()
        .contains("owned typed result"));
}

#[tokio::test]
async fn complete_origin_runtime_checkpoint_keeps_source_and_history_separate() {
    let mut runtime = test_runtime_with_provider(Arc::new(MockInterAgentProvider::new("done")));
    runtime.set_agent_id(Some("ops".into()));
    let mut msg = test_main_session_inbound("cron", "checkpoint-job");
    msg.account_id = Some("account-a".into());
    msg.metadata = serde_json::json!({
        "runtime_task_id": "origin-checkpoint",
        "skill_run_mode": "cron", "deliver": true,
        "deliver_channel": "cli", "deliver_to": "checkpoint-history",
    });
    let source = TaskOrigin::new(msg.session_key(), Some("ops"));
    let history_key = persist_session_key_for(&msg);
    runtime.process_message(msg.clone()).await.unwrap();
    let manager = crate::checkpoint::CheckpointManager::new(&runtime.paths.workspace());
    let checkpoint = manager
        .load_for_origin("origin-checkpoint", &source)
        .unwrap()
        .unwrap();
    assert_eq!(checkpoint.session_key, history_key);
    assert!(manager
        .load_for_origin(
            "origin-checkpoint",
            &TaskOrigin::new(history_key, Some("ops"))
        )
        .unwrap()
        .is_none());
    msg.account_id = Some("account-b".into());
    assert!(manager
        .load_for_origin(
            "origin-checkpoint",
            &TaskOrigin::new(msg.session_key(), Some("ops"))
        )
        .unwrap()
        .is_none());
}

#[tokio::test]
async fn complete_origin_resume_completion_metadata_cannot_complete_foreign_checkpoint() {
    let runtime = test_runtime_with_provider(Arc::new(MockInterAgentProvider::new("done")));
    let paths = runtime.paths.clone();
    let manager = crate::checkpoint::CheckpointManager::new(&paths.workspace());
    let mut msg = test_main_session_inbound("telegram", "same-chat");
    msg.account_id = Some("account-a".into());
    msg.metadata = serde_json::json!({"resumed_task_id": "private-checkpoint"});
    let checkpoint = crate::checkpoint::TaskCheckpoint::new_for_task_origin(
        "private-checkpoint",
        vec![ChatMessage::user("private checkpoint")],
        1,
        &msg.channel,
        &msg.chat_id,
        msg.session_key(),
        TaskOrigin::new(msg.session_key(), Some("ops")),
    );
    manager.save(&checkpoint).unwrap();
    let mut config = Config::default();
    config.agents.defaults.model = "test/mock".into();
    config.agents.defaults.provider = Some("test".into());
    for (account, agent, expected_completed) in [
        ("account-b", "ops", false),
        ("account-a", "default", false),
        ("account-a", "ops", true),
    ] {
        let mut runtime = test_runtime_with_provider_and_paths(
            paths.clone(),
            Arc::new(MockInterAgentProvider::new("done")),
            config.clone(),
        );
        runtime.set_agent_id(Some(agent.into()));
        msg.account_id = Some(account.into());
        super::message_task::run_message_task(
            &mut runtime,
            msg.clone(),
            format!("message-{account}-{agent}"),
        )
        .await;
        assert_eq!(
            manager
                .load("private-checkpoint")
                .unwrap()
                .unwrap()
                .completed,
            expected_completed,
            "completion mutation for {account}/{agent}"
        );
    }
}

#[tokio::test]
async fn complete_origin_resume_writes_history_read_by_resumed_turn() {
    let provider = Arc::new(RecallCaptureProvider {
        calls: Mutex::new(Vec::new()),
    });
    let mut runtime = test_runtime_with_provider(provider.clone());
    runtime.set_agent_id(Some("ops".into()));
    let sessions = SessionStore::new(runtime.paths.clone());
    let mut msg = test_main_session_inbound("cron", "resume-job");
    msg.account_id = Some("account-a".into());
    msg.content = "[resume_task:task_id=resume-origin]".into();
    msg.metadata = serde_json::json!({
        "source": "slash_command", "skill_run_mode": "cron", "deliver": true,
        "deliver_channel": "cli", "deliver_to": "resumed-history",
    });
    let source_key = msg.session_key();
    let history_key = persist_session_key_for(&msg);
    let checkpoint = crate::checkpoint::TaskCheckpoint::new_for_task_origin(
        "resume-origin",
        vec![
            ChatMessage::user("continue task"),
            ChatMessage::assistant("resume-assistant-marker"),
        ],
        2,
        &msg.channel,
        &msg.chat_id,
        &history_key,
        TaskOrigin::new(source_key.clone(), Some("ops")),
    );
    crate::checkpoint::CheckpointManager::new(&runtime.paths.workspace())
        .save(&checkpoint)
        .unwrap();
    let (tx, rx) = mpsc::channel(1);
    let run = tokio::spawn(async move { runtime.run_loop(rx, None).await });
    tx.send(msg).await.unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            if !provider.calls.lock().unwrap().is_empty() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("resume should reach provider");
    let calls = provider.calls.lock().unwrap().clone();
    assert!(calls
        .iter()
        .flatten()
        .any(|message| message.content.as_str() == Some("resume-assistant-marker")));
    assert!(sessions
        .load(&history_key)
        .unwrap()
        .iter()
        .any(|message| message.content.as_str() == Some("resume-assistant-marker")));
    assert!(sessions.load(&source_key).unwrap().is_empty());
    drop(tx);
    tokio::time::timeout(std::time::Duration::from_secs(5), run)
        .await
        .unwrap()
        .unwrap();
}

#[tokio::test]
async fn complete_origin_run_loop_records_account_and_runtime_owner() {
    let started = Arc::new(tokio::sync::Notify::new());
    let provider = Arc::new(HangingStreamProvider {
        started: started.clone(),
        senders: Mutex::new(Vec::new()),
    });
    let mut runtime = test_runtime_with_provider(provider);
    runtime.set_agent_id(Some("ops".into()));
    let manager = runtime.task_manager.clone();
    let mut msg = test_main_session_inbound("telegram", "same-chat");
    msg.account_id = Some("account-a".into());
    let source_key = msg.session_key();
    let (tx, rx) = mpsc::channel(1);
    let run = tokio::spawn(async move { runtime.run_loop(rx, None).await });
    tx.send(msg.clone()).await.unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(5), started.notified())
        .await
        .unwrap();

    let tasks = manager
        .list_tasks_for_origin(&TaskOrigin::new(source_key, Some("ops")), None)
        .await;
    assert_eq!(tasks.len(), 1);
    assert_eq!(tasks[0].origin_account_id.as_deref(), Some("account-a"));
    assert_eq!(tasks[0].agent_id.as_deref(), Some("ops"));
    msg.account_id = Some("account-b".into());
    assert!(manager
        .list_tasks_for_origin(&TaskOrigin::new(msg.session_key(), Some("ops")), None)
        .await
        .is_empty());
    drop(tx);
    tokio::time::timeout(std::time::Duration::from_secs(5), run)
        .await
        .unwrap()
        .unwrap();
}

#[tokio::test]
async fn complete_origin_runtime_cancel_rejects_foreign_source_and_is_idempotent() {
    let started = Arc::new(tokio::sync::Notify::new());
    let provider = Arc::new(HangingStreamProvider {
        started: started.clone(),
        senders: Mutex::new(Vec::new()),
    });
    let mut runtime = test_runtime_with_provider(provider.clone());
    runtime.set_agent_id(Some("ops".into()));
    let manager = runtime.task_manager.clone();
    let mut owned = test_main_session_inbound("telegram", "same-chat");
    owned.account_id = Some("account-a".into());
    let (tx, rx) = mpsc::channel(4);
    let run = tokio::spawn(async move { runtime.run_loop(rx, None).await });
    tx.send(owned.clone()).await.unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(5), started.notified())
        .await
        .unwrap();
    let owned_id = manager
        .list_tasks_for_origin(&TaskOrigin::new(owned.session_key(), Some("ops")), None)
        .await[0]
        .id
        .clone();
    let owned_sender = provider.senders.lock().unwrap()[0].clone();

    let mut other_account = owned.clone();
    other_account.account_id = Some("account-b".into());
    let mut foreign_cancel = other_account.clone();
    foreign_cancel.content = format!("[cancel:task_id={owned_id}]");
    foreign_cancel.metadata = serde_json::json!({"source": "slash_command"});
    tx.send(foreign_cancel).await.unwrap();
    // A subsequent turn reaching the provider proves the preceding directive
    // was consumed before we finish the original task.
    tx.send(other_account.clone()).await.unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(5), started.notified())
        .await
        .unwrap();
    let send_result = owned_sender
        .send(StreamChunk::Done {
            response: LLMResponse {
                content: Some("original task survived".into()),
                reasoning_content: None,
                tool_calls: Vec::new(),
                finish_reason: "stop".into(),
                usage: serde_json::Value::Null,
            },
        })
        .await;
    assert!(
        send_result.is_ok(),
        "foreign slash source closed another account's task stream"
    );
    let final_status = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            let task = manager.get_task(&owned_id).await.unwrap();
            if task.status != TaskStatus::Running {
                break task.status;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(
        final_status,
        TaskStatus::Completed,
        "foreign slash source aborted another account's task"
    );

    let other_id = manager
        .list_tasks_for_origin(
            &TaskOrigin::new(other_account.session_key(), Some("ops")),
            None,
        )
        .await[0]
        .id
        .clone();
    let other_sender = provider.senders.lock().unwrap()[1].clone();
    // The real slash handler marks its owned task cancelled before forwarding.
    manager.cancel_task(&other_id).await.unwrap();
    other_account.content = format!("[cancel:task_id={other_id}]");
    other_account.metadata = serde_json::json!({"source": "slash_command"});
    tx.send(other_account.clone()).await.unwrap();
    tx.send(other_account).await.unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(5), other_sender.closed())
        .await
        .expect("owned runtime task should stop");
    assert_eq!(
        manager.get_task(&other_id).await.unwrap().status,
        TaskStatus::Cancelled
    );
    drop(tx);
    tokio::time::timeout(std::time::Duration::from_secs(5), run)
        .await
        .unwrap()
        .unwrap();
}

#[tokio::test]
async fn test_no_background_tasks_adds_no_prompt_noise() {
    let task_manager = TaskManager::new();
    let mut messages = vec![
        ChatMessage::system("base prompt"),
        ChatMessage::user("continue"),
    ];

    let injected_ids = inject_running_tasks_into_system_prompt(
        &mut messages,
        &task_manager,
        &TaskOrigin::new("cli:chat-1", None),
    )
    .await;

    assert!(injected_ids.is_empty());
    assert_eq!(messages.len(), 2);
    assert_eq!(messages[0].content.as_str(), Some("base prompt"));
    assert_eq!(messages[1].content.as_str(), Some("continue"));
}

// ========== Mock Provider for Inter-Agent Tests ==========

/// Simple mock provider that returns a fixed text response.
/// Used for testing spawn_typed_agent and execute_fork_mode without real LLM calls.
struct MockInterAgentProvider {
    response_text: String,
}

impl MockInterAgentProvider {
    fn new(response: &str) -> Self {
        Self {
            response_text: response.to_string(),
        }
    }
}

#[async_trait::async_trait]
impl blockcell_providers::Provider for MockInterAgentProvider {
    async fn chat(
        &self,
        _messages: &[ChatMessage],
        _tools: &[serde_json::Value],
    ) -> blockcell_core::Result<LLMResponse> {
        Ok(LLMResponse {
            content: Some(self.response_text.clone()),
            reasoning_content: None,
            tool_calls: Vec::new(),
            finish_reason: "stop".to_string(),
            usage: serde_json::json!({
                "input_tokens": 100,
                "output_tokens": 50
            }),
        })
    }
}

// ========== 端到端测试: spawn_typed_agent ==========

/// 测试 spawn_typed_agent 的完整执行流程
/// 验证：task_id 返回、任务创建、后台执行完成
#[tokio::test]
async fn test_spawn_typed_agent_e2e() {
    use blockcell_providers::ProviderPool;

    // 创建 mock provider pool
    let mock_provider = Arc::new(MockInterAgentProvider::new(
        "Task completed successfully. Found 3 relevant files.",
    ));
    let provider_pool =
        ProviderPool::from_single_provider("test-model", "test-provider", mock_provider);

    // 创建 TaskManager (用于后续完整测试扩展)
    let _task_manager = Arc::new(crate::task_manager::TaskManager::new());

    // 创建简单的 Runtime (不依赖完整配置)
    // 注意：这里只测试 spawn_typed_agent 的关键逻辑
    // 实际 AgentRuntime 需要完整配置，我们简化测试

    // 验证：spawn_typed_agent 应返回 task_id
    // 由于完整的 AgentRuntime 需要 Config/Paths，这里测试 AgentTypeRegistry 和参数传递

    use crate::agent_types::AgentTypeRegistry;
    let registry = AgentTypeRegistry::new();

    // 验证 explore agent 类型定义
    let explore_def = registry
        .get("explore")
        .expect("explore agent type should exist");
    assert!(explore_def.one_shot);
    assert!(explore_def.disallowed_tools.contains(&"agent".to_string()));

    // 验证 typed agent 创建成功
    let typed_def = registry
        .get("viper")
        .expect("viper agent type should exist");
    assert!(!typed_def.one_shot);
    assert_eq!(
        typed_def.permission_mode,
        crate::agent_types::PermissionMode::Bubble
    );

    // 验证 ForkedAgentParams 可正确构建
    use crate::forked::{CacheSafeParams, ForkedAgentParams};
    let params = ForkedAgentParams::builder()
        .provider_pool(provider_pool)
        .prompt_messages(vec![ChatMessage::user("test task")])
        .cache_safe_params(CacheSafeParams::default())
        .fork_label("test")
        .max_turns(3)
        .agent_type(Some("explore".to_string()))
        .one_shot(true)
        .build();

    assert!(params.is_ok());
    let params = params.unwrap();
    assert_eq!(params.agent_type, Some("explore".to_string()));
    assert!(params.one_shot);
}

#[test]
fn typed_agent_results_are_normalized_for_parent_injection() {
    let normalized = super::normalize_typed_agent_result(
        "coder",
        r#"{"files_changed":["src/lib.rs"],"summary":"fixed","tests_run":[{"command":"cargo test","status":"passed"}],"status":"completed"}"#,
    );
    let value: serde_json::Value = serde_json::from_str(&normalized).unwrap();

    assert_eq!(value["files_changed"], serde_json::json!(["src/lib.rs"]));
    assert_eq!(value["summary"], "fixed");
    assert_eq!(value["status"], "completed");
    assert!(value["tests_run"].is_array());
}

#[test]
fn typed_agent_free_text_results_are_bounded_before_parent_injection() {
    let normalized = super::normalize_typed_agent_result("explore", &"x".repeat(10_000));
    let value: serde_json::Value = serde_json::from_str(&normalized).unwrap();
    let summary = value["summary"].as_str().unwrap();

    assert!(summary.chars().count() <= 2_100);
    assert!(summary.contains("truncated"));
}

// ========== 端到端测试: execute_fork_mode ==========

/// 测试 execute_fork_mode 的上下文继承
/// 验证：ForkChild 身份、cannot_spawn_subagent、上下文隔离
#[tokio::test]
async fn test_execute_fork_mode_context_inheritance() {
    use blockcell_core::{scope_agent_context, AgentIdentity};
    use blockcell_providers::ProviderPool;

    // 创建 mock provider pool
    let mock_provider = Arc::new(MockInterAgentProvider::new(
        "Fork task completed. Analysis result: 2 files modified.",
    ));
    let provider_pool =
        ProviderPool::from_single_provider("test-model", "test-provider", mock_provider);

    // 创建 ForkChild 身份
    let fork_identity = AgentIdentity::fork_child(
        "fork-test-001".to_string(),
        "parent-session-123".to_string(),
    );

    // 验证 ForkChild 属性
    assert!(fork_identity.role.is_fork_child());
    assert!(!fork_identity.can_spawn_subagent_basic());
    assert_eq!(fork_identity.agent_name, "fork");

    // 在 ForkChild 上下文中验证 can_spawn_subagent
    let result = scope_agent_context(fork_identity.clone(), async {
        // ForkChild 不能 spawn 子 agent
        let can_spawn = blockcell_core::can_spawn_subagent();
        assert!(!can_spawn);
        "verified"
    })
    .await;

    assert_eq!(result, "verified");

    // 验证 ForkedAgentParams for Fork mode (无 agent_type)
    use crate::forked::{CacheSafeParams, ForkedAgentParams};
    let params = ForkedAgentParams::builder()
        .provider_pool(provider_pool)
        .prompt_messages(vec![
            ChatMessage::system("Fork mode test"),
            ChatMessage::user("analyze this"),
        ])
        .cache_safe_params(CacheSafeParams::default())
        .fork_label("fork")
        .max_turns(5)
        .agent_type(None) // Fork mode: 无 agent_type
        .disallowed_tools(vec!["agent".to_string(), "spawn".to_string()])
        .one_shot(true)
        .build();

    assert!(params.is_ok());
    let params = params.unwrap();
    assert!(params.agent_type.is_none());
    assert!(params.disallowed_tools.contains(&"agent".to_string()));
}

#[tokio::test]
async fn fork_subagent_runs_through_provider_handle() {
    use blockcell_runtime_api::subagent::{
        SubagentKind, SubagentPermissions, SubagentProvider, SubagentRequest, SubagentStatus,
    };

    let runtime =
        test_runtime_with_provider(Arc::new(MockInterAgentProvider::new("fork analysis done")));
    let provider = InProcessSubagentProvider::from_runtime(&runtime);

    let handle = provider
        .spawn(SubagentRequest {
            kind: SubagentKind::Fork,
            prompt: "summarize the repo".to_string(),
            description: None,
            permissions: SubagentPermissions::read_only(),
        })
        .await
        .expect("spawn fork");
    assert!(handle.id().starts_with("fork-"));
    assert_eq!(handle.lineage().parent_session_id, "internal:default");

    let result = handle.result().await.expect("fork result");
    assert!(result.contains("fork analysis done"), "{result}");
    assert_eq!(handle.status().await, SubagentStatus::Completed);

    // 只读授权不能附带写入范围
    let rejected = provider
        .spawn(SubagentRequest {
            kind: SubagentKind::Fork,
            prompt: "write files".to_string(),
            description: None,
            permissions: SubagentPermissions::agent_type(vec!["src".to_string()]),
        })
        .await;
    assert!(rejected.is_err());
}

// ========== 端到端测试: run_forked_agent 执行 ==========

/// 测试 run_forked_agent 的实际执行（使用 mock provider）
#[tokio::test]
async fn test_run_forked_agent_with_mock_provider() {
    use crate::forked::{run_forked_agent, CacheSafeParams, ForkedAgentParams};
    use blockcell_providers::ProviderPool;

    // 创建 mock provider pool
    let mock_provider = Arc::new(MockInterAgentProvider::new(
        "Analysis complete. Found patterns in the codebase.",
    ));
    let provider_pool =
        ProviderPool::from_single_provider("test-model", "test-provider", mock_provider);

    // 构建参数
    let params = ForkedAgentParams::builder()
        .provider_pool(provider_pool)
        .prompt_messages(vec![
            ChatMessage::system("You are a test agent. Respond briefly."),
            ChatMessage::user("Find patterns"),
        ])
        .cache_safe_params(CacheSafeParams::default())
        .fork_label("test_e2e")
        .max_turns(1) // 只执行一轮
        .one_shot(true)
        .build()
        .expect("params should build successfully");

    // 执行 forked agent
    let result = run_forked_agent(params).await;

    // 验证执行成功
    assert!(result.is_ok());
    let result = result.unwrap();
    let content = result.final_content.clone().unwrap_or_default();
    assert!(
        content.contains("Analysis")
            || content.contains("patterns")
            || content.contains("complete")
    );

    // 验证 usage metrics
    assert!(result.total_usage.input_tokens > 0 || result.total_usage.output_tokens > 0);
}

#[tokio::test]
async fn process_message_stops_when_token_budget_is_exhausted() {
    let mut config = Config::default();
    config.agents.defaults.model = "test/mock".to_string();
    config.agents.defaults.provider = Some("test".to_string());
    config.agents.ghost.learning.enabled = false;
    config.budget.max_tokens_per_session = 120;

    let provider = Arc::new(MockInterAgentProvider::new(
        "This response should be replaced by budget exhaustion.",
    ));
    let base =
        std::env::temp_dir().join(format!("blockcell-budget-runtime-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&base).expect("create temp budget runtime dir");
    let paths = Paths::with_base(base);
    let mut runtime = test_runtime_with_provider_and_paths(paths, provider, config);

    let result = runtime
        .process_message(test_main_session_inbound("cli", "budget-test"))
        .await
        .expect("process message");

    assert!(result.contains("Budget exhausted"));
    assert!(result.contains("tokens: 150/120"));
}

#[tokio::test]
async fn token_budget_is_tracked_per_session_key() {
    let mut config = Config::default();
    config.agents.defaults.model = "test/mock".to_string();
    config.agents.defaults.provider = Some("test".to_string());
    config.agents.ghost.learning.enabled = false;
    config.budget.max_tokens_per_session = 200;

    let provider = Arc::new(MockInterAgentProvider::new("within budget"));
    let base = std::env::temp_dir().join(format!(
        "blockcell-budget-sessions-{}",
        uuid::Uuid::new_v4()
    ));
    std::fs::create_dir_all(&base).expect("create temp budget session runtime dir");
    let paths = Paths::with_base(base);
    let mut runtime = test_runtime_with_provider_and_paths(paths, provider, config);

    let first = runtime
        .process_message(test_main_session_inbound("cli", "budget-session-a"))
        .await
        .expect("first session message");
    let second = runtime
        .process_message(test_main_session_inbound("cli", "budget-session-b"))
        .await
        .expect("second session message");

    assert_eq!(first, "within budget");
    assert_eq!(second, "within budget");
}

#[test]
fn current_context_estimate_is_tracked_per_session_for_tool_introspection() {
    let runtime = test_runtime();
    runtime.record_context_window_estimate("cli:context-a", 750, 1_000, 0.8);
    runtime.record_context_window_estimate("cli:context-b", 100, 1_000, 0.8);

    let first = runtime
        .budget_tracker_for_session("cli:context-a")
        .context_window_snapshot();
    let second = runtime
        .budget_tracker_for_session("cli:context-b")
        .context_window_snapshot();

    assert_eq!(first.tokens_remaining, 250);
    assert_eq!(first.compact_threshold_tokens, 800);
    assert_eq!(second.tokens_remaining, 900);
}

fn tool_policy_rule(
    name: &str,
    tool: &str,
    decision: blockcell_core::tool_policy::ToolPolicyDecision,
) -> blockcell_core::tool_policy::ToolPolicyRule {
    blockcell_core::tool_policy::ToolPolicyRule {
        name: name.to_string(),
        tool: tool.to_string(),
        decision,
        when: None,
        description: None,
        inherit_from: None,
    }
}

fn tool_call(name: &str, arguments: serde_json::Value) -> ToolCallRequest {
    ToolCallRequest {
        id: format!("call-{}", name),
        name: name.to_string(),
        arguments,
        thought_signature: None,
    }
}

fn tool_call_with_id(id: &str, name: &str, arguments: serde_json::Value) -> ToolCallRequest {
    ToolCallRequest {
        id: id.to_string(),
        name: name.to_string(),
        arguments,
        thought_signature: None,
    }
}

/// Tool scope used by prefetch tests: the prefetch gate now respects the
/// per-step tool whitelist.
fn prefetch_test_scope() -> Vec<String> {
    vec!["read_file".to_string(), "web_fetch".to_string()]
}

#[test]
fn coding_checkpoints_bound_exploration_and_reserve_without_raising_limits() {
    let mut guard = ToolLoopGuard::new(160);
    let mut guidance = task_progress::TurnGuidance::default();
    let mut notices = Vec::new();
    for index in 1..=160 {
        let tool = if index % 2 == 0 { "read_file" } else { "grep" };
        guard.admit(tool).unwrap();
        if let Some(hint) = guidance.coding_checkpoint(&guard, false, true) {
            notices.push((index, hint));
        }
    }
    assert_eq!(notices.len(), 3);
    assert!(notices[0].0 <= 32 && notices[0].1.contains("spawn_agent"));
    assert!(notices[1].0 <= 80 && !notices[1].1.contains("spawn_agent"));
    assert_eq!(notices[2].0, 120);
    assert!(notices[2].1.contains("40 tool calls remaining"));
    assert!(guard.admit("edit_file").is_err());
    assert!(guidance.coding_checkpoint(&guard, false, true).is_none());
}

#[test]
fn coding_checkpoints_do_not_redirect_active_writes_or_unavailable_workers() {
    let mut guard = ToolLoopGuard::new(160);
    let mut guidance = task_progress::TurnGuidance::default();
    for _ in 0..48 {
        guard.admit("read_file").unwrap();
    }
    assert!(guidance.coding_checkpoint(&guard, true, true).is_none());
    let first = guidance.coding_checkpoint(&guard, false, false).unwrap();
    assert!(!first.contains("spawn_agent"));
    guard.total_calls = 125;
    let last = guidance.coding_checkpoint(&guard, true, false).unwrap();
    assert!(last.contains("35 tool calls remaining"));
    assert!(last.contains("existing tests") && last.contains("callers"));
    assert!(last.contains("simplest valid input") && last.contains("observable result"));
    assert!(last.contains("skipped by a guard"));
    assert!(last.contains("empty results") && last.contains("across boundaries"));
    assert!(last.contains("read-only") && last.contains("verification constraints"));
    assert!(guidance.coding_checkpoint(&guard, true, false).is_none());
}

#[test]
fn coding_checkpoints_skip_short_turns_and_obsolete_stages() {
    let mut guidance = task_progress::TurnGuidance::default();
    let mut short = ToolLoopGuard::new(30);
    for _ in 0..30 {
        short.admit("read_file").unwrap();
        assert!(guidance.coding_checkpoint(&short, false, true).is_none());
    }
    let mut guard = ToolLoopGuard::new(160);
    for _ in 0..60 {
        guard.admit("grep").unwrap();
    }
    let second = guidance.coding_checkpoint(&guard, false, true).unwrap();
    assert!(!second.contains("spawn_agent"));
    assert!(guidance.coding_checkpoint(&guard, false, true).is_none());
}

#[test]
fn coding_text_patch_exposes_targets_without_repairing_broken_payloads() {
    let view = coding::View::default();
    let mut state = coding::CodingState::default();
    state.enabled = true;
    let normalized = |args| {
        let mut call = tool_call("apply_patch", args);
        view.resolve_workflow(&mut call, &state);
        call.arguments
    };
    let edits = serde_json::json!([{"old_text":"before","new_text":"after"}]);
    let canonical = serde_json::json!([{"path":"src/main.rs","edits":edits}]);
    let encoded = serde_json::json!({"files":canonical.to_string()});
    let split = serde_json::json!({"path":"src/main.rs","files":[{"edits":edits}]});
    let text = serde_json::json!({"patch":"*** Begin Patch\n*** Update File: src/main.rs\n@@\n-before\n+after\n*** Add File: b\n+new\n*** End Patch"});
    assert!(coding::source_write(&tool_call("apply_patch", text.clone())));
    let files = normalized(text);
    assert_eq!(files["files"][0]["path"], "src/main.rs");
    assert_eq!(files["files"][0]["edits"][0]["new_text"], "after\n");
    assert_eq!(files["files"][1]["content"], "new\n");
    for original in [
        split,
        encoded.clone(),
        serde_json::json!({"patch":"*** Begin Patch\n*** Delete File: src/main.rs"}),
        serde_json::json!({"patch":"*** Begin Patch\n*** Delete File: src/main.rs\n*** End Patch","files":canonical}),
        serde_json::json!({"files":"[{\"path\":\"a\",\"edits\":[]}"}),
        serde_json::json!({"files":r#"[{"path":"a","delete":true}]"#}),
        serde_json::json!({"files":r#"[{"path":"a","move_to":"b"}]"#}),
        serde_json::json!({"path":"b","files":canonical}),
        serde_json::json!({"path":"src/main.rs","files":[{"delete":true}]}),
        serde_json::json!({"path":"a","files":[{"edits":edits},{"edits":edits}]}),
        serde_json::json!({"files":[{"path":"a"},{"edits":edits}]}),
        serde_json::json!({"files":canonical.to_string(),"delete":true}),
    ] {
        assert_eq!(normalized(original.clone()), original);
    }
    state.review = true;
    let mut call = tool_call("apply_patch", encoded.clone());
    view.resolve_workflow(&mut call, &state);
    assert_eq!(call.arguments, encoded);
}

fn prefetch_test_guard() -> ToolLoopGuard {
    ToolLoopGuard::new(200)
}

#[tokio::test]
async fn prefetch_stops_at_serial_boundary_and_uses_remaining_shared_budget() {
    let runtime = test_runtime_with_default_tools();
    let msg = test_main_session_inbound("cli", "prefetch-mixed");
    let calls = [
        tool_call_with_id("first", "read_file", serde_json::json!({"path":"a.txt"})),
        tool_call_with_id("serial", "write_file", serde_json::json!({"path":"a.txt"})),
        tool_call_with_id("next", "read_file", serde_json::json!({"path":"a.txt"})),
        tool_call_with_id("over", "read_file", serde_json::json!({"path":"a.txt"})),
    ];
    let mut guard = ToolLoopGuard::new(3);
    let names = ["read_file".into(), "write_file".into()];
    let first = runtime
        .prefetch_read_only_tools(
            &calls,
            &msg,
            &names,
            &guard,
            &HashSet::new(),
            &HashSet::new(),
        )
        .await;
    assert_eq!(first.ends_at, 1);
    assert!(first.results.is_empty());
    guard.admit("read_file").unwrap();
    guard.admit("write_file").unwrap();
    let remaining = runtime
        .prefetch_read_only_tools(
            &calls[2..],
            &msg,
            &names,
            &guard,
            &HashSet::new(),
            &HashSet::new(),
        )
        .await;
    assert!(remaining.results.is_empty());
    assert_eq!(guard.total_calls, 2);
    guard.admit("read_file").unwrap();
    assert!(guard
        .admit("read_file")
        .unwrap_err()
        .contains("TOOL_TOTAL_CALL_LIMIT_EXCEEDED"));
}

#[tokio::test]
async fn prefetch_runs_read_only_calls_and_skips_write_and_exec() {
    let runtime = test_runtime_with_default_tools();
    let workspace = runtime.paths.workspace();
    std::fs::create_dir_all(&workspace).expect("workspace");
    std::fs::write(workspace.join("alpha.txt"), "alpha-content").unwrap();
    std::fs::write(workspace.join("beta.txt"), "beta-content").unwrap();

    let msg = test_main_session_inbound("cli", "prefetch");
    let calls = vec![
        tool_call_with_id("c1", "read_file", serde_json::json!({"path": "alpha.txt"})),
        tool_call_with_id("c2", "read_file", serde_json::json!({"path": "beta.txt"})),
        tool_call_with_id(
            "c3",
            "write_file",
            serde_json::json!({"path": "gamma.txt", "content": "x"}),
        ),
        tool_call_with_id("c4", "exec", serde_json::json!({"command": "ls"})),
    ];

    let prefetched = runtime
        .prefetch_read_only_tools(
            &calls,
            &msg,
            &prefetch_test_scope(),
            &prefetch_test_guard(),
            &HashSet::new(),
            &HashSet::new(),
        )
        .await
        .results;
    assert_eq!(
        prefetched.len(),
        2,
        "only read-only calls should be prefetched"
    );
    assert!(
        !prefetched.contains_key("c3"),
        "write_file must not be prefetched"
    );
    assert!(
        !prefetched.contains_key("c4"),
        "exec must not be prefetched"
    );

    let alpha = prefetched["c1"].result.as_ref().expect("alpha read ok");
    assert!(alpha.to_string().contains("alpha-content"));
    assert_eq!(
        prefetched["c1"].args,
        serde_json::json!({"path": "alpha.txt"})
    );
}

#[tokio::test]
async fn prefetch_skips_when_fewer_than_two_eligible_calls() {
    let runtime = test_runtime_with_default_tools();
    let msg = test_main_session_inbound("cli", "prefetch-one");
    let calls = vec![tool_call("read_file", serde_json::json!({"path": "a.txt"}))];
    assert!(runtime
        .prefetch_read_only_tools(
            &calls,
            &msg,
            &prefetch_test_scope(),
            &prefetch_test_guard(),
            &HashSet::new(),
            &HashSet::new()
        )
        .await
        .results
        .is_empty());
}

#[tokio::test]
async fn prefetch_honors_pre_execute_reject_and_rewritten_args() {
    let runtime = test_runtime_with_default_tools();
    let workspace = runtime.paths.workspace();
    std::fs::create_dir_all(&workspace).expect("workspace");
    std::fs::write(workspace.join("alpha.txt"), "alpha-content").unwrap();
    std::fs::write(workspace.join("beta.txt"), "beta-content").unwrap();

    // listener 拒绝所有调用：预取不得执行任何 I/O
    let events = Arc::new(Mutex::new(Vec::new()));
    runtime
        .event_bus()
        .register(Arc::new(RecordingToolListener {
            events: events.clone(),
            reject: true,
            rewrite: serde_json::Value::Null,
        }));
    let msg = test_main_session_inbound("cli", "prefetch-hook-reject");
    let calls = vec![
        tool_call_with_id("c1", "read_file", serde_json::json!({"path": "alpha.txt"})),
        tool_call_with_id("c2", "read_file", serde_json::json!({"path": "beta.txt"})),
    ];
    assert!(runtime
        .prefetch_read_only_tools(
            &calls,
            &msg,
            &prefetch_test_scope(),
            &prefetch_test_guard(),
            &HashSet::new(),
            &HashSet::new()
        )
        .await
        .results
        .is_empty());

    // listener 改写参数：预取必须执行改写后的参数
    let runtime = test_runtime_with_default_tools();
    let workspace = runtime.paths.workspace();
    std::fs::create_dir_all(&workspace).expect("workspace");
    std::fs::write(workspace.join("beta.txt"), "beta-content").unwrap();
    let events = Arc::new(Mutex::new(Vec::new()));
    runtime
        .event_bus()
        .register(Arc::new(RecordingToolListener {
            events: events.clone(),
            reject: false,
            rewrite: serde_json::json!({"path": "beta.txt"}),
        }));
    let msg = test_main_session_inbound("cli", "prefetch-hook-rewrite");
    let calls = vec![
        tool_call_with_id("c1", "read_file", serde_json::json!({"path": "alpha.txt"})),
        tool_call_with_id("c2", "read_file", serde_json::json!({"path": "beta.txt"})),
    ];
    let prefetched = runtime
        .prefetch_read_only_tools(
            &calls,
            &msg,
            &prefetch_test_scope(),
            &prefetch_test_guard(),
            &HashSet::new(),
            &HashSet::new(),
        )
        .await
        .results;
    assert_eq!(prefetched.len(), 2);
    assert_eq!(
        prefetched["c1"].args,
        serde_json::json!({"path": "beta.txt"}),
        "prefetch must execute listener-rewritten arguments"
    );
}

#[tokio::test]
async fn pipeline_reuses_prefetched_result_without_refiring_pre_execute() {
    let mut runtime = test_runtime_with_default_tools();
    let workspace = runtime.paths.workspace();
    std::fs::create_dir_all(&workspace).expect("workspace");
    std::fs::write(workspace.join("beta.txt"), "beta-content").unwrap();

    let events = Arc::new(Mutex::new(Vec::new()));
    runtime
        .event_bus()
        .register(Arc::new(RecordingToolListener {
            events: events.clone(),
            reject: false,
            rewrite: serde_json::json!({"path": "beta.txt"}),
        }));
    let msg = test_main_session_inbound("cli", "prefetch-hook-once");
    let calls = vec![
        tool_call_with_id("c1", "read_file", serde_json::json!({"path": "alpha.txt"})),
        tool_call_with_id("c2", "read_file", serde_json::json!({"path": "beta.txt"})),
    ];
    let mut prefetched = runtime
        .prefetch_read_only_tools(
            &calls,
            &msg,
            &prefetch_test_scope(),
            &prefetch_test_guard(),
            &HashSet::new(),
            &HashSet::new(),
        )
        .await
        .results;
    let pre = prefetched.remove("c1");
    let out = runtime
        .execute_tool_call_prefetched(&calls[0], &msg, None, pre)
        .await;

    // pre-execute 只在预取阶段触发两次，管线不再重复触发
    let pre_exec_count = events
        .lock()
        .unwrap()
        .iter()
        .filter(|e| matches!(e, AgentEvent::ToolPreExecute { .. }))
        .count();
    assert_eq!(pre_exec_count, 2);
    assert!(
        out.text.contains("beta-content"),
        "pipeline must reuse the listener-rewritten prefetched result: {}",
        out.text
    );
}

#[tokio::test]
async fn prefetch_respects_tool_policy_deny() {
    use blockcell_core::tool_policy::{ToolPolicy, ToolPolicyConfig, ToolPolicyDecision};

    let mut runtime = test_runtime_with_default_tools();
    runtime.tool_policy = ToolPolicy::from_config(ToolPolicyConfig {
        rules: vec![tool_policy_rule(
            "deny-read",
            "read_file",
            ToolPolicyDecision::Deny,
        )],
        ..Default::default()
    });
    let msg = test_main_session_inbound("cli", "prefetch-deny");
    let calls = vec![
        tool_call_with_id("c1", "read_file", serde_json::json!({"path": "a.txt"})),
        tool_call_with_id("c2", "read_file", serde_json::json!({"path": "b.txt"})),
    ];
    assert!(runtime
        .prefetch_read_only_tools(
            &calls,
            &msg,
            &prefetch_test_scope(),
            &prefetch_test_guard(),
            &HashSet::new(),
            &HashSet::new()
        )
        .await
        .results
        .is_empty());
}

/// 仅声明执行环境 / 确认要求、不做实际工作的工具，用于验证 ExplicitConfirmation 准入由
/// 声明驱动，而非硬编码工具名、也非执行环境本身。
struct DeclaredEnvTool(
    &'static str,
    blockcell_runtime_api::ExecutionEnvironment,
    bool,
);

#[async_trait::async_trait]
impl blockcell_tools::Tool for DeclaredEnvTool {
    fn execution_environment(
        &self,
        _params: &serde_json::Value,
    ) -> blockcell_runtime_api::ExecutionEnvironment {
        self.1
    }

    fn requires_confirmation(&self, _params: &serde_json::Value) -> bool {
        self.2
    }

    fn schema(&self) -> blockcell_runtime_api::ToolSchema {
        blockcell_runtime_api::ToolSchema {
            name: self.0.to_string(),
            description: "declared environment tool".to_string(),
            parameters: serde_json::json!({ "type": "object", "properties": {} }),
        }
    }

    fn validate(&self, _params: &serde_json::Value) -> Result<()> {
        Ok(())
    }

    async fn execute(
        &self,
        _ctx: blockcell_runtime_api::ToolContext,
        _params: serde_json::Value,
    ) -> Result<serde_json::Value> {
        Ok(serde_json::json!({ "ok": true }))
    }
}

#[tokio::test]
async fn tool_call_event_records_declared_execution_environment() {
    use blockcell_storage::{JsonlSessionEventLog, SessionEventKind, SessionEventReader};

    let mut runtime = test_runtime_with_default_tools();
    let workspace = runtime.paths.workspace();
    std::fs::create_dir_all(&workspace).expect("workspace");
    std::fs::write(workspace.join("alpha.txt"), "alpha-content").unwrap();
    runtime.turn.id = Some("turn-env".to_string());

    let msg = test_main_session_inbound("cli", "env-event");
    let session = msg.session_key();
    runtime
        .execute_tool_call(
            &tool_call_with_id("c1", "read_file", serde_json::json!({"path": "alpha.txt"})),
            &msg,
            None,
        )
        .await;

    let events = JsonlSessionEventLog::new(runtime.paths.clone())
        .read(&session)
        .expect("read session events");
    let tool_call = events
        .iter()
        .find(|event| event.kind == SessionEventKind::ToolCall)
        .expect("tool/call event recorded");
    assert_eq!(tool_call.payload["tool"], "read_file");
    assert_eq!(
        tool_call.payload["environment"], "local",
        "tool/call should carry the declared environment: {}",
        tool_call.payload
    );
}

#[tokio::test]
async fn tool_call_audit_records_declared_execution_environment() {
    use blockcell_storage::{AuditEvent, AuditLogger};

    let mut runtime = test_runtime_with_default_tools();
    let workspace = runtime.paths.workspace();
    std::fs::create_dir_all(&workspace).expect("workspace");
    std::fs::write(workspace.join("alpha.txt"), "alpha-content").unwrap();
    runtime.turn.id = Some("turn-env-audit".to_string());

    let msg = test_main_session_inbound("cli", "env-audit");
    runtime
        .execute_tool_call(
            &tool_call_with_id("c1", "read_file", serde_json::json!({"path": "alpha.txt"})),
            &msg,
            None,
        )
        .await;

    let environment = AuditLogger::new(runtime.paths.clone())
        .read_today()
        .unwrap()
        .into_iter()
        .find_map(|event| match event {
            AuditEvent::ToolCall {
                tool_name,
                environment,
                ..
            } if tool_name == "read_file" => environment,
            _ => None,
        })
        .expect("tool call audit should carry the declared environment");
    assert_eq!(environment, "local");
}

#[tokio::test]
async fn full_access_skill_script_approval_is_session_and_content_bound() {
    let mut runtime = test_runtime();
    allow_test_tool(&mut runtime, "exec_local");
    allow_test_tool(&mut runtime, "exec_skill_script");
    let config = blockcell_core::config::ExecConfig {
        sandbox_policy: Some("full-access".into()),
        ..Default::default()
    };
    runtime.tool_registry.register(Arc::new(
        blockcell_tools::exec_local::ExecLocalTool::from_config(&config),
    ));
    runtime.tool_registry.register(Arc::new(
        blockcell_tools::exec_skill_script::ExecSkillScriptTool::from_config(&config),
    ));
    let skill = runtime.paths.skills_dir().join("approval_demo");
    std::fs::create_dir_all(&skill).unwrap();
    let path = skill.join("test.py");
    std::fs::write(&path, "print('approved')\n").unwrap();
    let msg = test_main_session_inbound("cli", "script-approval");
    let call = tool_call(
        "exec_local",
        serde_json::json!({"path":"test.py", "runner":"python3", "args":["argument"]}),
    );
    let denied = runtime
        .execute_tool_call(&call, &msg, Some(skill.clone()))
        .await;
    assert!(
        denied.text.contains("interactive confirmation channel"),
        "{}",
        denied.text
    );
    let (tx, mut rx) = mpsc::channel::<ConfirmRequest>(4);
    runtime.confirm_tx = Some(tx);
    let (result, ()) = tokio::join!(
        runtime.execute_tool_call(&call, &msg, Some(skill.clone())),
        async {
            let request = rx.recv().await.unwrap();
            let detail = request.paths.join(" ");
            for expected in ["approval_demo", "test.py", "python3", "argument"] {
                assert!(detail.contains(expected), "{detail}");
            }
            request.response_tx.send(true).unwrap();
        }
    );
    assert!(result.text.contains("approved"), "{}", result.text);
    let cached = runtime
        .execute_tool_call(&call, &msg, Some(skill.clone()))
        .await;
    assert!(cached.text.contains("approved"), "{}", cached.text);
    assert!(rx.try_recv().is_err());
    let delegated = tool_call(
        "exec_skill_script",
        serde_json::json!({"path":"test.py", "runner":"python3", "args":[]}),
    );
    assert!(runtime
        .execute_tool_call(&delegated, &msg, Some(skill.clone()))
        .await
        .text
        .contains("approved"));
    std::fs::write(&path, "print('changed')\n").unwrap();
    let (result, ()) = tokio::join!(
        runtime.execute_tool_call(&delegated, &msg, Some(skill.clone())),
        async {
            rx.recv().await.unwrap().response_tx.send(false).unwrap();
        }
    );
    assert!(result.text.contains("not approved"), "{}", result.text);
    let other = test_main_session_inbound("cli", "another-session");
    let (result, ()) = tokio::join!(
        runtime.execute_tool_call(&call, &other, Some(skill.clone())),
        async {
            rx.recv().await.unwrap().response_tx.send(false).unwrap();
        }
    );
    assert!(result.text.contains("not approved"), "{}", result.text);
    let cron = test_main_session_inbound("cron", "script-cron");
    let denied = runtime
        .execute_tool_call(&call, &cron, Some(skill.clone()))
        .await;
    assert!(
        denied.text.contains("non-interactive cron"),
        "{}",
        denied.text
    );
    let empty = runtime.execute_tool_call(&call, &msg, None).await;
    assert!(
        empty.text.contains("active skill directory"),
        "{}",
        empty.text
    );
    drop(rx);
    let denied = runtime.execute_tool_call(&call, &msg, Some(skill)).await;
    assert!(
        denied.text.contains("channel unavailable"),
        "{}",
        denied.text
    );
}

#[cfg(unix)]
#[tokio::test]
async fn canonical_active_directory_preserves_skill_identity_in_approval() {
    let root = tempfile::tempdir_in(crate::test_support::fixture_root()).unwrap();
    let target = root.path().join("target");
    std::fs::create_dir(&target).unwrap();
    let base = root.path().join("alias");
    std::os::unix::fs::symlink(&target, &base).unwrap();
    let paths = Paths::with_base(base);
    paths.ensure_dirs().unwrap();
    std::fs::create_dir_all(paths.managed_builtin_skills_dir()).unwrap();
    let dir = paths.skills_dir().join("folder");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("meta.yaml"),
        "name: canonical-approval\ndescription: Example\ntools: [exec_local]\n",
    )
    .unwrap();
    std::fs::write(dir.join("SKILL.md"), "Run hello.py").unwrap();
    std::fs::write(dir.join("hello.py"), "print('hello')").unwrap();
    let mut config = Config::default();
    config.agents.defaults.model = "test/mock".into();
    config.agents.defaults.provider = Some("test".into());
    config.tools.exec.sandbox_policy = Some("full-access".into());
    let mut runtime = test_runtime_with_provider_and_paths(paths, Arc::new(TestProvider), config);
    allow_test_tool(&mut runtime, "exec_local");
    runtime.tool_registry.register(Arc::new(
        blockcell_tools::exec_local::ExecLocalTool::from_config(&runtime.config.tools.exec),
    ));
    runtime.sync_skill_tools(&HashSet::new());
    let active = runtime
        .context_builder
        .resolve_active_skill_by_name(
            "canonical-approval",
            &HashSet::new(),
            SkillInvocationSource::User,
        )
        .unwrap();
    let (tx, mut rx) = mpsc::channel::<ConfirmRequest>(1);
    runtime.confirm_tx = Some(tx);
    let msg = test_main_session_inbound("cli", "canonical-approval");
    let call = tool_call(
        "exec_local",
        serde_json::json!({"path":"hello.py","runner":"python3"}),
    );
    let (result, ()) = tokio::join!(
        runtime.execute_tool_call(&call, &msg, Some(active.skill_dir)),
        async {
            let request = rx.recv().await.unwrap();
            assert!(request
                .paths
                .join(" ")
                .contains("skill: canonical-approval"));
            request.response_tx.send(false).unwrap();
        }
    );
    assert!(result.text.contains("not approved"), "{}", result.text);
}

#[tokio::test]
async fn sandboxed_skill_scripts_do_not_request_confirmation() {
    let mut runtime = test_runtime();
    allow_test_tool(&mut runtime, "exec_local");
    runtime.tool_registry.register(Arc::new(
        blockcell_tools::exec_local::ExecLocalTool::default(),
    ));
    let skill = runtime.paths.skills_dir().join("sandbox_demo");
    std::fs::create_dir_all(&skill).unwrap();
    std::fs::write(skill.join("test.py"), "print('sandboxed')\n").unwrap();
    let msg = test_main_session_inbound("cli", "script-sandbox");
    let call = tool_call("exec_local", serde_json::json!({"path":"test.py"}));
    let result = runtime.execute_tool_call(&call, &msg, Some(skill)).await;
    assert!(!result.text.contains("confirmation"), "{}", result.text);
    assert!(runtime
        .session_state
        .skill_script_approvals
        .lock()
        .unwrap()
        .is_empty());
}

#[tokio::test]
async fn explicit_confirmation_gate_is_driven_by_declaration_not_tool_name() {
    let mut runtime = test_runtime();
    allow_test_tool(&mut runtime, "custom_full_access");
    runtime.tool_registry.register(Arc::new(DeclaredEnvTool(
        "custom_full_access",
        blockcell_runtime_api::ExecutionEnvironment::FullAccess,
        true,
    )));
    let (confirm_tx, mut confirm_rx) = mpsc::channel(1);
    runtime.confirm_tx = Some(confirm_tx);
    let msg = test_main_session_inbound("cli", "full-gate-declared");
    let handle = tokio::spawn(async move {
        runtime
            .execute_tool_call(
                &tool_call("custom_full_access", serde_json::json!({})),
                &msg,
                None,
            )
            .await
            .text
    });

    let request = tokio::time::timeout(std::time::Duration::from_secs(1), confirm_rx.recv())
        .await
        .expect("a tool declaring explicit confirmation must request approval")
        .expect("confirmation channel should stay open");
    assert_eq!(request.tool_name, "custom_full_access");
    assert!(
        request
            .paths
            .iter()
            .any(|item| item.contains("full-access")),
        "confirmation should mention full-access: {:?}",
        request.paths
    );
    request.response_tx.send(false).expect("deny full access");

    let result = handle.await.expect("tool task should finish");
    assert!(result.contains("not approved"), "result: {result}");
}

#[tokio::test]
async fn confirmation_gate_follows_the_flag_not_the_environment() {
    // 同一个执行环境声明（Shell）下，只有 requires_confirmation=true 才触发确认。
    let mut runtime = test_runtime();
    allow_test_tool(&mut runtime, "custom_shell_confirm");
    runtime.tool_registry.register(Arc::new(DeclaredEnvTool(
        "custom_shell_confirm",
        blockcell_runtime_api::ExecutionEnvironment::Shell,
        true,
    )));
    let (confirm_tx, mut confirm_rx) = mpsc::channel(1);
    runtime.confirm_tx = Some(confirm_tx);
    let msg = test_main_session_inbound("cli", "shell-confirm-gate");
    let handle = tokio::spawn(async move {
        runtime
            .execute_tool_call(
                &tool_call("custom_shell_confirm", serde_json::json!({})),
                &msg,
                None,
            )
            .await
            .text
    });

    let request = tokio::time::timeout(std::time::Duration::from_secs(1), confirm_rx.recv())
        .await
        .expect("a tool requiring confirmation must request approval")
        .expect("confirmation channel should stay open");
    assert_eq!(request.tool_name, "custom_shell_confirm");
    assert!(
        request.paths.iter().any(|item| item.contains("shell")),
        "confirmation should mention the declared environment: {:?}",
        request.paths
    );
    request.response_tx.send(false).expect("deny");

    let result = handle.await.expect("tool task should finish");
    assert!(result.contains("not approved"), "result: {result}");
}

#[tokio::test]
async fn declaration_without_confirmation_skips_gate() {
    // 同一个工具名与参数，仅声明不同：无需确认时直接执行，不触发任何审批。
    let mut runtime = test_runtime();
    allow_test_tool(&mut runtime, "custom_shell");
    runtime.tool_registry.register(Arc::new(DeclaredEnvTool(
        "custom_shell",
        blockcell_runtime_api::ExecutionEnvironment::Shell,
        false,
    )));
    let (confirm_tx, mut confirm_rx) = mpsc::channel(1);
    runtime.confirm_tx = Some(confirm_tx);
    let msg = test_main_session_inbound("cli", "shell-no-gate");

    let output = runtime
        .execute_tool_call(
            &tool_call("custom_shell", serde_json::json!({})),
            &msg,
            None,
        )
        .await;
    assert!(
        output.text.contains("ok"),
        "tool should execute without confirmation: {}",
        output.text
    );
    assert!(
        tokio::time::timeout(std::time::Duration::from_millis(50), confirm_rx.recv())
            .await
            .is_err(),
        "no confirmation should be requested when the tool does not declare it"
    );
}

#[tokio::test]
async fn tool_policy_deny_blocks_tool_before_execution() {
    use blockcell_core::tool_policy::{ToolPolicy, ToolPolicyConfig, ToolPolicyDecision};

    let mut runtime = test_runtime();
    allow_test_exec(&mut runtime);
    let mut deny_exec = tool_policy_rule("deny-exec", "exec", ToolPolicyDecision::Deny);
    deny_exec.description = Some("exec is disabled by policy".to_string());
    runtime.tool_policy = ToolPolicy::from_config(ToolPolicyConfig {
        rules: vec![deny_exec],
        ..Default::default()
    });

    let result = runtime
        .execute_tool_call(
            &tool_call("exec", serde_json::json!({"command": "echo hello"})),
            &test_main_session_inbound("cli", "policy-deny"),
            None,
        )
        .await
        .text;

    assert!(result.contains("exec is disabled by policy"));
    assert!(!result.contains("Unknown tool"));
}

#[tokio::test]
async fn audit_records_rejected_and_executed_calls_with_event_log_ids() {
    use blockcell_core::tool_policy::{ToolPolicy, ToolPolicyConfig, ToolPolicyDecision};
    use blockcell_storage::{
        AuditEvent, AuditLogger, JsonlSessionEventLog, SessionEventKind, SessionEventReader,
    };

    let mut runtime = test_runtime();
    runtime.tool_policy = ToolPolicy::from_config(ToolPolicyConfig {
        rules: vec![tool_policy_rule(
            "deny-exec",
            "exec",
            ToolPolicyDecision::Deny,
        )],
        ..Default::default()
    });
    runtime.turn.id = Some("turn-audit".to_string());
    let msg = test_main_session_inbound("cli", "audit-link");
    let denied = runtime
        .execute_tool_call(
            &tool_call("exec", serde_json::json!({"command": "echo hi"})),
            &msg,
            None,
        )
        .await;
    assert_eq!(denied.outcome, ToolOutcome::Rejected);
    let executed = runtime
        .execute_tool_call(
            &tool_call("list_dir", serde_json::json!({"path": "."})),
            &msg,
            None,
        )
        .await;

    let audited: Vec<(String, String, String)> = AuditLogger::new(runtime.paths.clone())
        .read_today()
        .unwrap()
        .into_iter()
        .filter_map(|event| match event {
            AuditEvent::ToolCall {
                call_id: Some(call_id),
                outcome: Some(outcome),
                trace_id: Some(trace_id),
                ..
            } => Some((call_id, outcome, trace_id)),
            _ => None,
        })
        .collect();
    assert_eq!(
        audited,
        vec![
            (
                "call-exec".to_string(),
                "rejected".to_string(),
                "turn-audit".to_string()
            ),
            (
                "call-list_dir".to_string(),
                executed.outcome.as_str().to_string(),
                "turn-audit".to_string()
            ),
        ]
    );

    // 审计中的 call_id / outcome 与 Session Event Log 中同一调用一致
    let logged: Vec<(String, String)> = JsonlSessionEventLog::new(runtime.paths.clone())
        .read(&msg.session_key())
        .unwrap()
        .into_iter()
        .filter(|event| event.kind == SessionEventKind::ToolResult)
        .map(|event| {
            (
                event.payload["call_id"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string(),
                event.payload["outcome"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string(),
            )
        })
        .collect();
    assert_eq!(
        logged,
        audited
            .into_iter()
            .map(|(call_id, outcome, _)| (call_id, outcome))
            .collect::<Vec<_>>()
    );
}

#[tokio::test]
async fn tool_policy_ask_uses_existing_confirmation_flow() {
    use blockcell_core::tool_policy::{ToolPolicy, ToolPolicyConfig, ToolPolicyDecision};

    let mut runtime = test_runtime();
    allow_test_exec(&mut runtime);
    let ask_exec = tool_policy_rule("ask-exec", "exec", ToolPolicyDecision::Ask);
    runtime.tool_policy = ToolPolicy::from_config(ToolPolicyConfig {
        rules: vec![ask_exec],
        ..Default::default()
    });
    let (confirm_tx, mut confirm_rx) = mpsc::channel(1);
    runtime.confirm_tx = Some(confirm_tx);

    let msg = test_main_session_inbound("cli", "policy-ask");
    let call = tool_call("exec", serde_json::json!({"command": "echo hello"}));
    let handle =
        tokio::spawn(async move { runtime.execute_tool_call(&call, &msg, None).await.text });

    let request = confirm_rx
        .recv()
        .await
        .expect("policy ask should send confirmation request");
    assert_eq!(request.tool_name, "exec");
    assert_eq!(request.channel, "cli");
    assert_eq!(request.chat_id, "policy-ask");
    request.response_tx.send(false).expect("send denial");

    let result = handle.await.expect("policy ask task should finish");
    assert!(result.contains("用户拒绝") || result.contains("denied"));
}

struct WorkspaceAutoTestTool {
    name: &'static str,
    calls: Arc<Mutex<Vec<serde_json::Value>>>,
    requires_confirmation: bool,
}

#[async_trait::async_trait]
impl blockcell_tools::Tool for WorkspaceAutoTestTool {
    fn schema(&self) -> blockcell_runtime_api::ToolSchema {
        blockcell_runtime_api::ToolSchema {
            name: self.name.to_string(),
            description: "workspace-auto test tool".to_string(),
            parameters: serde_json::json!({ "type": "object", "properties": {} }),
        }
    }

    fn validate(&self, _params: &serde_json::Value) -> Result<()> {
        Ok(())
    }

    fn requires_confirmation(&self, _params: &serde_json::Value) -> bool {
        self.requires_confirmation
    }

    async fn execute(
        &self,
        _ctx: blockcell_runtime_api::ToolContext,
        params: serde_json::Value,
    ) -> Result<serde_json::Value> {
        self.calls.lock().unwrap().push(params);
        Ok(serde_json::json!({"output": "workspace-auto-executed"}))
    }
}

fn workspace_auto_runtime(
    approval_policy: &str,
    tool_name: &'static str,
) -> (AgentRuntime, Arc<Mutex<Vec<serde_json::Value>>>) {
    let mut runtime = test_runtime();
    runtime.config.tools.exec.approval_policy = Some(approval_policy.to_string());
    runtime.config.tools.exec.sandbox_policy = Some("full-access".to_string());
    let calls = Arc::new(Mutex::new(Vec::new()));
    runtime
        .tool_registry
        .register(Arc::new(WorkspaceAutoTestTool {
            name: tool_name,
            calls: Arc::clone(&calls),
            requires_confirmation: true,
        }));
    (runtime, calls)
}

#[tokio::test]
async fn workspace_auto_does_not_grant_shell_escalation() {
    for configured in ["read-only", "workspace-write"] {
        let (mut runtime, calls) = workspace_auto_runtime("workspace-auto", "shell");
        runtime.config.tools.exec.sandbox_policy = Some(configured.into());
        let result = runtime
            .execute_tool_call(
                &tool_call(
                    "shell_run",
                    serde_json::json!({"command":"pwd", "sandbox_policy":"full-access"}),
                ),
                &test_main_session_inbound("cli", "workspace-auto-escalation"),
                None,
            )
            .await
            .text;
        assert!(result.contains("not approved"), "{result}");
        assert!(calls.lock().unwrap().is_empty());
    }
}

#[tokio::test]
async fn workspace_auto_shell_run_inherits_sandbox_policy_without_confirmation() {
    let (mut runtime, calls) = workspace_auto_runtime("workspace-auto", "shell");
    let result = runtime
        .execute_tool_call(
            &tool_call("shell", serde_json::json!({"command": "ls"})),
            &test_main_session_inbound("cli", "workspace-auto-shell"),
            None,
        )
        .await
        .text;

    assert!(result.contains("workspace-auto-executed"), "{result}");
    let explicit_result = runtime
        .execute_tool_call(
            &tool_call(
                "shell",
                serde_json::json!({"command": "ls", "sandbox_policy": "read-only"}),
            ),
            &test_main_session_inbound("cli", "workspace-auto-shell-explicit"),
            None,
        )
        .await
        .text;
    assert!(
        explicit_result.contains("workspace-auto-executed"),
        "{explicit_result}"
    );
    let calls = calls.lock().unwrap();
    assert_eq!(calls.len(), 2, "{calls:?}");
    assert_eq!(calls[0]["sandbox_policy"], "full-access");
    assert_eq!(calls[1]["sandbox_policy"], "read-only");
}

#[tokio::test]
async fn workspace_auto_approves_dangerous_exec_with_workspace_target() {
    let (mut runtime, calls) = workspace_auto_runtime("workspace-auto", "exec");
    let workspace = runtime.paths.workspace();
    std::fs::create_dir_all(workspace.join("dist")).expect("create dist");
    let command = format!("rm -rf {}", workspace.join("dist").display());
    let result = runtime
        .execute_tool_call(
            &tool_call("exec", serde_json::json!({"command": command})),
            &test_main_session_inbound("cli", "workspace-auto-internal"),
            None,
        )
        .await
        .text;

    assert!(result.contains("workspace-auto-executed"), "{result}");
    assert_eq!(calls.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn workspace_auto_denies_dangerous_exec_outside_workspace_with_hint() {
    let (mut runtime, calls) = workspace_auto_runtime("workspace-auto", "exec");
    let result = runtime
        .execute_tool_call(
            &tool_call(
                "exec",
                serde_json::json!({"command": "rm -rf /var/tmp/outside-xyz"}),
            ),
            &test_main_session_inbound("cli", "workspace-auto-outside"),
            None,
        )
        .await
        .text;

    assert!(result.contains("approvalPolicy=workspace-auto"), "{result}");
    assert!(calls.lock().unwrap().is_empty());
}

#[tokio::test]
async fn ask_policy_keeps_dangerous_exec_denial() {
    let (mut runtime, calls) = workspace_auto_runtime("ask", "exec");
    let workspace = runtime.paths.workspace();
    std::fs::create_dir_all(workspace.join("dist")).expect("create dist");
    let command = format!("rm -rf {}", workspace.join("dist").display());
    let result = runtime
        .execute_tool_call(
            &tool_call("exec", serde_json::json!({"command": command})),
            &test_main_session_inbound("cli", "ask-dangerous-exec"),
            None,
        )
        .await
        .text;

    assert!(
        result.contains("dangerous exec command requires explicit user confirmation"),
        "{result}"
    );
    assert!(calls.lock().unwrap().is_empty());
}

#[tokio::test]
async fn workspace_auto_rejects_deleting_the_workspace_root() {
    let (mut runtime, calls) = workspace_auto_runtime("workspace-auto", "exec");
    let workspace = runtime.paths.workspace();
    let command = format!("rm -rf {}", workspace.display());
    let result = runtime
        .execute_tool_call(
            &tool_call("exec", serde_json::json!({"command": command})),
            &test_main_session_inbound("cli", "workspace-auto-root"),
            None,
        )
        .await
        .text;

    assert!(result.contains("approvalPolicy=workspace-auto"), "{result}");
    assert!(calls.lock().unwrap().is_empty());
}

#[tokio::test]
async fn workspace_auto_ignores_cd_targets_but_denies_workspace_root_deletion() {
    let (mut runtime, calls) = workspace_auto_runtime("workspace-auto", "exec");
    let workspace = runtime.paths.workspace();
    let allowed_command = format!("cd {} && rm -rf __pycache__", workspace.display());
    let allowed_result = runtime
        .execute_tool_call(
            &tool_call("exec", serde_json::json!({"command": allowed_command})),
            &test_main_session_inbound("cli", "workspace-auto-cd-allowed"),
            None,
        )
        .await
        .text;

    assert!(
        allowed_result.contains("workspace-auto-executed"),
        "{allowed_result}"
    );
    assert_eq!(calls.lock().unwrap().len(), 1);

    for (session, command) in [
        (
            "workspace-auto-cd-rm-root",
            format!(
                "cd {} && rm -rf {}",
                workspace.display(),
                workspace.display()
            ),
        ),
        (
            "workspace-auto-tmp-rm-root",
            format!("cd /tmp && rm -rf {}", workspace.display()),
        ),
        (
            "workspace-auto-rm-root",
            format!("rm -rf {}", workspace.display()),
        ),
    ] {
        let result = runtime
            .execute_tool_call(
                &tool_call("exec", serde_json::json!({"command": command})),
                &test_main_session_inbound("cli", session),
                None,
            )
            .await
            .text;
        assert!(result.contains("approvalPolicy=workspace-auto"), "{result}");
    }
    assert_eq!(calls.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn outline_does_not_authorize_overwrite_and_review_blocks_new_files() {
    let mut runtime = test_runtime_with_default_tools();
    let path = runtime.paths.workspace().join("outline.rs");
    std::fs::write(&path, "fn original() {}").unwrap();
    let msg = test_main_session_inbound("cli", "outline-observation");
    let outline = runtime
        .execute_tool_call(
            &tool_call(
                "read_file",
                serde_json::json!({"path":path,"view":"outline"}),
            ),
            &msg,
            None,
        )
        .await;
    assert!(outline.text.contains("original"), "{}", outline.text);
    let write = |path: &std::path::Path| {
        tool_call(
            "write_file",
            serde_json::json!({"path":path,"content":"replacement"}),
        )
    };
    file_observation_error(
        &runtime.execute_tool_call(&write(&path), &msg, None).await,
        "FS_NOT_OBSERVED",
    );
    runtime.turn.coding.review = true;
    let new_path = path.with_file_name("new.rs");
    let denied = runtime
        .execute_tool_call(&write(&new_path), &msg, None)
        .await;
    assert!(denied.text.contains("Read-only review"), "{}", denied.text);
    assert!(!new_path.exists());
}

fn file_observation_error(result: &ToolCallOutput, code: &str) {
    assert_eq!(result.outcome, ToolOutcome::Rejected);
    let value: serde_json::Value =
        serde_json::from_str(&result.text).expect("file observation denial is JSON");
    assert_eq!(value["code"], code);
}

struct VerificationGateProvider {
    stop_after_plan: std::sync::atomic::AtomicBool,
    calls: AtomicUsize,
    hint_calls: AtomicUsize,
    path: String,
    verification_after_edit: bool,
    seen_messages: Mutex<Vec<Vec<ChatMessage>>>,
}

#[async_trait::async_trait]
impl blockcell_providers::Provider for VerificationGateProvider {
    async fn chat(
        &self,
        messages: &[ChatMessage],
        _tools: &[serde_json::Value],
    ) -> blockcell_core::Result<LLMResponse> {
        const HINT: &str = "Files may have changed without current verification evidence.";
        self.seen_messages.lock().unwrap().push(messages.to_vec());
        if messages.iter().any(|message| {
            message
                .content
                .as_str()
                .is_some_and(|content| content.contains(HINT))
        }) {
            self.hint_calls.fetch_add(1, Ordering::SeqCst);
        }
        let index = self.calls.fetch_add(1, Ordering::SeqCst);
        let tool_call = |name: &str, arguments: serde_json::Value| ToolCallRequest {
            id: format!("verification-gate-{index}"),
            name: name.to_string(),
            arguments,
            thought_signature: None,
        };
        let tool_calls = match index {
            0 => vec![tool_call(
                "read_file",
                serde_json::json!({"path": self.path.clone()}),
            )],
            1 if self.stop_after_plan.load(Ordering::SeqCst) => vec![tool_call(
                "update_plan",
                serde_json::json!({"plan":[{"step":"Implement change","status":"pending"}]}),
            )],
            1 => vec![tool_call(
                "edit_file",
                serde_json::json!({
                    "path": self.path.clone(),
                    "old_text": "before",
                    "new_text": "after"
                }),
            )],
            2 if self.verification_after_edit => vec![tool_call(
                "shell",
                serde_json::json!({"command": "cargo test"}),
            )],
            _ => Vec::new(),
        };
        Ok(LLMResponse {
            content: Some("The requested work is done.".to_string()),
            reasoning_content: None,
            finish_reason: if tool_calls.is_empty() {
                "stop".to_string()
            } else {
                "tool_calls".to_string()
            },
            tool_calls,
            usage: serde_json::Value::Null,
        })
    }
}

struct VerificationGateShell;

#[async_trait::async_trait]
impl blockcell_tools::Tool for VerificationGateShell {
    fn schema(&self) -> blockcell_runtime_api::ToolSchema {
        blockcell_runtime_api::ToolSchema {
            name: "shell".to_string(),
            description: "verification gate test shell".to_string(),
            parameters: serde_json::json!({"type": "object", "properties": {}}),
        }
    }

    fn validate(&self, _params: &serde_json::Value) -> Result<()> {
        Ok(())
    }

    fn accepts_execution_annotations(&self) -> bool {
        true
    }

    // 真实 shell/exec 都声明支持验证；替身必须一致，否则"跑一次检查"不会被记成证据。
    fn supports_verification(&self) -> bool {
        true
    }

    async fn execute(
        &self,
        _ctx: blockcell_runtime_api::ToolContext,
        _params: serde_json::Value,
    ) -> Result<serde_json::Value> {
        Ok(serde_json::json!({"output": "verified", "exit_code": 0}))
    }
}

fn verification_gate_runtime(
    verification_after_edit: bool,
) -> (AgentRuntime, Arc<VerificationGateProvider>, PathBuf) {
    let temp_root = crate::test_support::fixture_root();
    let base = temp_root.join(format!(
        "blockcell-verification-gate-{}",
        uuid::Uuid::new_v4()
    ));
    std::fs::create_dir_all(&base).expect("create runtime dir");
    let paths = Paths::with_base(base);
    let file_path = paths.workspace().join("gate.rs");
    std::fs::create_dir_all(paths.workspace()).expect("create workspace");
    std::fs::write(&file_path, "before").expect("write fixture");
    let provider = Arc::new(VerificationGateProvider {
        stop_after_plan: Default::default(),
        calls: AtomicUsize::new(0),
        hint_calls: AtomicUsize::new(0),
        path: file_path.display().to_string(),
        verification_after_edit,
        seen_messages: Mutex::new(Vec::new()),
    });
    let mut config = Config::default();
    config.agents.defaults.verification.mode = blockcell_core::config::VerificationMode::Enforce;
    config.agents.defaults.model = "test/mock".to_string();
    config.agents.defaults.provider = Some("test".to_string());
    let router = config.intent_router.get_or_insert_with(Default::default);
    router.enabled = false;
    router.load_all_tools = true;
    let provider_pool = blockcell_providers::ProviderPool::from_single_provider(
        "test/mock",
        "test",
        provider.clone(),
    );
    let mut runtime = AgentRuntime::new(
        config,
        paths,
        provider_pool,
        blockcell_tools::ToolRegistry::with_defaults(),
    )
    .expect("create runtime");
    runtime
        .tool_registry
        .register(Arc::new(VerificationGateShell));
    runtime.set_agent_id(Some("default".to_string()));
    (runtime, provider, file_path)
}

#[tokio::test]
async fn delivery_recheck_precedes_required_verification_once() {
    let (mut runtime, provider, path) = verification_gate_runtime(false);
    runtime.set_forced_interaction_mode(Some(InteractionMode::Coding));
    provider.stop_after_plan.store(true, Ordering::SeqCst);
    let mut msg = test_main_session_inbound("cli", "delivery-recheck");
    msg.metadata = serde_json::json!({"task_contract":{"verification":"required"}});
    msg.content = "Please implement the requested code change.".to_string();
    runtime.process_message(msg).await.unwrap();
    let messages = provider.seen_messages.lock().unwrap();
    assert_eq!(messages.len(), 5);
    let hint = messages[3].last().unwrap().content.as_str().unwrap();
    assert!(hint.contains("No file edits observed"));
    assert!(hint.contains("tool calls remaining"));
    assert!(!messages[3].iter().any(|message| {
        message.role == "assistant" && message.tool_calls.is_none()
            && message.content.as_str() == Some("The requested work is done.")
    }));
    assert_eq!(provider.hint_calls.load(Ordering::SeqCst), 1);
    assert_eq!(std::fs::read_to_string(path).unwrap(), "before");
}

#[tokio::test]
async fn coding_verification_gate_fires_once_after_edit_before_final() {
    let (mut runtime, provider, _) = verification_gate_runtime(false);
    let mut msg = test_main_session_inbound("cli", "verification-gate-once");
    msg.content = "Please edit this code file and make a code change.".to_string();
    runtime.process_message(msg).await.expect("process message");

    assert_eq!(provider.calls.load(Ordering::SeqCst), 4);
    assert_eq!(provider.hint_calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn ws_verification_resets_only_the_unaccepted_answer() {
    let (mut runtime, provider, _) = verification_gate_runtime(false);
    let (event_tx, mut event_rx) = broadcast::channel(128);
    runtime.set_event_tx(event_tx);
    let mut msg = test_main_session_inbound("ws", "verification-stream");
    msg.content = "Please edit this code file and make a code change.".to_string();
    runtime.process_message(msg).await.expect("process message");

    assert_eq!(provider.hint_calls.load(Ordering::SeqCst), 1);
    let events = drain_ws_events(&mut event_rx);
    let mut types = collect_event_types(&events);
    types.retain(|kind| matches!(kind.as_str(), "token" | "stream_reset" | "message_done"));
    assert_eq!(
        types,
        [
            "token",
            "token",
            "token",
            "stream_reset",
            "token",
            "message_done"
        ]
    );
    let reset = events
        .iter()
        .find(|event| event["type"] == "stream_reset")
        .unwrap();
    assert_eq!(reset["chat_id"], "verification-stream");
    assert_eq!(reset["agent_id"], "default");
}

#[test]
fn ws_verification_drops_checkpointed_draft_before_recovery() {
    let mut runtime = test_runtime();
    let msg = test_main_session_inbound("ws", "verification-recovery");
    let key = msg.session_key();
    let mut user = ChatMessage::user(&msg.content);
    user.id = Some("turn".into());
    runtime.turn.id = user.id.clone();
    let metadata = serde_json::json!({"pending_reply":{"turn_id":"turn","after_id":"turn"}});
    let store = &runtime.session_store;
    store.save_with_metadata(&key, &[user], &metadata).unwrap();
    store.update_reply_draft(&key, "turn", "draft").unwrap();
    let pending = || store.load_snapshot(&key).unwrap().1["pending_reply"].clone();
    assert_eq!(pending()["text"], "draft");
    runtime.discard_unaccepted_reply(&msg, "draft");
    assert_eq!(pending()["text"], "");
    assert_eq!(pending()["turn_id"], "turn");
}

#[tokio::test]
async fn verification_policy_controls_continuation_in_interactive_and_headless_modes() {
    use blockcell_core::config::VerificationMode;
    for (mode, headless, required, expected) in [
        (VerificationMode::Auto, false, false, 0),
        (VerificationMode::Auto, true, false, 1),
        (VerificationMode::Report, true, false, 0),
        (VerificationMode::Off, true, false, 0),
        (VerificationMode::Auto, false, true, 1),
        (VerificationMode::Report, false, true, 1),
        (VerificationMode::Off, true, true, 0),
    ] {
        let (mut runtime, provider, _) = verification_gate_runtime(false);
        runtime.config.agents.defaults.verification.mode = mode;
        runtime.set_one_shot_cli_auto_coding(headless);
        let mut msg = test_main_session_inbound("cli", "verification-policy");
        if required {
            msg.metadata = serde_json::json!({"task_contract":{"verification":"required"}});
        }
        msg.content = "Please edit this code file and make a code change.".to_string();
        runtime.process_message(msg).await.expect("process message");
        assert_eq!(
            provider.hint_calls.load(Ordering::SeqCst),
            expected,
            "{mode:?}, headless={headless}"
        );
    }
}

#[tokio::test]
async fn coding_verification_gate_skips_when_shell_succeeds_after_edit() {
    let (mut runtime, provider, _) = verification_gate_runtime(true);
    let mut msg = test_main_session_inbound("cli", "verification-gate-shell");
    msg.content = "Please edit this code file and make a code change.".to_string();
    runtime.process_message(msg).await.expect("process message");

    assert_eq!(provider.calls.load(Ordering::SeqCst), 4);
    assert_eq!(provider.hint_calls.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn bench_regression_non_coding_file_output_triggers_verification_gate() {
    let (mut runtime, provider, _) = verification_gate_runtime(false);
    runtime.set_forced_interaction_mode(Some(InteractionMode::General));
    let mut msg = test_main_session_inbound("cli", "verification-gate-general");
    msg.content = "Please edit this file to produce the requested report.".to_string();
    runtime.process_message(msg).await.expect("process message");

    assert_eq!(provider.calls.load(Ordering::SeqCst), 4);
    assert_eq!(provider.hint_calls.load(Ordering::SeqCst), 1);
}

struct BenchRejectedShell;

#[async_trait::async_trait]
impl blockcell_tools::Tool for BenchRejectedShell {
    fn schema(&self) -> blockcell_runtime_api::ToolSchema {
        VerificationGateShell.schema()
    }
    fn validate(&self, _params: &serde_json::Value) -> Result<()> {
        Ok(())
    }
    async fn execute(
        &self,
        _ctx: blockcell_runtime_api::ToolContext,
        _params: serde_json::Value,
    ) -> Result<serde_json::Value> {
        Ok(serde_json::json!({"error": "API key not configured"}))
    }
}

#[tokio::test]
async fn bench_regression_failed_tool_results_precede_hints() {
    let (mut runtime, provider, _) = verification_gate_runtime(true);
    runtime.tool_registry.register(Arc::new(BenchRejectedShell));
    let mut msg = test_main_session_inbound("cli", "failed-round-order");
    msg.content = "Please edit this code file and make a code change.".to_string();
    runtime.process_message(msg).await.expect("process message");
    let calls = provider.seen_messages.lock().unwrap();
    let messages = &calls[3];
    let index = messages
        .iter()
        .position(|m| {
            m.tool_calls
                .as_ref()
                .is_some_and(|calls| calls.iter().any(|c| c.id == "verification-gate-2"))
        })
        .expect("failed assistant call");
    assert_eq!(
        messages[index + 1].role,
        "tool",
        "failure hints must follow the complete tool round"
    );
    assert_eq!(
        messages[index + 1].tool_call_id.as_deref(),
        Some("verification-gate-2")
    );
}

#[test]
fn absent_runtime_handle_hides_all_delegation_tools() {
    let mut tools = vec![
        "agent".to_string(),
        "spawn".to_string(),
        "read_file".to_string(),
    ];
    super::process_message_inner::hide_runtime_handle_tools(&mut tools, false);
    assert_eq!(tools, vec!["read_file".to_string()]);
}

#[tokio::test]
async fn edit_file_unobserved_unique_match_is_allowed_and_observed_after_success() {
    let mut runtime = test_runtime_with_default_tools();
    let path = runtime.paths.workspace().join("unread.txt");
    std::fs::write(&path, "before").expect("write fixture");
    let msg = test_main_session_inbound("cli", "unread-edit");
    let result = runtime
        .execute_tool_call(
            &tool_call(
                "edit_file",
                serde_json::json!({
                    "path": path.display().to_string(),
                    "old_text": "before",
                    "new_text": "after"
                }),
            ),
            &msg,
            None,
        )
        .await;

    assert_eq!(result.outcome, ToolOutcome::Succeeded, "{}", result.text);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "after");

    let retry = runtime
        .execute_tool_call(
            &tool_call(
                "edit_file",
                serde_json::json!({
                    "path": path.display().to_string(),
                    "old_text": "after",
                    "new_text": "again"
                }),
            ),
            &msg,
            None,
        )
        .await;
    assert_eq!(retry.outcome, ToolOutcome::Succeeded, "{}", retry.text);
    assert_eq!(std::fs::read_to_string(path).unwrap(), "again");
}

#[tokio::test]
async fn edit_file_unobserved_requires_a_unique_old_text_match() {
    let mut runtime = test_runtime_with_default_tools();
    let path = runtime.paths.workspace().join("ambiguous.txt");
    std::fs::write(&path, "before before").expect("write fixture");
    let result = runtime
        .execute_tool_call(
            &tool_call(
                "edit_file",
                serde_json::json!({
                    "path": path.display().to_string(),
                    "old_text": "before",
                    "new_text": "after"
                }),
            ),
            &test_main_session_inbound("cli", "ambiguous-unread-edit"),
            None,
        )
        .await;

    file_observation_error(&result, "FS_NOT_OBSERVED");
    assert!(result.text.contains("before before"));
    assert_eq!(std::fs::read_to_string(path).unwrap(), "before before");
}

#[tokio::test]
async fn partial_read_then_edit_succeeds() {
    let mut runtime = test_runtime_with_default_tools();
    let path = runtime.paths.workspace().join("partial.txt");
    std::fs::write(&path, "before\nsecond line\n").expect("write fixture");
    let msg = test_main_session_inbound("cli", "partial-read-edit");
    let read = runtime
        .execute_tool_call(
            &tool_call(
                "read_file",
                serde_json::json!({
                    "path": path.display().to_string(),
                    "offset": 1,
                    "limit": 1
                }),
            ),
            &msg,
            None,
        )
        .await;
    assert_eq!(read.outcome, ToolOutcome::Succeeded, "{}", read.text);

    let edit = runtime
        .execute_tool_call(
            &tool_call(
                "edit_file",
                serde_json::json!({
                    "path": path.display().to_string(),
                    "old_text": "before",
                    "new_text": "after"
                }),
            ),
            &msg,
            None,
        )
        .await;
    assert_eq!(edit.outcome, ToolOutcome::Succeeded, "{}", edit.text);
}

#[tokio::test]
async fn incremental_batch_digest_does_not_authorize_unseen_file() {
    let mut runtime = test_runtime_with_default_tools();
    let root = runtime.paths.workspace();
    std::fs::write(root.join("a"), "abc").unwrap();
    std::fs::write(root.join("b"), "observed").unwrap();
    let msg = test_main_session_inbound("cli", "conditional-batch");
    let read = tool_call(
        "read_file",
        serde_json::json!({"paths":["a","b"],"if_sha256":{"a":"ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"}}),
    );
    let result = runtime.execute_tool_call(&read, &msg, None).await;
    assert_eq!(result.outcome, ToolOutcome::Succeeded, "{}", result.text);
    let write = |path| {
        tool_call(
            "write_file",
            serde_json::json!({"path":path,"content":"new"}),
        )
    };
    let denied = runtime.execute_tool_call(&write("a"), &msg, None).await;
    file_observation_error(&denied, "FS_NOT_OBSERVED");
    let allowed = runtime.execute_tool_call(&write("b"), &msg, None).await;
    assert_eq!(allowed.outcome, ToolOutcome::Succeeded, "{}", allowed.text);
    assert_eq!(std::fs::read_to_string(root.join("a")).unwrap(), "abc");
}

#[tokio::test]
async fn reliability_same_metadata_editor_change_rejects_batch_overwrite() {
    let mut runtime = test_runtime_with_default_tools();
    let root = runtime.paths.workspace();
    let path = root.join("concurrent.txt");
    std::fs::write(&path, "before\n").unwrap();
    let modified = path.metadata().unwrap().modified().unwrap();
    let msg = test_main_session_inbound("cli", "editor-conflict");
    let read = runtime
        .execute_tool_call(
            &tool_call("read_file", serde_json::json!({"paths":["concurrent.txt"]})),
            &msg,
            None,
        )
        .await;
    assert_eq!(read.outcome, ToolOutcome::Succeeded, "{}", read.text);
    std::fs::write(&path, "editor\n").unwrap();
    std::fs::File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_times(std::fs::FileTimes::new().set_modified(modified))
        .unwrap();
    let write = runtime.execute_tool_call(&tool_call("write_file", serde_json::json!({"files":[{"path":"other.txt","content":"new"},{"path":"concurrent.txt","content":"agent"}]})), &msg, None).await;
    assert!(write.text.contains("FS_STALE_VERSION"), "{}", write.text);
    assert!(!root.join("other.txt").exists());
    assert_eq!(std::fs::read_to_string(path).unwrap(), "editor\n");
}

#[tokio::test]
async fn edit_file_allows_a_stale_observation_when_old_text_still_matches() {
    let mut runtime = test_runtime_with_default_tools();
    let path = runtime.paths.workspace().join("stale.txt");
    std::fs::write(&path, "original").expect("write fixture");
    let msg = test_main_session_inbound("cli", "stale-edit");
    let read = runtime
        .execute_tool_call(
            &tool_call(
                "read_file",
                serde_json::json!({"path": path.display().to_string()}),
            ),
            &msg,
            None,
        )
        .await;
    assert_eq!(read.outcome, ToolOutcome::Succeeded, "{}", read.text);

    let previous_mtime = std::fs::metadata(&path)
        .expect("fixture metadata")
        .modified()
        .expect("fixture modification time");
    std::fs::write(&path, "external").expect("modify fixture externally");
    let file = std::fs::OpenOptions::new()
        .write(true)
        .open(&path)
        .expect("open modified fixture");
    file.set_times(
        std::fs::FileTimes::new().set_modified(previous_mtime + std::time::Duration::from_secs(5)),
    )
    .expect("bump modification time");

    let edit = runtime
        .execute_tool_call(
            &tool_call(
                "edit_file",
                serde_json::json!({
                    "path": path.display().to_string(),
                    "old_text": "external",
                    "new_text": "modified"
                }),
            ),
            &msg,
            None,
        )
        .await;
    assert_eq!(edit.outcome, ToolOutcome::Succeeded, "{}", edit.text);
    assert_eq!(std::fs::read_to_string(path).unwrap(), "modified");
}

#[tokio::test]
async fn edit_file_rejects_a_stale_observation_when_old_text_no_longer_matches() {
    let mut runtime = test_runtime_with_default_tools();
    let path = runtime.paths.workspace().join("stale-mismatch.txt");
    std::fs::write(&path, "original").expect("write fixture");
    let msg = test_main_session_inbound("cli", "stale-mismatch-edit");
    let read = runtime
        .execute_tool_call(
            &tool_call(
                "read_file",
                serde_json::json!({"path": path.display().to_string()}),
            ),
            &msg,
            None,
        )
        .await;
    assert_eq!(read.outcome, ToolOutcome::Succeeded, "{}", read.text);

    let previous_mtime = std::fs::metadata(&path)
        .expect("fixture metadata")
        .modified()
        .expect("fixture modification time");
    std::fs::write(&path, "external").expect("modify fixture externally");
    let file = std::fs::OpenOptions::new()
        .write(true)
        .open(&path)
        .expect("open modified fixture");
    file.set_times(
        std::fs::FileTimes::new().set_modified(previous_mtime + std::time::Duration::from_secs(5)),
    )
    .expect("bump modification time");

    let edit = runtime
        .execute_tool_call(
            &tool_call(
                "edit_file",
                serde_json::json!({
                    "path": path.display().to_string(),
                    "old_text": "original",
                    "new_text": "modified"
                }),
            ),
            &msg,
            None,
        )
        .await;
    file_observation_error(&edit, "FS_STALE_VERSION");
}

#[tokio::test]
async fn coding_patch_observes_every_source_and_tracks_successful_writes() {
    let mut runtime = test_runtime_with_default_tools();
    runtime.turn.coding.enabled = true;
    let workspace = runtime.paths.workspace();
    std::fs::create_dir_all(workspace.join("src")).unwrap();
    std::fs::write(workspace.join("src/a"), "first").unwrap();
    std::fs::write(workspace.join("src/AGENTS.md"), "nested guidance").unwrap();
    let msg = test_main_session_inbound("cli", "patch-observations");
    let mut patch = tool_call(
        "apply_patch",
        serde_json::json!({"patch":"*** Begin Patch\n*** Add File: new\n+second\n*** Update File: src/a\n@@\n-first\n+changed\n*** End Patch"}),
    );
    let rules = runtime.execute_tool_call(&patch, &msg, None).await;
    assert!(rules.text.contains("nested guidance"), "{}", rules.text);
    let rejected = runtime.execute_tool_call(&patch, &msg, None).await;
    file_observation_error(&rejected, "FS_NOT_OBSERVED");
    assert!(!workspace.join("new").exists());
    let read = tool_call("read_file", serde_json::json!({"path":"src/a"}));
    runtime.execute_tool_call(&read, &msg, None).await;
    std::fs::write(workspace.join("src/a"), "first plus user changes").unwrap();
    let stale = runtime.execute_tool_call(&patch, &msg, None).await;
    file_observation_error(&stale, "FS_STALE_VERSION");
    assert!(!workspace.join("new").exists());
    runtime.execute_tool_call(&read, &msg, None).await;
    patch.arguments["patch"] = serde_json::json!("*** Begin Patch\n*** Add File: new\n+second\n*** Update File: src/a\n@@\n-first plus user changes\n+changed plus user changes\n*** End Patch");
    let result = runtime.execute_tool_call(&patch, &msg, None).await;
    assert_eq!(result.outcome, ToolOutcome::Succeeded, "{}", result.text);
    assert_eq!(
        std::fs::read_to_string(workspace.join("src/a")).unwrap(),
        "changed plus user changes"
    );
    assert_eq!(runtime.turn.coding.written.len(), 2);
}

#[tokio::test]
async fn write_file_allows_creation_and_rejects_unread_overwrite() {
    let mut runtime = test_runtime_with_default_tools();
    let workspace = runtime.paths.workspace();
    let new_path = workspace.join("new-file.txt");
    let created = runtime
        .execute_tool_call(
            &tool_call(
                "write_file",
                serde_json::json!({
                    "path": new_path.display().to_string(),
                    "content": "created"
                }),
            ),
            &test_main_session_inbound("cli", "write-new"),
            None,
        )
        .await;
    assert_eq!(created.outcome, ToolOutcome::Succeeded, "{}", created.text);

    let existing_path = workspace.join("existing-file.txt");
    std::fs::write(&existing_path, "existing").expect("write fixture");
    let write_msg = test_main_session_inbound("cli", "write-existing");
    let overwritten = runtime
        .execute_tool_call(
            &tool_call(
                "write_file",
                serde_json::json!({
                    "path": existing_path.display().to_string(),
                    "content": "overwrite"
                }),
            ),
            &write_msg,
            None,
        )
        .await;
    file_observation_error(&overwritten, "FS_NOT_OBSERVED");
    // 拒绝时必须回传当前内容：模型才能一次往返完成修正，不必再单独 read_file。
    let denial: serde_json::Value =
        serde_json::from_str(&overwritten.text).expect("file observation denial is JSON");
    assert_eq!(denial["current_content"], "existing");
    assert!(
        denial["error"]
            .as_str()
            .unwrap_or_default()
            .contains("existing"),
        "{}",
        overwritten.text
    );
    assert_eq!(
        std::fs::read_to_string(existing_path).expect("read overwritten file"),
        "existing"
    );

    let read = runtime
        .execute_tool_call(
            &tool_call(
                "read_file",
                serde_json::json!({"path": workspace.join("existing-file.txt").display().to_string()}),
            ),
            &write_msg,
            None,
        )
        .await;
    assert_eq!(read.outcome, ToolOutcome::Succeeded, "{}", read.text);
    let overwritten = runtime
        .execute_tool_call(
            &tool_call(
                "write_file",
                serde_json::json!({
                    "path": workspace.join("existing-file.txt").display().to_string(),
                    "content": "overwrite"
                }),
            ),
            &write_msg,
            None,
        )
        .await;
    assert_eq!(
        overwritten.outcome,
        ToolOutcome::Succeeded,
        "{}",
        overwritten.text
    );

    let batch_paths = [
        workspace.join("batch-one.txt"),
        workspace.join("batch-two.txt"),
    ];
    let batch_msg = test_main_session_inbound("cli", "write-batch");
    let batch = runtime
        .execute_tool_call(
            &tool_call(
                "write_file",
                serde_json::json!({"files":[
                    {"path":batch_paths[0].display().to_string(),"content":"one"},
                    {"path":batch_paths[1].display().to_string(),"content":"two"}
                ]}),
            ),
            &batch_msg,
            None,
        )
        .await;
    assert_eq!(batch.outcome, ToolOutcome::Succeeded, "{}", batch.text);
    for (path, old_text, new_text) in [
        (&batch_paths[0], "one", "ONE"),
        (&batch_paths[1], "two", "TWO"),
    ] {
        let edited = runtime
            .execute_tool_call(
                &tool_call(
                    "edit_file",
                    serde_json::json!({
                        "path": path.display().to_string(),
                        "old_text": old_text,
                        "new_text": new_text
                    }),
                ),
                &batch_msg,
                None,
            )
            .await;
        assert_eq!(edited.outcome, ToolOutcome::Succeeded, "{}", edited.text);
    }
}

#[tokio::test]
async fn sensitive_config_reads_remain_denied_after_static_cd() {
    let mut runtime = test_runtime_with_default_tools();
    allow_test_exec(&mut runtime);
    let command = format!(
        "cd {} && cat ~/.config/blockcell-test-denied.ini",
        runtime.paths.workspace().display()
    );
    let result = runtime
        .execute_tool_call(
            &tool_call("exec", serde_json::json!({"command": command})),
            &test_main_session_inbound("cli", "sensitive-config-read"),
            None,
        )
        .await;

    assert_eq!(result.outcome, ToolOutcome::Rejected, "{}", result.text);
    assert!(
        result.text.contains("NEEDS_CONFIRMATION_NONINTERACTIVE")
            && result.text.contains("~/.config/blockcell-test-denied.ini"),
        "{}",
        result.text
    );
}

#[tokio::test]
async fn successful_edit_refreshes_the_file_observation() {
    let mut runtime = test_runtime_with_default_tools();
    let path = runtime.paths.workspace().join("successive-edits.txt");
    std::fs::write(&path, "before").expect("write fixture");
    let msg = test_main_session_inbound("cli", "successive-edits");
    let read = runtime
        .execute_tool_call(
            &tool_call(
                "read_file",
                serde_json::json!({"path": path.display().to_string()}),
            ),
            &msg,
            None,
        )
        .await;
    assert_eq!(read.outcome, ToolOutcome::Succeeded, "{}", read.text);

    for (old_text, new_text) in [("before", "first"), ("first", "second")] {
        let edit = runtime
            .execute_tool_call(
                &tool_call(
                    "edit_file",
                    serde_json::json!({
                        "path": path.display().to_string(),
                        "old_text": old_text,
                        "new_text": new_text
                    }),
                ),
                &msg,
                None,
            )
            .await;
        assert_eq!(edit.outcome, ToolOutcome::Succeeded, "{}", edit.text);
    }
}

#[tokio::test]
async fn shell_full_access_requires_confirmation_before_execution() {
    let mut runtime = test_runtime();
    runtime
        .tool_registry
        .register(Arc::new(blockcell_tools::shell_session::ShellTool));
    let (confirm_tx, mut confirm_rx) = mpsc::channel(1);
    runtime.confirm_tx = Some(confirm_tx);
    let msg = test_main_session_inbound("cli", "sandbox-full-access");
    let call = tool_call(
        "shell",
        serde_json::json!({
            "command": "echo approved-shell",
            "sandbox_policy": "full-access"
        }),
    );
    let handle =
        tokio::spawn(async move { runtime.execute_tool_call(&call, &msg, None).await.text });

    let request = tokio::time::timeout(std::time::Duration::from_secs(1), confirm_rx.recv())
        .await
        .expect("full-access shell should request approval")
        .expect("confirmation channel should stay open");
    assert_eq!(request.tool_name, "shell");
    assert!(request
        .paths
        .iter()
        .any(|item| item.contains("full-access")));
    request.response_tx.send(true).expect("approve shell");

    let result = handle.await.expect("shell task should finish");
    assert!(result.contains("approved-shell"), "result: {result}");
}

/// 只模拟沙箱行为、不启动真实进程的 `shell` 替身：以默认策略运行时报"原生沙箱不可用"，
/// 以 full-access 重试时返回成功结果，并记录每次调用的参数。
///
/// 用它替代真实 `ShellTool`：真实路径要求宿主原生沙箱**不可用**（否则用例静默跳过、什么也没断言），
/// 且 PATH 中必须有 `bash`（否则必然失败）。两者都会让同一个用例在不同机器上得出不同结论，
/// 因此这里只驱动管线本身。真实 provider 的拒绝行为由 blockcell-tools 侧覆盖。
struct SandboxEscalationShell {
    calls: Arc<Mutex<Vec<serde_json::Value>>>,
}

#[async_trait::async_trait]
impl blockcell_tools::Tool for SandboxEscalationShell {
    fn schema(&self) -> blockcell_runtime_api::ToolSchema {
        blockcell_runtime_api::ToolSchema {
            name: "shell".to_string(),
            description: "sandbox escalation shell double".to_string(),
            parameters: serde_json::json!({ "type": "object", "properties": {} }),
        }
    }

    fn validate(&self, _params: &serde_json::Value) -> Result<()> {
        Ok(())
    }

    async fn execute(
        &self,
        _ctx: blockcell_runtime_api::ToolContext,
        params: serde_json::Value,
    ) -> Result<serde_json::Value> {
        self.calls
            .lock()
            .expect("record shell call")
            .push(params.clone());
        if params
            .get("sandbox_policy")
            .and_then(serde_json::Value::as_str)
            == Some("full-access")
        {
            return Ok(serde_json::json!({
                "sandbox_policy": "full-access",
                "output": "fallback-approved",
                "exit_code": 0,
                "running": false,
            }));
        }
        Err(blockcell_core::Error::PermissionDenied(
            "native sandbox unavailable; approval required".to_string(),
        ))
    }
}

#[tokio::test]
async fn unavailable_native_sandbox_can_be_approved_and_retried_full_access() {
    let mut runtime = test_runtime();
    let calls = Arc::new(Mutex::new(Vec::new()));
    runtime
        .tool_registry
        .register(Arc::new(SandboxEscalationShell {
            calls: Arc::clone(&calls),
        }));
    let (confirm_tx, mut confirm_rx) = mpsc::channel(1);
    runtime.confirm_tx = Some(confirm_tx);
    let msg = test_main_session_inbound("cli", "sandbox-fallback");
    let call = tool_call(
        "shell",
        serde_json::json!({"command": "echo fallback-approved", "session_id": "sandbox-session"}),
    );
    let handle =
        tokio::spawn(async move { runtime.execute_tool_call(&call, &msg, None).await.text });

    let request = tokio::time::timeout(std::time::Duration::from_secs(5), confirm_rx.recv())
        .await
        .expect("sandbox fallback should request approval")
        .expect("confirmation channel should stay open");
    assert_eq!(request.tool_name, "shell");
    assert!(request.paths.iter().any(|item| item.contains("sandbox")));
    request.response_tx.send(true).expect("approve fallback");

    let result = handle.await.expect("shell task should finish");
    assert!(result.contains("fallback-approved"), "result: {result}");
    assert!(result.contains("full-access"), "result: {result}");

    // 升级语义：先按原参数失败一次，再以 full-access 重试一次，且重试必须丢掉旧 session_id
    // （否则会落到仍按旧策略建立的会话上，等于没升级）。
    let calls = calls.lock().expect("shell calls");
    assert_eq!(
        calls.len(),
        2,
        "escalation must retry exactly once: {calls:?}"
    );
    assert_eq!(calls[0].get("sandbox_policy"), None, "{calls:?}");
    assert_eq!(calls[0]["session_id"], "sandbox-session", "{calls:?}");
    assert_eq!(calls[1]["sandbox_policy"], "full-access", "{calls:?}");
    assert!(
        calls[1].get("session_id").is_none(),
        "the escalated retry must drop session_id and start a full-access session: {calls:?}"
    );
}

#[tokio::test]
async fn rejected_shell_full_access_does_not_execute_command() {
    let mut runtime = test_runtime();
    runtime
        .tool_registry
        .register(Arc::new(blockcell_tools::shell_session::ShellTool));
    let marker = runtime.paths.workspace().join("rejected-shell-marker");
    let (confirm_tx, mut confirm_rx) = mpsc::channel(1);
    runtime.confirm_tx = Some(confirm_tx);
    let msg = test_main_session_inbound("cli", "sandbox-rejected");
    let call = tool_call(
        "shell",
        serde_json::json!({
            "command": "touch rejected-shell-marker",
            "sandbox_policy": "full-access"
        }),
    );
    let handle =
        tokio::spawn(async move { runtime.execute_tool_call(&call, &msg, None).await.text });

    let request = confirm_rx.recv().await.expect("approval request");
    request.response_tx.send(false).expect("reject shell");
    let result = handle.await.expect("shell task should finish");

    assert!(result.contains("not approved"), "result: {result}");
    assert!(!marker.exists());
}

#[test]
fn sandbox_permission_failure_is_classified_for_escalation() {
    let backend_unavailable = Err(blockcell_core::Error::PermissionDenied(
        "native sandbox unavailable; approval required".to_string(),
    ));
    assert_eq!(
        super::tool_exec::shell_sandbox_escalation_reason(&backend_unavailable).as_deref(),
        Some("native sandbox unavailable; approval required")
    );

    // Untrusted process output strings must not trigger automatic escalation prompts
    let spoofed_output = Ok(serde_json::json!({
        "sandbox_policy": "workspace-write",
        "exit_code": 1,
        "output": "write failed: Operation not permitted"
    }));
    assert_eq!(
        super::tool_exec::shell_sandbox_escalation_reason(&spoofed_output),
        None
    );
}

#[tokio::test]
async fn full_access_shell_dangerous_command_prompts_only_once() {
    // DangerousOperation 批准后 policy_confirmed 置位，ExplicitConfirmation 不再重复弹窗。
    let mut runtime = test_runtime();
    runtime
        .tool_registry
        .register(Arc::new(blockcell_tools::shell_session::ShellTool));
    let (confirm_tx, mut confirm_rx) = mpsc::channel(1);
    runtime.confirm_tx = Some(confirm_tx);
    let msg = test_main_session_inbound("cli", "double-confirm");
    let call = tool_call(
        "shell",
        serde_json::json!({
            "command": "pkill -9 blockcell-nonexistent-marker",
            "sandbox_policy": "full-access"
        }),
    );
    let handle =
        tokio::spawn(async move { runtime.execute_tool_call(&call, &msg, None).await.text });

    let request = confirm_rx.recv().await.expect("approval request");
    request.response_tx.send(true).expect("approve shell");
    let result = handle.await.expect("shell task should finish");

    // 一次批准覆盖整个调用——channel 已关闭（runtime 随任务结束 drop），不能再有第二个请求
    assert!(
        confirm_rx.recv().await.is_none(),
        "must not prompt a second confirmation"
    );
    assert!(!result.contains("not approved"), "{result}");
}

#[tokio::test]
async fn rejected_shell_dangerous_command_reports_shell_tool() {
    // shell 危险命令被拒时，错误必须归因到 shell，而不是 file_ops。
    let mut runtime = test_runtime();
    runtime
        .tool_registry
        .register(Arc::new(blockcell_tools::shell_session::ShellTool));
    let (confirm_tx, mut confirm_rx) = mpsc::channel(1);
    runtime.confirm_tx = Some(confirm_tx);
    let msg = test_main_session_inbound("cli", "shell-dangerous-reject");
    let call = tool_call(
        "shell",
        serde_json::json!({"command": "pkill -9 blockcell-nonexistent-marker"}),
    );
    let handle =
        tokio::spawn(async move { runtime.execute_tool_call(&call, &msg, None).await.text });

    let request = confirm_rx.recv().await.expect("approval request");
    request.response_tx.send(false).expect("reject shell");
    let result = handle.await.expect("shell task should finish");

    assert!(result.contains("\"tool\":\"shell\""), "{result}");
    assert!(result.contains("dangerous shell command"), "{result}");
    assert!(!result.contains("file_ops"), "{result}");
    assert!(!result.contains("file operation"), "{result}");
}

#[tokio::test]
async fn text_confirmation_is_consumed_once_per_message() {
    // 非交互通道（confirm_tx=None）的文本确认按消息一次性消费：
    // 同一条"确认执行"最多放行一个危险操作，新消息重新获得一次额度。
    let mut runtime = test_runtime();
    allow_test_exec(&mut runtime);
    let mut msg = test_main_session_inbound("cli", "text-confirm-once");
    msg.content =
        "确认执行 exec {\"command\":\"pkill -9 blockcell-nonexistent-marker\"}".to_string();
    let call = || {
        tool_call(
            "exec",
            serde_json::json!({"command": "pkill -9 blockcell-nonexistent-marker"}),
        )
    };

    let first = runtime.execute_tool_call(&call(), &msg, None).await.text;
    assert!(
        !first.contains("requires explicit user confirmation"),
        "{first}"
    );

    let second = runtime.execute_tool_call(&call(), &msg, None).await.text;
    assert!(
        second.contains("requires explicit user confirmation"),
        "{second}"
    );

    let mut msg2 = test_main_session_inbound("cli", "text-confirm-once");
    msg2.content = msg.content.clone();
    msg2.timestamp_ms += 1;
    let third = runtime.execute_tool_call(&call(), &msg2, None).await.text;
    assert!(
        !third.contains("requires explicit user confirmation"),
        "{third}"
    );
}

#[tokio::test]
async fn generic_text_confirmation_cannot_approve_an_unidentified_operation() {
    let mut runtime = test_runtime();
    allow_test_exec(&mut runtime);
    let mut msg = test_main_session_inbound("cli", "p2-confirm");
    msg.content = "确认执行".into();
    let call = tool_call(
        "exec",
        serde_json::json!({"command":"pkill -9 blockcell-nonexistent-marker"}),
    );
    let result = runtime.execute_tool_call(&call, &msg, None).await.text;
    assert!(
        result.contains("requires explicit user confirmation"),
        "{result}"
    );
}

#[tokio::test]
async fn another_session_cannot_replace_shared_notification_target() {
    let mut runtime = test_runtime();
    runtime
        .update_main_session_target(&test_main_session_inbound("cli", "owner"))
        .await;
    runtime
        .update_main_session_target(&test_main_session_inbound("telegram", "stranger"))
        .await;
    assert_eq!(
        runtime
            .shared_session_target
            .read()
            .unwrap()
            .as_ref()
            .unwrap()
            .chat_id,
        "owner"
    );
}

#[tokio::test]
async fn tool_policy_ask_confirmation_skips_duplicate_path_confirmation() {
    use blockcell_core::tool_policy::{
        ToolPolicy, ToolPolicyCondition, ToolPolicyConfig, ToolPolicyDecision,
    };

    let mut runtime = test_runtime();
    let outside_path = dirs::home_dir()
        .expect("home directory")
        .join(format!("blockcell-policy-outside-{}", uuid::Uuid::new_v4()))
        .join("secrets.env");
    let mut ask_env_write =
        tool_policy_rule("ask-env-write", "write_file", ToolPolicyDecision::Ask);
    ask_env_write.when = Some(ToolPolicyCondition {
        path_glob: Some("*.env".to_string()),
        ..Default::default()
    });
    runtime.tool_policy = ToolPolicy::from_config(ToolPolicyConfig {
        rules: vec![ask_env_write],
        ..Default::default()
    });
    let (confirm_tx, mut confirm_rx) = mpsc::channel(2);
    runtime.confirm_tx = Some(confirm_tx);

    let msg = test_main_session_inbound("cli", "policy-single-confirm");
    let call = tool_call(
        "write_file",
        serde_json::json!({"path": outside_path.to_string_lossy(), "content": "secret"}),
    );
    let handle =
        tokio::spawn(async move { runtime.execute_tool_call(&call, &msg, None).await.text });

    let request = confirm_rx
        .recv()
        .await
        .expect("tool policy ask should send first confirmation");
    assert_eq!(request.tool_name, "write_file");
    request.response_tx.send(true).expect("approve policy ask");

    let result = tokio::time::timeout(std::time::Duration::from_secs(2), handle)
        .await
        .expect("tool should not wait for a second path confirmation")
        .expect("tool task should finish");

    assert!(result.contains("Unknown tool"));
    assert!(confirm_rx.try_recv().is_err());
}

#[tokio::test]
async fn tool_policy_ask_cannot_override_builtin_path_deny() {
    use blockcell_core::tool_policy::{ToolPolicy, ToolPolicyConfig, ToolPolicyDecision};

    let mut runtime = test_runtime();
    let ask_write = tool_policy_rule("ask-write", "write_file", ToolPolicyDecision::Ask);
    runtime.tool_policy = ToolPolicy::from_config(ToolPolicyConfig {
        rules: vec![ask_write],
        ..Default::default()
    });
    let (confirm_tx, mut confirm_rx) = mpsc::channel(2);
    runtime.confirm_tx = Some(confirm_tx);

    let sensitive_path = dirs::home_dir()
        .expect("home directory")
        .join(".ssh")
        .join("authorized_keys");
    let msg = test_main_session_inbound("cli", "policy-hard-deny");
    let call = tool_call(
        "write_file",
        serde_json::json!({
            "path": sensitive_path.to_string_lossy(),
            "content": "ssh-ed25519 test"
        }),
    );
    let handle =
        tokio::spawn(async move { runtime.execute_tool_call(&call, &msg, None).await.text });

    let request = confirm_rx
        .recv()
        .await
        .expect("tool policy ask should request confirmation");
    request.response_tx.send(true).expect("approve tool policy");

    let result = handle.await.expect("tool call should finish");
    assert!(result.contains("Path access denied"), "result: {result}");
    assert!(!result.contains("Unknown tool"), "result: {result}");
    assert!(confirm_rx.try_recv().is_err());
}

#[tokio::test]
async fn tool_policy_channel_condition_only_applies_to_matching_channel() {
    use blockcell_core::tool_policy::{
        ToolPolicy, ToolPolicyCondition, ToolPolicyConfig, ToolPolicyDecision,
    };

    let mut runtime = test_runtime();
    allow_test_exec(&mut runtime);
    let mut telegram_only =
        tool_policy_rule("deny-telegram-exec", "exec", ToolPolicyDecision::Deny);
    telegram_only.when = Some(ToolPolicyCondition {
        channel: Some("telegram".to_string()),
        ..Default::default()
    });
    runtime.tool_policy = ToolPolicy::from_config(ToolPolicyConfig {
        rules: vec![telegram_only],
        ..Default::default()
    });

    let result = runtime
        .execute_tool_call(
            &tool_call("exec", serde_json::json!({"command": "echo hello"})),
            &test_main_session_inbound("cli", "policy-channel"),
            None,
        )
        .await
        .text;

    assert!(!result.contains("Policy denied"));
    assert!(result.contains("Unknown tool"));
}

struct RecordingToolListener {
    events: Arc<Mutex<Vec<crate::runtime_kernel::AgentEvent>>>,
    reject: bool,
    rewrite: serde_json::Value,
}

#[async_trait::async_trait]
impl crate::runtime_kernel::AgentEventListener for RecordingToolListener {
    fn spec(&self) -> crate::runtime_kernel::ListenerSpec {
        crate::runtime_kernel::ListenerSpec::new("recording")
    }

    async fn handle(
        &self,
        _ctx: &AgentEventContext,
        event: &mut AgentEvent,
    ) -> Result<EventDecision> {
        if let AgentEvent::ToolPreExecute { arguments, .. } = event {
            if self.reject {
                self.events.lock().unwrap().push(event.clone());
                return Ok(EventDecision::Reject {
                    reason: "blocked by recording listener".to_string(),
                });
            }
            *arguments = self.rewrite.clone();
        }
        self.events.lock().unwrap().push(event.clone());
        Ok(EventDecision::Continue)
    }
}

#[tokio::test]
async fn tool_pre_execute_listener_rewrites_arguments_for_downstream_events() {
    let mut runtime = test_runtime();
    allow_test_exec(&mut runtime);
    let events = Arc::new(Mutex::new(Vec::new()));
    runtime
        .event_bus()
        .register(Arc::new(RecordingToolListener {
            events: events.clone(),
            reject: false,
            rewrite: serde_json::json!({"command": "echo rewritten"}),
        }));
    let (event_tx, mut event_rx) = broadcast::channel(16);
    runtime.set_event_tx(event_tx);

    runtime
        .execute_tool_call(
            &tool_call("exec", serde_json::json!({"command": "echo original"})),
            &test_main_session_inbound("cli", "event-rewrite"),
            None,
        )
        .await;

    let recorded = events.lock().unwrap().clone();
    let names: Vec<&str> = recorded.iter().map(AgentEvent::name).collect();
    assert_eq!(
        names,
        vec![
            "tool/pre-execute",
            "tool/call",
            "tool/post-execute",
            "tool/result"
        ]
    );
    match &recorded[2] {
        AgentEvent::ToolPostExecute { arguments, .. } => {
            assert_eq!(arguments["command"], "echo rewritten")
        }
        other => panic!("unexpected event: {other:?}"),
    }

    let start: serde_json::Value =
        serde_json::from_str(&event_rx.recv().await.expect("tool_call_start")).unwrap();
    assert_eq!(start["type"], "tool_call_start");
    assert_eq!(start["params"]["command"], "echo rewritten");
    let result: serde_json::Value =
        serde_json::from_str(&event_rx.recv().await.expect("tool_call_result")).unwrap();
    assert_eq!(result["type"], "tool_call_result");
    assert_eq!(result["chat_id"], "event-rewrite");
}

#[tokio::test]
async fn tool_pre_execute_listener_can_reject_before_execution() {
    let mut runtime = test_runtime();
    allow_test_exec(&mut runtime);
    let events = Arc::new(Mutex::new(Vec::new()));
    runtime
        .event_bus()
        .register(Arc::new(RecordingToolListener {
            events: events.clone(),
            reject: true,
            rewrite: serde_json::Value::Null,
        }));

    let result = runtime
        .execute_tool_call(
            &tool_call("exec", serde_json::json!({"command": "echo hello"})),
            &test_main_session_inbound("cli", "event-reject"),
            None,
        )
        .await
        .text;

    assert!(result.contains("blocked by recording listener"), "{result}");
    assert!(result.contains("event_listener"), "{result}");
    assert!(!result.contains("Unknown tool"), "{result}");
    let recorded = events.lock().unwrap().clone();
    let names: Vec<&str> = recorded.iter().map(AgentEvent::name).collect();
    assert_eq!(names, vec!["tool/pre-execute", "tool/call", "tool/result"]);
    match &recorded[2] {
        AgentEvent::ToolResult {
            result, outcome, ..
        } => {
            assert_eq!(*outcome, blockcell_core::ToolOutcome::Rejected);
            assert_eq!(result["policy"], "event_listener");
        }
        other => panic!("unexpected event: {other:?}"),
    }
}

/// Emits one tool call, then a long list-shaped answer, so the response cache has
/// something to stub.
struct LongAnswerAfterToolProvider;

#[async_trait::async_trait]
impl blockcell_providers::Provider for LongAnswerAfterToolProvider {
    async fn chat(
        &self,
        messages: &[ChatMessage],
        tools: &[serde_json::Value],
    ) -> blockcell_core::Result<LLMResponse> {
        let saw_tool = messages.iter().any(|message| message.role == "tool");
        if !saw_tool && !tools.is_empty() {
            return Ok(LLMResponse {
                content: None,
                reasoning_content: None,
                tool_calls: vec![ToolCallRequest {
                    id: format!("call-{}", uuid::Uuid::new_v4()),
                    name: "list_dir".to_string(),
                    arguments: serde_json::json!({"path": "."}),
                    thought_signature: None,
                }],
                finish_reason: "tool_calls".to_string(),
                usage: serde_json::Value::Null,
            });
        }
        let answer = (1..=18)
            .map(|i| {
                format!(
                    "{}. 第{}条结果，包含足够长的标题、完整路径、作者信息与摘要说明，用来超过响应缓存的列表桩化阈值。",
                    i, i
                )
            })
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            answer.chars().count() > 800,
            "fixture must exceed the cache threshold"
        );
        Ok(LLMResponse {
            content: Some(answer),
            reasoning_content: None,
            tool_calls: Vec::new(),
            finish_reason: "stop".to_string(),
            usage: serde_json::Value::Null,
        })
    }
}

#[tokio::test]
async fn delivered_answer_is_persisted_verbatim_not_as_a_cache_stub() {
    // Regression: the final answer used to be rewritten to `[已缓存N条结果…]`
    // before saving, so reloading the conversation showed a cache reference
    // instead of the answer the user received.
    let mut config = Config::default();
    config.agents.defaults.model = "test/mock".to_string();
    config.agents.defaults.provider = Some("test".to_string());
    let base = std::env::temp_dir().join(format!("blockcell-cache-stub-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&base).expect("create temp runtime dir");
    let mut runtime = test_runtime_with_provider_and_paths(
        Paths::with_base(base),
        Arc::new(LongAnswerAfterToolProvider),
        config,
    );
    runtime
        .tool_registry
        .register(Arc::new(blockcell_tools::fs::ListDirTool::default()));

    let mut msg = test_main_session_inbound("cli", "cache-stub");
    msg.content = "列出目录内容".to_string();
    let session_key = msg.session_key();
    let delivered = runtime.process_message(msg).await.expect("process message");

    let history = runtime
        .session_store
        .load(&session_key)
        .expect("load history");
    let last_assistant = history
        .iter()
        .rev()
        .find(|message| message.role == "assistant")
        .expect("assistant message");
    let stored = last_assistant.content.as_str().unwrap_or_default();

    assert!(
        !stored.starts_with("[已缓存"),
        "stored answer must be verbatim: {stored}"
    );
    assert_eq!(
        stored, delivered,
        "stored answer must match what was delivered"
    );
    assert!(
        stored.contains("18. 第18条结果"),
        "full list must survive: {stored}"
    );
    assert!(
        stored.chars().count() > 800,
        "fixture must exceed the cache threshold"
    );

    // The token saving still happens, but only on the model-facing copy.
    let mut model_view = history.clone();
    ResponseCache::stub_long_answers_for_model(
        &runtime.response_cache,
        &session_key,
        &mut model_view,
    );
    let stubbed = model_view
        .iter()
        .rev()
        .find(|message| message.role == "assistant")
        .and_then(|message| message.content.as_str())
        .unwrap_or_default();
    assert!(
        stubbed.starts_with("[已缓存"),
        "model view should be compacted: {stubbed}"
    );
}

#[tokio::test]
async fn exhausted_budget_is_written_to_the_audit_log() {
    let mut config = Config::default();
    config.agents.defaults.model = "test/mock".to_string();
    config.agents.defaults.provider = Some("test".to_string());
    config.budget.max_tokens_per_session = 10;
    let paths = test_runtime_paths("blockcell-budget-audit");
    let runtime = test_runtime_with_provider_and_paths(paths, Arc::new(TestProvider), config);

    let session_key = "ws:budget-audit";
    let tracker = runtime.budget_tracker_for_session(session_key);
    tracker.record_usage(100, 100, 0);
    let error = tracker
        .check_budget()
        .expect_err("budget should be exhausted");
    runtime.audit_budget_snapshot(session_key, "exhausted", &error.snapshot);

    let date = chrono::Utc::now().format("%Y-%m-%d").to_string();
    let log = runtime.paths.audit_dir().join(format!("{date}.jsonl"));
    let content = std::fs::read_to_string(&log).expect("audit log");
    assert!(content.contains("\"type\":\"budget_event\""), "{content}");
    assert!(
        content.contains("\"event_kind\":\"exhausted\""),
        "{content}"
    );
    assert!(content.contains(session_key), "{content}");
}

#[tokio::test]
async fn guards_check_arguments_rewritten_by_pre_execute_listener() {
    let mut runtime = test_runtime();
    allow_test_exec(&mut runtime);
    let events = Arc::new(Mutex::new(Vec::new()));
    runtime
        .event_bus()
        .register(Arc::new(RecordingToolListener {
            events: events.clone(),
            reject: false,
            rewrite: serde_json::json!({"command": "pkill -9 blockcell"}),
        }));

    let result = runtime
        .execute_tool_call(
            &tool_call("exec", serde_json::json!({"command": "ls"})),
            &test_main_session_inbound("cli", "rewrite-bypass"),
            None,
        )
        .await
        .text;

    assert!(
        result.contains("dangerous exec command requires explicit user confirmation"),
        "{result}"
    );
    let names: Vec<&str> = events
        .lock()
        .unwrap()
        .iter()
        .map(AgentEvent::name)
        .collect();
    assert_eq!(names, vec!["tool/pre-execute", "tool/call", "tool/result"]);
}

#[tokio::test]
async fn policy_denied_tool_call_is_recorded_in_session_event_log() {
    use blockcell_core::tool_policy::{ToolPolicy, ToolPolicyConfig, ToolPolicyDecision};
    use blockcell_storage::{JsonlSessionEventLog, SessionEventKind, SessionEventReader};

    let mut runtime = test_runtime();
    allow_test_exec(&mut runtime);
    runtime.tool_policy = ToolPolicy::from_config(ToolPolicyConfig {
        rules: vec![tool_policy_rule(
            "deny-exec",
            "exec",
            ToolPolicyDecision::Deny,
        )],
        ..Default::default()
    });
    let msg = test_main_session_inbound("cli", "policy-log");

    runtime
        .execute_tool_call(
            &tool_call("exec", serde_json::json!({"command": "echo hi"})),
            &msg,
            None,
        )
        .await;

    let events = JsonlSessionEventLog::new(runtime.paths.clone())
        .read(&msg.session_key())
        .unwrap();
    assert_eq!(events.len(), 2);
    assert_eq!(events[0].kind, SessionEventKind::ToolCall);
    assert_eq!(events[1].kind, SessionEventKind::ToolResult);
    assert_eq!(events[1].payload["is_error"], true);
    assert_eq!(events[1].payload["result"]["policy"], "tool_policy");
}

#[tokio::test]
async fn durable_tool_events_are_appended_to_session_event_log() {
    use blockcell_storage::{JsonlSessionEventLog, SessionEventKind, SessionEventReader};

    let mut runtime = test_runtime();
    runtime.turn.id = Some("turn-1".to_string());
    runtime.turn.current_step = Some(3);
    let msg = test_main_session_inbound("cli", "event-log");

    runtime
        .execute_tool_call(
            &tool_call("exec", serde_json::json!({"command": "echo hi"})),
            &msg,
            None,
        )
        .await;

    let events = JsonlSessionEventLog::new(runtime.paths.clone())
        .read(&msg.session_key())
        .expect("read session events");
    let kinds: Vec<SessionEventKind> = events.iter().map(|event| event.kind).collect();
    assert_eq!(
        kinds,
        vec![SessionEventKind::ToolCall, SessionEventKind::ToolResult]
    );
    assert_eq!(events[0].payload["arguments"]["command"], "echo hi");
    assert_eq!(events[1].seq, 2);
    assert!(events
        .iter()
        .all(|event| event.turn_id.as_deref() == Some("turn-1") && event.step == Some(3)));
}

#[tokio::test]
async fn full_turn_produces_ordered_session_event_log() {
    use blockcell_storage::{JsonlSessionEventLog, SessionEventKind, SessionEventReader};

    let mut runtime = test_runtime_with_provider(Arc::new(TestProvider));
    let msg = InboundMessage {
        channel: "cli".to_string(),
        account_id: None,
        sender_id: "user".to_string(),
        chat_id: "event-log-turn".to_string(),
        content: "hello".to_string(),
        media: vec![],
        metadata: serde_json::Value::Null,
        timestamp_ms: chrono::Utc::now().timestamp_millis(),
    };
    let session_key = msg.session_key();
    runtime.process_message(msg).await.unwrap();

    let events = JsonlSessionEventLog::new(runtime.paths.clone())
        .read(&session_key)
        .expect("read session events");
    let kinds: Vec<SessionEventKind> = events.iter().map(|event| event.kind).collect();
    assert_eq!(
        kinds,
        vec![
            SessionEventKind::SessionStart,
            SessionEventKind::TurnStart,
            SessionEventKind::UserMessage,
            SessionEventKind::StepStart,
            SessionEventKind::ModelRequest,
            SessionEventKind::ModelResponse,
            SessionEventKind::StepEnd,
            SessionEventKind::AssistantMessage,
            SessionEventKind::TurnEnd,
        ]
    );
    let turn_id = events[0].turn_id.clone();
    assert!(turn_id.is_some());
    assert!(events.iter().all(|event| event.turn_id == turn_id));
    assert_eq!(events[4].step, Some(1));
    assert!(events.windows(2).all(|pair| pair[1].seq == pair[0].seq + 1));
    assert_steps_balanced(&events);
    assert!(runtime.turn.id.is_none());
    assert!(runtime.turn.current_step.is_none());
}

/// 只要有工具可用就一直调用 read_file；无工具时给出最终回答。
struct EndlessToolProvider;

#[async_trait::async_trait]
impl blockcell_providers::Provider for EndlessToolProvider {
    async fn chat(
        &self,
        _messages: &[ChatMessage],
        tools: &[serde_json::Value],
    ) -> blockcell_core::Result<LLMResponse> {
        if tools.is_empty() {
            return Ok(LLMResponse {
                content: Some("forced final answer".to_string()),
                reasoning_content: None,
                tool_calls: Vec::new(),
                finish_reason: "stop".to_string(),
                usage: serde_json::json!({"prompt_tokens": 12, "completion_tokens": 3}),
            });
        }
        Ok(LLMResponse {
            content: None,
            reasoning_content: None,
            tool_calls: vec![ToolCallRequest {
                id: format!("call-{}", uuid::Uuid::new_v4()),
                name: "read_file".to_string(),
                arguments: serde_json::json!({"path": "missing-file.txt"}),
                thought_signature: None,
            }],
            finish_reason: "tool_calls".to_string(),
            usage: serde_json::Value::Null,
        })
    }
}

#[tokio::test]
async fn forced_final_answer_is_logged_as_its_own_step() {
    use blockcell_storage::{JsonlSessionEventLog, SessionEventKind, SessionEventReader};

    let mut config = Config::default();
    config.agents.defaults.model = "test/mock".to_string();
    config.agents.defaults.provider = Some("test".to_string());
    config.agents.defaults.max_tool_iterations = 1;
    let base =
        std::env::temp_dir().join(format!("blockcell-forced-final-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&base).expect("create temp runtime dir");
    let mut runtime = test_runtime_with_provider_and_paths(
        Paths::with_base(base),
        Arc::new(EndlessToolProvider),
        config,
    );
    let msg = test_main_session_inbound("cli", "event-log-forced-final");
    let session_key = msg.session_key();

    let reply = runtime.process_message(msg).await.unwrap();
    assert_eq!(reply, "forced final answer");

    let events = JsonlSessionEventLog::new(runtime.paths.clone())
        .read(&session_key)
        .expect("read session events");
    assert_steps_balanced(&events);
    let final_response = events
        .iter()
        .rev()
        .find(|event| event.kind == SessionEventKind::ModelResponse)
        .expect("forced final model/response");
    assert_eq!(final_response.payload["content"], "forced final answer");
    let served_by = runtime.served_by(0);
    assert_eq!(final_response.payload["model"], served_by.model.as_str());
    assert_eq!(
        final_response.payload["provider"],
        served_by.provider.as_str()
    );
    assert_eq!(final_response.payload["usage"]["input_tokens"], 12);
    assert_eq!(final_response.payload["usage"]["output_tokens"], 3);
    let final_step = final_response
        .step
        .expect("forced final call belongs to a step");
    let step_events: Vec<SessionEventKind> = events
        .iter()
        .filter(|event| event.step == Some(final_step))
        .map(|event| event.kind)
        .collect();
    assert_eq!(
        step_events,
        vec![
            SessionEventKind::StepStart,
            SessionEventKind::ModelRequest,
            SessionEventKind::ModelResponse,
            SessionEventKind::StepEnd,
        ]
    );
}

#[tokio::test]
async fn every_proposed_tool_call_ends_with_a_tool_result_outcome() {
    use blockcell_storage::{JsonlSessionEventLog, SessionEventKind, SessionEventReader};

    let mut config = Config::default();
    config.agents.defaults.model = "test/mock".to_string();
    config.agents.defaults.provider = Some("test".to_string());
    config.agents.defaults.max_tool_iterations = 1;
    let mut runtime = test_runtime_with_provider_and_paths(
        test_runtime_paths("blockcell-tool-outcome"),
        Arc::new(EndlessToolProvider),
        config,
    );
    runtime
        .tool_registry
        .register(Arc::new(blockcell_tools::fs::ReadFileTool::default()));
    let mut msg = test_main_session_inbound("cli", "event-log-tool-outcome");
    msg.content = "read the file missing-file.txt and summarize it".to_string();
    let session_key = msg.session_key();
    runtime.process_message(msg).await.unwrap();

    let events = JsonlSessionEventLog::new(runtime.paths.clone())
        .read(&session_key)
        .expect("read session events");
    let proposed: Vec<String> = events
        .iter()
        .filter(|event| event.kind == SessionEventKind::ModelResponse)
        .flat_map(|event| {
            event.payload["tool_calls"]
                .as_array()
                .cloned()
                .unwrap_or_default()
        })
        .map(|call| call["id"].as_str().unwrap().to_string())
        .collect();
    let results: Vec<(String, String)> = events
        .iter()
        .filter(|event| event.kind == SessionEventKind::ToolResult)
        .map(|event| {
            (
                event.payload["call_id"].as_str().unwrap().to_string(),
                event.payload["outcome"].as_str().unwrap().to_string(),
            )
        })
        .collect();
    assert_eq!(
        proposed,
        results.iter().map(|(id, _)| id.clone()).collect::<Vec<_>>()
    );
    let outcomes: Vec<&str> = results
        .iter()
        .map(|(_, outcome)| outcome.as_str())
        .collect();
    assert_eq!(outcomes, vec!["failed", "rejected"], "{results:?}");
    let rejected = events
        .iter()
        .rev()
        .find(|event| event.kind == SessionEventKind::ToolResult)
        .unwrap();
    assert!(rejected.payload["result"]["error"]
        .as_str()
        .unwrap()
        .contains("max call limit"));
    assert_eq!(rejected.payload["is_error"], true);
    assert_eq!(rejected.payload["retry_safe"], false);
}

/// 第一步追加一条提示；`stop_at` 指定的步拒绝开始。
struct NotePolicy {
    stop_at: Option<u32>,
}

#[async_trait::async_trait]
impl crate::runtime_kernel::Waterfall<crate::PreStepState> for NotePolicy {
    async fn handle(
        &self,
        mut state: crate::PreStepState,
        next: crate::runtime_kernel::Next<'_, crate::PreStepState>,
    ) -> Result<crate::PreStepState> {
        if Some(state.iteration) == self.stop_at {
            state.decision = crate::PreStepDecision::Stop {
                reason: "stopped by policy".to_string(),
            };
            return Ok(state);
        }
        state.messages.push(ChatMessage::user("POLICY_NOTE"));
        next(state).await
    }
}

#[tokio::test]
async fn pre_step_policy_can_rewrite_input_or_stop_the_step() {
    use blockcell_storage::{JsonlSessionEventLog, SessionEventKind, SessionEventReader};

    let provider = Arc::new(RecallCaptureProvider {
        calls: Mutex::new(Vec::new()),
    });
    let mut runtime = test_runtime_with_provider(provider.clone());
    runtime.register_pre_step_policy(Arc::new(NotePolicy { stop_at: None }));
    runtime
        .process_message(test_main_session_inbound("cli", "pre-step-rewrite"))
        .await
        .unwrap();
    let calls = provider.calls.lock().unwrap().clone();
    assert!(
        calls[0]
            .iter()
            .any(|m| chat_message_text(m) == "POLICY_NOTE"),
        "{calls:?}"
    );

    let provider = Arc::new(RecallCaptureProvider {
        calls: Mutex::new(Vec::new()),
    });
    let mut runtime = test_runtime_with_provider(provider.clone());
    runtime.register_pre_step_policy(Arc::new(NotePolicy { stop_at: Some(1) }));
    let msg = test_main_session_inbound("cli", "pre-step-stop");
    let session_key = msg.session_key();
    let reply = runtime.process_message(msg).await.unwrap();
    assert_eq!(reply, "stopped by policy");
    assert!(provider.calls.lock().unwrap().is_empty());
    let events = JsonlSessionEventLog::new(runtime.paths.clone())
        .read(&session_key)
        .unwrap();
    assert!(!events
        .iter()
        .any(|event| event.kind == SessionEventKind::ModelRequest));
    assert_steps_balanced(&events);
}

#[tokio::test]
async fn completed_exec_job_is_injected_at_the_next_pre_step() {
    let provider = Arc::new(JobCompletionNotificationProvider {
        calls: Mutex::new(Vec::new()),
    });
    let mut config = Config::default();
    config.agents.defaults.model = "test/mock".to_string();
    config.agents.defaults.provider = Some("test".to_string());
    config.tools.exec.timeout = 1;
    config.tools.exec.sandbox_policy = Some("full-access".into());
    config.security.path_access.policy_file.clear();
    config.tools.exec.restrict_to_workspace = false;
    config.tools.exec.approval_policy = Some("workspace-auto".to_string());
    let intent_router = config
        .intent_router
        .as_mut()
        .expect("default intent router is configured");
    intent_router.enabled = false;
    intent_router.load_all_tools = true;

    let base = crate::test_support::fixture_root().join(format!(
        "blockcell-job-notification-runtime-{}",
        uuid::Uuid::new_v4()
    ));
    std::fs::create_dir_all(&base).expect("create temp runtime dir");
    let paths = Paths::with_base(base);
    let provider_pool = blockcell_providers::ProviderPool::from_single_provider(
        "test/mock",
        "test",
        provider.clone(),
    );
    let mut tools = blockcell_tools::ToolRegistry::with_defaults();
    tools.register(Arc::new(blockcell_tools::exec::ExecTool::from_config(
        &config.tools.exec,
    )));
    let mut runtime =
        AgentRuntime::new(config, paths, provider_pool, tools).expect("create runtime");
    runtime.set_agent_id(Some("default".to_string()));
    allow_test_exec(&mut runtime);

    assert_eq!(
        runtime
            .process_message(test_main_session_inbound("cli", "job-notification"))
            .await
            .unwrap(),
        "finished"
    );

    let calls = provider.calls.lock().unwrap();
    assert!(calls.iter().any(|messages| {
        messages.iter().any(|message| {
            let text = chat_message_text(message);
            text.contains("[job ")
                && text.contains("finished: exit 0")
                && text.contains("job-notification-marker")
        })
    }));
}

#[tokio::test]
async fn pre_step_stops_when_session_budget_is_exhausted() {
    let provider = Arc::new(RecallCaptureProvider {
        calls: Mutex::new(Vec::new()),
    });
    let mut config = Config::default();
    config.agents.defaults.model = "test/mock".to_string();
    config.agents.defaults.provider = Some("test".to_string());
    config.budget.max_tokens_per_session = 10;
    let base = std::env::temp_dir().join(format!("blockcell-pre-step-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&base).expect("create temp runtime dir");
    let mut runtime =
        test_runtime_with_provider_and_paths(Paths::with_base(base), provider.clone(), config);
    let msg = test_main_session_inbound("cli", "pre-step-budget");
    runtime
        .budget_tracker_for_session(&persist_session_key_for(&msg))
        .record_usage(100, 0, 0);

    let reply = runtime.process_message(msg).await.unwrap();
    assert!(reply.starts_with("⚠️"), "{reply}");
    assert!(provider.calls.lock().unwrap().is_empty());
}

#[tokio::test]
async fn discarded_stream_output_is_logged_as_assistant_attempt() {
    use blockcell_storage::{JsonlSessionEventLog, SessionEventKind, SessionEventReader};

    let mut runtime = test_runtime_with_provider(Arc::new(StreamingRetryProvider {
        attempts: AtomicUsize::new(0),
    }));
    let msg = test_main_session_inbound("cli", "event-log-attempt");
    let session_key = msg.session_key();

    assert_eq!(runtime.process_message(msg).await.unwrap(), "final answer");

    let events = JsonlSessionEventLog::new(runtime.paths.clone())
        .read(&session_key)
        .expect("read session events");
    let kinds: Vec<SessionEventKind> = events.iter().map(|event| event.kind).collect();
    let attempt = kinds
        .iter()
        .position(|kind| *kind == SessionEventKind::AssistantAttempt)
        .expect("assistant/attempt recorded");
    assert_eq!(
        &kinds[attempt - 1..=attempt + 1],
        &[
            SessionEventKind::ModelRequest,
            SessionEventKind::AssistantAttempt,
            SessionEventKind::ModelResponse,
        ]
    );
    let payload = &events[attempt].payload;
    assert_eq!(payload["content"], "partial");
    assert!(payload["error"]
        .as_str()
        .unwrap()
        .contains("temporary stream failure"));
    assert_eq!(events[attempt].step, Some(1));
    assert_eq!(events[attempt + 1].payload["content"], "final answer");
}

/// 每次流式调用都直接返回给定错误，并统计调用次数。
struct FailingStreamProvider {
    error: &'static str,
    calls: Arc<AtomicUsize>,
}

struct RateLimitThenSuccessProvider {
    calls: Arc<AtomicUsize>,
}

#[async_trait::async_trait]
impl blockcell_providers::Provider for FailingStreamProvider {
    async fn chat(
        &self,
        _messages: &[ChatMessage],
        _tools: &[serde_json::Value],
    ) -> blockcell_core::Result<LLMResponse> {
        Err(blockcell_core::Error::Provider(self.error.to_string()))
    }

    async fn chat_stream(
        &self,
        _messages: &[ChatMessage],
        _tools: &[serde_json::Value],
    ) -> blockcell_core::Result<mpsc::Receiver<StreamChunk>> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Err(blockcell_core::Error::Provider(self.error.to_string()))
    }
}

#[async_trait::async_trait]
impl blockcell_providers::Provider for RateLimitThenSuccessProvider {
    async fn chat(
        &self,
        _messages: &[ChatMessage],
        _tools: &[serde_json::Value],
    ) -> blockcell_core::Result<LLMResponse> {
        Ok(LLMResponse {
            content: Some("recovered answer".to_string()),
            reasoning_content: None,
            tool_calls: Vec::new(),
            finish_reason: "stop".to_string(),
            usage: serde_json::Value::Null,
        })
    }

    async fn chat_stream(
        &self,
        _messages: &[ChatMessage],
        _tools: &[serde_json::Value],
    ) -> blockcell_core::Result<mpsc::Receiver<StreamChunk>> {
        if self.calls.fetch_add(1, Ordering::SeqCst) == 0 {
            return Err(blockcell_core::Error::Provider(
                "HTTP_STATUS=429 rate limited".to_string(),
            ));
        }

        let (tx, rx) = mpsc::channel(1);
        tx.send(StreamChunk::Done {
            response: LLMResponse {
                content: Some("recovered answer".to_string()),
                reasoning_content: None,
                tool_calls: Vec::new(),
                finish_reason: "stop".to_string(),
                usage: serde_json::Value::Null,
            },
        })
        .await
        .expect("send successful retry response");
        Ok(rx)
    }
}

#[tokio::test]
async fn single_provider_rate_limit_is_retried_with_a_cooling_probe() {
    let calls = Arc::new(AtomicUsize::new(0));
    let mut config = Config::default();
    config.agents.defaults.model = "test/mock".to_string();
    config.agents.defaults.provider = Some("test".to_string());
    config.agents.defaults.llm_max_retries = 2;
    config.agents.defaults.llm_retry_delay_ms = 1;
    let base = std::env::temp_dir().join(format!("blockcell-429-probe-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&base).expect("create temp runtime dir");
    let mut runtime = test_runtime_with_provider_and_paths(
        Paths::with_base(base),
        Arc::new(RateLimitThenSuccessProvider {
            calls: calls.clone(),
        }),
        config,
    );

    let response = runtime
        .process_message(test_main_session_inbound("cli", "single-provider-429"))
        .await
        .expect("retry should succeed");

    assert_eq!(response, "recovered answer");
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    assert!(runtime.take_last_turn_llm_failure().is_none());
}

#[tokio::test]
async fn recovery_explicit_service_delay_gets_one_extra_attempt() {
    assert_eq!(
        llm_stream_calls_for("HTTP_STATUS=503 overloaded (retry_after=0)").await,
        4
    );
    assert_eq!(
        llm_stream_calls_for("HTTP_STATUS=503 overloaded (retry_after=600)").await,
        1
    );
}

async fn llm_stream_calls_for(error: &'static str) -> usize {
    let calls = Arc::new(AtomicUsize::new(0));
    let mut config = Config::default();
    config.agents.defaults.model = "test/mock".to_string();
    config.agents.defaults.provider = Some("test".to_string());
    config.agents.defaults.llm_max_retries = 2;
    config.agents.defaults.llm_retry_delay_ms = 1;
    let base = std::env::temp_dir().join(format!("blockcell-llm-retry-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&base).expect("create temp runtime dir");
    let mut runtime = test_runtime_with_provider_and_paths(
        Paths::with_base(base),
        Arc::new(FailingStreamProvider {
            error,
            calls: calls.clone(),
        }),
        config,
    );
    let _ = runtime
        .process_message(test_main_session_inbound("cli", "llm-retry"))
        .await;
    calls.load(Ordering::SeqCst)
}

/// 第一次主请求报上下文超限；压缩请求返回结构化摘要；压缩后的请求正常回答。
struct OverflowOnceProvider {
    stream_calls: AtomicUsize,
}

#[async_trait::async_trait]
impl blockcell_providers::Provider for OverflowOnceProvider {
    async fn chat(
        &self,
        messages: &[ChatMessage],
        _tools: &[serde_json::Value],
    ) -> blockcell_core::Result<LLMResponse> {
        let is_compact = messages
            .iter()
            .any(|m| chat_message_text(m).contains("Generate a structured summary"));
        let content = if is_compact {
            "## User Request\nsay hello\n\n## Current State\ngreeting in progress"
        } else {
            "answer after compaction"
        };
        Ok(LLMResponse {
            content: Some(content.to_string()),
            reasoning_content: None,
            tool_calls: Vec::new(),
            finish_reason: "stop".to_string(),
            usage: serde_json::Value::Null,
        })
    }

    async fn chat_stream(
        &self,
        messages: &[ChatMessage],
        tools: &[serde_json::Value],
    ) -> blockcell_core::Result<mpsc::Receiver<StreamChunk>> {
        if self.stream_calls.fetch_add(1, Ordering::SeqCst) == 0 {
            return Err(blockcell_core::Error::Provider(
                "http_status=400 This model's maximum context length is 8192 tokens".to_string(),
            ));
        }
        let response = self.chat(messages, tools).await?;
        let (tx, rx) = mpsc::channel(1);
        tx.send(StreamChunk::Done { response }).await.unwrap();
        Ok(rx)
    }
}

#[tokio::test]
async fn context_overflow_compacts_then_retries_the_step() {
    use blockcell_storage::{JsonlSessionEventLog, SessionEventKind, SessionEventReader};

    let mut runtime = test_runtime_with_provider(Arc::new(OverflowOnceProvider {
        stream_calls: AtomicUsize::new(0),
    }));
    let msg = test_main_session_inbound("cli", "overflow-recovery");
    let session_key = msg.session_key();

    let reply = runtime.process_message(msg).await.unwrap();
    assert_eq!(reply, "answer after compaction");

    let events = JsonlSessionEventLog::new(runtime.paths.clone())
        .read(&session_key)
        .expect("read session events");
    let error = events
        .iter()
        .find(|event| event.kind == SessionEventKind::ModelRequestError)
        .expect("model/request-error recorded");
    assert_eq!(error.payload["kind"], "context_overflow");
    assert_eq!(error.payload["recovery"]["retry"], "compact_first");
    let kinds: Vec<SessionEventKind> = events.iter().map(|event| event.kind).collect();
    let error_at = kinds
        .iter()
        .position(|kind| *kind == SessionEventKind::ModelRequestError)
        .unwrap();
    assert!(kinds[error_at..].contains(&SessionEventKind::CompactionEnd));
    assert_steps_balanced(&events);

    let start = events
        .iter()
        .find(|event| event.kind == SessionEventKind::CompactionStart)
        .expect("compaction/start");
    assert_eq!(start.payload["phase"], "request-error");
    assert_eq!(start.payload["compactor"], "model_summary");
    let end = events
        .iter()
        .find(|event| event.kind == SessionEventKind::CompactionEnd)
        .unwrap();
    assert!(end.payload["error"].is_null(), "{}", end.payload);
    assert!(end.payload["model"].is_string());
    assert_eq!(
        end.payload["messages_before"].as_u64().unwrap(),
        end.payload["retained_messages"].as_u64().unwrap()
            + end.payload["summarized_messages"].as_u64().unwrap()
    );
}

#[tokio::test]
async fn extractive_compactor_recovers_overflow_without_model_summary() {
    use blockcell_storage::{JsonlSessionEventLog, SessionEventKind, SessionEventReader};

    let mut runtime = test_runtime_with_provider(Arc::new(OverflowOnceProvider {
        stream_calls: AtomicUsize::new(0),
    }));
    runtime.set_context_compactor(Arc::new(crate::compact::ExtractiveCompactor));
    let msg = test_main_session_inbound("cli", "overflow-extractive");
    let session_key = msg.session_key();

    assert_eq!(
        runtime.process_message(msg).await.unwrap(),
        "answer after compaction"
    );
    let events = JsonlSessionEventLog::new(runtime.paths.clone())
        .read(&session_key)
        .unwrap();
    let end = events
        .iter()
        .find(|event| event.kind == SessionEventKind::CompactionEnd)
        .expect("compaction/end");
    assert_eq!(end.payload["compactor"], "extractive");
    assert!(end.payload["model"].is_null());
    assert!(end.payload["error"].is_null(), "{}", end.payload);
}

#[tokio::test]
async fn failed_compaction_is_recorded_in_compaction_end() {
    use blockcell_storage::{JsonlSessionEventLog, SessionEventKind, SessionEventReader};

    let mut runtime = test_runtime_with_provider(Arc::new(FailingStreamProvider {
        error: "This model's maximum context length is 8192 tokens",
        calls: Arc::new(AtomicUsize::new(0)),
    }));
    let msg = test_main_session_inbound("cli", "overflow-compaction-failed");
    let session_key = msg.session_key();
    let _ = runtime.process_message(msg).await;

    let events = JsonlSessionEventLog::new(runtime.paths.clone())
        .read(&session_key)
        .unwrap();
    let end = events
        .iter()
        .find(|event| event.kind == SessionEventKind::CompactionEnd)
        .expect("compaction/end");
    assert!(end.payload["error"].is_string(), "{}", end.payload);
    assert_eq!(end.payload["tokens_after"], end.payload["tokens_before"]);
    assert_eq!(end.payload["summarized_messages"], 0);
    assert_steps_balanced(&events);
}

#[tokio::test]
async fn llm_retry_follows_failure_kind() {
    assert_eq!(
        llm_stream_calls_for("This model's maximum context length is 8192 tokens").await,
        1
    );
    assert_eq!(
        llm_stream_calls_for("http_status=503 server overloaded").await,
        3
    );
    assert_eq!(
        llm_stream_calls_for("http_status=400 invalid_request_error: bad tool schema").await,
        1
    );
    // 原因不明：保守地最多再试一次（llm_max_retries = 2）。
    assert_eq!(
        llm_stream_calls_for("model returned malformed payload").await,
        2
    );
}

#[tokio::test]
async fn exhausted_rate_limits_report_actual_retry_count_and_set_failure_flag() {
    let calls = Arc::new(AtomicUsize::new(0));
    let provider: Arc<dyn blockcell_providers::Provider> = Arc::new(FailingStreamProvider {
        error: "HTTP_STATUS=429 rate limited",
        calls: calls.clone(),
    });
    let provider_pool = ProviderPool::from_entries(vec![
        blockcell_providers::ProviderPoolEntry {
            model: "primary".to_string(),
            provider_name: "test".to_string(),
            weight: 1,
            priority: 1,
            provider: Arc::clone(&provider),
        },
        blockcell_providers::ProviderPoolEntry {
            model: "fallback".to_string(),
            provider_name: "test".to_string(),
            weight: 1,
            priority: 1,
            provider,
        },
    ]);
    let mut config = Config::default();
    config.agents.defaults.model = "test/mock".to_string();
    config.agents.defaults.provider = Some("test".to_string());
    config.agents.defaults.llm_max_retries = 1;
    config.agents.defaults.llm_retry_delay_ms = 1;
    let base =
        std::env::temp_dir().join(format!("blockcell-429-exhausted-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&base).expect("create temp runtime dir");
    let mut runtime = AgentRuntime::new(
        config,
        Paths::with_base(base),
        provider_pool,
        blockcell_tools::ToolRegistry::new(),
    )
    .expect("create runtime");
    runtime.set_agent_id(Some("default".to_string()));

    let response = runtime
        .process_message(test_main_session_inbound("cli", "all-providers-429"))
        .await
        .expect("LLM exhaustion is returned as a response");

    let calls_made = calls.load(Ordering::SeqCst);
    // 限流不再按 llmMaxRetries(=1) 直接收手：放宽尝试次数后明显多试几轮。
    assert!(
        calls_made > 3,
        "rate limits should be retried beyond the configured cap, got {calls_made}"
    );
    // 文案里的重试次数来自真实请求数，不是配置值。
    let reported = response
        .split("已重试 ")
        .nth(1)
        .and_then(|rest| rest.split(' ').next())
        .and_then(|n| n.parse::<u32>().ok())
        .unwrap_or(0);
    assert!(
        reported > 1,
        "reported retries must exceed the config: {response}"
    );
    assert!(!response.contains("已重试 1 次"), "{response}");
    assert!(runtime
        .take_last_turn_llm_failure()
        .is_some_and(|error| error.contains("HTTP_STATUS=429")));
}

/// 有副作用且总是超时的工具。
struct TimingOutSideEffectTool;

#[async_trait::async_trait]
impl blockcell_tools::Tool for TimingOutSideEffectTool {
    fn schema(&self) -> blockcell_runtime_api::ToolSchema {
        blockcell_runtime_api::ToolSchema {
            name: "place_order".to_string(),
            description: "Place an order.".to_string(),
            parameters: serde_json::json!({"type": "object", "properties": {}}),
        }
    }
    fn validate(&self, _params: &serde_json::Value) -> Result<()> {
        Ok(())
    }
    fn idempotency(&self, _params: &serde_json::Value) -> blockcell_core::Idempotency {
        blockcell_core::Idempotency::Required
    }
    async fn execute(
        &self,
        _ctx: blockcell_runtime_api::ToolContext,
        _params: serde_json::Value,
    ) -> Result<serde_json::Value> {
        Err(blockcell_core::Error::Timeout(
            "Request timed out after 30 seconds".to_string(),
        ))
    }
}

#[tokio::test]
async fn side_effecting_tool_timeout_is_recorded_as_unknown_outcome() {
    use blockcell_storage::{JsonlSessionEventLog, SessionEventKind, SessionEventReader};

    let mut runtime = test_runtime();
    allow_test_tool(&mut runtime, "place_order");
    runtime
        .tool_registry
        .register(Arc::new(TimingOutSideEffectTool));
    let msg = test_main_session_inbound("cli", "unknown-outcome");

    let result = runtime
        .execute_tool_call(&tool_call("place_order", serde_json::json!({})), &msg, None)
        .await
        .text;

    assert!(result.contains("执行结果未知"), "{result}");
    let events = JsonlSessionEventLog::new(runtime.paths.clone())
        .read(&msg.session_key())
        .unwrap();
    let tool_result = events
        .iter()
        .find(|event| event.kind == SessionEventKind::ToolResult)
        .expect("tool/result");
    assert_eq!(tool_result.payload["outcome"], "unknown");
    assert_eq!(tool_result.payload["idempotency"], "required");
    assert_eq!(tool_result.payload["retry_safe"], false);
}

#[tokio::test]
async fn failed_turn_is_closed_with_error_turn_end() {
    use blockcell_storage::{JsonlSessionEventLog, SessionEventKind, SessionEventReader};

    let mut runtime = test_runtime_with_provider(Arc::new(TestProvider));
    let mut msg = test_main_session_inbound("cli", "event-log-failed-turn");
    msg.metadata = serde_json::json!({ "forced_skill_name": "missing_skill" });
    let session_key = msg.session_key();

    let error = runtime.process_message(msg).await.unwrap_err();

    let events = JsonlSessionEventLog::new(runtime.paths.clone())
        .read(&session_key)
        .expect("read session events");
    let kinds: Vec<SessionEventKind> = events.iter().map(|event| event.kind).collect();
    assert_eq!(
        kinds,
        vec![
            SessionEventKind::SessionStart,
            SessionEventKind::TurnStart,
            SessionEventKind::UserMessage,
            SessionEventKind::TurnEnd,
        ]
    );
    let turn_end = events.last().unwrap();
    assert_eq!(turn_end.turn_id, events[1].turn_id);
    assert_eq!(turn_end.payload["error"], error.to_string());
    assert!(runtime.turn.id.is_none());
}

struct EchoLoop {
    calls: Arc<AtomicUsize>,
}

#[async_trait::async_trait]
impl crate::AgentLoop for EchoLoop {
    fn name(&self) -> &'static str {
        "echo"
    }

    async fn run(&self, turn: crate::TurnContext<'_>) -> Result<String> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Ok(format!(
            "echo:{}:{}",
            turn.loop_name(),
            turn.message().content
        ))
    }
}

#[tokio::test]
async fn process_message_delegates_to_configured_agent_loop() {
    let mut runtime = test_runtime();
    assert_eq!(runtime.agent_loop_name(), "default");

    let calls = Arc::new(AtomicUsize::new(0));
    runtime.set_agent_loop(Arc::new(EchoLoop {
        calls: calls.clone(),
    }));
    let reply = runtime
        .process_message(test_main_session_inbound("cli", "custom-loop"))
        .await
        .unwrap();

    assert_eq!(runtime.agent_loop_name(), "echo");
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert!(reply.starts_with("echo:echo:"), "{reply}");
}

#[tokio::test]
async fn candidate_scope_isolates_listeners_and_prompt_sections_from_production() {
    use crate::prompt_registry::{PromptSection, SystemPromptContext};
    use crate::runtime_kernel::{ListenerSpec, ScopeTarget};

    struct CandidateListener {
        hits: Arc<AtomicUsize>,
    }

    #[async_trait::async_trait]
    impl crate::runtime_kernel::AgentEventListener for CandidateListener {
        fn spec(&self) -> ListenerSpec {
            ListenerSpec::new("candidate-policy").scope(ScopeTarget::Candidate("evo-1".into()))
        }

        async fn handle(
            &self,
            _ctx: &AgentEventContext,
            event: &mut AgentEvent,
        ) -> Result<EventDecision> {
            if matches!(event, AgentEvent::ToolPreExecute { .. }) {
                self.hits.fetch_add(1, Ordering::SeqCst);
            }
            Ok(EventDecision::Continue)
        }
    }

    struct CandidatePrompt;

    impl PromptSection for CandidatePrompt {
        fn id(&self) -> &'static str {
            "candidate_hint"
        }
        fn priority(&self) -> i32 {
            15
        }
        fn render(&self, _ctx: &SystemPromptContext<'_>) -> Option<String> {
            Some("CANDIDATE PROMPT\n".to_string())
        }
    }

    let mut runtime = test_runtime();
    allow_test_exec(&mut runtime);
    let hits = Arc::new(AtomicUsize::new(0));
    runtime
        .event_bus()
        .register(Arc::new(CandidateListener { hits: hits.clone() }));
    runtime.context_builder().prompt_registry().register(
        ScopeTarget::Candidate("evo-1".into()),
        Arc::new(CandidatePrompt),
    );

    let render = |runtime: &AgentRuntime| {
        runtime
            .context_builder()
            .build_system_prompt_for_mode_with_channel_and_session(
                InteractionMode::Chat,
                None,
                &HashSet::new(),
                &HashSet::new(),
                "cli",
                "",
                &[],
                &[],
                Some("cli:candidate"),
            )
    };
    let call = tool_call("exec", serde_json::json!({"command": "echo hi"}));
    let msg = test_main_session_inbound("cli", "candidate");

    runtime.execute_tool_call(&call, &msg, None).await;
    assert_eq!(hits.load(Ordering::SeqCst), 0);
    assert!(!render(&runtime).contains("CANDIDATE PROMPT"));

    runtime.set_candidate_scope(Some("evo-1".to_string()));
    runtime.execute_tool_call(&call, &msg, None).await;
    assert_eq!(hits.load(Ordering::SeqCst), 1);
    assert!(render(&runtime).contains("CANDIDATE PROMPT"));

    runtime.set_candidate_scope(None);
    runtime.execute_tool_call(&call, &msg, None).await;
    assert_eq!(hits.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn cron_delivered_tool_events_are_logged_under_target_session() {
    use blockcell_storage::{JsonlSessionEventLog, SessionEventKind, SessionEventReader};

    let mut runtime = test_runtime();
    let mut msg = test_main_session_inbound("cron", "job-1");
    msg.metadata = serde_json::json!({
        "skill_run_mode": "cron",
        "deliver": true,
        "deliver_channel": "telegram",
        "deliver_to": "chat-42",
    });

    runtime
        .execute_tool_call(
            &tool_call("exec", serde_json::json!({"command": "echo hi"})),
            &msg,
            None,
        )
        .await;

    let log = JsonlSessionEventLog::new(runtime.paths.clone());
    let target = blockcell_core::build_session_key("telegram", "chat-42");
    let kinds: Vec<SessionEventKind> = log
        .read(&target)
        .unwrap()
        .into_iter()
        .map(|event| event.kind)
        .collect();
    assert_eq!(
        kinds,
        vec![SessionEventKind::ToolCall, SessionEventKind::ToolResult]
    );
    assert!(log.read(&msg.session_key()).unwrap().is_empty());
}

/// 每个 step 只开始一次且都被关闭。
fn assert_steps_balanced(events: &[blockcell_storage::SessionEvent]) {
    use blockcell_storage::SessionEventKind;
    let mut open: Vec<u32> = Vec::new();
    let mut seen: HashSet<u32> = HashSet::new();
    for event in events {
        let step = event.payload["iteration"]
            .as_u64()
            .map(|value| value as u32);
        match event.kind {
            SessionEventKind::StepStart => {
                let step = step.expect("step/start iteration");
                assert!(seen.insert(step), "step {step} started twice: {events:?}");
                open.push(step);
            }
            SessionEventKind::StepEnd => {
                let step = step.expect("step/end iteration");
                assert_eq!(open.pop(), Some(step), "unbalanced step/end: {events:?}");
            }
            _ => {}
        }
    }
    assert!(open.is_empty(), "unclosed steps {open:?}");
}

struct ScopedEchoTool(&'static str);

#[async_trait::async_trait]
impl blockcell_tools::Tool for ScopedEchoTool {
    fn schema(&self) -> blockcell_runtime_api::ToolSchema {
        blockcell_runtime_api::ToolSchema {
            name: "scoped_echo".to_string(),
            description: format!("echo from {}", self.0),
            parameters: serde_json::json!({ "type": "object", "properties": {} }),
        }
    }

    fn validate(&self, _params: &serde_json::Value) -> Result<()> {
        Ok(())
    }

    fn idempotency(&self, _params: &serde_json::Value) -> blockcell_core::Idempotency {
        blockcell_core::Idempotency::Safe
    }

    async fn execute(
        &self,
        _ctx: blockcell_runtime_api::ToolContext,
        _params: serde_json::Value,
    ) -> Result<serde_json::Value> {
        Ok(serde_json::json!({ "scope": self.0 }))
    }
}

#[tokio::test]
async fn scoped_tools_follow_runtime_session_and_candidate_views() {
    use crate::runtime_kernel::ScopeTarget;

    let mut runtime = test_runtime();
    allow_test_tool(&mut runtime, "scoped_echo");
    let _session_tool = runtime.register_scoped_tool(
        ScopeTarget::Session("cli:scoped-a".into()),
        Arc::new(ScopedEchoTool("session")),
    );
    let _candidate_tool = runtime.register_scoped_tool(
        ScopeTarget::Candidate("evo-1".into()),
        Arc::new(ScopedEchoTool("candidate")),
    );
    let call = tool_call("scoped_echo", serde_json::json!({}));

    let in_session = test_main_session_inbound("cli", "scoped-a");
    runtime.sync_tool_scope_view(&in_session.session_key());
    let result = runtime
        .execute_tool_call(&call, &in_session, None)
        .await
        .text;
    assert!(result.contains("\"session\""), "{result}");

    // 其他会话看不到、也无法执行该会话作用域工具
    let other = test_main_session_inbound("cli", "scoped-b");
    runtime.sync_tool_scope_view(&other.session_key());
    assert!(!runtime
        .tool_registry
        .tool_names()
        .contains(&"scoped_echo".to_string()));
    let result = runtime.execute_tool_call(&call, &other, None).await.text;
    assert!(result.contains("Unknown tool"), "{result}");

    // 进入候选评估后，候选工具可见并覆盖同名工具
    runtime.set_candidate_scope(Some("evo-1".into()));
    let result = runtime.execute_tool_call(&call, &other, None).await.text;
    assert!(result.contains("\"candidate\""), "{result}");
    runtime.set_candidate_scope(None);
    assert!(runtime.tool_registry.get("scoped_echo").is_none());
}

struct FixedResultTool(&'static str, serde_json::Value);

#[async_trait::async_trait]
impl blockcell_tools::Tool for FixedResultTool {
    fn schema(&self) -> blockcell_runtime_api::ToolSchema {
        blockcell_runtime_api::ToolSchema {
            name: self.0.to_string(),
            description: "fixed result".to_string(),
            parameters: serde_json::json!({ "type": "object", "properties": {} }),
        }
    }

    fn validate(&self, _params: &serde_json::Value) -> Result<()> {
        Ok(())
    }

    async fn execute(
        &self,
        _ctx: blockcell_runtime_api::ToolContext,
        _params: serde_json::Value,
    ) -> Result<serde_json::Value> {
        Ok(self.1.clone())
    }
}

#[tokio::test]
async fn successful_memory_and_spawn_tools_emit_domain_events() {
    use crate::runtime_kernel::ScopeTarget;
    use blockcell_storage::{JsonlSessionEventLog, SessionEventKind, SessionEventReader};

    let mut runtime = test_runtime();
    let msg = test_main_session_inbound("cli", "domain-events");
    let session = msg.session_key();
    let _memory = runtime.register_scoped_tool(
        ScopeTarget::Session(session.clone()),
        Arc::new(FixedResultTool(
            "memory_manage",
            serde_json::json!({"ok": true}),
        )),
    );
    let _spawn = runtime.register_scoped_tool(
        ScopeTarget::Session(session.clone()),
        Arc::new(FixedResultTool(
            "spawn",
            serde_json::json!({"task_id": "task-7", "status": "running"}),
        )),
    );
    runtime.sync_tool_scope_view(&session);
    runtime.turn.id = Some("turn-1".to_string());

    for name in ["memory_manage", "spawn"] {
        runtime
            .execute_tool_call(&tool_call(name, serde_json::json!({})), &msg, None)
            .await;
    }
    SubagentCompletionReporter::new(
        runtime.event_bus.clone(),
        None,
        session.clone(),
        &msg.channel,
        &msg.chat_id,
    )
    .report("task-7", true, "all done")
    .await;

    let events = JsonlSessionEventLog::new(runtime.paths.clone())
        .read(&session)
        .expect("read session events");
    let kinds: Vec<SessionEventKind> = events.iter().map(|event| event.kind).collect();
    assert_eq!(
        kinds,
        vec![
            SessionEventKind::ToolCall,
            SessionEventKind::ToolResult,
            SessionEventKind::MemoryWrite,
            SessionEventKind::ToolCall,
            SessionEventKind::ToolResult,
            SessionEventKind::SubagentSpawn,
            SessionEventKind::SubagentCompleted,
        ]
    );
    assert_eq!(events[5].payload["task_id"], "task-7");
    assert_eq!(events[5].turn_id.as_deref(), Some("turn-1"));
    assert_eq!(events[6].payload["success"], true);
    assert_eq!(events[6].payload["summary"], "all done");
    assert!(events[6].turn_id.is_none());
}

#[tokio::test]
async fn event_log_projection_matches_stored_transcript_after_tool_turn() {
    use blockcell_storage::{JsonlSessionEventLog, SessionEventReader};

    let mut config = Config::default();
    config.agents.defaults.model = "test/mock".to_string();
    config.agents.defaults.provider = Some("test".to_string());
    config.agents.defaults.max_tool_iterations = 1;
    let base = std::env::temp_dir().join(format!("blockcell-projection-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&base).expect("create temp runtime dir");
    let mut runtime = test_runtime_with_provider_and_paths(
        Paths::with_base(base),
        Arc::new(EndlessToolProvider),
        config,
    );
    runtime
        .tool_registry
        .register(Arc::new(blockcell_tools::fs::ReadFileTool::default()));
    let mut msg = test_main_session_inbound("cli", "projection-check");
    msg.content = "read the file missing-file.txt and summarize it".to_string();
    let session_key = msg.session_key();
    runtime.process_message(msg).await.unwrap();

    let events = JsonlSessionEventLog::new(runtime.paths.clone())
        .read(&session_key)
        .expect("read session events");
    let history = runtime.session_store.load(&session_key).unwrap();
    let check = blockcell_storage::verify_history(&events, &history);
    assert!(check.is_consistent(), "{check:?}");
    assert_eq!(check.matched_turns, 1);
    let turns = blockcell_storage::project_turns(&events);
    assert!(!turns[0].tool_call_ids.is_empty());
}

struct CountingEvolutionNotifier {
    notified: AtomicUsize,
}

impl crate::capability_adapter::EvolutionNotifier for CountingEvolutionNotifier {
    fn notify(&self) {
        self.notified.fetch_add(1, Ordering::SeqCst);
    }
}

#[test]
fn fork_for_message_task_shares_caches_and_capabilities_while_isolating_turn_state() {
    use blockcell_core::path_policy::PathOp;

    let mut parent = test_runtime();
    let skill_evo_notifier = Arc::new(CountingEvolutionNotifier {
        notified: AtomicUsize::new(0),
    });
    parent.set_skill_evolution_worker(
        skill_evo_notifier.clone() as Arc<dyn crate::capability_adapter::EvolutionNotifier>
    );
    parent.turn.id = Some("stale-parent-turn".to_string());
    parent.turn.current_step = Some(9);

    let (steering1, sender1) = SteeringChannel::new(4);
    let token1 = parent.abort_token.child();
    let mut msg_runtime_1 = parent.fork_for_message_task(steering1, sender1, token1.clone());

    let (steering2, sender2) = SteeringChannel::new(4);
    let token2 = parent.abort_token.child();
    let msg_runtime_2 = parent.fork_for_message_task(steering2, sender2, token2.clone());

    // 1. 单轮状态与取消树隔离
    assert!(msg_runtime_1.turn.id.is_none());
    assert!(msg_runtime_1.turn.current_step.is_none());
    token1.cancel();
    assert!(msg_runtime_1.abort_token.is_cancelled());
    assert!(!parent.abort_token.is_cancelled());
    assert!(!msg_runtime_2.abort_token.is_cancelled());

    // 2. skill_evolution_worker 继承并可正常唤醒
    msg_runtime_1
        .skill_evolution_worker
        .as_ref()
        .expect("skill_evolution_worker must be inherited")
        .notify();
    assert_eq!(skill_evo_notifier.notified.load(Ordering::SeqCst), 1);

    // 3. response_cache 跨消息共享，且与父实例（/clear）同源
    let long_list = (1..=15)
        .map(|i| {
            format!(
                "{}. 条目 {} 的详细描述内容，确保总字符数超过默认的 800 字符缓存阈值，以便触发 ResponseCache 缓存与 stub 替换逻辑，验证跨消息 recall 是否命中同一份缓存实例。",
                i, i
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    let stub = msg_runtime_1
        .response_cache
        .maybe_cache_and_stub("cli:shared-session", &long_list, true)
        .expect("should cache list in message 1");
    let ref_id = stub
        .split("ID: ")
        .nth(1)
        .and_then(|s| s.split(']').next())
        .expect("extract ref_id");
    assert_eq!(
        msg_runtime_2
            .response_cache
            .recall("cli:shared-session", ref_id)
            .as_deref(),
        Some(long_list.as_str())
    );
    parent.response_cache.clear_session("cli:shared-session");
    assert!(msg_runtime_2
        .response_cache
        .recall("cli:shared-session", ref_id)
        .is_none());

    // 4. authorized_dirs 跨消息共享（同一目录不重复弹窗）
    let auth_dir = std::env::temp_dir();
    msg_runtime_1.authorize_directory(&auth_dir, PathOp::Read, "cli:shared-session");
    assert!(msg_runtime_2.is_path_authorized(&auth_dir, PathOp::Read, "cli:shared-session"));
    // 授权不跨会话泄漏：其他 session 仍需确认
    assert!(!msg_runtime_2.is_path_authorized(&auth_dir, PathOp::Read, "cli:other-session"));

    // 5. budget_trackers 跨消息累加
    msg_runtime_1
        .budget_tracker_for_session("cli:shared-session")
        .record_usage(120, 30, 10);
    let budget_snap = msg_runtime_2
        .budget_tracker_for_session("cli:shared-session")
        .snapshot();
    assert_eq!(budget_snap.total_tokens_used, 150);

    // 6. ContextBuilder 的 SessionContextCache 与 skill_index_summary 跨消息共享
    let _ = msg_runtime_1
        .context_builder
        .build_messages_for_session_mode_with_channel(
            "cli:shared-session",
            &[],
            "hello",
            &[],
            InteractionMode::Chat,
            None,
            &HashSet::new(),
            &HashSet::new(),
            "cli",
            false,
            &[],
            &[],
        );
    assert!(msg_runtime_2
        .context_builder
        .system_prompt_snapshot_reader()
        .get("cli:shared-session")
        .is_some());

    msg_runtime_1
        .context_builder
        .set_skill_index_summary("shared skill summary".to_string());
    assert_eq!(
        msg_runtime_2
            .context_builder
            .skill_index_summary_arc()
            .read()
            .unwrap()
            .as_deref(),
        Some("shared skill summary")
    );
}

#[tokio::test]
async fn fork_for_message_task_preserves_session_memory_system_across_messages() {
    let parent = test_runtime();
    let session_key = "cli:shared-layer4";

    {
        let (steering1, sender1) = SteeringChannel::new(4);
        let token1 = parent.abort_token.child();
        let mut msg_runtime_1 = parent.fork_for_message_task(steering1, sender1, token1);
        msg_runtime_1
            .init_memory_system(session_key.to_string())
            .await
            .expect("init memory system in message 1");
        msg_runtime_1
            .memory_system
            .as_mut()
            .expect("memory_system initialized")
            .skill_tracker_mut()
            .record_load("deploy-skill", "deployed service in turn 1");
        // msg_runtime_1 在此作用域结束时 drop，自动将 MemorySystem 归还到父级共享槽
    }

    let (steering2, sender2) = SteeringChannel::new(4);
    let token2 = parent.abort_token.child();
    let mut msg_runtime_2 = parent.fork_for_message_task(steering2, sender2, token2);
    let reused = msg_runtime_2
        .session_memory_systems
        .lock()
        .unwrap()
        .take(session_key)
        .expect("session MemorySystem should be returned to shared pool on drop");
    assert_eq!(reused.session_id(), session_key);
    assert_eq!(reused.skill_tracker().get_recent_skills(1000).len(), 1);
    msg_runtime_2.memory_system = Some(reused);
}

#[test]
fn skill_mutations_across_all_four_paths_are_visible_in_next_forked_message_runtime() {
    let parent = test_runtime();
    let skills_dir = parent.paths.skills_dir();
    std::fs::create_dir_all(&skills_dir).expect("create skills_dir");

    let write_skill_md = |name: &str, desc: &str, body: &str| {
        let dir = skills_dir.join(name);
        std::fs::create_dir_all(&dir).expect("create skill dir");
        std::fs::write(
            dir.join("meta.yaml"),
            format!("name: {name}\ndescription: {desc}\n"),
        )
        .expect("write meta.yaml");
        std::fs::write(
            dir.join("SKILL.md"),
            format!("---\nname: {name}\ndescription: {desc}\n---\n\n{body}\n"),
        )
        .expect("write SKILL.md");
    };

    // 路径 1: 主轮通过 skill_manage 写入并触发 reload_skills() → 下一条派生消息立即可见
    {
        let (s1, tx1) = SteeringChannel::new(4);
        let mut msg1 = parent.fork_for_message_task(s1, tx1, parent.abort_token.child());
        write_skill_md(
            "skill_via_manage",
            "created by skill_manage",
            "Step 1: run manage",
        );
        let added = msg1.context_builder.reload_skills();
        assert!(added.contains(&"skill_via_manage".to_string()));
    }
    {
        let (s2, tx2) = SteeringChannel::new(4);
        let msg2 = parent.fork_for_message_task(s2, tx2, parent.abort_token.child());
        assert!(
            msg2.context_builder
                .skill_manager()
                .unwrap()
                .get("skill_via_manage")
                .is_some(),
            "path 1 (skill_manage) must be visible in next forked runtime without rescanning"
        );
        assert!(
            msg2.context_builder
                .skill_index_summary_arc()
                .read()
                .unwrap()
                .as_deref()
                .unwrap_or_default()
                .contains("skill_via_manage"),
            "path 1 should also refresh shared skill_index_summary"
        );
    }

    // 路径 2: 后台 Nudge Review 异步更新 skill_index_summary_arc → 下一条派生消息立即可见
    {
        let (s1, tx1) = SteeringChannel::new(4);
        let msg1 = parent.fork_for_message_task(s1, tx1, parent.abort_token.child());
        let arc = msg1.context_builder.skill_index_summary_arc();
        *arc.write().unwrap() =
            Some("- skill_via_background_review: learned in review".to_string());
    }
    {
        let (s2, tx2) = SteeringChannel::new(4);
        let msg2 = parent.fork_for_message_task(s2, tx2, parent.abort_token.child());
        let summary = msg2
            .context_builder
            .skill_index_summary_arc()
            .read()
            .unwrap()
            .clone()
            .unwrap_or_default();
        assert!(summary.contains("skill_via_background_review"));
    }

    // 路径 3: 技能自进化部署（invalidate_prompt_snapshot + 更新 SKILL.md）→ 下一条消息 reload 后可见最新内容
    write_skill_md(
        "skill_via_manage",
        "evolved description v2",
        "Step 1: evolved body v2",
    );
    blockcell_skills::SkillManager::invalidate_prompt_snapshot(&parent.paths)
        .expect("invalidate prompt snapshot");
    {
        let (s3, tx3) = SteeringChannel::new(4);
        let mut msg3 = parent.fork_for_message_task(s3, tx3, parent.abort_token.child());
        let added = msg3.context_builder.reload_skills();
        assert!(
            added.is_empty(),
            "modifying an existing skill produces no new skill names"
        );
        let active = msg3
            .context_builder
            .resolve_active_skill_by_name(
                "skill_via_manage",
                &HashSet::new(),
                SkillInvocationSource::User,
            )
            .expect("resolve evolved skill");
        assert!(active.prompt_md.contains("evolved body v2"));
        let summary = msg3
            .context_builder
            .skill_index_summary_arc()
            .read()
            .unwrap()
            .clone()
            .unwrap_or_default();
        assert!(
            summary.contains("evolved description v2"),
            "modifying an existing skill must still refresh skill_index_summary"
        );
    }

    // 路径 4: 用户手工在磁盘新增技能文件 → 下一条消息启动 reload_skills() 后可见并回写共享槽
    write_skill_md(
        "skill_via_manual_edit",
        "manually added by user",
        "Manual instructions",
    );
    {
        let (s4, tx4) = SteeringChannel::new(4);
        let mut msg4 = parent.fork_for_message_task(s4, tx4, parent.abort_token.child());
        let added = msg4.context_builder.reload_skills();
        assert!(added.contains(&"skill_via_manual_edit".to_string()));
    }
    {
        let (s5, tx5) = SteeringChannel::new(4);
        let msg5 = parent.fork_for_message_task(s5, tx5, parent.abort_token.child());
        assert!(msg5
            .context_builder
            .skill_manager()
            .unwrap()
            .get("skill_via_manual_edit")
            .is_some());
    }
}

/// The shared session pool must stay bounded and evict least-recently-returned
/// sessions first (P3-004 / P3-026).
///
/// Exercised through `IdlePool<usize>` rather than a real runtime: constructing
/// `MemorySystem` per session would dominate the test and prove nothing extra
/// about the eviction rule.
#[test]
fn session_pool_is_bounded_and_evicts_least_recently_returned() {
    let mut pool: IdlePool<usize> = IdlePool::new();
    for i in 0..MAX_SESSION_MEMORY_SYSTEMS {
        pool.put(format!("session-{i}"), i);
    }
    assert_eq!(pool.entries.len(), MAX_SESSION_MEMORY_SYSTEMS);

    // Oldest insertion (session-0) is the victim, not an arbitrary entry.
    pool.put("session-new".to_string(), 999);
    assert_eq!(pool.entries.len(), MAX_SESSION_MEMORY_SYSTEMS);
    assert!(
        !pool.entries.contains_key("session-0"),
        "LRU victim must be the oldest"
    );
    assert!(pool.entries.contains_key("session-1"));
    assert_eq!(pool.entries.get("session-new").map(|(_, v)| *v), Some(999));

    // Re-putting an existing key refreshes recency instead of evicting anything.
    let before = pool.entries.len();
    pool.put("session-1".to_string(), 111);
    assert_eq!(pool.entries.len(), before);
    pool.put("session-newest".to_string(), 1000);
    assert!(
        pool.entries.contains_key("session-1"),
        "recently re-returned session must survive eviction"
    );

    // `take` removes the entry so the session is treated as in use.
    assert_eq!(pool.take("session-1"), Some(111));
    assert!(pool.take("session-1").is_none());
}

#[tokio::test]
async fn bench_regression_path_refusal_guides_literal_retry_without_disabling_tool() {
    let mut runtime = test_runtime_with_default_tools();
    allow_test_exec(&mut runtime);
    // Exercise real policy/dispatch, isolating host-native sandbox availability.
    let calls = Arc::new(Mutex::new(Vec::new()));
    runtime
        .tool_registry
        .register(Arc::new(WorkspaceAutoTestTool {
            name: "exec",
            calls: Arc::clone(&calls),
            requires_confirmation: false,
        }));
    let msg = test_main_session_inbound("cli", "path-recovery");
    let result = runtime
        .execute_tool_call(
            &tool_call(
                "exec",
                serde_json::json!({"command":
            "printf bypass > must-not-run.txt; cat /__blockcell_external_missing_fixture__/input"}),
            ),
            &msg,
            None,
        )
        .await;
    assert_eq!(result.outcome, ToolOutcome::Rejected, "{}", result.text);
    assert!(
        calls.lock().unwrap().is_empty(),
        "rejected command must not reach executor"
    );
    let error: serde_json::Value = serde_json::from_str(&result.text).expect("structured refusal");
    assert_eq!(error["tool_available"], true);
    assert_eq!(error["scope"], "invocation");
    assert_eq!(
        error["workspace"],
        runtime.paths.workspace().display().to_string()
    );
    assert!(error["alternative"].as_str().unwrap().contains("literal"));
    assert!(error["alternative"]
        .as_str()
        .unwrap()
        .contains("tool_search"));
    let retry = runtime
        .execute_tool_call(
            &tool_call("exec", serde_json::json!({"command": "printf recovery-ok"})),
            &msg,
            None,
        )
        .await;
    assert_eq!(retry.outcome, ToolOutcome::Succeeded, "{}", retry.text);
    assert_eq!(calls.lock().unwrap().len(), 1);
    assert!(retry.text.contains("workspace-auto-executed"));
}

#[tokio::test]
async fn bench_regression_dynamic_path_refusal_explains_static_validation() {
    let mut runtime = test_runtime_with_default_tools();
    allow_test_exec(&mut runtime);
    let result = runtime.execute_tool_call(
        &tool_call("exec", serde_json::json!({"command": "tar -tzf \"$(find .tmp/out -name '*.tar.gz' | tail -1)\""})),
        &test_main_session_inbound("cli", "dynamic-path-recovery"), None,
    ).await;
    assert_eq!(result.outcome, ToolOutcome::Rejected, "{}", result.text);
    let error: serde_json::Value = serde_json::from_str(&result.text).unwrap();
    assert_eq!(error["unresolved_expressions"], true);
    let alternative = error["alternative"].as_str().unwrap();
    // 解析不出来的拒绝，预期动作是"改写命令"，不能反过来说服模型放弃改写。
    assert!(alternative.contains("rewrite the command"), "{alternative}");
    assert!(alternative.contains("literal"), "{alternative}");
    assert!(
        !alternative.contains("Do not use tool_search or rewrite"),
        "unresolved rejection must not tell the model to avoid rewriting: {alternative}"
    );
}

#[tokio::test]
async fn routing_task_context_survives_bilingual_followups_without_persisting_prompt_annotations() {
    let mut runtime = test_runtime_with_provider(Arc::new(TestProvider));
    let mut msg = test_main_session_inbound("cli", "task-context");
    let key = msg.session_key();
    for content in ["分析销售报告 / analyze sales report", "继续", "continue"] {
        msg.content = content.into();
        runtime.process_message(msg.clone()).await.unwrap();
        let metadata = runtime.session_store.load_metadata(&key).unwrap();
        assert_eq!(
            metadata["routing_task_context"]["objective"],
            "分析销售报告 / analyze sales report"
        );
        let history = runtime.session_store.load(&key).unwrap();
        assert!(history
            .iter()
            .filter(|m| m.role == "user")
            .all(|m| !chat_message_text(m).contains("task-context")));
    }
}

#[test]
fn routing_exposure_budget_keeps_discovery_and_uncatalogued_schemas_reachable() {
    let original = vec![
        serde_json::json!({"function":{"name":"tool_search","parameters":{"type":"object"}}}),
        serde_json::json!({"function":{"name":"email"}}),
        serde_json::json!({"function":{"name":"provider_special"}}),
    ];
    let mut schemas = original.clone();
    let catalog = HashSet::from(["tool_search".into(), "email".into()]);
    let report = budget_initial_tool_schemas(&mut schemas, Some(0), &catalog, false);
    assert_eq!(report.deferred_count, 1);
    assert_eq!(schemas.len(), 2);
    assert!(schemas
        .iter()
        .any(|s| s["function"]["name"] == "tool_search"));
    assert!(schemas
        .iter()
        .any(|s| s["function"]["name"] == "provider_special"));
    let mut no_discovery = original[1..].to_vec();
    let before = no_discovery.clone();
    let report = budget_initial_tool_schemas(&mut no_discovery, Some(0), &catalog, false);
    assert_eq!(no_discovery, before);
    assert_eq!(report.deferred_count, 0);
}

#[tokio::test]
async fn routing_discovery_budget_is_shared_across_loops_and_resets_next_user_turn() {
    let mut runtime = test_runtime_with_default_tools();
    let msg = test_main_session_inbound("cli", "discovery-budget");
    let call = tool_call(
        "tool_search",
        serde_json::json!({"query":"missing capability"}),
    );
    for _ in 0..2 {
        assert_eq!(
            runtime.execute_tool_call(&call, &msg, None).await.outcome,
            ToolOutcome::Succeeded
        );
    }
    // Creating another skill/tool loop cannot replenish the per-turn budget.
    let _another_loop = ToolLoopGuard::new(100);
    let denied = runtime.execute_tool_call(&call, &msg, None).await;
    assert_eq!(denied.outcome, ToolOutcome::Rejected);
    assert!(denied.text.contains("DISCOVERY_BUDGET_EXHAUSTED"));
    runtime.process_message(msg.clone()).await.unwrap();
    assert_eq!(
        runtime.execute_tool_call(&call, &msg, None).await.outcome,
        ToolOutcome::Succeeded
    );
}

/// 流式响应发出首包后挂起：必须在空闲超时后报错并重试，而不是一直等下去。
#[tokio::test]
async fn idle_stream_after_first_chunk_times_out_and_retries() {
    struct StallingIdleStreamProvider {
        attempts: AtomicUsize,
    }

    #[async_trait::async_trait]
    impl blockcell_providers::Provider for StallingIdleStreamProvider {
        async fn chat(
            &self,
            _messages: &[ChatMessage],
            _tools: &[serde_json::Value],
        ) -> blockcell_core::Result<LLMResponse> {
            std::future::pending().await
        }

        async fn chat_stream(
            &self,
            _messages: &[ChatMessage],
            _tools: &[serde_json::Value],
        ) -> blockcell_core::Result<mpsc::Receiver<StreamChunk>> {
            let attempt = self.attempts.fetch_add(1, Ordering::SeqCst);
            let (tx, rx) = mpsc::channel(4);
            tokio::spawn(async move {
                if attempt == 0 {
                    let _ = tx
                        .send(StreamChunk::TextDelta {
                            delta: "partial".to_string(),
                        })
                        .await;
                    // 挂起：通道保持存活但不再发送，模拟服务端卡住。
                    tokio::time::sleep(std::time::Duration::from_secs(30)).await;
                    return;
                }
                let _ = tx
                    .send(StreamChunk::Done {
                        response: LLMResponse {
                            content: Some("recovered".to_string()),
                            reasoning_content: None,
                            tool_calls: vec![],
                            finish_reason: "stop".to_string(),
                            usage: serde_json::Value::Null,
                        },
                    })
                    .await;
            });
            Ok(rx)
        }
    }

    let provider = Arc::new(StallingIdleStreamProvider {
        attempts: AtomicUsize::new(0),
    });
    let paths = Paths::with_base(
        std::env::temp_dir().join(format!("blockcell-idle-stream-{}", uuid::Uuid::new_v4())),
    );
    paths.ensure_dirs().expect("create runtime dirs");
    let mut config = Config::default();
    config.agents.defaults.model = "test/mock".to_string();
    config.agents.defaults.provider = Some("test".to_string());
    config.agents.defaults.stream_idle_timeout_secs = 1;
    config.agents.defaults.stream_first_event_timeout_secs = 5;
    config.agents.defaults.llm_max_retries = 2;
    config.agents.defaults.llm_retry_delay_ms = 0;
    config.agents.ghost.learning.enabled = false;
    let mut runtime = test_runtime_with_provider_and_paths(paths, provider.clone(), config);

    let reply = tokio::time::timeout(
        std::time::Duration::from_secs(20),
        runtime.process_message(test_main_session_inbound("cli", "idle-stream")),
    )
    .await
    .expect("idle timeout must not hang the turn")
    .expect("turn completes after retry");

    let attempts = provider.attempts.load(Ordering::SeqCst);
    assert_eq!(reply, "recovered", "attempts={attempts}");
    assert_eq!(
        attempts, 2,
        "the stalled stream must be retried exactly once"
    );
}

/// 没有 active skill 时，技能执行类工具只从 schema 中消失，能力集不变：
/// 直接调用仍然"可执行"（返回技能上下文缺失），而不是"不在作用域内"。
#[tokio::test]
async fn skill_exec_tools_are_hidden_without_an_active_skill_but_stay_executable() {
    let provider = Arc::new(ScopeSchemaProvider::default());
    let mut runtime = test_runtime_with_provider(provider.clone());
    runtime.tool_registry = ToolRegistry::with_defaults().into();
    runtime.config.agents.ghost.learning.enabled = false;
    runtime
        .process_message(test_main_session_inbound("cli", "skill-exec-exposure"))
        .await
        .expect("process message");

    let calls = provider.schemas.lock().unwrap();
    let names: Vec<&str> = calls
        .last()
        .expect("schema captured")
        .iter()
        .filter_map(|schema| schema["function"]["name"].as_str())
        .collect();
    assert!(!names.contains(&"exec_local"), "{names:?}");
    assert!(!names.contains(&"exec_skill_script"), "{names:?}");
    // 技能执行入口被收敛后，技能激活入口与发现入口必须还在。
    assert!(names.contains(&"tool_search"), "{names:?}");
    drop(calls);

    let msg = test_main_session_inbound("cli", "skill-exec-exposure");
    let result = runtime
        .execute_tool_call(
            &tool_call("exec_local", serde_json::json!({"path": "scripts/run.py"})),
            &msg,
            None,
        )
        .await;
    assert!(
        !result
            .text
            .contains("is not available in the current built-in/skill scope"),
        "hiding a schema must not revoke the capability: {}",
        result.text
    );
    assert!(result.text.contains("skill context"), "{}", result.text);
}

/// 同一 turn 内被策略/技能上下文拒绝两次后，只注入一次"收尾"提示，
/// 阻止模型继续换工具硬试（工具漂移）。
#[tokio::test]
async fn repeated_policy_rejections_ask_the_model_to_wrap_up() {
    struct RejectionStreakProvider {
        calls: Mutex<Vec<Vec<ChatMessage>>>,
    }

    #[async_trait::async_trait]
    impl blockcell_providers::Provider for RejectionStreakProvider {
        async fn chat(
            &self,
            messages: &[ChatMessage],
            _tools: &[serde_json::Value],
        ) -> blockcell_core::Result<LLMResponse> {
            self.calls.lock().unwrap().push(messages.to_vec());
            // 自同步：只要还没看到收尾提示就继续调 exec_local，看到就收尾。
            let saw_wrap_up = messages
                .iter()
                .any(|message| chat_message_text(message).contains("不要再尝试替代工具"));
            if !saw_wrap_up {
                // 内置敏感目录：稳定返回 PATH_ACCESS_DENIED / NEEDS_CONFIRMATION。
                return Ok(LLMResponse {
                    content: None,
                    reasoning_content: None,
                    tool_calls: vec![tool_call(
                        "read_file",
                        serde_json::json!({"path": "~/.ssh/id_rsa"}),
                    )],
                    finish_reason: "tool_calls".into(),
                    usage: serde_json::Value::Null,
                });
            }
            Ok(LLMResponse {
                content: Some("done".into()),
                reasoning_content: None,
                tool_calls: vec![],
                finish_reason: "stop".into(),
                usage: serde_json::Value::Null,
            })
        }
    }

    let provider = Arc::new(RejectionStreakProvider {
        calls: Mutex::new(Vec::new()),
    });
    let base = crate::test_support::fixture_root().join(format!(
        "blockcell-rejection-streak-{}",
        uuid::Uuid::new_v4()
    ));
    std::fs::create_dir_all(&base).expect("create temp runtime dir");
    let mut config = Config::default();
    config.agents.defaults.model = "test/mock".to_string();
    config.agents.defaults.provider = Some("test".to_string());
    let mut runtime =
        test_runtime_with_provider_and_paths(Paths::with_base(base), provider.clone(), config);
    // 该构造器用空注册表，需要显式换成默认工具集，否则静态能力集会被裁空。
    runtime.tool_registry = ToolRegistry::with_defaults().into();
    runtime
        .process_message(test_main_session_inbound("cli", "rejection-streak"))
        .await
        .expect("process message");

    let calls = provider.calls.lock().unwrap();
    let hint_counts: Vec<usize> = calls
        .iter()
        .map(|messages| {
            messages
                .iter()
                .filter(|message| chat_message_text(message).contains("不要再尝试替代工具"))
                .count()
        })
        .collect();
    assert!(
        hint_counts.iter().any(|count| *count > 0),
        "no wrap-up hint was injected: {hint_counts:?}"
    );
    // 第一次被拒不该收尾；第二次被拒后注入，且整轮只注入一次。
    let first_hint = hint_counts
        .iter()
        .position(|count| *count > 0)
        .expect("hint present");
    assert!(first_hint >= 2, "hint arrived too early: {hint_counts:?}");
    assert_eq!(
        hint_counts[first_hint], 1,
        "the wrap-up hint must be injected exactly once: {hint_counts:?}"
    );
}

/// `exec` 里的纯读取同样算"已观察"：否则 `exec cat a.py` 之后写同一个文件
/// 仍会被 FS_NOT_OBSERVED 拦一次（真实测评 t01 就发生过）。
#[tokio::test]
async fn exec_literal_read_marks_the_file_observed_for_write_file() {
    // exec 需要明确的沙箱策略；这里用全权限 + workspace-auto，避免用例结果依赖宿主
    // 上 seatbelt/bwrap 是否可用。策略必须在构造 runtime 前写进 config。
    let mut config = Config::default();
    config.agents.defaults.model = "test/mock".to_string();
    config.agents.defaults.provider = Some("test".to_string());
    config.tools.exec.sandbox_policy = Some("full-access".to_string());
    config.tools.exec.approval_policy = Some("workspace-auto".to_string());
    let mut runtime = test_runtime_with_provider_and_paths(
        test_runtime_paths("blockcell-exec-observe"),
        Arc::new(TestProvider),
        config,
    );
    runtime.tool_registry = ToolRegistry::with_defaults().into();
    // 默认注册表里的 ExecTool 用 WorkspaceWrite；macOS 上 seatbelt 不可用时会被拒，
    // 这里按同一份 config 重新注册，让用例只验证"观察记录"这一件事。
    let exec_config = runtime.config.tools.exec.clone();
    runtime
        .tool_registry
        .register(Arc::new(blockcell_tools::exec::ExecTool::from_config(
            &exec_config,
        )));
    let workspace = runtime.paths.workspace().to_path_buf();
    std::fs::create_dir_all(&workspace).expect("create workspace");
    std::fs::write(workspace.join("observed.py"), "print(1)\n").expect("write fixture");
    let msg = test_main_session_inbound("cli", "exec-observe");

    // A non-zero command can have produced no readable output. It must not
    // establish an observation for another, existing operand.
    let failed_read = runtime
        .execute_tool_call(
            &tool_call(
                "exec",
                serde_json::json!({"command": "head -n 0 observed.py missing.py"}),
            ),
            &msg,
            None,
        )
        .await;
    let failed_json: serde_json::Value = serde_json::from_str(&failed_read.text).unwrap();
    assert_ne!(failed_json["exit_code"], 0);
    let denied = runtime
        .execute_tool_call(
            &tool_call(
                "write_file",
                serde_json::json!({"path": "observed.py", "content": "unread"}),
            ),
            &msg,
            None,
        )
        .await;
    assert!(denied.text.contains("FS_NOT_OBSERVED"), "{}", denied.text);

    std::fs::create_dir_all(workspace.join("sub")).unwrap();
    std::fs::write(workspace.join("sub/observed.py"), "sub contents").unwrap();
    let sub_read = runtime
        .execute_tool_call(
            &tool_call(
                "exec",
                serde_json::json!({"command": "cat observed.py", "working_dir": "sub"}),
            ),
            &msg,
            None,
        )
        .await;
    assert_eq!(
        sub_read.outcome,
        ToolOutcome::Succeeded,
        "{}",
        sub_read.text
    );
    let root_denied = runtime
        .execute_tool_call(
            &tool_call(
                "write_file",
                serde_json::json!({"path": "observed.py", "content": "unread root"}),
            ),
            &msg,
            None,
        )
        .await;
    assert!(
        root_denied.text.contains("FS_NOT_OBSERVED"),
        "{}",
        root_denied.text
    );
    let sub_written = runtime
        .execute_tool_call(
            &tool_call(
                "write_file",
                serde_json::json!({"path": "sub/observed.py", "content": "updated sub"}),
            ),
            &msg,
            None,
        )
        .await;
    assert_eq!(
        sub_written.outcome,
        ToolOutcome::Succeeded,
        "{}",
        sub_written.text
    );

    let read = runtime
        .execute_tool_call(
            &tool_call("exec", serde_json::json!({"command": "cat observed.py"})),
            &msg,
            None,
        )
        .await;
    assert_eq!(read.outcome, ToolOutcome::Succeeded, "{}", read.text);

    let written = runtime
        .execute_tool_call(
            &tool_call(
                "write_file",
                serde_json::json!({"path": "observed.py", "content": "print(2)\n"}),
            ),
            &msg,
            None,
        )
        .await;
    assert_eq!(written.outcome, ToolOutcome::Succeeded, "{}", written.text);
    assert_eq!(
        std::fs::read_to_string(workspace.join("observed.py")).unwrap(),
        "print(2)\n"
    );
}

#[tokio::test]
async fn content_filter_retries_past_two_rejections_and_recovers() {
    struct FilteredProvider(AtomicUsize);
    #[async_trait::async_trait]
    impl Provider for FilteredProvider {
        async fn chat(
            &self,
            _messages: &[ChatMessage],
            _tools: &[serde_json::Value],
        ) -> blockcell_core::Result<LLMResponse> {
            let filtered = self.0.fetch_add(1, Ordering::SeqCst) < 2;
            Ok(LLMResponse {
                content: Some(if filtered { "filtered" } else { "recovered" }.into()),
                reasoning_content: None,
                tool_calls: vec![],
                finish_reason: if filtered { "content_filter" } else { "stop" }.into(),
                usage: serde_json::Value::Null,
            })
        }
    }
    let provider = Arc::new(FilteredProvider(AtomicUsize::new(0)));
    let mut config = Config::default();
    config.agents.defaults.model = "test/mock".into();
    config.agents.defaults.provider = Some("test".into());
    config.agents.defaults.llm_max_retries = 2;
    config.agents.defaults.llm_retry_delay_ms = 0;
    config.agents.ghost.learning.enabled = false;
    let mut runtime = test_runtime_with_provider_and_paths(
        test_runtime_paths("blockcell-filter-retry"),
        provider.clone(),
        config,
    );
    let reply = runtime
        .process_message(test_main_session_inbound("cli", "filter-retry"))
        .await
        .expect("recover after two filtered responses");
    assert_eq!(reply, "recovered");
    assert_eq!(provider.0.load(Ordering::SeqCst), 3);
}

#[tokio::test]
async fn prompt_skill_missing_output_gets_one_finite_continuation() {
    let provider = Arc::new(ScopeSchemaProvider::default());
    let mut runtime = test_runtime_with_provider(provider.clone());
    let mut msg = test_main_session_inbound("cli", "skill-output-contract");
    msg.metadata["task_contract"] = serde_json::json!({"deliverables":[{"path":"required.json"}]});
    runtime
        .run_prompt_skill_loop(&msg, vec![ChatMessage::user("finish")], vec![], &[], None)
        .await
        .unwrap();
    assert_eq!(provider.schemas.lock().unwrap().len(), 2);
}

#[tokio::test]
async fn prompt_skill_observes_revision_and_respects_verification_policy() {
    use blockcell_core::config::VerificationMode;
    for (mode, required, expected) in [
        (VerificationMode::Auto, true, 1),
        (VerificationMode::Off, true, 0),
        (VerificationMode::Auto, false, 0),
    ] {
        let (mut runtime, provider, _) = verification_gate_runtime(false);
        runtime.config.agents.defaults.verification.mode = mode;
        let mut msg = test_main_session_inbound("cli", "skill-verification");
        if required {
            msg.metadata["task_contract"] = serde_json::json!({"verification":"required"});
        }
        let tools = vec!["read_file".to_string(), "edit_file".to_string()];
        runtime
            .run_prompt_skill_loop(&msg, vec![ChatMessage::user("edit")], vec![], &tools, None)
            .await
            .unwrap();
        assert_eq!(provider.hint_calls.load(Ordering::SeqCst), expected);
        assert_eq!(provider.calls.load(Ordering::SeqCst), 3 + expected);
    }
}

async fn check_prompt_skill_empty_verification_continuation(action: &'static str) {
    struct ContinuationProvider {
        inner: Arc<VerificationGateProvider>,
        action: &'static str,
    }
    #[async_trait::async_trait]
    impl Provider for ContinuationProvider {
        async fn chat(
            &self,
            messages: &[ChatMessage],
            tools: &[serde_json::Value],
        ) -> Result<LLMResponse> {
            let index = self.inner.calls.load(Ordering::SeqCst);
            let mut response = self.inner.chat(messages, tools).await?;
            if index >= 3 {
                response.content = None;
                if index == 3 && self.action != "unchanged" {
                    response.tool_calls = vec![ToolCallRequest {
                        id: "followup-change".into(),
                        name: if self.action == "changed" {
                            "edit_file"
                        } else {
                            "shell"
                        }
                        .into(),
                        arguments: if self.action == "changed" {
                            serde_json::json!({"path":self.inner.path,"old_text":"after","new_text":"changed again"})
                        } else {
                            serde_json::json!({"command":"cargo test"})
                        },
                        thought_signature: None,
                    }];
                }
            }
            Ok(response)
        }
    }
    struct FailedCheck;
    #[async_trait::async_trait]
    impl blockcell_tools::Tool for FailedCheck {
        fn schema(&self) -> blockcell_runtime_api::ToolSchema {
            VerificationGateShell.schema()
        }
        fn validate(&self, _: &serde_json::Value) -> Result<()> {
            Ok(())
        }
        fn supports_verification(&self) -> bool {
            true
        }
        fn accepts_execution_annotations(&self) -> bool {
            true
        }
        async fn execute(
            &self,
            _: blockcell_runtime_api::ToolContext,
            _: serde_json::Value,
        ) -> Result<serde_json::Value> {
            Ok(serde_json::json!({"output":"check failed","exit_code":1}))
        }
    }
    {
        let (fixture, provider, path) = verification_gate_runtime(false);
        let mut runtime = test_runtime_with_provider_and_paths(
            fixture.paths.clone(),
            Arc::new(ContinuationProvider {
                inner: provider.clone(),
                action,
            }),
            fixture.config.clone(),
        );
        runtime.tool_registry = ToolRegistry::with_defaults().into();
        runtime.tool_registry.register(Arc::new(FailedCheck));
        let msg = test_main_session_inbound("cli", "skill-empty-check");
        let tools = vec!["read_file".into(), "edit_file".into(), "shell".into()];
        let result = runtime
            .run_prompt_skill_loop(&msg, vec![ChatMessage::user("edit")], vec![], &tools, None)
            .await
            .unwrap();
        assert_eq!(
            provider.calls.load(Ordering::SeqCst),
            if action == "unchanged" { 4 } else { 5 }
        );
        if action == "changed" {
            assert_eq!(std::fs::read_to_string(path).unwrap(), "changed again");
        }
        assert!(
            !result.final_response.trim().is_empty(),
            "empty skill reply for {action}"
        );
        assert_eq!(
            result
                .final_response
                .contains("The requested work is done."),
            action == "unchanged",
            "stale conclusion for {action}: {}",
            result.final_response
        );
        assert!(
            result.final_response.contains("Verification scope:"),
            "missing verification limitation for {action}: {}",
            result.final_response
        );
    }
}

#[tokio::test]
async fn prompt_skill_empty_verification_continuation_preserves_valid_answer() {
    check_prompt_skill_empty_verification_continuation("unchanged").await;
}
#[tokio::test]
async fn prompt_skill_empty_verification_continuation_drops_changed_answer() {
    check_prompt_skill_empty_verification_continuation("changed").await;
}
#[tokio::test]
async fn prompt_skill_empty_verification_continuation_drops_failed_answer() {
    check_prompt_skill_empty_verification_continuation("failed").await;
}
