//! Unexecuted regressions for the real fork loop with a scripted provider.
//! The parent module wires this file in; no external model or local tool backend is used.

use super::{run_forked_agent, ForkedAgentParams, ForkedAgentResult};
use crate::forked::{create_allowlist_can_use_tool, CacheSafeParams};
use blockcell_core::types::{ChatMessage, LLMResponse, ToolCallRequest};
use blockcell_model_api::{Provider, ProviderPool};
use blockcell_runtime_api::fork_tools::{
    CanUseToolFn, ForkToolExecutor, ForkToolExecutorHandle, ForkToolRequest, ForkedAgentError,
    ToolPermission, WorkspaceScopeEntry,
};
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};
use tempfile::TempDir;

const CALL_ID: &str = "injected-read";
const REMOTE_PATH: &str = "exists-only-in-injected-backend.txt";
const INJECTED_RESULT: &str = "fork executor returned remote-only content 31";
const STOP_CONTENT: &str = "scripted fork finished";

#[tokio::test]
async fn observed_fork_requires_explicit_audit_without_creating_local_files() {
    let root = TempDir::new().unwrap();
    let paths = blockcell_core::Paths::with_base(root.path().join("uncreated"));
    let mut params = ForkedAgentParams::new(
        ProviderPool::from_entries(Vec::new()),
        vec![],
        CacheSafeParams::default(),
    );
    params.observation = Some(super::ForkObservation {
        remaining_tools: None,
        paths: paths.clone(),
        session_key: "cli:explicit-backends".into(),
        budget: Arc::new(blockcell_core::BudgetTracker::new(
            &blockcell_core::Config::default().budget,
        )),
        model_prices: vec![],
    });
    let error = run_forked_agent(params)
        .await
        .err()
        .expect("missing audit must fail");
    assert!(
        error.to_string().contains("host-supplied audit sink"),
        "{error}"
    );
    assert!(
        !paths.base.exists(),
        "missing injection must not initialize a local backend"
    );
}

#[tokio::test]
async fn observed_fork_requires_explicit_event_log_without_local_fallback() {
    let root = TempDir::new().unwrap();
    let paths = blockcell_core::Paths::with_base(root.path().join("uncreated"));
    let audit_paths = blockcell_core::Paths::with_base(root.path().join("injected-audit"));
    let mut params = ForkedAgentParams::new(
        ProviderPool::from_entries(Vec::new()),
        vec![],
        CacheSafeParams::default(),
    );
    params.observation = Some(super::ForkObservation {
        remaining_tools: None,
        paths: paths.clone(),
        session_key: "cli:explicit-backends".into(),
        budget: Arc::new(blockcell_core::BudgetTracker::new(
            &blockcell_core::Config::default().budget,
        )),
        model_prices: vec![],
    });
    params.audit_sink = Some(Arc::new(Mutex::new(Box::new(
        blockcell_storage::AuditLogger::new(audit_paths),
    ))));
    let error = run_forked_agent(params)
        .await
        .err()
        .expect("missing event log must fail");
    assert!(
        error
            .to_string()
            .contains("host-supplied session event log"),
        "{error}"
    );
    assert!(
        !paths.base.exists(),
        "missing event log must not recover a local log"
    );
}

struct ProviderCall {
    messages: Vec<ChatMessage>,
    tools: Vec<Value>,
}

struct ReadThenStopProvider {
    name: String,
    input: Value,
    calls: Mutex<Vec<ProviderCall>>,
}

#[async_trait::async_trait]
impl Provider for ReadThenStopProvider {
    async fn chat(
        &self,
        messages: &[ChatMessage],
        tools: &[Value],
    ) -> blockcell_core::Result<LLMResponse> {
        let mut calls = self.calls.lock().unwrap();
        let turn = calls.len();
        calls.push(ProviderCall {
            messages: messages.to_vec(),
            tools: tools.to_vec(),
        });
        assert!(
            turn < 2,
            "fork should stop after the second provider response"
        );
        Ok(LLMResponse {
            content: (turn == 1).then(|| STOP_CONTENT.to_owned()),
            reasoning_content: None,
            tool_calls: if turn == 0 {
                vec![ToolCallRequest {
                    id: CALL_ID.into(),
                    name: self.name.clone(),
                    arguments: self.input.clone(),
                    thought_signature: None,
                }]
            } else {
                Vec::new()
            },
            finish_reason: if turn == 0 { "tool_calls" } else { "stop" }.into(),
            usage: Value::Null,
        })
    }
}

#[derive(Default)]
struct RecordingForkExecutor {
    requests: Mutex<Vec<ForkToolRequest>>,
}

#[async_trait::async_trait]
impl ForkToolExecutor for RecordingForkExecutor {
    fn validate_inputs(
        &self,
        name: &str,
        input: &serde_json::Value,
        working_dir: &Option<std::path::PathBuf>,
        workspace_scope: &[blockcell_runtime_api::fork_tools::WorkspaceScopeEntry],
    ) -> Result<(), ForkedAgentError> {
        blockcell_tools::fork_executor::validate_fork_tool_inputs(
            name,
            input,
            working_dir,
            workspace_scope,
        )
    }

    async fn execute(&self, request: ForkToolRequest) -> Result<String, ForkedAgentError> {
        // Intentionally performs no file access and no permission check: the
        // negative cases must be rejected by the loop before this boundary.
        self.requests.lock().unwrap().push(request);
        Ok(INJECTED_RESULT.into())
    }
}

struct Fixture {
    root: TempDir,
    provider: Arc<ReadThenStopProvider>,
    executor: Arc<RecordingForkExecutor>,
    callback: CanUseToolFn,
    callback_calls: Arc<Mutex<Vec<(String, Value)>>>,
    params: ForkedAgentParams,
}

impl Fixture {
    fn new(deny_callback: bool) -> Self {
        Self::with_call(deny_callback, "read_file", json!({"file_path":REMOTE_PATH}))
    }

    fn with_call(deny_callback: bool, name: &str, input: Value) -> Self {
        let root = TempDir::new().expect("isolated fork root");
        let provider = Arc::new(ReadThenStopProvider {
            name: name.into(),
            input,
            calls: Mutex::new(Vec::new()),
        });
        let pool =
            ProviderPool::from_single_provider("test-model", "scripted-fork", provider.clone());
        let executor = Arc::new(RecordingForkExecutor::default());
        let handle: ForkToolExecutorHandle = executor.clone();
        let callback_calls = Arc::new(Mutex::new(Vec::new()));
        let recorded = callback_calls.clone();
        let allowlist = create_allowlist_can_use_tool(vec![name.into()]);
        let callback: CanUseToolFn = Arc::new(move |name, input| {
            recorded
                .lock()
                .unwrap()
                .push((name.to_owned(), input.clone()));
            if deny_callback {
                ToolPermission::Deny {
                    message: "fixture callback denies read_file".into(),
                }
            } else {
                allowlist(name, input)
            }
        });
        let mut params = ForkedAgentParams::new(
            pool,
            vec![ChatMessage::user("Read the remote-only file, then stop")],
            CacheSafeParams::new("Use the supplied tool", "test-model"),
        )
        .with_tool_executor(handle)
        .with_can_use_tool(callback.clone())
        .with_max_turns(2)
        .with_tool_schemas(vec![tool_schema(name)]);
        params.tools = Some(vec![name.into()]);
        params.working_dir = Some(root.path().to_path_buf());
        params.workspace_scope = vec![
            WorkspaceScopeEntry::file(root.path().join(REMOTE_PATH)),
            WorkspaceScopeEntry::directory(root.path().join("scoped-directory")),
        ];
        // A nonmatching deny entry must survive adaptation into the request.
        params.disallowed_tools = vec!["write_file".into()];
        params.skip_transcript = true;
        params.skip_cache_write = true;
        Self {
            root,
            provider,
            executor,
            callback,
            callback_calls,
            params,
        }
    }
}

fn tool_schema(name: &str) -> Value {
    let parameters = match name {
        "exec" => json!({"type":"object", "properties":{"command":{"type":"string"}},
            "required":["command"]}),
        "write_file" => json!({"type":"object", "properties":{
            "file_path":{"type":"string"}, "content":{"type":"string"}
        }, "required":["file_path", "content"]}),
        _ => json!({"type":"object", "properties":{"file_path":{"type":"string"}},
            "required":["file_path"]}),
    };
    json!({"type":"function", "function":{
        "name":name, "description":"Scripted fork tool", "parameters":parameters
    }})
}

fn tool_message(messages: &[ChatMessage]) -> &ChatMessage {
    let matching: Vec<_> = messages
        .iter()
        .filter(|message| {
            message.role == "tool" && message.tool_call_id.as_deref() == Some(CALL_ID)
        })
        .collect();
    assert_eq!(matching.len(), 1, "one result for the scripted tool call");
    matching[0]
}

fn assert_completed(result: &ForkedAgentResult) {
    assert_eq!(result.final_content.as_deref(), Some(STOP_CONTENT));
    assert!(!result.truncated);
    assert!(result.files_modified.is_empty());
}

#[tokio::test]
async fn fork_loop_uses_injected_executor_and_feeds_result_to_next_provider_call() {
    let fixture = Fixture::new(false);
    let expected_working_dir = fixture.params.working_dir.clone();
    let expected_scope = fixture.params.workspace_scope.clone();
    let expected_disallowed = fixture.params.disallowed_tools.clone();
    assert!(!fixture.root.path().join(REMOTE_PATH).exists());
    let result = run_forked_agent(fixture.params)
        .await
        .expect("fork loop with injected executor");

    assert_completed(&result);
    assert!(!result.had_tool_error);
    assert_eq!(
        tool_message(&result.messages).content,
        json!(INJECTED_RESULT)
    );
    let provider_calls = fixture.provider.calls.lock().unwrap();
    assert_eq!(provider_calls.len(), 2);
    assert_eq!(
        tool_message(&provider_calls[1].messages).content,
        json!(INJECTED_RESULT)
    );
    for call in provider_calls.iter() {
        assert_eq!(call.tools.len(), 1);
        assert_eq!(call.tools[0]["function"]["name"], "read_file");
    }
    assert_eq!(
        *fixture.callback_calls.lock().unwrap(),
        vec![("read_file".into(), json!({"file_path":REMOTE_PATH}))]
    );
    let requests = fixture.executor.requests.lock().unwrap();
    assert_eq!(requests.len(), 1);
    let request = &requests[0];
    assert_eq!(request.name, "read_file");
    assert_eq!(
        tool_message(&result.messages).name.as_deref(),
        Some("read_file")
    );
    assert_eq!(request.input, json!({"file_path":REMOTE_PATH}));
    assert_eq!(request.working_dir, expected_working_dir);
    assert_eq!(request.workspace_scope, expected_scope);
    assert_eq!(request.disallowed_tools, expected_disallowed);
    assert!(Arc::ptr_eq(&request.can_use_tool, &fixture.callback));
    assert!(
        !fixture.root.path().join(REMOTE_PATH).exists(),
        "injected read succeeds without a local file"
    );
}

async fn assert_denied_before_executor(deny_callback: bool) {
    let mut fixture = Fixture::new(deny_callback);
    if !deny_callback {
        fixture.params.disallowed_tools.push("read_file".into());
    }
    let result = run_forked_agent(fixture.params)
        .await
        .expect("fork loop reports denied tool");

    assert_completed(&result);
    assert!(result.had_tool_error);
    assert!(
        fixture.executor.requests.lock().unwrap().is_empty(),
        "permission rejection must precede the injected execution port"
    );
    let output = tool_message(&result.messages).content.as_str().unwrap();
    assert!(output.contains("Tool execution error"), "{output}");
    assert!(output.contains("denied"), "{output}");
    assert!(!output.contains(INJECTED_RESULT));
    let calls = fixture.provider.calls.lock().unwrap();
    assert_eq!(calls.len(), 2);
    assert_eq!(tool_message(&calls[1].messages).content, json!(output));
    if deny_callback {
        assert_eq!(
            calls[0].tools.len(),
            1,
            "callback denial is independent of schema filtering"
        );
        assert_eq!(
            *fixture.callback_calls.lock().unwrap(),
            vec![("read_file".into(), json!({"file_path":REMOTE_PATH}))]
        );
    } else {
        // The scripted provider deliberately calls a tool absent from its schema.
        assert!(calls.iter().all(|call| call.tools.is_empty()));
    }
    assert!(!fixture.root.path().join(REMOTE_PATH).exists());
}

#[tokio::test]
async fn fork_explicit_allowlist_limits_even_a_permissive_callback() {
    for allowed in [vec![], vec!["grep".to_string()]] {
        let mut fixture = Fixture::new(false);
        fixture.params.tools = Some(allowed);
        let result = run_forked_agent(fixture.params).await.unwrap();
        assert_completed(&result);
        assert!(result.had_tool_error);
        assert!(fixture.executor.requests.lock().unwrap().is_empty());
        assert!(fixture.callback_calls.lock().unwrap().is_empty());
        assert!(fixture.provider.calls.lock().unwrap()[0].tools.is_empty());
        assert!(tool_message(&result.messages)
            .content
            .as_str()
            .unwrap()
            .contains("denied"));
    }
}

#[tokio::test]
async fn fork_loop_callback_denial_skips_injected_executor_and_sets_tool_error() {
    assert_denied_before_executor(true).await;
}

#[tokio::test]
async fn fork_loop_disallowed_tool_skips_injected_executor_and_sets_tool_error() {
    assert_denied_before_executor(false).await;
}

async fn assert_invalid_input_before_executor(name: &str, input: Value, error_marker: &str) {
    let mut fixture = Fixture::with_call(false, name, input.clone());
    // Keep the tool explicitly allowed so rejection exercises input validation,
    // independently of the callback and disallowed-list gates.
    fixture.params.disallowed_tools.clear();
    let result = run_forked_agent(fixture.params)
        .await
        .expect("fork loop reports invalid input");

    assert_completed(&result);
    assert!(result.had_tool_error);
    assert!(
        fixture.executor.requests.lock().unwrap().is_empty(),
        "invalid input must not reach a custom backend"
    );
    assert_eq!(
        *fixture.callback_calls.lock().unwrap(),
        vec![(name.into(), input)]
    );
    let message = tool_message(&result.messages);
    assert_eq!(message.name.as_deref(), Some(name));
    let output = message.content.as_str().unwrap();
    assert!(output.contains("Tool execution error"), "{output}");
    assert!(output.contains(error_marker), "{output}");
    assert!(!output.contains(INJECTED_RESULT));
    let calls = fixture.provider.calls.lock().unwrap();
    assert_eq!(calls.len(), 2);
    assert_eq!(tool_message(&calls[1].messages).content, json!(output));
    for call in calls.iter() {
        assert_eq!(call.tools, vec![tool_schema(name)]);
    }
    assert!(!fixture.root.path().join(REMOTE_PATH).exists());
    assert!(!fixture.root.path().join("outside-scope.txt").exists());
}

#[tokio::test]
async fn fork_loop_read_missing_file_path_never_reaches_injected_backend() {
    assert_invalid_input_before_executor("read_file", json!({}), "file_path").await;
}

#[tokio::test]
async fn fork_loop_write_outside_workspace_scope_never_reaches_injected_backend() {
    // Inside working_dir but outside both the assigned file and directory.
    assert_invalid_input_before_executor(
        "write_file",
        json!({
            "file_path":"outside-scope.txt", "content":"must not be written"
        }),
        "workspace_scope",
    )
    .await;
}

#[tokio::test]
async fn fork_loop_dangerous_shell_never_reaches_injected_backend() {
    assert_invalid_input_before_executor("exec", json!({"command":"rm -rf /"}), "dangerous").await;
}
