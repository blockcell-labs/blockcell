use super::*;
use tokio::sync::oneshot;
use tokio::time::{timeout, Duration};

struct Turn {
    msg: InboundMessage,
    release: oneshot::Sender<()>,
}

struct ControlledLoop(mpsc::UnboundedSender<Turn>);

#[async_trait::async_trait]
impl crate::AgentLoop for ControlledLoop {
    fn name(&self) -> &'static str {
        "mailbox-fixture"
    }

    async fn run(&self, mut turn: crate::TurnContext<'_>) -> Result<String> {
        let (release, wait) = oneshot::channel();
        let drain = turn.message().content == "drain";
        self.0
            .send(Turn {
                msg: turn.message().clone(),
                release,
            })
            .unwrap();
        wait.await.unwrap();
        if drain {
            let mut messages = Vec::new();
            let mut history = Vec::new();
            assert_eq!(turn.drain_steering(&mut messages, &mut history), 1);
            assert_eq!(turn.drain_steering(&mut messages, &mut history), 0);
            assert_eq!(messages[0].content.as_str(), Some("same sender"));
            assert_eq!(history[0].content.as_str(), Some("same sender"));
        }
        Ok("finished".into())
    }
}

fn runtime(root: &std::path::Path) -> (AgentRuntime, mpsc::UnboundedReceiver<Turn>) {
    let paths = Paths::with_base(root.to_owned());
    paths.ensure_dirs().unwrap();
    let mut runtime = AgentRuntime::new(
        Config::default(),
        paths,
        ProviderPool::from_entries(Vec::new()),
        blockcell_tools::ToolRegistry::new(),
    )
    .unwrap();
    let (observed, turns) = mpsc::unbounded_channel();
    runtime.set_agent_loop(Arc::new(ControlledLoop(observed)));
    runtime.set_background_tasks_enabled(false);
    (runtime, turns)
}

async fn barrier(sender: &mpsc::Sender<InboundMessage>, turns: &mut mpsc::UnboundedReceiver<Turn>) {
    let mut other = InboundMessage::cli("barrier");
    other.chat_id = "independent".into();
    sender.send(other).await.unwrap();
    let turn = turns.recv().await.unwrap();
    assert_eq!(turn.msg.content, "barrier");
    turn.release.send(()).unwrap();
}

#[tokio::test]
async fn final_turn_hands_off_unconsumed_messages_without_crossing_senders() {
    let temp = tempfile::tempdir().unwrap();
    let (mut runtime, mut turns) = runtime(temp.path());
    let manager = runtime.task_manager().clone();
    let (sender, receiver) = mpsc::channel(8);
    let entry = tokio::spawn(async move { runtime.run_loop(receiver, None).await });
    timeout(Duration::from_secs(5), async {
        sender.send(InboundMessage::cli("drain")).await.unwrap();
        let first = turns.recv().await.unwrap();
        let id = first.msg.metadata["runtime_task_id"]
            .as_str()
            .unwrap()
            .to_owned();
        sender
            .send(InboundMessage::cli("same sender"))
            .await
            .unwrap();
        let mut foreign = InboundMessage::cli("other sender");
        foreign.sender_id = "other".into();
        sender.send(foreign).await.unwrap();
        sender
            .send(InboundMessage::cli("after barrier"))
            .await
            .unwrap();
        barrier(&sender, &mut turns).await;
        first.release.send(()).unwrap();
        let next = turns.recv().await.unwrap();
        assert_eq!(
            manager.get_task(&id).await.unwrap().status,
            TaskStatus::Completed
        );
        assert_eq!(next.msg.sender_id, "other");
        assert_eq!(next.msg.content, "other sender");
        next.release.send(()).unwrap();
        let last = turns.recv().await.unwrap();
        assert_eq!(last.msg.content, "after barrier");
        assert_eq!(last.msg.sender_id, "user");
        last.release.send(()).unwrap();
        drop(sender);
        entry.await.unwrap();
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn late_text_after_the_last_pre_step_starts_exactly_one_fresh_turn() {
    let temp = tempfile::tempdir().unwrap();
    let (mut runtime, mut turns) = runtime(temp.path());
    let (sender, receiver) = mpsc::channel(8);
    let entry = tokio::spawn(async move { runtime.run_loop(receiver, None).await });
    timeout(Duration::from_secs(5), async {
        sender
            .send(InboundMessage::cli("finalizing"))
            .await
            .unwrap();
        let first = turns.recv().await.unwrap();
        let mut late = InboundMessage::cli("late text");
        late.timestamp_ms = 42;
        sender.send(late).await.unwrap();
        barrier(&sender, &mut turns).await;
        first.release.send(()).unwrap();
        let next = turns.recv().await.unwrap();
        assert_ne!(
            first.msg.metadata["runtime_task_id"],
            next.msg.metadata["runtime_task_id"]
        );
        assert_eq!(next.msg.content, "late text");
        assert_eq!(next.msg.timestamp_ms, 42);
        next.release.send(()).unwrap();
        barrier(&sender, &mut turns).await;
        drop(sender);
        entry.await.unwrap();
        assert!(turns.try_recv().is_err());
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn task_manager_cancellation_drops_the_running_turn_and_advances_its_queue() {
    let temp = tempfile::tempdir().unwrap();
    let (mut runtime, mut turns) = runtime(temp.path());
    let manager = runtime.task_manager().clone();
    let (sender, receiver) = mpsc::channel(8);
    let entry = tokio::spawn(async move { runtime.run_loop(receiver, None).await });
    timeout(Duration::from_secs(5), async {
        sender.send(InboundMessage::cli("first")).await.unwrap();
        let first = turns.recv().await.unwrap();
        let id = first.msg.metadata["runtime_task_id"].as_str().unwrap();
        let mut cancel = InboundMessage::cli("cancel");
        cancel.metadata = serde_json::json!({"cancel":true});
        cancel.sender_id = "different".into();
        sender.send(cancel).await.unwrap();
        sender.send(InboundMessage::cli("late text")).await.unwrap();
        barrier(&sender, &mut turns).await;
        assert!(!first.release.is_closed());
        manager.cancel_task(id).await.unwrap();
        let next = turns.recv().await.unwrap();
        assert_eq!(next.msg.content, "late text");
        assert!(first.release.is_closed());
        assert_eq!(
            manager.get_task(id).await.unwrap().status,
            TaskStatus::Cancelled
        );
        assert!(!manager.try_complete(id, "late").await);
        assert!(!manager.try_fail(id, "late").await);
        next.release.send(()).unwrap();
        drop(sender);
        entry.await.unwrap();
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn rejection_never_waits_for_a_saturated_outbound_channel() {
    let (sender, _receiver) = mpsc::channel(1);
    sender
        .try_send(OutboundMessage::new("telegram", "room", "busy"))
        .unwrap();
    let mut msg = InboundMessage::cli("overflow");
    msg.channel = "telegram".into();
    timeout(
        Duration::from_secs(1),
        super::super::message_task::deliver_message_task_failure(
            &msg,
            "rejected",
            None,
            "full",
            None,
            Some(&sender),
        ),
    )
    .await
    .unwrap();
}
