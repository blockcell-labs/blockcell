use super::*;

#[test]
fn cron_correction_only_for_preflight_add_validation() {
    use super::super::process_message_inner::cron_validation_hint;
    use serde_json::json;
    let error = "Error: Validation error: Specify exactly one of at_ms, delay_seconds, every_seconds or cron_expr";
    let add = json!({"action":"add"});
    let hint =
        |outcome, result, attempted| cron_validation_hint("cron", &add, outcome, result, attempted);
    assert!(hint(ToolOutcome::Rejected, error, false)
        .unwrap()
        .contains("修正"));
    assert!(hint(ToolOutcome::Rejected, error, true)
        .unwrap()
        .contains("停止"));
    assert!(hint(ToolOutcome::Rejected, "Error: Permission denied", false).is_none());
    for outcome in [
        ToolOutcome::Failed,
        ToolOutcome::Unknown,
        ToolOutcome::Succeeded,
    ] {
        assert!(hint(outcome, error, false).is_none());
    }
    assert!(cron_validation_hint(
        "cron",
        &json!({"action":"remove"}),
        ToolOutcome::Rejected,
        error,
        false
    )
    .is_none());
    assert!(cron_validation_hint("other", &add, ToolOutcome::Rejected, error, false).is_none());
}

fn cron_message(kind: &str, account: Option<&str>) -> InboundMessage {
    InboundMessage {
        channel: "cron".into(),
        account_id: account.map(str::to_string),
        sender_id: "cron".into(),
        chat_id: format!("{kind}-{}", account.unwrap_or("legacy")),
        content: "scheduled answer".into(),
        media: vec![],
        metadata: serde_json::json!({
            "deliver": true,
            "deliver_channel": "telegram",
            "deliver_to": "same-chat",
            "deliver_account_id": account,
            "reminder": kind == "reminder",
            "cron_agent": kind == "agent",
        }),
        timestamp_ms: chrono::Utc::now().timestamp_millis(),
    }
}

#[test]
fn r2_cron_history_uses_delivery_account_and_legacy_key() {
    let mut keys = Vec::new();
    for account in [Some("bot-a"), Some("bot-b"), None] {
        let msg = cron_message("agent", account);
        let mut recipient = msg.clone();
        recipient.channel = "telegram".into();
        recipient.chat_id = "same-chat".into();
        let key = persist_session_key_for(&msg);
        assert_eq!(key, recipient.session_key());
        keys.push(key);
    }
    assert_ne!(keys[0], keys[1]);
    assert_eq!(keys[2], "telegram:same-chat");
}

#[tokio::test]
async fn cron_output_belongs_only_to_local_agent_runs() {
    use blockcell_core::message_receipt::{
        observe_message_receipt, register_message_receipt, MESSAGE_RECEIPT_ID,
    };
    for (kind, local) in [("agent", true), ("reminder", true), ("agent", false)] {
        let mut runtime = test_runtime();
        let mut message = cron_message(kind, None);
        if local {
            message.metadata["deliver"] = false.into();
            message.metadata["deliver_channel"] = serde_json::Value::Null;
        }
        let (id, receipt) = register_message_receipt();
        let observation = observe_message_receipt(&id).unwrap();
        message.metadata[MESSAGE_RECEIPT_ID] = id.into();
        run_message_task(&mut runtime, message, "output-test".into()).await;
        let _ = receipt.await.unwrap();
        assert_eq!(
            observation.take_output().is_some(),
            local && kind == "agent"
        );
    }
}

#[tokio::test]
async fn cron_inbox_retains_local_and_ws_reminders_without_a_subscriber() {
    let mut runtime = test_runtime();
    for channel in [None, Some("ws")] {
        let mut msg = cron_message("reminder", None);
        msg.metadata["job_id"] = "local-job".into();
        msg.metadata["job_name"] = "Standup".into();
        msg.metadata["deliver"] = channel.is_some().into();
        msg.metadata["deliver_channel"] = serde_json::json!(channel);
        runtime.process_message(msg).await.unwrap();
        assert!(runtime.turn.delivery_error.take().is_none());
    }
    let inbox = blockcell_core::cron::inbox::read(&runtime.paths).unwrap();
    assert_eq!(inbox.items.len(), 2);
    assert!(inbox
        .items
        .iter()
        .all(|item| item.unread && item.message == "scheduled answer"));
    let external = cron_message("reminder", Some("bot-b"));
    runtime.process_message(external).await.unwrap();
    for source in ["ghost", "cron", "cli", "telegram"] {
        let mut internal = cron_message("reminder", None);
        internal.metadata["deliver"] = false.into();
        internal.metadata["deliver_channel"] = source.into();
        runtime.process_message(internal).await.unwrap();
    }
    assert_eq!(
        blockcell_core::cron::inbox::read(&runtime.paths)
            .unwrap()
            .items
            .len(),
        2
    );
}

#[tokio::test]
async fn cron_inbox_acknowledges_only_seen_ids_for_the_current_agent() {
    use blockcell_core::cron::inbox;
    let runtime = test_runtime();
    let paths = &runtime.paths;
    let other = paths.for_agent("ops");
    inbox::deliver(paths, "job".into(), "first".into(), "one".into()).unwrap();
    let snapshot = inbox::read(paths).unwrap();
    let seen = [snapshot.items[0].id.clone()];
    inbox::deliver(paths, "job".into(), "second".into(), "two".into()).unwrap();
    assert!(inbox::mark_read(&other, &seen).unwrap().items.is_empty());
    let updated = inbox::mark_read(paths, &seen).unwrap();
    assert_ne!(updated.revision, snapshot.revision);
    assert!(updated.items[0].unread);
    assert!(!updated.items[1].unread);
    assert_eq!(
        inbox::mark_read(paths, &seen).unwrap().revision,
        updated.revision
    );
}

#[tokio::test]
async fn cron_inbox_corruption_fails_delivery_without_overwriting_data() {
    use blockcell_core::message_receipt::{
        register_message_receipt, DELIVERY_FAILED, MESSAGE_RECEIPT_ID,
    };
    let mut runtime = test_runtime();
    let dir = runtime.paths.cron_dir();
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("inbox.json");
    std::fs::write(&file, "broken").unwrap();
    let mut msg = cron_message("reminder", None);
    msg.metadata["deliver"] = false.into();
    msg.metadata["deliver_channel"] = serde_json::Value::Null;
    let (id, result) = register_message_receipt();
    msg.metadata[MESSAGE_RECEIPT_ID] = id.into();
    run_message_task(&mut runtime, msg, "cron-inbox-error".into()).await;
    assert!(result
        .await
        .unwrap()
        .unwrap_err()
        .starts_with(DELIVERY_FAILED));
    assert_eq!(std::fs::read_to_string(file).unwrap(), "broken");
}

#[tokio::test]
async fn cron_ack_reports_channel_failure_without_failing_the_turn() {
    use blockcell_core::message_receipt::{
        register_message_receipt, DELIVERY_FAILED, MESSAGE_RECEIPT_ID,
    };
    let mut runtime = test_runtime();
    let (tx, mut rx) = mpsc::channel(4);
    runtime.set_outbound(tx);
    let mut msg = cron_message("reminder", Some("bot-b"));
    let (id, result) = register_message_receipt();
    msg.metadata[MESSAGE_RECEIPT_ID] = id.into();
    let delivery = async {
        assert_eq!(rx.recv().await.unwrap().channel, "cron");
        let message = rx.recv().await.unwrap();
        assert_eq!(message.account_id.as_deref(), Some("bot-b"));
        message.acknowledge_delivery(Err("channel unavailable".into()));
    };
    tokio::join!(
        run_message_task(&mut runtime, msg, "cron-ack".into()),
        delivery
    );
    assert!(result
        .await
        .unwrap()
        .unwrap_err()
        .starts_with(DELIVERY_FAILED));
    assert_eq!(
        runtime
            .task_manager
            .get_task("cron-ack")
            .await
            .unwrap()
            .status,
        TaskStatus::Completed
    );
}

#[tokio::test]
async fn r2_cron_reminder_and_agent_deliver_to_source_account() {
    let mut runtime = test_runtime();
    let (tx, mut rx) = mpsc::channel(16);
    runtime.set_outbound(tx);
    for kind in ["reminder", "agent"] {
        for account in [Some("bot-a"), Some("bot-b"), None] {
            let msg = cron_message(kind, account);
            let key = persist_session_key_for(&msg);
            runtime.process_message(msg).await.unwrap();
            let mut delivered = Vec::new();
            while let Ok(message) = rx.try_recv() {
                if message.channel == "telegram" {
                    delivered.push(message);
                }
            }
            assert_eq!(delivered.len(), 1, "{kind}/{account:?}");
            assert_eq!(delivered[0].chat_id, "same-chat");
            assert_eq!(delivered[0].account_id.as_deref(), account, "{kind}");
            if kind == "agent" {
                assert!(!runtime.session_store.load(&key).unwrap().is_empty());
            }
        }
    }
}
