use super::*;
use serde_json::{json, Value};

#[derive(Default)]
struct DeliveryProbe {
    restore: bool,
    requests: Mutex<Vec<(Vec<ChatMessage>, bool)>>,
}

#[async_trait::async_trait]
impl Provider for DeliveryProbe {
    async fn chat(&self, messages: &[ChatMessage], tools: &[Value]) -> Result<LLMResponse> {
        let mut requests = self.requests.lock().unwrap();
        let verify = tools.iter().any(|tool| tool["function"]["name"] == "verify");
        requests.push((messages.to_vec(), verify));
        let patch = |before: &str, after: &str| {
            let files: Vec<_> = ["api.rs", "core.rs"].iter().map(|path| {
                json!({"path":path,"edits":[{"old_text":before,"new_text":after}]})
            }).collect();
            ("apply_patch", json!({"files":files}))
        };
        let call = match requests.len() {
            1 => Some(("read_file", json!({"paths":["api.rs", "core.rs"]}))),
            2 => Some(patch("existing", "updated")),
            3 if self.restore => Some(patch("updated", "existing")),
            _ => None,
        };
        Ok(LLMResponse {
            content: call.is_none().then(|| "Stopped".into()),
            finish_reason: if call.is_some() { "tool_calls" } else { "stop" }.into(),
            tool_calls: call.into_iter().map(|(name, args)| {
                tool_call_with_id(&format!("step-{}", requests.len()), name, args)
            }).collect(),
            ..Default::default()
        })
    }
}

async fn delivery_probe(restore: bool, request: &str) -> Vec<(Vec<ChatMessage>, bool)> {
    let probe = Arc::new(DeliveryProbe { restore, ..Default::default() });
    let mut runtime = test_runtime_with_provider(probe.clone());
    runtime.tool_registry = ToolRegistry::with_defaults().into();
    runtime.set_background_tasks_enabled(false);
    runtime.set_forced_interaction_mode(Some(InteractionMode::Coding));
    runtime.set_one_shot_cli_auto_coding(true);
    runtime.init_runtime_handle();
    let root = runtime.paths.workspace();
    std::fs::create_dir_all(&root).unwrap();
    for path in ["api.rs", "core.rs"] {
        std::fs::write(root.join(path), "existing user changes").unwrap();
    }
    let mut msg = test_main_session_inbound("cli", "delivery-probe");
    msg.content = request.to_owned();
    runtime.process_message(msg).await.unwrap();
    for path in ["api.rs", "core.rs"] {
        let expected = if restore { "existing user changes" } else { "updated user changes" };
        assert_eq!(std::fs::read_to_string(root.join(path)).unwrap(), expected);
    }
    let requests = probe.requests.lock().unwrap();
    assert!(requests[2].0.last().unwrap().content.to_string().contains("updated"));
    requests.clone()
}

#[tokio::test]
async fn delivery_after_inverse_patch_resumes_implementation_once() {
    let requests = delivery_probe(true, "Implement the API and core changes.").await;
    let last = &requests[4].0;
    let hint = chat_message_text(last.last().unwrap());
    assert!(hint.contains("No net file changes"), "{hint}");
    assert_eq!(chat_message_text(&last[last.len() - 2]), "Stopped");
    assert!(!last.iter().any(|msg| chat_message_text(msg).contains("Final acceptance")));
    assert_eq!(requests.len(), 5);
}

#[tokio::test]
async fn delivery_with_external_tests_keeps_review_without_execution_gate() {
    let requests = delivery_probe(false, "Implement the API. Shell execution is unavailable. Use file tools only; the runner will execute tests separately.").await;
    assert!(requests.iter().all(|(_, verify)| !verify));
    assert!(chat_message_text(requests[3].0.last().unwrap()).contains("Final acceptance"));
    let messages = &requests[3].0;
    assert_eq!(messages[messages.len() - 2].role, "assistant");
    assert_eq!(chat_message_text(&messages[messages.len() - 2]), "Stopped");
    assert_eq!(requests.len(), 4);
}

#[derive(Default)]
struct PersonalReviewProbe {
    requests: Mutex<Vec<Vec<ChatMessage>>>,
    finish_review: bool,
}

#[async_trait::async_trait]
impl Provider for PersonalReviewProbe {
    async fn chat(&self, messages: &[ChatMessage], _: &[Value]) -> Result<LLMResponse> {
        let mut requests = self.requests.lock().unwrap();
        requests.push(messages.to_vec());
        let mut completed = json!({"plan":[
            {"step":"Preserve zero","status":"completed"},
            {"step":"Distinguish empty input","status":"completed"}
        ]});
        let call = match requests.len() {
            1 => Some(("update_plan", json!({
                "coding_contract":{"requirements":"Parse input","acceptance":["Keep zero", "Reject empty input"]},
                "plan":[{"step":"Preserve zero","status":"in_progress"},
                        {"step":"Distinguish empty input","status":"pending"}]
            }))),
            2 => Some(("read_file", json!({"path":"parser.rs"}))),
            3 => Some(("edit_file", json!({"path":"parser.rs","old_text":"missing","new_text":"zero"}))),
            4 => Some(("update_plan", completed)),
            6 => Some(("edit_file", json!({"path":"parser.rs","old_text":"zero","new_text":"zero and empty"}))),
            8 if self.finish_review => Some(("read_file", json!({"path":"parser.rs"}))),
            9 if self.finish_review => {
                completed["plan"][1]["review"] = json!({
                    "evidence":["Zero remains a value", "Empty inputs are rejected"],
                    "counterexample":"Treating zero as missing would fail the zero case",
                    "compatibility":"Nonzero inputs are unchanged; tests deferred"
                });
                Some(("update_plan", completed))
            }
            _ => None,
        };
        let draft = match requests.len() {
            5 => "Unresolved: empty input is still accepted.",
            7 => "The zero and empty cases still need review.",
            _ => "Finished",
        };
        Ok(LLMResponse {
            content: call.is_none().then(|| draft.into()),
            finish_reason: if call.is_some() { "tool_calls" } else { "stop" }.into(),
            tool_calls: call.into_iter().map(|(name, args)| {
                tool_call_with_id(&format!("personal-{}", requests.len()), name, args)
            }).collect(),
            ..Default::default()
        })
    }
}

#[tokio::test]
async fn personal_review_preserves_drafts_rechecks_edits_and_bounds_stalls() {
    for finish_review in [false, true] {
        let probe = Arc::new(PersonalReviewProbe { finish_review, ..Default::default() });
        let mut runtime = test_runtime_with_provider(probe.clone());
        runtime.tool_registry = ToolRegistry::with_defaults().into();
        runtime.set_background_tasks_enabled(false);
        runtime.set_forced_interaction_mode(Some(InteractionMode::Coding));
        runtime.set_one_shot_cli_auto_coding(true);
        let root = runtime.paths.workspace();
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("parser.rs"), "missing").unwrap();
        let mut msg = test_main_session_inbound("cli", "personal-review");
        msg.content = "Preserve zero and reject empty inputs. The runner will execute tests separately.".into();
        let reply = runtime.process_message(msg).await.unwrap();
        let requests = probe.requests.lock().unwrap();
        assert_eq!(requests.len(), if finish_review { 10 } else { 8 }, "{reply}");
        for (index, gap) in [(5, "Unresolved: empty input"), (7, "zero and empty cases")] {
            let messages = &requests[index];
            let draft = &messages[messages.len() - 2];
            assert_eq!(draft.role, "assistant");
            assert!(chat_message_text(draft).contains(gap));
            let hint = chat_message_text(messages.last().unwrap());
            assert!(hint.contains("Final acceptance") && hint.contains("2 evidence entries"), "{hint}");
        }
        assert_eq!(reply.contains("Delivery review: incomplete"), !finish_review, "{reply}");
        assert_eq!(std::fs::read_to_string(root.join("parser.rs")).unwrap(), "zero and empty");
    }
}

#[tokio::test]
async fn personal_review_requires_fresh_reads_and_existing_test_evidence() {
    let mut runtime = test_runtime_with_default_tools();
    runtime.turn.coding.enabled = true;
    runtime.set_one_shot_cli_auto_coding(true);
    let root = runtime.paths.workspace();
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("runner.json"), "{}").unwrap();
    let msg = test_main_session_inbound("cli", "personal-evidence");
    let mut plan = json!({"plan":[{"status":"completed","step":"Handle zero"},
        {"status":"completed","step":"Exercise the public API","review":{
            "evidence":"zero survives", "counterexample":"an empty result fails", "compatibility":"negative values unchanged"
        }}]});
    let write = tool_call("write_file", json!({"path":"api.test.ts","content":"check(0)"}));
    assert_eq!(runtime.run_tool_pipeline(&write, &msg, None, None, None).await.outcome, ToolOutcome::Succeeded);
    runtime.turn.coding.accept_reads(&json!({"path":"api.test.ts","content":"check", "truncated":true}), &root);
    for (reason, action) in [
        ("read_file", tool_call("read_file", json!({"path":"api.test.ts"}))),
        ("test_basis", tool_call("read_file", json!({"path":"runner.json"}))),
    ] {
        let submit = tool_call("update_plan", plan.clone());
        let result = runtime.run_tool_pipeline(&submit, &msg, None, None, None).await;
        assert_eq!(result.outcome, ToolOutcome::Rejected, "{}", result.text);
        assert!(result.text.contains(reason), "{}", result.text);
        assert_eq!(runtime.run_tool_pipeline(&action, &msg, None, None, None).await.outcome, ToolOutcome::Succeeded);
    }
    let basis = &mut plan["plan"][1]["review"]["test_basis"];
    *basis = json!({"source":"api.test.ts","check":"existing runner supports check"});
    let invalid = tool_call("update_plan", plan.clone());
    assert_eq!(runtime.run_tool_pipeline(&invalid, &msg, None, None, None).await.outcome, ToolOutcome::Rejected);
    plan["plan"][1]["review"]["test_basis"]["source"] = json!("runner.json");
    let valid = tool_call("update_plan", plan);
    assert_eq!(runtime.run_tool_pipeline(&valid, &msg, None, None, None).await.outcome, ToolOutcome::Succeeded);
}

#[tokio::test]
async fn delivery_after_partial_restore_keeps_only_outstanding_paths() {
    let mut runtime = test_runtime_with_default_tools();
    runtime.turn.coding.enabled = true;
    runtime.set_one_shot_cli_auto_coding(true);
    let root = runtime.paths.workspace();
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("keep.rs"), "existing").unwrap();
    let msg = test_main_session_inbound("cli", "partial-restore");
    for call in [
        tool_call("read_file", json!({"path":"keep.rs"})),
        tool_call("edit_file", json!({"path":"keep.rs","old_text":"existing","new_text":"pending"})),
        tool_call("write_file", json!({"path":"new.rs","content":"new"})),
        tool_call("edit_file", json!({"path":"./keep.rs","old_text":"pending","new_text":"existing"})),
    ] {
        let result = runtime.run_tool_pipeline(&call, &msg, None, None, None).await;
        assert_eq!(result.outcome, ToolOutcome::Succeeded, "{}", result.text);
    }
    assert_eq!(runtime.turn.coding.written, ["new.rs".to_owned()].into());
}

#[tokio::test]
async fn delivery_tracks_file_ops_destinations_without_claiming_the_copy_source() {
    let mut runtime = test_runtime_with_default_tools();
    runtime.config.tools.exec.approval_policy = Some("workspace-auto".into());
    runtime.turn.coding.enabled = true;
    let root = runtime.paths.workspace();
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("source.rs"), "existing").unwrap();
    let msg = test_main_session_inbound("cli", "file-ops");
    for (action, path, destination) in [
        ("copy", "source.rs", "copy.rs"),
        ("rename", "copy.rs", "renamed.rs"),
        ("move", "renamed.rs", "moved.rs"),
    ] {
        let call = tool_call("file_ops", json!({"action":action,"path":path,"destination":destination}));
        let result = runtime.run_tool_pipeline(&call, &msg, None, None, None).await;
        assert_eq!(result.outcome, ToolOutcome::Succeeded, "{}", result.text);
        assert_eq!(runtime.turn.coding.written, [destination.to_owned()].into());
    }
}

#[tokio::test]
async fn simultaneous_overwrites_cannot_both_commit_the_same_version() {
    let mut first = test_runtime_with_default_tools();
    let (steering, sender) = SteeringChannel::new(1);
    let mut second = first.fork_for_message_task(steering, sender, first.abort_token.child());
    let workspace = workspace_coordinator::WorkspaceCoordinator::for_team();
    first.turn.workspace = Some(workspace.clone());
    second.turn.workspace = Some(workspace);
    let path = first.paths.workspace().join("shared.rs");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, "old").unwrap();
    let left = test_main_session_inbound("cli", "left");
    let right = test_main_session_inbound("cli", "right");
    let read = tool_call("read_file", json!({"path":"shared.rs"}));
    for (runtime, msg) in [(&mut first, &left), (&mut second, &right)] {
        let result = runtime
            .run_tool_pipeline(&read, msg, None, None, None)
            .await;
        assert_eq!(result.outcome, ToolOutcome::Succeeded);
    }
    let write_left = tool_call("write_file", json!({"path":"shared.rs","content":"left"}));
    let write_right = tool_call("write_file", json!({"path":"shared.rs","content":"right"}));
    let (one, two) = tokio::join!(
        first.run_tool_pipeline(&write_left, &left, None, None, None),
        second.run_tool_pipeline(&write_right, &right, None, None, None)
    );
    assert_ne!(
        one.outcome == ToolOutcome::Succeeded,
        two.outcome == ToolOutcome::Succeeded
    );
    assert!(one.text.contains("FS_STALE_VERSION") || two.text.contains("FS_STALE_VERSION"));
}

#[tokio::test]
async fn browser_test_runtime_risk_is_visible_on_test_writes_only() {
    let mut runtime = test_runtime_with_default_tools();
    runtime.set_one_shot_cli_auto_coding(true);
    runtime.turn.coding.enabled = true;
    std::fs::create_dir_all(runtime.paths.workspace().join("test")).unwrap();
    let msg = test_main_session_inbound("cli", "test-provider");
    for (path, code, warn) in [
        (
            "test/ui-spec.ts",
            "const root = document.createElement('main');",
            true,
        ),
        (
            "ui.test.js",
            "window.addEventListener('load', render);",
            true,
        ),
        (
            "test/pure-spec.ts",
            "expect(renderText()).toBe('hello');",
            false,
        ),
        ("ui.ts", "document.createElement('main');", false),
    ] {
        for call in [
            tool_call("write_file", json!({"path":path,"content":code})),
            tool_call("read_file", json!({"path":path})),
        ] {
            let result = runtime
                .run_tool_pipeline(&call, &msg, None, None, None)
                .await;
            assert_eq!(result.outcome, ToolOutcome::Succeeded, "{}", result.text);
            let body: Value = serde_json::from_str(&result.text).unwrap();
            assert!(body.get("test_assertions").is_none());
            assert_eq!(
                body["test_runtime_check"].is_string(),
                warn && call.name == "write_file",
                "{path}: {}",
                result.text
            );
        }
    }
}
