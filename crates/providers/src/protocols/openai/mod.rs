use crate::security::{
    http_status_error_with_retry_after, read_error_body, retry_after_from_headers,
};
use blockcell_core::{Error, FailureKind};
use serde_json::Value;
use sha2::{Digest, Sha256};

pub mod chat;
pub mod responses;

fn known_kind(tag: &str) -> Option<FailureKind> {
    Some(match tag {
        "request_blocked" => FailureKind::RequestBlocked,
        "context_length_exceeded" | "context_window_exceeded" => FailureKind::ContextOverflow,
        "rate_limit_exceeded" | "rate_limit_error" | "insufficient_quota" => {
            FailureKind::RateLimited
        }
        "server_error" | "internal_server_error" | "service_unavailable" | "overloaded" => {
            FailureKind::ProviderUnavailable
        }
        "invalid_api_key" | "authentication_error" => FailureKind::AuthenticationFailed,
        "invalid_request_error" | "invalid_prompt" | "invalid_request" => {
            FailureKind::InvalidRequest
        }
        "cancelled" | "canceled" => FailureKind::Cancelled,
        _ => return None,
    })
}

fn classify_error(details: &Value) -> Option<(&str, FailureKind)> {
    let mut tags = ["code", "type"]
        .into_iter()
        .filter_map(|field| details[field].as_str());
    if tags.clone().any(|tag| tag == "request_blocked")
        || details["message"]
            .as_str()
            .is_some_and(|text| text.trim().eq_ignore_ascii_case("Request blocked."))
    {
        return Some(("request_blocked", FailureKind::RequestBlocked));
    }
    if let Some(tag) = tags
        .clone()
        .find(|tag| known_kind(tag) == Some(FailureKind::ContextOverflow))
    {
        return Some((tag, FailureKind::ContextOverflow));
    }
    tags.find_map(|tag| known_kind(tag).map(|kind| (tag, kind)))
}

async fn http_error(provider: &str, response: reqwest::Response) -> Error {
    let status = response.status();
    let headers = response.headers();
    let retry_after = retry_after_from_headers(headers);
    let fingerprint = ["x-request-id", "x-openai-request-id"]
        .into_iter()
        .find_map(|name| headers.get(name))
        .filter(|value| (1..=128).contains(&value.len()))
        .map(|value| format!("{:x}", Sha256::digest(value.as_bytes())));
    let body = read_error_body(response).await;
    let length = body.as_ref().map(Vec::len).unwrap_or_else(|length| *length);
    let mut error =
        http_status_error_with_retry_after(provider, status, length, retry_after.as_deref());
    if let Error::ProviderFailure(failure) = &mut error {
        failure.message.push_str(" stage=http_status");
        if let Some(hash) = fingerprint {
            failure
                .message
                .push_str(&format!(" request_id_hash={}", &hash[..16]));
        }
        if status == reqwest::StatusCode::BAD_REQUEST {
            if let Some(parsed) = body
                .ok()
                .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
            {
                let details = &parsed["error"];
                for field in ["code", "type"] {
                    if let Some(tag) = details[field]
                        .as_str()
                        .filter(|tag| known_kind(tag).is_some())
                    {
                        failure.message.push_str(&format!(" error_{field}={tag}"));
                    }
                }
                if let Some((
                    code,
                    kind @ (FailureKind::RequestBlocked
                    | FailureKind::ContextOverflow
                    | FailureKind::InvalidRequest),
                )) = classify_error(details)
                {
                    failure.kind = kind;
                    failure.code = Some(code.into());
                }
            }
        }
        failure
            .message
            .push_str(&format!(" kind={}", failure.kind.as_str()));
    }
    error
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{test_http::serve_status, Provider};
    use blockcell_core::{Error, ProviderFailure, RequestRetry};

    async fn failure(status: &'static str, body: &str, mode: &str) -> ProviderFailure {
        let (url, capture) = serve_status(status, body.into()).await;
        let error = if mode == "responses" {
            let provider =
                responses::OpenAIResponsesProvider::new("test", Some(&url), "test", 100, 0.0)
                    .unwrap();
            provider.chat(&[], &[]).await.unwrap_err()
        } else {
            let provider = chat::OpenAIProvider::new("test", Some(&url), "test", 100, 0.0).unwrap();
            if mode == "stream" {
                provider.chat_stream(&[], &[]).await.unwrap_err()
            } else {
                provider.chat(&[], &[]).await.unwrap_err()
            }
        };
        capture.await.unwrap();
        let Error::ProviderFailure(failure) = error else {
            panic!("expected structured error")
        };
        failure
    }

    #[tokio::test]
    async fn openai_http_blocked_is_terminal_and_redacted() {
        let body = r#"{"error":{"code":"invalid_request_error","type":"invalid_request_error","message":"Request blocked.","param":"private-prompt"}}"#;
        for mode in ["chat", "stream", "responses"] {
            let result = failure(
                "400 Bad Request\r\nX-Request-Id: private-identifier",
                body,
                mode,
            )
            .await;
            assert_eq!(result.kind.as_str(), "request_blocked");
            assert_eq!(result.kind.request_recovery().retry, RequestRetry::Never);
            assert!(!result.kind.request_recovery().switch_provider);
            assert_eq!(result.code.as_deref(), Some("request_blocked"));
            for field in [
                "HTTP_STATUS=400",
                "body_len=",
                "stage=",
                "error_type=invalid_request_error",
                "request_id_hash=",
            ] {
                assert!(result.message.contains(field), "{result:?}");
            }
            assert!(!format!("{result:?}").contains("private"));
        }
    }

    #[tokio::test]
    async fn openai_http_preserves_status_and_only_compacts_explicit_overflow() {
        for body in [
            r#"{"error":{"type":"private-type","code":"private-code","message":"field Request blocked. invalid context length"}}"#,
            "private not JSON",
        ] {
            let result = failure("400 Bad Request", body, "chat").await;
            assert_eq!(result.kind.as_str(), "invalid_request");
            assert!(!format!("{result:?}").contains("private"));
        }
        let body = r#"{"error":{"type":"invalid_request_error","code":"context_length_exceeded"}}"#;
        let result = failure("400 Bad Request", body, "stream").await;
        assert_eq!(
            result.kind.request_recovery().retry,
            RequestRetry::CompactFirst
        );
        let result = failure("429 Too Many Requests\r\nRetry-After: 3", body, "stream").await;
        assert_eq!(result.kind.as_str(), "rate_limited");
        assert_eq!(result.retry_after_ms, Some(3000));
    }
}
