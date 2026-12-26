//! T2「注册不授予权限」的运行时证据。
//!
//! 判定点不是「工具能不能被注册」，而是注册、隐藏/展示、作用域与 MCP 白名单
//! 各自给出什么样的能力来源，以及被拒时**错误文本**与**实际执行次数**是否对得上。
//! 每个用例都带一个计数替身工具，避免只看返回值。

use super::*;
use crate::runtime_kernel::ScopeTarget;
use blockcell_core::tool_policy::{ToolPolicy, ToolPolicyConfig, ToolPolicyDecision};
use blockcell_tools::ToolCapabilityOrigin;

/// 记录真实执行次数的替身工具：注册、展示、搜索都不应让它被调用。
struct CountingTool {
    name: &'static str,
    calls: Arc<AtomicUsize>,
}

impl CountingTool {
    fn new(name: &'static str, calls: Arc<AtomicUsize>) -> Self {
        Self { name, calls }
    }
}

#[async_trait::async_trait]
impl blockcell_tools::Tool for CountingTool {
    fn schema(&self) -> blockcell_runtime_api::ToolSchema {
        blockcell_runtime_api::ToolSchema {
            name: self.name.to_string(),
            description: "counting tool".to_string(),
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
        self.calls.fetch_add(1, Ordering::SeqCst);
        Ok(serde_json::json!({ "ok": true }))
    }
}

/// 一次只提议一个工具调用的模型替身：记录它看到的 schema 与真实的工具回包。
struct SingleToolCallProvider {
    target: &'static str,
    advertised: Mutex<Vec<Vec<String>>>,
    tool_replies: Mutex<Vec<String>>,
}

impl SingleToolCallProvider {
    fn new(target: &'static str) -> Self {
        Self {
            target,
            advertised: Mutex::new(Vec::new()),
            tool_replies: Mutex::new(Vec::new()),
        }
    }
}

#[async_trait::async_trait]
impl Provider for SingleToolCallProvider {
    async fn chat(
        &self,
        messages: &[ChatMessage],
        tools: &[serde_json::Value],
    ) -> Result<LLMResponse> {
        self.advertised.lock().unwrap().push(
            tools
                .iter()
                .filter_map(|schema| schema["function"]["name"].as_str().map(str::to_string))
                .collect(),
        );
        let replies: Vec<String> = messages
            .iter()
            .filter(|message| message.role == "tool")
            .map(|message| message.content.to_string())
            .collect();
        if let Some(last) = replies.last() {
            self.tool_replies.lock().unwrap().push(last.clone());
            return Ok(LLMResponse {
                content: Some("done".into()),
                finish_reason: "stop".into(),
                ..Default::default()
            });
        }
        Ok(LLMResponse {
            content: Some("calling".into()),
            tool_calls: vec![ToolCallRequest {
                id: "t2-call".to_string(),
                name: self.target.to_string(),
                arguments: serde_json::json!({}),
                thought_signature: None,
            }],
            finish_reason: "tool_calls".into(),
            ..Default::default()
        })
    }
}

const CAPABILITY_DENIED: &str = "is not available in the current built-in/skill scope";

#[tokio::test]
async fn ordinary_registration_never_grants_execution() {
    let calls = Arc::new(AtomicUsize::new(0));
    let mut runtime = test_runtime();
    runtime
        .tool_registry
        .register(Arc::new(CountingTool::new("package_echo", calls.clone())));
    assert!(
        runtime.tool_registry.capability_grants().is_empty(),
        "普通注册产生了 grant: {:?}",
        runtime.tool_registry.capability_grants()
    );
    assert!(!runtime.tool_within_capability("package_echo", &serde_json::json!({})));

    let msg = test_main_session_inbound("cli", "t2-ordinary");
    let rejected = runtime
        .execute_tool_call(
            &tool_call("package_echo", serde_json::json!({})),
            &msg,
            None,
        )
        .await;
    assert_eq!(rejected.outcome, ToolOutcome::Rejected);
    assert!(
        rejected.text.contains(CAPABILITY_DENIED),
        "注册未授权时的错误不是能力拒绝: {}",
        rejected.text
    );
    assert_eq!(calls.load(Ordering::SeqCst), 0, "注册本身执行了工具");

    // 只有显式宿主授权才改变结果。
    runtime
        .tool_registry
        .register_host_granted(Arc::new(CountingTool::new("package_echo", calls.clone())));
    assert_eq!(
        runtime
            .tool_registry
            .capability_grants()
            .get("package_echo"),
        Some(&ToolCapabilityOrigin::HostGrant)
    );
    let executed = runtime
        .execute_tool_call(
            &tool_call("package_echo", serde_json::json!({})),
            &msg,
            None,
        )
        .await;
    assert_eq!(
        executed.outcome,
        ToolOutcome::Succeeded,
        "{}",
        executed.text
    );
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn replacement_implementation_does_not_inherit_the_old_grant() {
    let calls = Arc::new(AtomicUsize::new(0));
    let mut runtime = test_runtime();
    runtime
        .tool_registry
        .register_host_granted(Arc::new(CountingTool::new("host_extension", calls.clone())));
    let msg = test_main_session_inbound("cli", "t2-replacement");

    let granted = runtime
        .execute_tool_call(
            &tool_call("host_extension", serde_json::json!({})),
            &msg,
            None,
        )
        .await;
    assert_eq!(granted.outcome, ToolOutcome::Succeeded, "{}", granted.text);
    assert_eq!(calls.load(Ordering::SeqCst), 1);

    // 换成普通实现：旧授权必须一起失效，而不是跟着名字留下。
    runtime
        .tool_registry
        .register(Arc::new(CountingTool::new("host_extension", calls.clone())));
    assert!(
        !runtime
            .tool_registry
            .capability_grants()
            .contains_key("host_extension"),
        "替换实现继承了旧授权"
    );
    assert!(!runtime.tool_within_capability("host_extension", &serde_json::json!({})));
    let replaced = runtime
        .execute_tool_call(
            &tool_call("host_extension", serde_json::json!({})),
            &msg,
            None,
        )
        .await;
    assert_eq!(replaced.outcome, ToolOutcome::Rejected);
    assert!(
        replaced.text.contains(CAPABILITY_DENIED),
        "{}",
        replaced.text
    );
    assert_eq!(calls.load(Ordering::SeqCst), 1, "替换后的实现仍然被执行");

    // 重新显式授权才恢复执行。
    runtime
        .tool_registry
        .register_host_granted(Arc::new(CountingTool::new("host_extension", calls.clone())));
    let regranted = runtime
        .execute_tool_call(
            &tool_call("host_extension", serde_json::json!({})),
            &msg,
            None,
        )
        .await;
    assert_eq!(
        regranted.outcome,
        ToolOutcome::Succeeded,
        "{}",
        regranted.text
    );
    assert_eq!(calls.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn scoped_registration_grant_lasts_only_while_the_guard_lives() {
    let calls = Arc::new(AtomicUsize::new(0));
    let mut runtime = test_runtime();
    let inside = test_main_session_inbound("cli", "t2-scoped-inside");
    let outside = test_main_session_inbound("cli", "t2-scoped-outside");
    let session = inside.session_key();
    runtime.sync_tool_scope_view(&session);
    let guard = runtime.register_scoped_tool(
        ScopeTarget::Session(session.clone()),
        Arc::new(CountingTool::new("session_echo", calls.clone())),
    );
    assert_eq!(
        runtime
            .tool_registry
            .capability_grants()
            .get("session_echo"),
        Some(&ToolCapabilityOrigin::ScopedRegistration)
    );

    let executed = runtime
        .execute_tool_call(
            &tool_call("session_echo", serde_json::json!({})),
            &inside,
            None,
        )
        .await;
    assert_eq!(
        executed.outcome,
        ToolOutcome::Succeeded,
        "{}",
        executed.text
    );
    assert_eq!(calls.load(Ordering::SeqCst), 1);

    // 换一个会话视图：同名工具不可见，也不可执行。
    runtime.sync_tool_scope_view(&outside.session_key());
    assert!(!runtime.tool_within_capability("session_echo", &serde_json::json!({})));
    let other_session = runtime
        .execute_tool_call(
            &tool_call("session_echo", serde_json::json!({})),
            &outside,
            None,
        )
        .await;
    assert_eq!(other_session.outcome, ToolOutcome::Rejected);
    assert_eq!(calls.load(Ordering::SeqCst), 1);

    // guard 释放后原会话同样失去授权。
    runtime.sync_tool_scope_view(&session);
    drop(guard);
    assert!(
        !runtime
            .tool_registry
            .capability_grants()
            .contains_key("session_echo"),
        "作用域注销后仍留有 grant"
    );
    let after_drop = runtime
        .execute_tool_call(
            &tool_call("session_echo", serde_json::json!({})),
            &inside,
            None,
        )
        .await;
    assert_eq!(after_drop.outcome, ToolOutcome::Rejected);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn hidden_mcp_registration_needs_the_allowlist_and_loses_it_when_revoked() {
    let calls = Arc::new(AtomicUsize::new(0));
    let mut runtime = test_runtime();
    runtime.config.agents.defaults.allowed_mcp_servers = vec!["demo".into()];
    runtime.tool_registry.register_mcp(
        Arc::new(CountingTool::new("demo__lookup", calls.clone())),
        true,
    );
    assert!(
        runtime.tool_registry.is_model_hidden("demo__lookup"),
        "hidden 注册不应先被展示"
    );
    assert_eq!(
        runtime
            .tool_registry
            .capability_grants()
            .get("demo__lookup"),
        Some(&ToolCapabilityOrigin::McpAllowlist)
    );
    assert!(runtime.tool_within_capability("demo__lookup", &serde_json::json!({})));

    let msg = test_main_session_inbound("cli", "t2-mcp-allowlist");
    let executed = runtime
        .execute_tool_call(
            &tool_call("demo__lookup", serde_json::json!({})),
            &msg,
            None,
        )
        .await;
    assert_eq!(
        executed.outcome,
        ToolOutcome::Succeeded,
        "{}",
        executed.text
    );
    assert_eq!(calls.load(Ordering::SeqCst), 1);

    // 撤销白名单：注册与隐藏状态都还在，但调用必须被拒。
    runtime.config.agents.defaults.allowed_mcp_servers.clear();
    assert!(runtime.tool_registry.get("demo__lookup").is_some());
    assert!(!runtime.tool_within_capability("demo__lookup", &serde_json::json!({})));
    let revoked = runtime
        .execute_tool_call(
            &tool_call("demo__lookup", serde_json::json!({})),
            &msg,
            None,
        )
        .await;
    assert_eq!(revoked.outcome, ToolOutcome::Rejected);
    assert!(revoked.text.contains(CAPABILITY_DENIED), "{}", revoked.text);
    assert_eq!(calls.load(Ordering::SeqCst), 1, "撤销白名单后仍执行了工具");
}

/// 用给定策略跑一次真实回合，返回 (执行次数, 每次请求的 schema 名称, 工具回包)。
async fn turn_against_host_extension(
    deny_description: Option<&'static str>,
) -> (usize, Vec<Vec<String>>, Vec<String>) {
    let calls = Arc::new(AtomicUsize::new(0));
    let provider = Arc::new(SingleToolCallProvider::new("host_extension"));
    let mut runtime = test_runtime_with_provider(provider.clone());
    runtime
        .tool_registry
        .register_host_granted(Arc::new(CountingTool::new("host_extension", calls.clone())));
    runtime.tool_policy = match deny_description {
        Some(description) => {
            let mut rule = tool_policy_rule(
                "legacy-deny-extension",
                "host_extension",
                ToolPolicyDecision::Deny,
            );
            rule.description = Some(description.to_string());
            ToolPolicy::from_config(ToolPolicyConfig {
                rules: vec![rule],
                ..Default::default()
            })
        }
        None => ToolPolicy::permissive(),
    };
    runtime
        .process_message(test_main_session_inbound("cli", "t2-policy"))
        .await
        .unwrap();
    let advertised = provider.advertised.lock().unwrap().clone();
    let replies = provider.tool_replies.lock().unwrap().clone();
    (calls.load(Ordering::SeqCst), advertised, replies)
}

/// 「允许 A 看到但仍被旧策略拒绝」：schema 照常下发，拒绝来自 ToolPolicy，
/// 而不是能力集；同一工具在没有该规则时确实执行一次。
#[tokio::test]
async fn model_visible_tool_is_still_rejected_by_the_legacy_policy() {
    const REASON: &str = "host_extension is disabled by the legacy policy";

    let (denied_calls, advertised, denied_replies) =
        turn_against_host_extension(Some(REASON)).await;
    assert!(
        advertised
            .iter()
            .any(|names| names.iter().any(|name| name == "host_extension")),
        "模型没有收到该工具的 schema: {advertised:?}"
    );
    assert_eq!(denied_calls, 0, "被策略拒绝的工具仍执行了");
    assert_eq!(denied_replies.len(), 1, "{denied_replies:?}");
    assert!(
        denied_replies[0].contains(REASON),
        "回包缺少策略描述: {}",
        denied_replies[0]
    );
    assert!(
        denied_replies[0].contains("tool_policy"),
        "回包没有标明拒绝来源: {}",
        denied_replies[0]
    );
    assert!(
        !denied_replies[0].contains(CAPABILITY_DENIED),
        "策略拒绝被记成了能力拒绝: {}",
        denied_replies[0]
    );

    let (allowed_calls, _, allowed_replies) = turn_against_host_extension(None).await;
    assert_eq!(allowed_calls, 1, "{allowed_replies:?}");
    assert!(
        !allowed_replies.is_empty() && !allowed_replies[0].contains(REASON),
        "{allowed_replies:?}"
    );
}
