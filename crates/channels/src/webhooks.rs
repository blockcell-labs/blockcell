use crate::{manager::plugins, ChannelManager};
#[cfg(any(feature = "lark", feature = "qq", feature = "wecom"))]
use axum::{extract::State, response::IntoResponse};
use axum::{routing::MethodRouter, Router};
use std::sync::Arc;

pub(crate) type WebhookFactory = fn() -> MethodRouter<Arc<ChannelManager>>;

pub fn webhook_router(manager: Arc<ChannelManager>) -> Router {
    let mut router = Router::new();
    let mut active = std::collections::HashSet::new();
    for plugin in plugins::PLUGINS {
        let channel = plugin.info.channel;
        if let Some(bind) = plugin.webhook {
            if manager.is_selected(channel) && (plugin.enabled)(&manager.config) {
                router = router.route(&format!("/webhook/{channel}"), bind());
                active.insert(channel);
            }
        }
    }
    let _ = manager.webhooks.set(active);
    router.with_state(manager)
}

#[cfg(feature = "lark")]
pub(crate) fn lark() -> MethodRouter<Arc<ChannelManager>> {
    axum::routing::post(handle_lark_webhook)
}

#[cfg(feature = "lark")]
async fn handle_lark_webhook(
    State(state): State<Arc<ChannelManager>>,
    body: String,
) -> impl IntoResponse {
    use axum::http::StatusCode;

    if !state.config.channels.lark.enabled {
        return (StatusCode::OK, axum::Json(serde_json::json!({"code": 0}))).into_response();
    }

    let account_id = crate::lark::resolve_lark_webhook_account_id(&state.config, &body);
    let owner = state
        .config
        .resolve_effective_channel_owner("lark", account_id.as_deref())
        .unwrap_or("default")
        .to_string();
    let media_dir = state.paths.for_agent(&owner).media_dir();

    match crate::lark::process_webhook(&state.config, &body, Some(&state.inbound_tx), media_dir)
        .await
    {
        Ok(resp_json) => {
            let val: serde_json::Value =
                serde_json::from_str(&resp_json).unwrap_or(serde_json::json!({"code": 0}));
            (StatusCode::OK, axum::Json(val)).into_response()
        }
        Err(e) => {
            let status = if matches!(e, blockcell_core::Error::PermissionDenied(_)) {
                tracing::warn!(error = %e, "Lark webhook authentication rejected");
                StatusCode::UNAUTHORIZED
            } else {
                tracing::error!(error = %e, "Lark webhook processing error");
                StatusCode::BAD_REQUEST
            };
            (status, axum::Json(serde_json::json!({"code": 1}))).into_response()
        }
    }
}

#[cfg(feature = "wecom")]
pub(crate) fn wecom() -> MethodRouter<Arc<ChannelManager>> {
    axum::routing::get(handle_wecom_webhook).post(handle_wecom_webhook)
}

#[cfg(feature = "wecom")]
async fn handle_wecom_webhook(
    State(state): State<Arc<ChannelManager>>,
    axum::extract::Query(query): axum::extract::Query<std::collections::HashMap<String, String>>,
    req: axum::extract::Request,
) -> impl IntoResponse {
    use axum::http::StatusCode;

    if !state.config.channels.wecom.enabled {
        return (StatusCode::OK, "success".to_string()).into_response();
    }

    let http_method = req.method().as_str().to_uppercase();
    let body = if http_method == "POST" {
        match axum::body::to_bytes(req.into_body(), 1024 * 1024).await {
            Ok(b) => String::from_utf8_lossy(&b).to_string(),
            Err(_) => return StatusCode::PAYLOAD_TOO_LARGE.into_response(),
        }
    } else {
        String::new()
    };

    let account_id =
        crate::wecom::resolve_wecom_webhook_account_id(&state.config, &http_method, &query, &body);
    let owner = state
        .config
        .resolve_effective_channel_owner("wecom", account_id.as_deref())
        .unwrap_or("default")
        .to_string();
    let media_dir = state.paths.for_agent(&owner).media_dir();

    let (status, body_str) = crate::wecom::process_webhook(
        &state.config,
        &http_method,
        &query,
        &body,
        Some(&state.inbound_tx),
        media_dir,
    )
    .await;

    (
        StatusCode::from_u16(status).unwrap_or(StatusCode::OK),
        body_str,
    )
        .into_response()
}

#[cfg(feature = "qq")]
pub(crate) fn qq() -> MethodRouter<Arc<ChannelManager>> {
    axum::routing::post(handle_qq_webhook)
}

#[cfg(feature = "qq")]
async fn handle_qq_webhook(
    State(state): State<Arc<ChannelManager>>,
    body: String,
) -> impl IntoResponse {
    use axum::http::StatusCode;

    if !state.config.channels.qq.enabled {
        return (
            StatusCode::OK,
            axum::Json(serde_json::json!({"retcode": 0})),
        )
            .into_response();
    }

    let payload: serde_json::Value = match serde_json::from_str(&body) {
        Ok(p) => p,
        Err(e) => {
            tracing::error!(error = %e, "QQ webhook invalid JSON");
            return (
                StatusCode::OK,
                axum::Json(serde_json::json!({"retcode": 0})),
            )
                .into_response();
        }
    };

    let qq_channel = crate::qq::QQChannel::new(state.config.clone(), state.inbound_tx.clone());

    match qq_channel.handle_webhook_payload(&payload).await {
        Ok(resp_json) => (StatusCode::OK, axum::Json(resp_json)).into_response(),
        Err(e) => {
            tracing::error!(error = %e, "QQ webhook processing error");
            (
                StatusCode::OK,
                axum::Json(serde_json::json!({"retcode": 1})),
            )
                .into_response()
        }
    }
}
