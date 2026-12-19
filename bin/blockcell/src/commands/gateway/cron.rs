use super::*;
use blockcell_core::cron::{inbox, ExecutionPolicy};

#[derive(Deserialize)]
pub(super) struct InboxQuery {
    agent: Option<String>,
    revision: Option<String>,
}

#[derive(Deserialize)]
pub(super) struct ReadReminders {
    ids: Vec<String>,
}

pub(super) async fn handle_cron_inbox(
    State(state): State<GatewayState>,
    Query(query): Query<InboxQuery>,
) -> impl IntoResponse {
    cron_inbox(&state, query, None).await
}

pub(super) async fn handle_cron_read(
    State(state): State<GatewayState>,
    Query(query): Query<InboxQuery>,
    Json(body): Json<ReadReminders>,
) -> impl IntoResponse {
    cron_inbox(&state, query, Some(body.ids)).await
}

async fn cron_inbox(
    state: &GatewayState,
    query: InboxQuery,
    ids: Option<Vec<String>>,
) -> Json<serde_json::Value> {
    let agent = match resolve_requested_agent_id(&state.config, query.agent.as_deref()) {
        Ok(id) => id,
        Err(error) => return Json(serde_json::json!({"error":error})),
    };
    let paths = state.paths.for_agent(&agent);
    let result = blockcell_core::blocking::spawn_blocking(move || match ids {
        Some(ids) => inbox::mark_read(&paths, &ids),
        None => inbox::read(&paths),
    })
    .await;
    match result {
        Ok(Ok(data)) if query.revision.as_ref() == Some(&data.revision) => {
            Json(serde_json::json!({"unchanged":true}))
        }
        Ok(Ok(data)) => Json(serde_json::json!(data)),
        Ok(Err(error)) => Json(serde_json::json!({"error":error.to_string()})),
        Err(error) => Json(serde_json::json!({"error":error.to_string()})),
    }
}
// ---------------------------------------------------------------------------
// P1: Cron management endpoints
// ---------------------------------------------------------------------------

/// GET /v1/cron — list all cron jobs
pub(super) async fn handle_cron_list(
    State(state): State<GatewayState>,
    Query(agent): Query<AgentScopedQuery>,
) -> impl IntoResponse {
    let (_, cron_service) = match cron_service_for_agent(&state, agent.agent.as_deref()) {
        Ok(value) => value,
        Err(err) => return Json(serde_json::json!({ "error": err })),
    };
    if let Err(error) = cron_service.load().await {
        return Json(serde_json::json!({"error": error.to_string()}));
    }
    let jobs = cron_service.list_jobs().await;
    let (mut runs, history_error) = match cron_service.history().await {
        Ok(runs) => (runs, None),
        Err(error) => (Vec::new(), Some(error.to_string())),
    };
    let with_output: std::collections::HashSet<_> = runs
        .iter_mut()
        .filter_map(|run| run.output.take().map(|_| run.id.clone()))
        .collect();
    let jobs_json: Vec<serde_json::Value> = jobs
        .iter()
        .map(|job| {
            let mut value = serde_json::json!(job);
            let active = cron_service.active_run(&job.id);
            value["running"] = active.is_some().into();
            if let Some((id, started, cancelling)) = active {
                value["activeRunId"] = id.into();
                value["startedAtMs"] = started.into();
                value["cancelling"] = cancelling.into();
            }
            value["requiresReview"] = CronService::requires_review(job).into();
            value["runs"] = serde_json::json!(runs
                .iter()
                .filter(|run| run.job_id == job.id)
                .take(10)
                .map(|run| {
                    let mut row = serde_json::json!(run);
                    row["hasOutput"] = with_output.contains(&run.id).into();
                    row
                })
                .collect::<Vec<_>>());
            if let Some(error) = &history_error {
                value["historyError"] = error.clone().into();
            }
            value
        })
        .collect();

    let count = jobs_json.len();
    Json(serde_json::json!({
        "jobs": jobs_json,
        "count": count,
    }))
}

pub(super) async fn handle_cron_output(
    State(state): State<GatewayState>,
    AxumPath((job_id, run_id)): AxumPath<(String, String)>,
    Query(query): Query<AgentScopedQuery>,
) -> impl IntoResponse {
    let (_, service) = match cron_service_for_agent(&state, query.agent.as_deref()) {
        Ok(value) => value,
        Err(error) => return Json(serde_json::json!({"error":error})),
    };
    let runs = match service.history().await {
        Ok(runs) => runs,
        Err(error) => return Json(serde_json::json!({"error":error.to_string()})),
    };
    match runs
        .into_iter()
        .find(|run| run.job_id == job_id && run.id == run_id)
        .and_then(|run| run.output)
    {
        Some(output) => Json(serde_json::json!({"output":output})),
        None => Json(serde_json::json!({"error":"执行结果不存在或已过期"})),
    }
}

#[derive(Deserialize)]
pub(super) struct CronCreateRequest {
    #[serde(default)]
    policy: ExecutionPolicy,
    kind: Option<String>,
    name: String,
    message: String,
    #[serde(flatten)]
    schedule: blockcell_core::cron::ScheduleInput,
    #[serde(default)]
    skill_name: Option<String>,
    #[serde(default)]
    delete_after_run: bool,
    #[serde(default)]
    deliver: bool,
    #[serde(default)]
    deliver_channel: Option<String>,
    #[serde(default)]
    deliver_to: Option<String>,
    #[serde(default)]
    deliver_account_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(untagged, deny_unknown_fields)]
pub(super) enum CronUpdateRequest {
    Cancel {
        cancel_run_id: String,
    },
    Retry {
        retry_at_ms: i64,
    },
    Toggle {
        enabled: bool,
    },
    Edit {
        expected_updated_at_ms: i64,
        name: String,
        message: String,
        schedule: Option<blockcell_core::cron::ScheduleInput>,
        policy: Option<ExecutionPolicy>,
    },
}

fn payload_kind(
    kind: Option<&str>,
    skill: Option<&str>,
) -> std::result::Result<&'static str, &'static str> {
    match (kind, skill) {
        (None | Some("reminder"), None) => Ok("reminder"),
        (Some("agent"), None) => Ok("agent"),
        (None | Some("script"), Some(name)) if !name.trim().is_empty() => Ok("script"),
        _ => Err("任务类型与技能不匹配"),
    }
}

/// POST /v1/cron — create a cron job
pub(super) async fn handle_cron_create(
    State(state): State<GatewayState>,
    Query(agent): Query<AgentScopedQuery>,
    Json(req): Json<CronCreateRequest>,
) -> impl IntoResponse {
    let now_ms = chrono::Utc::now().timestamp_millis();

    let schedule = match req.schedule.build(now_ms, None) {
        Ok(schedule) if schedule.at_ms.is_some_and(|time| time <= now_ms) => {
            return Json(serde_json::json!({"error":"请选择未来的执行时间"}));
        }
        Ok(schedule) => schedule,
        Err(error) => return Json(serde_json::json!({ "error": error.to_string() })),
    };

    let agent_id = match resolve_requested_agent_id(&state.config, agent.agent.as_deref()) {
        Ok(agent_id) => agent_id,
        Err(err) => return Json(serde_json::json!({ "error": err })),
    };
    let (_, cron_service) = match cron_service_for_agent(&state, Some(&agent_id)) {
        Ok(value) => value,
        Err(err) => return Json(serde_json::json!({ "error": err })),
    };
    if req.name.trim().is_empty() || req.message.trim().is_empty() {
        return Json(serde_json::json!({"error":"名称和内容不能为空"}));
    }
    let payload_kind = match payload_kind(req.kind.as_deref(), req.skill_name.as_deref()) {
        Ok(kind) => kind,
        Err(error) => return Json(serde_json::json!({"error":error})),
    };
    let script_kind = match req.skill_name.as_deref() {
        Some(name) => match cron_skill_kind(&state, &agent_id, name).await {
            Ok(kind) => Some(kind),
            Err(error) => return Json(serde_json::json!({"error":error.to_string()})),
        },
        None => None,
    };

    let job = CronJob {
        policy: req.policy,
        id: uuid::Uuid::new_v4().to_string(),
        name: req.name.clone(),
        enabled: true,
        schedule,
        payload: JobPayload {
            kind: payload_kind.to_string(),
            message: req.message,
            deliver: req.deliver,
            channel: req.deliver_channel,
            to: req.deliver_to,
            account_id: req.deliver_account_id,
            script_kind: script_kind.map(|value| value.to_string()),
            skill_name: req.skill_name,
        },
        state: JobState::default(),
        created_at_ms: now_ms,
        updated_at_ms: now_ms,
        delete_after_run: req.delete_after_run,
    };

    let job_id = job.id.clone();
    match cron_service.create_job(job).await {
        Ok(_) => Json(serde_json::json!({ "status": "created", "job_id": job_id })),
        Err(e) => Json(serde_json::json!({ "error": format!("{}", e) })),
    }
}

pub(super) async fn handle_cron_update(
    State(state): State<GatewayState>,
    AxumPath(job_id): AxumPath<String>,
    Query(agent): Query<AgentScopedQuery>,
    Json(req): Json<CronUpdateRequest>,
) -> impl IntoResponse {
    let (_, cron_service) = match cron_service_for_agent(&state, agent.agent.as_deref()) {
        Ok(value) => value,
        Err(err) => return Json(serde_json::json!({ "error": err })),
    };
    let enabled = match req {
        CronUpdateRequest::Cancel { cancel_run_id } => {
            return if cron_service.cancel_run(&job_id, &cancel_run_id) {
                Json(serde_json::json!({"status":"ok", "job_id":job_id}))
            } else {
                Json(serde_json::json!({"error":"该次执行已结束或已变化，请刷新任务"}))
            };
        }
        CronUpdateRequest::Retry { retry_at_ms } => {
            return match cron_service.retry_now(&job_id, retry_at_ms).await {
                Ok(()) => Json(serde_json::json!({"status":"ok", "job_id":job_id})),
                Err(error) => Json(serde_json::json!({"error":error.to_string()})),
            };
        }
        CronUpdateRequest::Toggle { enabled } => enabled,
        CronUpdateRequest::Edit {
            expected_updated_at_ms,
            name,
            message,
            schedule,
            policy,
        } => {
            let schedule = match schedule
                .map(|input| input.build(chrono::Utc::now().timestamp_millis(), None))
                .transpose()
            {
                Ok(schedule) => schedule,
                Err(error) => return Json(serde_json::json!({"error":error.to_string()})),
            };
            return match cron_service
                .edit_with_policy(
                    &job_id,
                    expected_updated_at_ms,
                    name,
                    message,
                    schedule,
                    policy,
                )
                .await
            {
                Ok(true) => Json(serde_json::json!({"status":"ok", "job_id":job_id})),
                Ok(false) => Json(serde_json::json!({"status":"not_found", "job_id":job_id})),
                Err(error) => Json(serde_json::json!({"error":error.to_string()})),
            };
        }
    };
    match cron_service.update_job_enabled(&job_id, enabled).await {
        Ok(Some(name)) => Json(serde_json::json!({
            "status": "ok",
            "job_id": job_id,
            "name": name,
            "enabled": enabled,
        })),
        Ok(None) => Json(serde_json::json!({ "status": "not_found", "job_id": job_id })),
        Err(e) => Json(serde_json::json!({ "error": format!("{}", e) })),
    }
}

/// DELETE /v1/cron/:id — delete a cron job
pub(super) async fn handle_cron_delete(
    State(state): State<GatewayState>,
    AxumPath(job_id): AxumPath<String>,
    Query(agent): Query<AgentScopedQuery>,
) -> impl IntoResponse {
    let (_, cron_service) = match cron_service_for_agent(&state, agent.agent.as_deref()) {
        Ok(value) => value,
        Err(err) => return Json(serde_json::json!({ "error": err })),
    };
    match cron_service.remove_job(&job_id).await {
        Ok(true) => Json(serde_json::json!({ "status": "deleted", "job_id": job_id })),
        Ok(false) => Json(serde_json::json!({ "status": "not_found", "job_id": job_id })),
        Err(e) => Json(serde_json::json!({ "error": format!("{}", e) })),
    }
}

/// POST /v1/cron/:id/run — manually trigger a cron job
pub(super) async fn handle_cron_run(
    State(state): State<GatewayState>,
    AxumPath(job_id): AxumPath<String>,
    Query(agent): Query<AgentScopedQuery>,
) -> impl IntoResponse {
    let (_, service) = match cron_service_for_agent(&state, agent.agent.as_deref()) {
        Ok(value) => value,
        Err(error) => return Json(serde_json::json!({"error": error})),
    };
    match service.trigger(&job_id).await {
        Ok(Some(run_id)) => {
            Json(serde_json::json!({"status":"triggered", "job_id":job_id, "run_id":run_id}))
        }
        Ok(None) => Json(serde_json::json!({"status":"not_found", "job_id":job_id})),
        Err(error) => Json(serde_json::json!({"error":error.to_string(), "job_id":job_id})),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use blockcell_scheduler::{JobSchedule, ScheduleKind};

    #[test]
    fn r2_manual_cron_trigger_preserves_delivery_account() {
        for kind in ["reminder", "agent", "script"] {
            let mut value = serde_json::to_value(test_job(kind)).unwrap();
            value["payload"]["accountId"] = serde_json::json!("bot-b");
            let job = serde_json::from_value(value).unwrap();
            let inbound = build_manual_cron_inbound(&job, "ops");
            assert_eq!(inbound.account_id.as_deref(), Some("bot-b"));
            assert_eq!(inbound.metadata["deliver_account_id"], "bot-b");
        }
    }

    fn test_job(kind: &str) -> CronJob {
        let now_ms = chrono::Utc::now().timestamp_millis();
        CronJob {
            id: "job-1".to_string(),
            name: "test job".to_string(),
            enabled: true,
            schedule: JobSchedule {
                kind: ScheduleKind::At,
                at_ms: Some(now_ms + 60_000),
                every_ms: None,
                expr: None,
                tz: None,
                run_immediately: false,
            },
            payload: JobPayload {
                kind: kind.to_string(),
                message: "payload body".to_string(),
                deliver: true,
                channel: Some("ws".to_string()),
                to: Some("manual:test".to_string()),
                account_id: None,
                script_kind: Some("markdown".to_string()),
                skill_name: Some("weather".to_string()),
            },
            state: JobState::default(),
            created_at_ms: now_ms,
            updated_at_ms: now_ms,
            delete_after_run: false,
        }
    }

    #[test]
    fn test_build_manual_cron_inbound_routes_reminder_with_delivery_metadata() {
        let inbound = build_manual_cron_inbound(&test_job("reminder"), "default");
        assert_eq!(inbound.content, "payload body");
        assert_eq!(
            inbound.metadata.get("reminder").and_then(|v| v.as_bool()),
            Some(true)
        );
        assert_eq!(
            inbound
                .metadata
                .get("deliver_channel")
                .and_then(|v| v.as_str()),
            Some("ws")
        );
        assert_eq!(
            inbound.metadata.get("deliver_to").and_then(|v| v.as_str()),
            Some("manual:test")
        );
        assert!(inbound.metadata.get("skill_script").is_none());
    }

    #[test]
    fn test_build_manual_cron_inbound_routes_script_with_current_kind_flags() {
        let inbound = build_manual_cron_inbound(&test_job("script"), "default");
        assert_eq!(inbound.content, "payload body");
        assert_eq!(
            inbound
                .metadata
                .get("forced_skill_name")
                .and_then(|v| v.as_str()),
            Some("weather")
        );
        assert_eq!(
            inbound
                .metadata
                .get("skill_run_mode")
                .and_then(|v| v.as_str()),
            Some("cron")
        );
        assert_eq!(
            inbound
                .metadata
                .get("deliver_channel")
                .and_then(|v| v.as_str()),
            Some("ws")
        );
        assert_eq!(
            inbound.metadata.get("deliver_to").and_then(|v| v.as_str()),
            Some("manual:test")
        );
    }

    fn build_every_schedule(
        every_seconds: i64,
        run_immediately: bool,
    ) -> blockcell_core::Result<JobSchedule> {
        blockcell_core::cron::ScheduleInput {
            every_seconds: Some(every_seconds),
            run_immediately,
            ..Default::default()
        }
        .build(1, None)
    }

    #[test]
    fn conflicting_schedules_are_rejected() {
        let request: CronCreateRequest = serde_json::from_value(serde_json::json!({
            "name":"conflict", "message":"test", "every_seconds":1, "cron_expr":"0 0 9 * * *"
        }))
        .unwrap();
        assert!(request.schedule.build(1, None).is_err());
    }

    #[test]
    fn test_build_every_schedule_rejects_non_positive_and_overflowing_values() {
        assert!(build_every_schedule(0, false).is_err());
        assert!(build_every_schedule(-1, false).is_err());
        assert!(build_every_schedule(i64::MAX, false).is_err());
    }

    #[test]
    fn test_build_every_schedule_converts_checked_seconds_to_millis() {
        let schedule = build_every_schedule(60, true).expect("valid every schedule");
        assert_eq!(schedule.every_ms, Some(60_000));
        assert!(schedule.run_immediately);
    }
}
