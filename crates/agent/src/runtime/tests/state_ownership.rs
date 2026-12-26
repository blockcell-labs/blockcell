use super::*;
use blockcell_core::path_policy::PathOp;

#[tokio::test]
async fn history_ownership_serializes_cron_and_chat_without_blocking_other_targets() {
    let runtime = test_runtime();
    let fork = message_fork(&runtime);
    let first = runtime.session_state.claim_history("telegram:a").await;
    let waiting = fork.session_state.claim_history("telegram:a");
    tokio::pin!(waiting);
    assert!(futures::poll!(&mut waiting).is_pending());
    let _other = fork.session_state.claim_history("telegram:b").await;
    drop(first);
    let _next = waiting.await;
}

fn message_fork(parent: &AgentRuntime) -> AgentRuntime {
    let (steering, sender) = SteeringChannel::new(4);
    parent.fork_for_message_task(steering, sender, parent.abort_token.child())
}

#[tokio::test]
async fn reminder_turn_does_not_inherit_previous_verification_or_step_state() {
    let mut runtime = test_runtime();
    runtime.turn.verification_command = Some("old-command".into());
    runtime.turn.verification_reason = Some("old-reason".into());
    runtime.turn.current_step = Some(3);
    runtime.turn.step_counter = 3;
    runtime.turn.tool_search_calls = 2;
    let mut reminder = test_main_session_inbound("cron", "reminder");
    reminder.metadata = serde_json::json!({"reminder": true});
    runtime.process_message(reminder).await.unwrap();
    assert_eq!(runtime.last_verification_command(), None);
    assert_eq!(runtime.last_verification_reason(), None);
    assert_eq!(runtime.turn.current_step, None);
    assert_eq!(runtime.turn.step_counter, 0);
    assert_eq!(runtime.turn.tool_search_calls, 0);
}

#[tokio::test]
async fn cancelled_loop_retires_steering_and_running_record() {
    let started = Arc::new(tokio::sync::Notify::new());
    let provider = Arc::new(HangingStreamProvider {
        started: started.clone(),
        senders: Mutex::new(Vec::new()),
    });
    let mut runtime = test_runtime_with_provider(provider);
    let registry = SteeringRegistry::default();
    runtime.set_active_steering_registry(registry.clone());
    let manager = runtime.task_manager.clone();
    let msg = test_main_session_inbound("ws", "cancelled-loop");
    let key = ActiveConversationKey::from_message("default", &msg);
    let origin = TaskOrigin::new(msg.session_key(), Some("default"));
    let (sender, receiver) = mpsc::channel(1);
    let entry = tokio::spawn(async move { runtime.run_loop(receiver, None).await });
    sender.send(msg).await.unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(5), started.notified())
        .await
        .unwrap();
    assert!(registry.lock().await.contains_key(&key));
    let task = manager.list_tasks_for_origin(&origin, None).await.remove(0);
    entry.abort();
    assert!(entry.await.unwrap_err().is_cancelled());
    tokio::time::timeout(std::time::Duration::from_secs(2), async {
        while registry.lock().await.contains_key(&key)
            || manager
                .get_task(&task.id)
                .await
                .is_some_and(|task| task.status == TaskStatus::Running)
        {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("cancelled loop leaked a steering route or running record");
}

#[test]
fn session_state_is_shared_by_message_forks_but_not_independent_agents() {
    let mut parent = test_runtime();
    parent.set_agent_id(Some("first".into()));
    parent.turn.id = Some("parent-turn".into());
    parent.turn.current_step = Some(7);
    parent.turn.step_counter = 8;
    parent.turn.tool_search_calls = 3;
    parent.turn.verification_command = Some("parent-command".into());
    let first = message_fork(&parent);
    let second = message_fork(&parent);
    let mut other = test_runtime();
    other.set_agent_id(Some("second".into()));

    assert!(Arc::ptr_eq(&parent.session_state, &first.session_state));
    assert!(Arc::ptr_eq(&first.session_state, &second.session_state));
    assert!(!Arc::ptr_eq(&parent.session_state, &other.session_state));
    for runtime in [&first, &second] {
        assert_eq!(runtime.agent_id.as_deref(), Some("first"));
        assert!(runtime.turn.id.is_none());
        assert!(runtime.turn.current_step.is_none());
        assert_eq!(runtime.turn.step_counter, 0);
        assert_eq!(runtime.turn.tool_search_calls, 0);
        assert!(runtime.turn.verification_command.is_none());
        assert!(runtime.runtime_handle.is_some());
        assert!(runtime.background_task_handles.is_empty());
    }
    first.cancel();
    assert!(!parent.is_cancelled());
    assert!(!second.is_cancelled());
    assert!(!other.is_cancelled());
    parent.cancel();
    assert!(second.is_cancelled());
    assert!(!other.is_cancelled());
}

struct BackgroundProbe(
    mpsc::UnboundedSender<(tokio::task::AbortHandle, tokio::sync::oneshot::Sender<()>)>,
);

#[async_trait::async_trait]
impl crate::AgentLoop for BackgroundProbe {
    fn name(&self) -> &'static str {
        "background-probe"
    }

    async fn run(&self, mut turn: crate::TurnContext<'_>) -> Result<String> {
        let (release, wait) = tokio::sync::oneshot::channel();
        let task = tokio::spawn(async move {
            let _ = wait.await;
        });
        self.0.send((task.abort_handle(), release)).unwrap();
        turn.track_background(task);
        Ok("done".into())
    }
}

#[tokio::test]
async fn completed_message_background_work_is_owned_until_loop_cancellation() {
    let mut runtime = test_runtime();
    let (observed, mut handles) = mpsc::unbounded_channel();
    runtime.set_agent_loop(Arc::new(BackgroundProbe(observed)));
    let registry = SteeringRegistry::default();
    runtime.set_active_steering_registry(registry.clone());
    let (sender, receiver) = mpsc::channel(1);
    let entry = tokio::spawn(async move { runtime.run_loop(receiver, None).await });
    sender
        .send(test_main_session_inbound("ws", "background"))
        .await
        .unwrap();
    let budget = std::time::Duration::from_secs(3);
    let (task, _release) = tokio::time::timeout(budget, handles.recv())
        .await
        .unwrap()
        .unwrap();
    tokio::time::timeout(budget, async {
        while !registry.lock().await.is_empty() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert!(!task.is_finished());
    entry.abort();
    assert!(entry.await.unwrap_err().is_cancelled());
    let stopped = tokio::time::timeout(budget, async {
        while !task.is_finished() {
            tokio::task::yield_now().await;
        }
    })
    .await;
    task.abort();
    stopped.expect("message fork detached its background task");
}

#[tokio::test]
async fn runtime_token_stops_dispatch_and_drains_completed_message_work() {
    let mut runtime = test_runtime();
    let token = runtime.abort_token().clone();
    let (observed, mut handles) = mpsc::unbounded_channel();
    runtime.set_agent_loop(Arc::new(BackgroundProbe(observed)));
    let (sender, receiver) = mpsc::channel(1);
    sender
        .send(test_main_session_inbound("ws", "graceful"))
        .await
        .unwrap();
    let entry = runtime.run_loop(receiver, None);
    tokio::pin!(entry);
    let budget = std::time::Duration::from_secs(3);
    let (task, release) = tokio::select! {
        _ = &mut entry => panic!("loop exited before cancellation"),
        observed = tokio::time::timeout(budget, handles.recv()) => observed.unwrap().unwrap(),
    };
    token.cancel();
    assert!(futures::poll!(&mut entry).is_pending());
    release.send(()).unwrap();
    tokio::time::timeout(budget, entry).await.unwrap();
    assert!(task.is_finished());
    assert!(sender.is_closed());
}

#[tokio::test]
async fn old_loop_shutdown_preserves_replacement_steering_route() {
    let started = Arc::new(tokio::sync::Notify::new());
    let mut runtime = test_runtime_with_provider(Arc::new(HangingStreamProvider {
        started: started.clone(),
        senders: Mutex::new(Vec::new()),
    }));
    let registry = SteeringRegistry::default();
    runtime.set_active_steering_registry(registry.clone());
    let msg = test_main_session_inbound("ws", "handoff");
    let key = ActiveConversationKey::from_message("default", &msg);
    let (sender, receiver) = mpsc::channel(1);
    let entry = tokio::spawn(async move { runtime.run_loop(receiver, None).await });
    sender.send(msg).await.unwrap();
    let budget = std::time::Duration::from_secs(5);
    tokio::time::timeout(budget, started.notified())
        .await
        .unwrap();
    let (mut channel, replacement) = SteeringChannel::new(1);
    assert!(registry
        .lock()
        .await
        .insert(key.clone(), replacement)
        .is_some());
    drop(sender);
    tokio::time::timeout(budget, entry).await.unwrap().unwrap();
    registry
        .lock()
        .await
        .get(&key)
        .expect("old loop removed new route")
        .try_send(SteeringMessage {
            channel: "ws".into(),
            chat_id: "handoff".into(),
            content: "still active".into(),
        })
        .unwrap();
    assert_eq!(channel.try_recv().unwrap().content, "still active");
}

#[test]
fn grants_observations_and_script_approvals_keep_session_keys() {
    let parent = test_runtime();
    let mut first = message_fork(&parent);
    let second = message_fork(&parent);
    let other = test_runtime();
    let session = "cli:ownership-a";
    let other_session = "cli:ownership-b";
    let directory = parent.paths.workspace();
    std::fs::create_dir_all(&directory).unwrap();
    let directory = directory.canonicalize().unwrap();
    first.authorize_directory(&directory, PathOp::Read, session);
    assert!(second.is_path_authorized(&directory, PathOp::Read, session));
    assert!(!second.is_path_authorized(&directory, PathOp::Write, session));
    assert!(!second.is_path_authorized(&directory, PathOp::Read, other_session));
    assert!(!other.is_path_authorized(&directory, PathOp::Read, session));

    let path = directory.join("observed.txt");
    std::fs::write(&path, "version one").unwrap();
    first.record_file_observations(session, &[path.to_string_lossy().into_owned()]);
    let observations = second.session_state.file_observations.lock().unwrap();
    assert!(observations
        .entries
        .contains_key(&(session.into(), path.clone())));
    assert!(!observations
        .entries
        .contains_key(&(other_session.into(), path.clone())));
    assert!(other
        .session_state
        .file_observations
        .lock()
        .unwrap()
        .entries
        .is_empty());
    drop(observations);

    let approval = (
        session.to_string(),
        "skill".into(),
        path.clone(),
        "digest".into(),
    );
    first
        .session_state
        .skill_script_approvals
        .lock()
        .unwrap()
        .insert(approval.clone());
    assert!(second
        .session_state
        .skill_script_approvals
        .lock()
        .unwrap()
        .contains(&approval));
    assert!(!second
        .session_state
        .skill_script_approvals
        .lock()
        .unwrap()
        .contains(&(other_session.into(), "skill".into(), path, "digest".into())));
    assert!(other
        .session_state
        .skill_script_approvals
        .lock()
        .unwrap()
        .is_empty());
}

#[tokio::test]
async fn textual_confirmation_is_consumed_once_across_message_forks() {
    let parent = test_runtime();
    let mut first = message_fork(&parent);
    let mut second = message_fork(&parent);
    let mut other = test_runtime();
    let args = serde_json::json!({"command": "owned-command"});
    let mut msg = test_main_session_inbound("cli", "confirmation-ownership");
    msg.content = format!("确认执行 exec {args}");
    assert!(
        first
            .approve_dangerous_operation("exec", &args, Vec::new(), &msg)
            .await
    );
    assert!(
        !second
            .approve_dangerous_operation("exec", &args, Vec::new(), &msg)
            .await
    );
    assert!(
        other
            .approve_dangerous_operation("exec", &args, Vec::new(), &msg)
            .await
    );
}

#[test]
fn parent_budget_is_inherited_without_sharing_child_session_state() {
    let parent = test_runtime();
    let budget = parent.budget_tracker_for_session("cli:parent-budget");
    let mut child = test_runtime();
    child.set_parent_budget(Some(budget.clone()));
    let fork = message_fork(&child);
    assert!(!Arc::ptr_eq(&parent.session_state, &child.session_state));
    assert!(Arc::ptr_eq(&child.session_state, &fork.session_state));
    assert!(Arc::ptr_eq(fork.parent_budget.as_ref().unwrap(), &budget));

    let tracker = child.budget_tracker_for_session("subagent:owned");
    assert!(Arc::ptr_eq(
        &tracker,
        &fork.budget_tracker_for_session("subagent:owned")
    ));
    tracker.record_usage(12, 3, 9);
    fork.budget_tracker_for_session("subagent:owned")
        .record_usage(4, 1, 2);
    assert_eq!(budget.snapshot().total_tokens_used, 20);
    assert_eq!(budget.snapshot().cost_used_micro_usd, 11);
    assert_eq!(
        fork.budget_tracker_for_session("subagent:other")
            .snapshot()
            .total_tokens_used,
        0
    );
    assert_eq!(
        parent
            .budget_tracker_for_session("cli:unrelated")
            .snapshot()
            .total_tokens_used,
        0
    );
    let rebuilt = test_runtime();
    assert_eq!(
        rebuilt
            .budget_tracker_for_session("cli:parent-budget")
            .snapshot()
            .total_tokens_used,
        0
    );
}

#[test]
fn lightweight_handle_retains_the_same_session_accounting_period() {
    let runtime = test_runtime();
    let tracker = runtime.budget_tracker_for_session("cli:handle-owner");
    let weak_state = Arc::downgrade(&runtime.session_state);
    let weak_budget = Arc::downgrade(&runtime.session_state.budget_trackers);
    let weak_grants = Arc::downgrade(&runtime.session_state.authorized_dirs);
    let handle = LightweightRuntimeHandle::from_runtime(&runtime);
    drop(runtime);
    assert!(weak_state.upgrade().is_none());
    assert!(weak_grants.upgrade().is_none());
    assert!(weak_budget.upgrade().is_some());
    tracker.record_context_window(40, 100, 80);
    let snapshot =
        blockcell_runtime_api::RuntimeHandle::context_window_snapshot(&handle, "cli:handle-owner");
    assert_eq!(snapshot.tokens_used, 40);
    drop(handle);
    assert!(weak_budget.upgrade().is_none());
}

#[test]
fn fork_cancellation_without_task_local_scope_uses_captured_runtime() {
    let runtime = test_runtime();
    let provider = InProcessSubagentProvider::from_runtime(&runtime);
    let first = provider.fork_abort_token();
    let second = provider.fork_abort_token();
    first.cancel();
    assert!(!runtime.is_cancelled());
    assert!(!second.is_cancelled());
    runtime.cancel();
    assert!(second.is_cancelled());
}

#[tokio::test]
async fn fork_cancellation_prefers_current_task_local_scope() {
    let runtime = test_runtime();
    let provider = InProcessSubagentProvider::from_runtime(&runtime);
    let task_token = AbortToken::new();
    let child = blockcell_core::scope_abort_token(task_token.clone(), async {
        provider.fork_abort_token()
    })
    .await;
    task_token.cancel();
    assert!(child.is_cancelled());
    assert!(!runtime.is_cancelled());
}
