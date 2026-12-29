use super::*;

pub(crate) fn persist_ghost_learning_boundary_with_decision(
    config: &Config,
    paths: &Paths,
    boundary: GhostLearningBoundary,
    sources: Vec<GhostEpisodeSource>,
    decision: LearningDecision,
    ledger_factory: &services::GhostLedgerFactory,
) -> Result<Option<String>> {
    if !blockcell_learning::ghost_learning::ghost_capture_enabled(config)
        || boundary.session_key.as_deref().is_some_and(|key| {
            !blockcell_learning::learning_coordinator::LearningCoordinator::allows_session_capture(
                key,
            )
        })
    {
        return Ok(None);
    }

    let Some(status) = decision.episode_status() else {
        return Ok(None);
    };

    let snapshot = GhostEpisodeSnapshot::from((boundary.clone(), decision));
    let episode = NewGhostEpisode {
        boundary_kind: boundary.kind.as_str().to_string(),
        subject_key: snapshot.subject_key.clone(),
        status: status.to_string(),
        summary: snapshot.summary(),
        metadata: serde_json::to_value(&snapshot)?,
        sources,
    };

    let ledger = ledger_factory(paths)?;
    let episode_id = ledger.insert_episode(episode)?;
    blockcell_learning::ghost_metrics::get_ghost_metrics(paths).record_episode_captured();
    Ok(Some(episode_id))
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn capture_delegation_end_learning_boundary_with_config(
    policy: &dyn blockcell_learning::LearningPolicy,
    config: &Config,
    paths: &Paths,
    origin_session_key: &str,
    origin_chat_id: &str,
    task_id: Option<&str>,
    task_goal: &str,
    child_summary: &str,
    success: bool,
    ledger_factory: &services::GhostLedgerFactory,
) -> Result<Option<String>> {
    let task_goal = task_goal.trim();
    let child_summary = child_summary.trim();
    if task_goal.is_empty() || child_summary.is_empty() {
        return Ok(None);
    }

    let mut sources = vec![
        GhostEpisodeSource {
            source_type: "session".to_string(),
            source_key: origin_session_key.to_string(),
            role: "primary".to_string(),
        },
        GhostEpisodeSource {
            source_type: "chat".to_string(),
            source_key: origin_chat_id.to_string(),
            role: "context".to_string(),
        },
    ];
    if let Some(task_id) = task_id {
        sources.push(GhostEpisodeSource {
            source_type: "task".to_string(),
            source_key: task_id.to_string(),
            role: "delegation".to_string(),
        });
    }

    let boundary = GhostLearningBoundary {
        kind: GhostLearningBoundaryKind::DelegationEnd,
        session_key: Some(origin_session_key.to_string()),
        subject_key: Some(format!("chat:{}", origin_chat_id)),
        user_intent_summary: task_goal.to_string(),
        assistant_outcome_summary: child_summary.to_string(),
        tool_call_count: 0,
        memory_write_count: 0,
        correction_count: 0,
        preference_correction_count: 0,
        success,
        complexity_score: estimate_turn_complexity_score(task_goal),
        reusable_lesson: Some(truncate_str(child_summary, 240)),
        turn_facts: None,
    };

    let decision = LearningCoordinator::ghost_decide_with_policy(config, &boundary, policy);
    persist_ghost_learning_boundary_with_decision(
        config,
        paths,
        boundary,
        sources,
        decision,
        ledger_factory,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ghost_delegation_keeps_parent_key_and_honors_master_switch() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::with_base(dir.path().to_path_buf());
        let mut config = Config::default();
        config.agents.ghost.learning.capture_enabled = Some(true);
        let capture = |config: &Config, msg: &InboundMessage| {
            capture_delegation_end_learning_boundary_with_config(
                &blockcell_learning::DefaultLearningPolicy,
                config,
                &paths,
                &msg.session_key(),
                &msg.chat_id,
                None,
                "task",
                "done",
                true,
                crate::AgentServices::local_filesystem().ghost_ledger_factory(),
            )
            .unwrap()
        };
        config.memory.learning_system.enabled = Some(false);
        let mut msg = InboundMessage::cli("delegate");
        assert!(capture(&config, &msg).is_none());
        if let Some(callback) = create_evolution_deploy_callback(
            &config,
            &paths,
            crate::AgentServices::local_filesystem(),
        ) {
            callback("test-skill");
        }
        assert!(!paths.ghost_ledger_db().exists());
        config.memory.learning_system.enabled = Some(true);
        let ledger = GhostLedger::open(&paths.ghost_ledger_db()).unwrap();
        for account in ["account-a", "account-b"] {
            msg.account_id = Some(account.into());
            let key = msg.session_key();
            let id = capture(&config, &msg).unwrap();
            assert_eq!(
                ledger.get_episode(&id).unwrap().unwrap().metadata["sessionKey"],
                key
            );
            assert!(ledger
                .list_episode_sources(&id)
                .unwrap()
                .iter()
                .any(|source| source.source_type == "session" && source.source_key == key));
        }
    }
}
