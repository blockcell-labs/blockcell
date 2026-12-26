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
        runtime.init_runtime_handle();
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
    let workspace = workspace_coordinator::WorkspaceCoordinator::new(Default::default());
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

#[derive(Default)]
struct QueueProbe {
    primary: AtomicUsize,
    children: AtomicUsize,
    tools: Mutex<Vec<Value>>,
    restore: bool,
}

#[async_trait::async_trait]
impl Provider for QueueProbe {
    async fn chat(&self, messages: &[ChatMessage], tools: &[Value]) -> Result<LLMResponse> {
        let task = messages
            .iter()
            .find(|msg| msg.role == "user" && chat_message_text(msg).contains("<team-task>"));
        let system = chat_message_text(&messages[0]);
        let last = chat_message_text(messages.last().unwrap());
        let plan = |first: &str, second: &str| {
            json!({"plan":[
                {"id":"parse","step":"Parse a value","acceptance":"accept zero","execution":"serial","status":first},
                {"id":"render","step":"Render a value","acceptance":"show zero","execution":"parallel","depends_on":["parse"],"status":second}
            ]})
        };
        let call = if let Some(task) = task {
            let lead = self.tools.lock().unwrap();
            assert_eq!(lead.len(), tools.len());
            for (shared, member) in lead.iter().zip(tools) {
                if shared["function"]["name"] == "update_plan" {
                    let function = &member["function"];
                    assert_eq!(function["name"], "update_plan");
                    let properties = &function["parameters"]["properties"];
                    assert_eq!(properties.as_object().unwrap().len(), 1);
                    let item = &properties["plan"]["items"]["properties"];
                    assert_eq!(item.as_object().unwrap().len(), 2);
                    assert!(item["step"].is_object() && item["status"].is_object());
                    assert!(!function.to_string().contains("dispatch"));
                } else {
                    assert_eq!(shared, member);
                }
            }
            let contract = messages
                .iter()
                .find(|msg| {
                    msg.role == "user" && chat_message_text(msg).starts_with("<coding-contract>")
                })
                .expect("shared pre-implementation contract");
            assert!(chat_message_text(contract).contains("empty is not zero"));
            assert!(!system.contains("empty is not zero"));
            assert!(system.contains("DOM structure") && system.contains("CSS classes"));
            assert!(system.contains("reuse the same element"));
            assert!(system.contains("Your plan is local"));
            assert!(!system.contains("not just a plan or tests"));
            assert!(!system.contains("For an evidence-only assignment"));
            assert!(chat_message_text(task).contains("first concrete edit"));
            assert!(chat_message_text(task).contains("review the edits in source"));
            assert!(!system.contains("prefer delegating") && !system.contains("`review`"));
            assert!(chat_message_text(task).contains("implementation"));
            assert!(chat_message_text(task).contains("deferred"));
            let index = self.children.fetch_add(1, Ordering::SeqCst);
            let index = if !self.restore && index >= 2 { index + 4 } else { index };
            match index {
                0 => Some((
                    "update_plan",
                    json!({"plan":[{"step":"Inspect the input","status":"in_progress"}]}),
                )),
                1 => {
                    assert!(
                        last.contains("Inspect the input") && !last.contains("work_queue"),
                        "{last}"
                    );
                    Some(("read_file", json!({"path":"input.rs"})))
                }
                2 => {
                    assert!(last.contains("source marker"));
                    Some(("edit_file", json!({"path":"input.rs","old_text":"source","new_text":"draft"})))
                }
                3 => {
                    assert!(last.contains("edits_applied"), "{last}");
                    Some(("edit_file", json!({"path":"input.rs","old_text":"draft","new_text":"source"})))
                }
                4 => {
                    assert!(last.contains("edits_applied"), "{last}");
                    Some(("write_file", json!({"path":"draft.rs","content":"temporary"})))
                }
                5 => {
                    assert!(last.contains("created"), "{last}");
                    Some(("file_ops", json!({"action":"delete","path":"draft.rs"})))
                }
                6 => {
                    assert!(last.contains(if self.restore { "deleted" } else { "source marker" }), "{last}");
                    return Ok(LLMResponse {
                        content: Some("Coordinated layout changes are needed.".into()),
                        finish_reason: "stop".into(),
                        ..Default::default()
                    });
                }
                7 => {
                    let draft = &messages[messages.len() - 2];
                    assert_eq!(draft.role, "assistant");
                    assert_eq!(
                        chat_message_text(draft),
                        "Coordinated layout changes are needed."
                    );
                    assert_eq!(messages.last().unwrap().role, "user");
                    assert!(last.contains("accept zero") && last.contains("change"));
                    assert!(!last.contains("or identify a concrete blocker"));
                    Some(("write_file", json!({"path":"parser.rs","content":"value"})))
                }
                8 => None,
                9 => {
                    assert!(chat_message_text(task).contains("show zero"));
                    assert!(self.primary.load(Ordering::SeqCst) >= 4);
                    Some((
                        "write_file",
                        json!({"path":"render.rs","content":"visible"}),
                    ))
                }
                _ => None,
            }
        } else {
            match self.primary.fetch_add(1, Ordering::SeqCst) {
                0 => {
                    let names = crate::forked::tool_names_from_schemas(tools);
                    assert!(!names.iter().any(|name| name == "dispatch_team"));
                    *self.tools.lock().unwrap() = tools.to_vec();
                    assert!(system.contains("prefer delegating"));
                    let mut first = plan("pending", "pending");
                    first["coding_contract"] = json!({
                        "requirements":"Parse and show zero", "acceptance":"Zero round trips",
                        "invariants":"empty is not zero", "edge_cases":"empty input",
                        "compatibility":"existing numeric inputs still round trip"
                    });
                    Some(("update_plan", first))
                }
                1 => {
                    assert!(
                        last.contains("submitted") && last.contains("parser.rs") && !last.contains("draft.rs"),
                        "{last}"
                    );
                    Some(("grep", json!({"path":"parser.rs","pattern":"value"})))
                }
                2 => {
                    assert!(last.contains("read_before_acceptance") && last.contains("parser.rs"), "{last}");
                    let schema = tools.iter().find(|tool| tool["function"]["name"] == "update_plan").unwrap();
                    let description = schema["function"]["description"].as_str().unwrap();
                    assert!(description.contains("read_before_acceptance") && description.contains("grep"));
                    assert!(description.contains("depends_on") && description.contains("completed rows"));
                    Some(("update_plan", plan("completed", "pending")))
                }
                3 => {
                    assert!(last.contains("read_file") && last.contains("parser.rs"), "{last}");
                    assert!(!last.contains("in_progress") && !last.contains("Correct the step fields"));
                    Some(("read_file", json!({"path":"parser.rs"})))
                }
                4 => {
                    assert!(!last.contains("read_before_acceptance"), "{last}");
                    Some(("edit_file", json!({"path":"parser.rs","old_text":"value","new_text":"zero value"})))
                }
                5 => {
                    assert!(last.contains("read_before_acceptance") && last.contains("parser.rs"), "{last}");
                    Some(("read_file", json!({"path":"parser.rs"})))
                }
                6 => {
                    assert!(last.contains("zero value") && !last.contains("read_before_acceptance"), "{last}");
                    Some(("update_plan", plan("completed", "pending")))
                }
                7 => {
                    assert!(last.contains("counterexample"), "{last}");
                    let mut accepted = plan("completed", "pending");
                    accepted["plan"][0]["review"] = json!({
                        "evidence":"parser accepts zero", "counterexample":"dropping zero loses the value",
                        "compatibility":"empty input remains distinct"
                    });
                    Some(("update_plan", accepted))
                }
                8 => {
                    assert!(last.contains("render.rs"), "{last}");
                    Some(("read_file", json!({"path":"render.rs"})))
                }
                9 => {
                    let mut accepted = plan("completed", "completed");
                    accepted["plan"][1]["review"] = json!({
                        "evidence":"zero remains visible", "counterexample":"blank output fails the display case",
                        "compatibility":"existing values are unchanged"
                    });
                    Some(("update_plan", accepted))
                }
                _ => None,
            }
        };
        Ok(LLMResponse {
            content: call.is_none().then(|| "finished".into()),
            finish_reason: if call.is_some() { "tool_calls" } else { "stop" }.into(),
            tool_calls: call
                .into_iter()
                .map(|(name, args)| {
                    tool_call_with_id(&uuid::Uuid::new_v4().to_string(), name, args)
                })
                .collect(),
            ..Default::default()
        })
    }
}

#[tokio::test]
async fn team_plan_runs_without_dispatch_and_requires_review_before_dependencies() {
    check_team_delivery(false).await;
}

#[tokio::test]
async fn delivery_worker_inherits_external_tests_and_recovers_restored_work() {
    check_team_delivery(true).await;
}

#[test]
fn review_reads_follow_resubmissions_without_replacing_deliveries_or_history() {
    let queue = plan_queue::SharedPlan::default();
    let mut plan = json!([{"id":"parser","step":"Parse values","acceptance":"accept zero"}]);
    let submit = |state: &mut plan_queue::PlanQueue, path: &str| {
        state.claim().unwrap();
        state.submit(
            "parser",
            plan_queue::Delivery {
                files: [path.to_owned()].into(),
                ..Default::default()
            },
        );
        state.report(&mut Default::default());
    };
    let mut state = queue.lock().unwrap();
    state.revise(&plan, true).unwrap();
    submit(&mut state, "api.rs");
    let root = std::path::Path::new("/project");
    let read = json!({"path":"api.rs","content":"value"});
    state.observe(root, "read_file", &read);
    assert!(state.pending_review_reads().is_none());
    plan[0]["decision"] = json!("rework");
    state.revise(&plan, true).unwrap();
    submit(&mut state, "parser.rs");
    let pending = |state: &plan_queue::PlanQueue| {
        state.pending_review_reads().unwrap()["tasks"][0]["read_before_acceptance"].clone()
    };
    assert_eq!(pending(&state), json!(["api.rs", "parser.rs"]));
    state.observe(root, "read_file", &read);
    assert_eq!(pending(&state), json!(["parser.rs"]));
    state.record_change("api.rs", false, false, false);
    assert_eq!(pending(&state), json!(["api.rs", "parser.rs"]));
    drop(state);

    for (body, expected) in [
        ("{\"matches\":[]}", true),
        ("File preview only", true),
        ("{\"work_queue\":{\"tasks\":[{\"summary\":\"new delivery\"}]}}", false),
    ] {
        let mut message = ChatMessage::tool_result("read", body);
        message.name = Some("read_file".into());
        let context = ChatMessage::user("<runtime-context>Workspace</runtime-context>");
        let history = [message, context];
        let mut request = std::borrow::Cow::Borrowed(history.as_slice());
        work_dispatch::project_review_reads(&mut request, &queue);
        assert_eq!(history[0].content, body);
        assert_eq!(request[1].content, history[1].content);
        if expected {
            assert!(chat_message_text(&request[0]).contains("read_before_acceptance"), "{body}");
        } else {
            assert_eq!(request[0].content, body);
        }
    }
}

async fn check_team_delivery(restore: bool) {
    let probe = Arc::new(QueueProbe { restore, ..Default::default() });
    let mut runtime = test_runtime_with_provider(probe.clone());
    runtime.config.tools.exec.approval_policy = Some("workspace-auto".into());
    runtime.tool_registry = ToolRegistry::with_defaults().into();
    runtime.set_background_tasks_enabled(false);
    runtime.set_forced_interaction_mode(Some(InteractionMode::Coding));
    runtime.set_one_shot_cli_auto_coding(true);
    runtime.init_runtime_handle();
    std::fs::create_dir_all(runtime.paths.workspace()).unwrap();
    std::fs::write(runtime.paths.workspace().join("input.rs"), "source marker").unwrap();
    let mut msg = test_main_session_inbound("cli", &format!("queue-test-{restore}"));
    msg.content = "Implement parsing and rendering for zero".into();
    if restore {
        msg.content.push_str(". The runner will run tests separately.");
    } else {
        msg.metadata = json!({"task_contract":{"verification":"deferred"}});
    }
    let reply = tokio::time::timeout(
        std::time::Duration::from_secs(60),
        runtime.process_message(msg),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(reply, "finished");
    assert_eq!(probe.children.load(Ordering::SeqCst), if restore { 11 } else { 7 });
    assert_eq!(std::fs::read_to_string(runtime.paths.workspace().join("input.rs")).unwrap(), "source marker");
    assert_eq!(
        std::fs::read_to_string(runtime.paths.workspace().join("render.rs")).unwrap(),
        "visible"
    );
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

#[tokio::test]
async fn lead_cannot_accept_tests_from_a_preview_or_an_unseen_runner() {
    let mut runtime = test_runtime_with_default_tools();
    runtime.set_one_shot_cli_auto_coding(true);
    runtime.turn.coding.enabled = true;
    let queue = plan_queue::SharedPlan::default();
    runtime.turn.plan_queue = Some(queue.clone());
    runtime.turn.workspace = Some(workspace_coordinator::WorkspaceCoordinator::new(
        queue.clone(),
    ));
    let root = runtime.paths.workspace();
    std::fs::create_dir_all(root.join("test")).unwrap();
    let file = "test/parser-spec.ts";
    let body = format!("first line\n{}\nassertion();", "text\n".repeat(15000));
    std::fs::write(root.join(file), body).unwrap();
    std::fs::write(root.join("runner.json"), "{\"framework\":\"local\"}").unwrap();
    let mut plan = json!([{"id":"impl","step":"Change parser","acceptance":"reject invalid"}]);
    {
        let mut state = queue.lock().unwrap();
        state.revise(&plan, true).unwrap();
        state.claim().unwrap();
        state.submit(
            "impl",
            plan_queue::Delivery {
                files: [file.to_owned()].into(),
                ..Default::default()
            },
        );
        state.report(&mut Default::default());
    }
    let msg = test_main_session_inbound("cli", "test-review");
    let read = tool_call("read_file", json!({"path":file}));
    let result = runtime
        .run_tool_pipeline(&read, &msg, None, None, None)
        .await;
    assert_eq!(result.outcome, ToolOutcome::Succeeded);
    assert!(result.text.chars().count() > runtime.response_cache.max_result_size_chars());
    plan[0]["status"] = json!("completed");
    plan[0]["review"] = json!({"evidence":"parser", "compatibility":"unchanged", "counterexample":"wrong exception"});
    let reject = |plan: &Value| queue.lock().unwrap().revise(plan, false).unwrap_err();
    assert!(reject(&plan).contains("read_file"));
    let targeted = tool_call("read_file", json!({"path":file,"offset":15001,"limit":3}));
    let result = runtime
        .run_tool_pipeline(&targeted, &msg, None, None, None)
        .await;
    assert!(result.text.contains("assertion()"), "{}", result.text);
    assert!(reject(&plan).contains("test_basis"));
    plan[0]["review"]["test_basis"] =
        json!({"source":"runner.json", "check":"Runner supports the assertion"});
    assert!(reject(&plan).contains("runner.json"));
    let search = tool_call("grep", json!({"path":"runner.json","pattern":"framework"}));
    let result = runtime
        .run_tool_pipeline(&search, &msg, None, None, None)
        .await;
    assert!(result.text.contains("framework"), "{}", result.text);
    let mut state = queue.lock().unwrap();
    state.revise(&plan, false).unwrap();
    state.record_change("runner.json", true, false, false);
    assert!(state
        .revise(&plan, false)
        .unwrap_err()
        .contains("runner.json"));
    state.record_change("new-test.ts", false, false, true);
    state.observe(
        &root,
        "read_file",
        &json!({"path":"new-test.ts","content":"assertion();"}),
    );
    plan[0]["review"]["test_basis"]["source"] = json!("new-test.ts");
    assert!(state
        .revise(&plan, false)
        .unwrap_err()
        .contains("new-test.ts"));
    state.observe(
        &root,
        "read_file",
        &json!({"path":"runner.json","content":"framework"}),
    );
    plan[0]["review"]["test_basis"]["source"] = json!("runner.json");
    state.revise(&plan, true).unwrap();
}
