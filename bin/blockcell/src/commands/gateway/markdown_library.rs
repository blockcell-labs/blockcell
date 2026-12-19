use super::*;
use anyhow::{ensure, Context};
use blockcell_markdown_library::Question;
use serde_json::{json, Value};
use tokio::sync::mpsc;

async fn ask(
    state: &GatewayState,
    agent: &str,
    body: Value,
    events: mpsc::Sender<Value>,
) -> anyhow::Result<Value> {
    let paths = state.paths.for_agent(agent);
    let config = state.load_config_or_snapshot();
    let profile = config.tool_profile(Some(agent));
    let settings = blockcell_storage::toggle_settings::JsonToggleSettings::for_paths(&paths);
    let denied = |name: &str| {
        profile.is_some_and(|profile| profile.denies_tool(name))
            || settings.check_tool_enabled(name).is_err()
    };
    ensure!(
        !denied("knowledge_search") && !denied("knowledge_read"),
        "当前智能体不允许读取知识库"
    );
    let pool = state
        .chat_pools
        .get(agent)
        .context("当前智能体不可用")?
        .borrow()
        .clone()
        .or_else(|| {
            blockcell_providers::create_provider_pool(&config.config_for_agent(agent)?).ok()
        })
        .context("请先配置智能体模型")?;
    let route = body
        .get("model_selection")
        .filter(|route| !route.is_null())
        .map(|route| {
            let provider = route["provider"].as_str().context("缺少模型提供商")?;
            let model = route["model"].as_str().context("缺少模型名称")?;
            ensure!(
                state
                    .chat_models(agent)
                    .iter()
                    .any(|entry| entry.provider == provider && entry.model == model),
                "模型不在当前智能体的模型池中"
            );
            Ok::<_, anyhow::Error>((provider.to_owned(), model.to_owned()))
        })
        .transpose()?;
    let disabled = ["knowledge_list", "knowledge_save", "knowledge_edit"]
        .into_iter()
        .filter(|name| denied(name))
        .map(str::to_owned)
        .collect();
    let _ = events.send(json!({"type":"search"})).await;
    let base = paths.base.clone();
    ensure!(body.get("thread").is_some(), "缺少知识库会话");
    let (question, body) = tokio::task::spawn_blocking(move || {
        Question::prepare(&base, &body).map(|question| (question, body))
    })
    .await??;
    let result = blockcell_agent::runtime::knowledge_agent::run(
        paths.base.clone(),
        question,
        pool,
        route,
        disabled,
        events,
    )
    .await
    .map_err(anyhow::Error::msg)?;
    let base = paths.base.clone();
    Ok(tokio::task::spawn_blocking(move || {
        let mut result = result;
        match blockcell_markdown_library::record_answer(&base, &body, &result) {
            Ok(id) => result["id"] = json!(id),
            Err(_) => result["unsaved"] = json!(true),
        }
        result
    })
    .await?)
}

pub(super) async fn handle(
    State(state): State<GatewayState>,
    Query(query): Query<AgentScopedQuery>,
    Json(body): Json<serde_json::Value>,
) -> Response {
    let agent = match resolve_requested_agent_id(&state.config, query.agent.as_deref()) {
        Ok(agent) => agent,
        Err(error) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(serde_json::json!({"error":error})),
            )
                .into_response()
        }
    };
    if body["action"] == "ask" {
        let (events, rx) = mpsc::channel::<Value>(32);
        tokio::spawn(async move {
            let event = tokio::select! {
                biased;
                _ = events.closed() => return,
                result = tokio::time::timeout(std::time::Duration::from_secs(180),ask(&state,&agent,body,events.clone())) => match result {
                    Ok(Ok(value)) => json!({"type":"done","result":value}),
                    Ok(Err(error)) => json!({"type":"error","message":error.to_string()}),
                    Err(_) => json!({"type":"error","message":"知识库问答超时，请缩小范围后重试"}),
                }
            };
            let _ = events.send(event).await;
        });
        let stream = futures::stream::unfold(rx, |mut receiver| async move {
            let event = receiver.recv().await?;
            Some((
                Ok::<_, std::convert::Infallible>(format!("{event}\n")),
                receiver,
            ))
        });
        return (
            [
                ("content-type", "application/x-ndjson"),
                ("cache-control", "no-store"),
            ],
            axum::body::Body::from_stream(stream),
        )
            .into_response();
    }
    let base = state.paths.for_agent(&agent).base;
    match tokio::task::spawn_blocking(move || blockcell_markdown_library::manage(&base, body)).await
    {
        Ok(Ok(value)) => Json(value).into_response(),
        Ok(Err(error)) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({"error":error.to_string()})),
        )
            .into_response(),
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}
