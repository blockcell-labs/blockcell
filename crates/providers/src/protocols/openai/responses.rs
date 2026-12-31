use async_trait::async_trait;
use blockcell_core::config::ToolCallMode;
use blockcell_core::types::{ChatMessage, LLMResponse, StreamChunk, ToolCallRequest};
use blockcell_core::{Error, FailureKind, ProviderFailure, Result};
use blockcell_model_api::attempt::Attempt;
use futures::StreamExt;
use reqwest::Client;
use serde::{Serialize, Serializer};
use serde_json::{json, Value};
use std::collections::HashSet;
use tracing::{debug, error, info};

use crate::client::{build_http_client, http_request_timeout};
use crate::security::{
    consume_error_body, http_status_error_with_retry_after, read_response_limited, redact_url,
    request_error, StreamGuard, MAX_PROVIDER_RESPONSE_BYTES, MAX_STREAM_BUFFER_BYTES,
};
use crate::Provider;

pub struct OpenAIResponsesProvider {
    client: Client,
    api_key: String,
    api_base: String,
    model: String,
    max_tokens: u32,
    temperature: f32,
    tool_call_mode: ToolCallMode,
}

#[derive(Debug)]
struct ResponsesError {
    failure: ProviderFailure,
    usage: Value,
}

impl ResponsesError {
    fn with_usage(error: Error, usage: Value) -> Self {
        let failure = match error {
            Error::ProviderFailure(failure) => failure,
            error => ProviderFailure {
                kind: error.provider_failure_kind(),
                status: None,
                code: None,
                retry_after_ms: None,
                message: error.to_string(),
            },
        };
        Self { failure, usage }
    }
}

impl From<Error> for ResponsesError {
    fn from(error: Error) -> Self {
        Self::with_usage(error, Value::Null)
    }
}

fn responses_failure(kind: FailureKind, code: &'static str, message: &'static str) -> Error {
    Error::ProviderFailure(ProviderFailure {
        kind,
        status: Some(200),
        code: Some(code.into()),
        retry_after_ms: None,
        message: message.into(),
    })
}

fn upstream_failure(error: &Value) -> Error {
    let classification = ["code", "type"].into_iter().find_map(|key| {
        Some(match error[key].as_str()? {
            code @ ("context_length_exceeded" | "context_window_exceeded") => {
                (code, FailureKind::ContextOverflow)
            }
            code @ ("rate_limit_exceeded" | "rate_limit_error" | "insufficient_quota") => {
                (code, FailureKind::RateLimited)
            }
            code @ ("server_error"
            | "internal_server_error"
            | "service_unavailable"
            | "overloaded") => (code, FailureKind::ProviderUnavailable),
            code @ ("invalid_api_key" | "authentication_error") => {
                (code, FailureKind::AuthenticationFailed)
            }
            code @ ("invalid_request_error" | "invalid_prompt" | "invalid_request") => {
                (code, FailureKind::InvalidRequest)
            }
            code @ ("cancelled" | "canceled") => (code, FailureKind::Cancelled),
            _ => return None,
        })
    });
    Error::ProviderFailure(ProviderFailure {
        kind: classification.map_or(FailureKind::Unknown, |(_, kind)| kind),
        status: Some(200),
        code: classification.map(|(code, _)| code.to_owned()),
        retry_after_ms: None,
        message: "Responses API returned an error".into(),
    })
}

impl OpenAIResponsesProvider {
    fn normalize_usage(mut usage: Value) -> Value {
        let cached_tokens = usage
            .get("input_tokens_details")
            .and_then(|details| details.get("cached_tokens"))
            .and_then(Value::as_u64);
        if let (Some(cached_tokens), Some(object)) = (cached_tokens, usage.as_object_mut()) {
            object.insert(
                "cache_read_input_tokens".to_string(),
                Value::from(cached_tokens),
            );
        }
        usage
    }

    fn request_text_part(role: &str, text: &str) -> Value {
        let part_type = if role == "assistant" {
            "output_text"
        } else {
            "input_text"
        };
        json!({
            "type": part_type,
            "text": text,
        })
    }

    pub fn new(
        api_key: &str,
        api_base: Option<&str>,
        model: &str,
        max_tokens: u32,
        temperature: f32,
    ) -> Result<Self> {
        Self::new_with_proxy(
            api_key,
            api_base,
            model,
            max_tokens,
            temperature,
            None,
            None,
            &[],
            ToolCallMode::Native,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn new_with_proxy(
        api_key: &str,
        api_base: Option<&str>,
        model: &str,
        max_tokens: u32,
        temperature: f32,
        provider_proxy: Option<&str>,
        global_proxy: Option<&str>,
        no_proxy: &[String],
        tool_call_mode: ToolCallMode,
    ) -> Result<Self> {
        let resolved_base = api_base
            .unwrap_or(blockcell_core::config::OPENAI_API_BASE)
            .trim_end_matches('/')
            .to_string();
        let client = build_http_client(provider_proxy, global_proxy, no_proxy, &resolved_base)?;
        Ok(Self {
            client,
            api_key: api_key.to_string(),
            api_base: resolved_base,
            model: model.to_string(),
            max_tokens,
            temperature,
            tool_call_mode,
        })
    }

    fn content_to_text(content: &Value) -> String {
        match content {
            Value::String(s) => s.clone(),
            Value::Array(parts) => {
                let mut out = Vec::new();
                for part in parts {
                    if let Some(part_type) = part.get("type").and_then(|v| v.as_str()) {
                        match part_type {
                            "input_text" | "output_text" | "text" => {
                                if let Some(text) = part.get("text").and_then(|v| v.as_str()) {
                                    out.push(text.to_string());
                                }
                            }
                            "image_url" => {
                                if let Some(url) = part
                                    .get("image_url")
                                    .and_then(|v| v.get("url"))
                                    .and_then(|v| v.as_str())
                                {
                                    out.push(format!("[image:{}]", url));
                                }
                            }
                            _ => {
                                if let Some(text) = part.get("text").and_then(|v| v.as_str()) {
                                    out.push(text.to_string());
                                }
                            }
                        }
                    } else if let Some(text) = part.get("text").and_then(|v| v.as_str()) {
                        out.push(text.to_string());
                    }
                }
                out.join("\n")
            }
            _ => content.to_string(),
        }
    }

    fn image_part_to_input(part: &Value) -> Option<Value> {
        let image_url = part.get("image_url")?;
        let url = image_url.get("url").and_then(|v| v.as_str())?;
        let detail = image_url
            .get("detail")
            .and_then(|v| v.as_str())
            .unwrap_or("auto");

        Some(json!({
            "type": "input_image",
            "image_url": url,
            "detail": detail,
        }))
    }

    fn content_to_input_parts(role: &str, content: &Value) -> Vec<Value> {
        match content {
            Value::String(s) => {
                if s.is_empty() {
                    Vec::new()
                } else {
                    vec![Self::request_text_part(role, s)]
                }
            }
            Value::Array(parts) => {
                let mut out = Vec::new();
                for part in parts {
                    let part_type = part.get("type").and_then(|v| v.as_str()).unwrap_or("text");
                    match part_type {
                        "text" | "input_text" | "output_text" => {
                            if let Some(text) = part.get("text").and_then(|v| v.as_str()) {
                                if !text.is_empty() {
                                    out.push(Self::request_text_part(role, text));
                                }
                            }
                        }
                        "image_url" => {
                            if let Some(image_part) = Self::image_part_to_input(part) {
                                out.push(image_part);
                            }
                        }
                        _ => {
                            if let Some(text) = part.get("text").and_then(|v| v.as_str()) {
                                if !text.is_empty() {
                                    out.push(Self::request_text_part(role, text));
                                }
                            }
                        }
                    }
                }
                out
            }
            _ => {
                let text = content.to_string();
                if text.is_empty() || text == "null" {
                    Vec::new()
                } else {
                    vec![Self::request_text_part(role, &text)]
                }
            }
        }
    }

    fn build_input(messages: &[ChatMessage]) -> Vec<Value> {
        let mut input = Vec::new();
        let mut known_call_ids = HashSet::new();

        for message in messages {
            match message.role.as_str() {
                "system" | "user" | "assistant" => {
                    let content = Self::content_to_input_parts(&message.role, &message.content);
                    let tool_calls = message.tool_calls.as_ref().cloned().unwrap_or_default();
                    if content.is_empty() && tool_calls.is_empty() {
                        continue;
                    }

                    if !content.is_empty() {
                        input.push(json!({
                            "role": message.role,
                            "content": content,
                        }));
                    }

                    if message.role == "assistant" {
                        for tool_call in tool_calls {
                            known_call_ids.insert(tool_call.id.clone());
                            input.push(json!({
                                "type": "function_call",
                                "call_id": tool_call.id,
                                "name": tool_call.name,
                                "arguments": tool_call.arguments.to_string(),
                            }));
                        }
                    }
                }
                "tool" => {
                    let call_id = message.tool_call_id.clone().unwrap_or_default();
                    if call_id.is_empty() || !known_call_ids.contains(&call_id) {
                        debug!(
                            call_id = %call_id,
                            "Dropping orphaned function_call_output without matching function_call"
                        );
                        continue;
                    }
                    input.push(json!({
                        "type": "function_call_output",
                        "call_id": call_id,
                        "output": Self::content_to_text(&message.content),
                    }));
                }
                _ => {
                    let text = Self::content_to_text(&message.content);
                    if !text.is_empty() {
                        input.push(json!({
                            "role": "user",
                            "content": [Self::request_text_part("user", &text)],
                        }));
                    }
                }
            }
        }

        input
    }

    fn build_tools(tools: &[Value]) -> Vec<Value> {
        tools
            .iter()
            .filter_map(|tool| {
                let func = tool.get("function")?;
                let name = func.get("name")?.as_str()?;
                let description = func
                    .get("description")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let parameters = func.get("parameters").cloned().unwrap_or(Value::Null);
                Some(json!({
                    "type": "function",
                    "name": name,
                    "description": description,
                    "parameters": parameters,
                }))
            })
            .collect()
    }

    async fn request(
        &self,
        messages: &[ChatMessage],
        tools: &[Value],
        stream: bool,
    ) -> Result<reqwest::Response> {
        let url = format!("{}/responses", self.api_base);
        let request = ResponsesRequest {
            stream: stream.then_some(true),
            model: self.model.clone(),
            input: Self::build_input(messages),
            tools: if matches!(self.tool_call_mode, ToolCallMode::Text | ToolCallMode::None) {
                vec![]
            } else {
                Self::build_tools(tools)
            },
            max_output_tokens: self.max_tokens,
            temperature: self.temperature,
            prompt_cache_key: crate::prompt_utils::prompt_cache_key_with_tools(
                messages,
                tools,
                &self.model,
            ),
        };

        let request_body = serde_json::to_string(&request).map_err(|e| {
            Error::Provider(format!("Failed to serialize responses request: {}", e))
        })?;

        info!(
            url = %redact_url(&url),
            model = %self.model,
            messages_count = messages.len(),
            tools_count = tools.len(),
            "Calling OpenAI Responses API"
        );
        debug!(
            body_len = request_body.len(),
            "Responses request body prepared"
        );

        let mut request = self
            .client
            .post(&url)
            .header("Content-Type", "application/json")
            .body(request_body);
        if !stream {
            request = request.timeout(http_request_timeout());
        } else {
            request = request.header("Accept", "text/event-stream");
        }
        if !self.api_key.is_empty() {
            request = request.header("Authorization", format!("Bearer {}", self.api_key));
        }
        let response = request
            .send()
            .await
            .map_err(|e| request_error("Responses request failed", e))?;

        let status = response.status();
        if let Some(trace) = Attempt::current() {
            let content_type = response
                .headers()
                .get(reqwest::header::CONTENT_TYPE)
                .and_then(|value| value.to_str().ok())
                .unwrap_or_default();
            trace.headers(status.as_u16(), content_type);
        }
        if !status.is_success() {
            let retry_after = crate::security::retry_after_from_headers(response.headers());
            let body_len = consume_error_body(response).await;
            error!(status = %status, body_len, "OpenAI Responses API error");
            return Err(http_status_error_with_retry_after(
                "OpenAI Responses",
                status,
                body_len,
                retry_after.as_deref(),
            ));
        }
        Ok(response)
    }

    async fn send_request(&self, messages: &[ChatMessage], tools: &[Value]) -> Result<LLMResponse> {
        let response = self.request(messages, tools, false).await?;
        let raw_bytes = read_response_limited(response, MAX_PROVIDER_RESPONSE_BYTES).await?;
        let raw_body = String::from_utf8_lossy(&raw_bytes).into_owned();

        debug!(body_len = raw_body.len(), "Responses raw response received");
        Self::parse_response_body(&raw_body)
    }

    fn parse_response_body(raw_body: &str) -> Result<LLMResponse> {
        match serde_json::from_str::<Value>(raw_body) {
            Ok(response) => Self::parse_response(&response),
            Err(error) => {
                let mut event_data = String::new();
                for line in raw_body.lines().chain(std::iter::once("")) {
                    if let Some(data) = line.strip_prefix("data:") {
                        event_data.push_str(data.strip_prefix(' ').unwrap_or(data));
                        event_data.push('\n');
                    } else if line.is_empty() && !event_data.is_empty() {
                        let event = serde_json::from_str::<Value>(&event_data);
                        event_data.clear();
                        let Ok(event) = event else { continue };
                        if let Some(response) = terminal_responses_event(event)
                            .map_err(|error| Error::ProviderFailure(error.failure))?
                        {
                            return Ok(response);
                        }
                    }
                }
                Err(Error::Provider(format!(
                    "Failed to parse Responses API response: {} (body_len={})",
                    error,
                    raw_body.len()
                )))
            }
        }
    }

    fn parse_response(response: &Value) -> Result<LLMResponse> {
        if response["status"] == "failed"
            || response.get("error").is_some_and(|error| !error.is_null())
        {
            return Err(upstream_failure(&response["error"]));
        }
        match response.get("status") {
            None => {}
            Some(status) => match status.as_str() {
                Some("completed") => {}
                Some("incomplete") => {
                    return Err(match response["incomplete_details"]["reason"].as_str() {
                        Some("max_output_tokens") => responses_failure(
                            FailureKind::InvalidRequest,
                            "max_output_tokens",
                            "Responses API reached the output token limit before completion",
                        ),
                        Some("content_filter") => responses_failure(
                            FailureKind::ProviderUnavailable,
                            "content_filter",
                            "Responses API content filter stopped the response",
                        ),
                        _ => responses_failure(
                            FailureKind::Unknown,
                            "incomplete_response",
                            "Responses API did not complete the response",
                        ),
                    });
                }
                Some("cancelled" | "canceled") => {
                    return Err(responses_failure(
                        FailureKind::Cancelled,
                        "cancelled",
                        "Responses API cancelled the response",
                    ));
                }
                _ => {
                    return Err(responses_failure(
                        FailureKind::ProviderUnavailable,
                        "invalid_response_status",
                        "Responses API returned an invalid terminal status",
                    ))
                }
            },
        }
        let empty_response = || {
            responses_failure(
                FailureKind::ProviderUnavailable,
                "empty_response",
                "Responses API returned an empty response",
            )
        };
        let output = response["output"].as_array().ok_or_else(empty_response)?;

        let mut content_parts = Vec::new();
        let mut reasoning_parts = Vec::new();
        let mut tool_calls = Vec::new();

        for item in output {
            let item_type = item
                .get("type")
                .and_then(|v| v.as_str())
                .unwrap_or_default();
            match item_type {
                "message" => {
                    if let Some(content) = item.get("content").and_then(|v| v.as_array()) {
                        for part in content {
                            let part_type = part
                                .get("type")
                                .and_then(|v| v.as_str())
                                .unwrap_or_default();
                            match part_type {
                                "output_text" | "text" => {
                                    if let Some(text) =
                                        part["text"].as_str().filter(|text| !text.is_empty())
                                    {
                                        content_parts.push(text.to_string());
                                    }
                                }
                                "refusal" => {
                                    if let Some(refusal) =
                                        part["refusal"].as_str().filter(|text| !text.is_empty())
                                    {
                                        content_parts.push(refusal.to_string());
                                    }
                                }
                                "reasoning" => {
                                    if let Some(text) = part.get("text").and_then(|v| v.as_str()) {
                                        reasoning_parts.push(text.to_string());
                                    }
                                }
                                _ => {}
                            }
                        }
                    }
                }
                "function_call" => {
                    if item
                        .get("status")
                        .is_some_and(|status| status != "completed")
                    {
                        return Err(Error::Provider(
                            "Responses API returned incomplete tool calls".into(),
                        ));
                    }
                    let call_id = item
                        .get("call_id")
                        .or_else(|| item.get("id"))
                        .and_then(|v| v.as_str())
                        .filter(|value| !value.is_empty())
                        .ok_or_else(|| {
                            Error::Provider("Responses tool call is missing its id".into())
                        })?
                        .to_string();
                    let name = item
                        .get("name")
                        .and_then(|v| v.as_str())
                        .filter(|value| !value.is_empty())
                        .ok_or_else(|| {
                            Error::Provider("Responses tool call is missing its name".into())
                        })?
                        .to_string();
                    let arguments = item
                        .get("arguments")
                        .and_then(|v| v.as_str())
                        .and_then(|s| serde_json::from_str::<Value>(s).ok())
                        .filter(Value::is_object)
                        .ok_or_else(|| {
                            Error::Provider(
                                "Responses tool call arguments must be a complete JSON object"
                                    .into(),
                            )
                        })?;
                    let thought_signature = item
                        .get("thought_signature")
                        .or_else(|| item.get("thoughtSignature"))
                        .and_then(|v| v.as_str())
                        .map(|s| s.to_string());
                    tool_calls.push(ToolCallRequest {
                        id: call_id,
                        name,
                        arguments,
                        thought_signature,
                    });
                }
                _ => {}
            }
        }

        if content_parts.iter().all(|text| text.trim().is_empty()) && tool_calls.is_empty() {
            return Err(empty_response());
        }
        let finish_reason = if tool_calls.is_empty() {
            "stop"
        } else {
            "tool_calls"
        };

        Ok(LLMResponse {
            content: if content_parts.is_empty() {
                None
            } else {
                Some(content_parts.join("\n"))
            },
            reasoning_content: if reasoning_parts.is_empty() {
                None
            } else {
                Some(reasoning_parts.join("\n"))
            },
            tool_calls,
            finish_reason: finish_reason.into(),
            usage: response_usage(response),
        })
    }
}

#[derive(Debug, Serialize)]
struct ResponsesRequest {
    #[serde(skip_serializing_if = "Option::is_none")]
    stream: Option<bool>,
    model: String,
    input: Vec<Value>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    tools: Vec<Value>,
    max_output_tokens: u32,
    #[serde(serialize_with = "serialize_temperature")]
    temperature: f32,
    #[serde(skip_serializing_if = "Option::is_none")]
    prompt_cache_key: Option<String>,
}

fn serialize_temperature<S>(
    temperature: &f32,
    serializer: S,
) -> std::result::Result<S::Ok, S::Error>
where
    S: Serializer,
{
    let rounded = (*temperature as f64 * 1000.0).round() / 1000.0;
    serializer.serialize_f64(rounded)
}

#[async_trait]
impl Provider for OpenAIResponsesProvider {
    async fn chat(&self, messages: &[ChatMessage], tools: &[Value]) -> Result<LLMResponse> {
        self.send_request(messages, tools).await
    }

    async fn chat_stream(
        &self,
        messages: &[ChatMessage],
        tools: &[Value],
    ) -> Result<tokio::sync::mpsc::Receiver<StreamChunk>> {
        let response = self.request(messages, tools, true).await?;
        let (tx, rx) = tokio::sync::mpsc::channel(32);
        let trace = Attempt::current();
        crate::stream_task::spawn_stream(tx.clone(), async move {
            match read_responses_stream(response.bytes_stream(), &tx, trace.as_deref()).await {
                Ok(response) => {
                    let _ = tx.send(StreamChunk::Done { response }).await;
                }
                Err(error) => {
                    let _ = tx
                        .send(StreamChunk::RequestFailed {
                            failure: error.failure,
                            usage: error.usage,
                        })
                        .await;
                }
            }
        });
        Ok(rx)
    }
}

fn parse_terminal_response(
    response: &Value,
    status: Option<&str>,
) -> std::result::Result<LLMResponse, ResponsesError> {
    let result = if status.is_some_and(|expected| response["status"] != expected) {
        Err(responses_failure(
            FailureKind::ProviderUnavailable,
            "invalid_terminal_event",
            "Responses SSE terminal event disagrees with its response status",
        ))
    } else {
        OpenAIResponsesProvider::parse_response(response)
    };
    result.map_err(|error| ResponsesError::with_usage(error, response_usage(response)))
}

fn response_usage(response: &Value) -> Value {
    OpenAIResponsesProvider::normalize_usage(response.get("usage").cloned().unwrap_or(Value::Null))
}

fn is_terminal_responses_event(event_type: &str) -> bool {
    matches!(
        event_type,
        "response.completed" | "response.incomplete" | "response.failed" | "error"
    )
}

fn terminal_responses_event(
    mut event: Value,
) -> std::result::Result<Option<LLMResponse>, ResponsesError> {
    let status = match event["type"].as_str() {
        Some("response.completed") => "completed",
        Some("response.incomplete") => "incomplete",
        Some("response.failed" | "error") => {
            let response = &event["response"];
            let details = response
                .get("error")
                .filter(|error| error.is_object())
                .or_else(|| event.get("error").filter(|error| error.is_object()))
                .unwrap_or(&event);
            let usage = if response.get("usage").is_some() {
                response_usage(response)
            } else {
                response_usage(&event)
            };
            return Err(ResponsesError::with_usage(upstream_failure(details), usage));
        }
        _ => return Ok(None),
    };
    let response = event
        .get_mut("response")
        .and_then(Value::as_object_mut)
        .ok_or_else(|| {
            Error::Provider("Responses terminal event is missing its response".into())
        })?;
    response
        .entry("status")
        .or_insert_with(|| Value::from(status));
    parse_terminal_response(&event["response"], Some(status)).map(Some)
}

async fn responses_event(
    data: &str,
    tx: &tokio::sync::mpsc::Sender<StreamChunk>,
    guard: &StreamGuard,
    trace: Option<&Attempt>,
) -> std::result::Result<Option<LLMResponse>, ResponsesError> {
    if data.trim().is_empty() || data.trim() == "[DONE]" {
        return Ok(None);
    }
    let event: Value = serde_json::from_str(data)
        .map_err(|_| Error::Provider("Invalid Responses SSE event".into()))?;
    let event_type = event["type"].as_str().unwrap_or_default();
    if let Some(trace) = trace {
        trace.sse(match event_type {
            "response.created" => "response.created",
            "response.in_progress" => "response.in_progress",
            "response.output_item.added" => "response.output_item.added",
            "response.function_call_arguments.delta" => "response.function_call_arguments.delta",
            "response.output_text.delta" => "response.output_text.delta",
            "response.reasoning_text.delta" | "response.reasoning_summary_text.delta" => {
                "reasoning"
            }
            "response.completed" => "response.completed",
            "response.failed" | "error" => "error",
            _ => "other",
        });
        match event_type {
            "response.created" | "response.in_progress" | "response.output_item.added" => {
                trace.generation();
            }
            "response.function_call_arguments.delta"
                if event["delta"]
                    .as_str()
                    .is_some_and(|delta| !delta.is_empty()) =>
            {
                trace.tool_delta();
            }
            _ => {}
        }
    }
    if is_terminal_responses_event(event_type) {
        return terminal_responses_event(event);
    }
    if matches!(
        event_type,
        "response.output_text.done"
            | "response.content_part.done"
            | "response.output_item.done"
            | "response.function_call_arguments.done"
            | "response.reasoning_text.done"
            | "response.reasoning_summary_text.done"
            | "response.reasoning_summary_part.done"
            | "response.refusal.done"
    ) {
        return Ok(None);
    }
    guard.check_buffer(data.len())?;
    if event_type.ends_with(".delta") && event["delta"].as_str() == Some("") {
        return Ok(None);
    }
    let chunk = match event_type {
        "response.output_text.delta"
        | "response.reasoning_summary_text.delta"
        | "response.reasoning_text.delta" => event["delta"].as_str().map(|delta| {
            let delta = delta.to_owned();
            match event_type {
                "response.output_text.delta" => StreamChunk::TextDelta { delta },
                "response.reasoning_summary_text.delta" => StreamChunk::SummaryDelta { delta },
                _ => StreamChunk::ReasoningDelta { delta },
            }
        }),
        "response.function_call_arguments.delta" if event["delta"].is_string() => {
            Some(match event["output_index"].as_u64() {
                Some(index) => StreamChunk::ToolPreview {
                    index: index as usize,
                    name: None,
                    delta: event["delta"].as_str().unwrap_or_default().to_owned(),
                },
                None => StreamChunk::Activity,
            })
        }
        "response.output_item.added" if event["item"]["type"] == "function_call" => Some(
            match (
                event["output_index"].as_u64(),
                event["item"]["name"].as_str(),
            ) {
                (Some(index), Some(name)) => StreamChunk::ToolPreview {
                    index: index as usize,
                    name: Some(name.to_owned()),
                    delta: String::new(),
                },
                _ => StreamChunk::Activity,
            },
        ),
        _ => None,
    };
    if let Some(chunk) = chunk {
        tx.send(chunk)
            .await
            .map_err(|_| Error::Provider("Responses stream consumer closed".into()))?;
    }
    Ok(None)
}

async fn read_responses_stream(
    mut stream: impl futures::Stream<Item = reqwest::Result<bytes::Bytes>> + Unpin,
    tx: &tokio::sync::mpsc::Sender<StreamChunk>,
    trace: Option<&Attempt>,
) -> std::result::Result<LLMResponse, ResponsesError> {
    let mut decoder = crate::utf8_stream::Utf8Stream::default();
    let mut guard = StreamGuard::new(MAX_PROVIDER_RESPONSE_BYTES);
    let mut buffer = String::new();
    let mut data = String::new();
    let mut json_mode = None;
    loop {
        let chunk = tokio::select! {
            _ = tx.closed() => return Err(Error::Provider("Responses stream consumer closed".into()).into()),
            chunk = stream.next() => chunk,
        };
        let Some(chunk) = chunk else { break };
        let bytes = chunk.map_err(|error| request_error("Responses stream failed", error))?;
        if !bytes.is_empty() {
            if let Some(trace) = trace {
                trace.first_byte();
            }
        }
        guard.observe(bytes.len())?;
        let decoded = decoder
            .push(&bytes)
            .map_err(|_| Error::Provider("Invalid UTF-8 in Responses stream".into()))?;
        if json_mode.is_none() {
            if let Some(first) = decoded.trim_start().chars().next() {
                json_mode = Some(first == '{');
                if first == '{' {
                    if let Some(trace) = trace {
                        trace.generation();
                    }
                }
            } else {
                continue;
            }
        }
        if json_mode == Some(true) {
            buffer.push_str(&decoded);
            continue;
        }
        for fragment in decoded.split_inclusive('\n') {
            let Some(fragment) = fragment.strip_suffix('\n') else {
                buffer.push_str(fragment);
                if !buffer.starts_with("data:") {
                    guard.check_buffer(buffer.len())?;
                }
                break;
            };
            buffer.push_str(fragment);
            let line = buffer.trim_end_matches('\r');
            if let Some(value) = line.strip_prefix("data:") {
                data.push_str(value.strip_prefix(' ').unwrap_or(value));
                data.push('\n');
            } else if line.is_empty() && !data.is_empty() {
                if let Some(response) = responses_event(&data, tx, &guard, trace).await? {
                    return Ok(response);
                }
                data.clear();
            } else {
                guard.check_buffer(line.len())?;
            }
            buffer.clear();
            if buffer.capacity() > MAX_STREAM_BUFFER_BYTES {
                buffer = String::new();
            }
        }
    }
    if json_mode == Some(true) {
        let response = serde_json::from_str(&buffer)
            .map_err(|_| Error::Provider("Invalid JSON in Responses stream".into()))?;
        return parse_terminal_response(&response, None);
    }
    if let Some(value) = buffer.trim_end_matches('\r').strip_prefix("data:") {
        data.push_str(value.strip_prefix(' ').unwrap_or(value));
    }
    if let Some(response) = responses_event(&data, tx, &guard, trace).await? {
        return Ok(response);
    }
    Err(responses_failure(
        FailureKind::ProviderUnavailable,
        "stream_incomplete",
        "Responses stream ended before its completion marker",
    )
    .into())
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn collect_responses_stream(body: String) -> Vec<StreamChunk> {
        let (url, server) = crate::test_http::serve(body).await;
        let provider = OpenAIResponsesProvider::new("", Some(&url), "test", 100, 0.0).unwrap();
        let mut stream = provider.chat_stream(&[], &[]).await.unwrap();
        let mut chunks = Vec::new();
        while let Some(chunk) = stream.recv().await {
            chunks.push(chunk);
        }
        server.await.unwrap();
        chunks
    }

    #[test]
    fn responses_reject_empty_json_and_non_success_tool_snapshots() {
        assert!(OpenAIResponsesProvider::parse_response(&json!({})).is_err());
        let response = json!({"output":[{"type":"function_call","call_id":"call_a","name":"read_file","arguments":"{}"}]});
        assert_eq!(
            OpenAIResponsesProvider::parse_response(&response)
                .unwrap()
                .tool_calls
                .len(),
            1
        );
        for status in ["cancelled", "queued", "in_progress", "unknown"] {
            let mut response = response.clone();
            response["status"] = json!(status);
            assert!(
                OpenAIResponsesProvider::parse_response(&response).is_err(),
                "{status}"
            );
        }
    }

    #[tokio::test]
    async fn responses_trace_records_wire_progress_without_turning_heartbeats_into_output() {
        let body = concat!(
            "data: {\"type\":\"response.created\"}\n\n: ping\n\n",
            "data: {\"type\":\"response.in_progress\"}\n\n",
            "data: {\"type\":\"response.output_text.delta\",\"delta\":\"\"}\n\n",
            "data: {\"type\":\"response.output_item.added\",\"item\":{\"type\":\"reasoning\"}}\n\n",
            "data: {\"type\":\"response.function_call_arguments.delta\",\"delta\":\"private contents\"}\n\n",
            "data: {\"type\":\"response.completed\",\"response\":{\"status\":\"completed\",\"output\":[{\"type\":\"function_call\",\"call_id\":\"call_a\",\"name\":\"read_file\",\"arguments\":\"{}\"}]}}\n\n",
        );
        let trace = blockcell_model_api::attempt::Attempt::new(false);
        let chunks = trace.scope(collect_responses_stream(body.into())).await;
        assert!(matches!(
            chunks.as_slice(),
            [StreamChunk::Activity, StreamChunk::Done { .. }]
        ));
        let timing = trace.snapshot();
        assert_eq!(timing["http_status"], 200);
        assert_eq!(timing["first_sse_type"], "response.created");
        for field in [
            "headers_ms",
            "first_byte_ms",
            "first_sse_ms",
            "first_tool_delta_ms",
        ] {
            assert!(timing[field].is_number(), "{timing}");
        }
        assert!(trace.generation_started());
        assert!(!timing.to_string().contains("private contents"));
    }

    #[tokio::test]
    async fn responses_stream_reports_tool_activity_before_terminal_response() {
        let body = concat!(
            "data: {\"type\":\"response.output_item.added\",\"item\":{\"type\":\"function_call\"}}\n\n",
            "data: {\"type\":\"response.function_call_arguments.delta\",\"delta\":\"{\"}\n\n",
            "data: {\"type\":\"response.completed\",\"response\":{\"status\":\"completed\",\"output\":[{\"type\":\"function_call\",\"call_id\":\"call_a\",\"name\":\"read_file\",\"arguments\":\"{}\"}]}}\n\n",
        );
        let chunks = collect_responses_stream(body.into()).await;
        assert_eq!(chunks.len(), 3, "{chunks:?}");
        assert!(matches!(chunks[0], StreamChunk::Activity));
        assert!(matches!(chunks[1], StreamChunk::Activity));
        assert!(
            matches!(&chunks[2], StreamChunk::Done { response } if response.tool_calls.len() == 1)
        );
    }

    #[tokio::test]
    async fn responses_stream_indexed_preview_does_not_replace_terminal_calls() {
        let chunks = collect_responses_stream(concat!(
            "data: {\"type\":\"response.output_item.added\",\"output_index\":2,\"item\":{\"type\":\"function_call\",\"name\":\"write_file\"}}\n\n",
            "data: {\"type\":\"response.function_call_arguments.delta\",\"output_index\":2,\"delta\":\"{\"}\n\n",
            "data: {\"type\":\"response.completed\",\"response\":{\"status\":\"completed\",\"output\":[{\"type\":\"function_call\",\"call_id\":\"call_a\",\"name\":\"write_file\",\"arguments\":\"{}\"}]}}\n\n",
        ).into()).await;
        assert!(
            matches!(&chunks[0], StreamChunk::ToolPreview { index: 2, name: Some(name), .. } if name == "write_file")
        );
        assert!(
            matches!(&chunks[1], StreamChunk::ToolPreview { index: 2, name: None, delta } if delta == "{")
        );
        assert!(
            matches!(&chunks[2], StreamChunk::Done { response } if response.tool_calls.len() == 1)
        );
    }

    #[tokio::test]
    async fn responses_stream_preserves_structured_sse_errors() {
        use blockcell_core::FailureKind;
        for (code, kind) in [
            ("rate_limit_exceeded", FailureKind::RateLimited),
            ("server_error", FailureKind::ProviderUnavailable),
            ("context_length_exceeded", FailureKind::ContextOverflow),
        ] {
            for event in [
                json!({"type":"error","code":code,"message":"sensitive upstream detail"}),
                json!({"type":"response.failed","response":{"status":"failed","error":{"type":code,"message":"sensitive upstream detail"}}}),
            ] {
                let body = format!("data: {event}\n\n");
                assert_eq!(
                    OpenAIResponsesProvider::parse_response_body(&body)
                        .unwrap_err()
                        .provider_failure_kind(),
                    kind
                );
                let chunks = collect_responses_stream(body).await;
                assert!(
                    matches!(chunks.as_slice(), [StreamChunk::RequestFailed { failure, usage }]
                    if failure.kind == kind && failure.code.as_deref() == Some(code) && !failure.message.contains("sensitive") && usage.is_null()),
                    "{chunks:?}"
                );
            }
        }
    }

    #[tokio::test]
    async fn responses_reject_incomplete_text_and_preserve_stream_usage() {
        for (reason, kind, code) in [
            (
                "max_output_tokens",
                FailureKind::InvalidRequest,
                "max_output_tokens",
            ),
            (
                "content_filter",
                FailureKind::ProviderUnavailable,
                "content_filter",
            ),
            ("unrecognized", FailureKind::Unknown, "incomplete_response"),
        ] {
            let response = json!({
                "status":"incomplete",
                "incomplete_details":{"reason":reason},
                "output":[{"type":"message","content":[{"type":"output_text","text":"partial answer"}]}],
                "usage":{"input_tokens":10,"output_tokens":5}
            });
            assert!(matches!(
                OpenAIResponsesProvider::parse_response_body(&response.to_string()),
                Err(Error::ProviderFailure(failure))
                    if failure.kind == kind && failure.code.as_deref() == Some(code)
            ));
            let (tx, mut rx) = tokio::sync::mpsc::channel(2);
            let body = format!(
                "data: {}\n\ndata: {}\n\n",
                json!({"type":"response.output_text.delta","delta":"partial answer"}),
                json!({"type":"response.incomplete","response":response}),
            );
            let stream = futures::stream::iter([Ok(bytes::Bytes::from(body))]);
            let error = read_responses_stream(stream, &tx, None).await.unwrap_err();
            assert_eq!(error.failure.kind, kind);
            assert_eq!(error.failure.code.as_deref(), Some(code));
            assert_eq!(error.usage["output_tokens"], 5);
            assert!(matches!(rx.try_recv(), Ok(StreamChunk::TextDelta { .. })));
        }
    }

    #[test]
    fn responses_treat_reasoning_only_as_a_retryable_empty_response() {
        let response = json!({
            "status":"completed",
            "output":[{"type":"reasoning","summary":[{"type":"summary_text","text":"analysis"}]}]
        });
        assert!(matches!(
            OpenAIResponsesProvider::parse_response(&response),
            Err(Error::ProviderFailure(failure))
                if failure.kind == FailureKind::ProviderUnavailable
                    && failure.code.as_deref() == Some("empty_response")
        ));
    }

    #[tokio::test]
    async fn responses_stream_reports_usage_once_when_terminal_validation_fails() {
        let usage = json!({"input_tokens":100,"output_tokens":50,"input_tokens_details":{"cached_tokens":30}});
        for (status, arguments) in [
            ("completed", "{"),
            ("incomplete", "{}"),
            ("cancelled", "{}"),
            ("completed", "{}"),
        ] {
            let response = json!({"status":status,"usage":usage,"output":[{"type":"function_call","call_id":"call_a","name":"read_file","arguments":arguments}]});
            let body = match (status, arguments) {
                ("cancelled", _) => response.to_string(),
                ("completed", "{}") => format!(
                    "data: {}\n\n",
                    json!({"type":"response.incomplete","response":response})
                ),
                _ => format!(
                    "data: {}\n\n",
                    json!({"type":format!("response.{status}"),"response":response})
                ),
            };
            let chunks = collect_responses_stream(body).await;
            assert!(
                matches!(chunks.as_slice(), [StreamChunk::RequestFailed { usage, .. }]
                if usage["input_tokens"] == 100 && usage["output_tokens"] == 50 && usage["cache_read_input_tokens"] == 30),
                "{chunks:?}"
            );
        }
        let chunks = collect_responses_stream("{}".into()).await;
        assert!(
            matches!(chunks.as_slice(), [StreamChunk::RequestFailed { .. }]),
            "{chunks:?}"
        );
    }

    fn snapshot_stream(
        body: String,
    ) -> impl futures::Stream<Item = reqwest::Result<bytes::Bytes>> + Unpin {
        let body = bytes::Bytes::from(body);
        futures::stream::iter(
            (0..body.len())
                .step_by(4096)
                .map(move |start| Ok(body.slice(start..(start + 4096).min(body.len())))),
        )
    }

    async fn check_large_preterminal_snapshot(event_type: &str) {
        let large = "x".repeat(MAX_STREAM_BUFFER_BYTES + 1);
        let part = json!({"type":"output_text","text":large,"annotations":[]});
        let item = json!({"id":"msg_1","type":"message","status":"completed","role":"assistant","content":[part]});
        let arguments = json!({"content":large}).to_string();
        let tool = json!({"id":"fc_1","type":"function_call","status":"completed","call_id":"call_1","name":"write_file","arguments":arguments});
        let snapshot = match event_type {
            "response.output_text.done" | "response.reasoning_text.done" => {
                json!({"type":event_type,"item_id":"msg_1","output_index":0,"content_index":0,"text":large})
            }
            "response.reasoning_summary_text.done" => {
                json!({"type":event_type,"item_id":"rs_1","output_index":0,"summary_index":0,"text":large})
            }
            "response.reasoning_summary_part.done" => {
                json!({"type":event_type,"item_id":"rs_1","output_index":0,"summary_index":0,"part":{"type":"summary_text","text":large}})
            }
            "response.refusal.done" => {
                json!({"type":event_type,"item_id":"msg_1","output_index":0,"content_index":0,"refusal":large})
            }
            "response.content_part.done" => {
                json!({"type":event_type,"item_id":"msg_1","output_index":0,"content_index":0,"part":part})
            }
            "response.output_item.done" => json!({"type":event_type,"output_index":0,"item":item}),
            "response.function_call_arguments.done" => {
                json!({"type":event_type,"item_id":"fc_1","output_index":1,"arguments":arguments})
            }
            _ => unreachable!(),
        };
        assert!(snapshot.to_string().len() > MAX_STREAM_BUFFER_BYTES);
        let terminal = json!({"type":"response.completed","response":{"status":"completed","output":[item,tool],"usage":{"input_tokens":10,"output_tokens":20}}});
        let body = format!("data: {snapshot}\n\ndata: {terminal}\n\n");
        assert!(body.len() < MAX_PROVIDER_RESPONSE_BYTES);
        let (tx, mut rx) = tokio::sync::mpsc::channel(1);
        let response = read_responses_stream(snapshot_stream(body), &tx, None)
            .await
            .unwrap();
        assert_eq!(response.content.as_deref(), Some(large.as_str()));
        assert_eq!(response.tool_calls.len(), 1);
        assert_eq!(response.tool_calls[0].arguments["content"], large);
        assert_eq!(response.usage["output_tokens"], 20);
        assert!(
            rx.try_recv().is_err(),
            "snapshots must not emit duplicate deltas"
        );
    }

    #[tokio::test]
    async fn responses_stream_large_output_text_done() {
        check_large_preterminal_snapshot("response.output_text.done").await;
    }

    #[tokio::test]
    async fn responses_stream_large_content_part_done() {
        check_large_preterminal_snapshot("response.content_part.done").await;
    }

    #[tokio::test]
    async fn responses_stream_large_output_item_done() {
        check_large_preterminal_snapshot("response.output_item.done").await;
    }

    #[tokio::test]
    async fn responses_stream_large_function_call_arguments_done() {
        check_large_preterminal_snapshot("response.function_call_arguments.done").await;
    }

    #[tokio::test]
    async fn responses_stream_large_reasoning_text_done() {
        check_large_preterminal_snapshot("response.reasoning_text.done").await;
    }

    #[tokio::test]
    async fn responses_stream_large_reasoning_summary_text_done() {
        check_large_preterminal_snapshot("response.reasoning_summary_text.done").await;
    }

    #[tokio::test]
    async fn responses_stream_large_reasoning_summary_part_done() {
        check_large_preterminal_snapshot("response.reasoning_summary_part.done").await;
    }

    #[tokio::test]
    async fn responses_stream_large_refusal_done() {
        check_large_preterminal_snapshot("response.refusal.done").await;
    }

    #[tokio::test]
    async fn responses_stream_large_non_snapshot_events_remain_bounded() {
        let large = "x".repeat(MAX_STREAM_BUFFER_BYTES + 1);
        for event_type in [
            "response.output_text.delta",
            "response.reasoning_text.delta",
            "response.reasoning_summary_text.delta",
            "response.function_call_arguments.delta",
            "response.output_item.added",
            "response.unknown.done",
        ] {
            let event = json!({"type":event_type,"delta":large,"item":{"type":"function_call","arguments":large}});
            let (tx, mut rx) = tokio::sync::mpsc::channel(1);
            let error =
                read_responses_stream(snapshot_stream(format!("data: {event}\n\n")), &tx, None)
                    .await
                    .unwrap_err();
            assert!(
                error
                    .failure
                    .message
                    .contains("stream line exceeds size limit"),
                "{event_type}: {error:?}"
            );
            assert!(rx.try_recv().is_err());
        }
    }

    #[tokio::test]
    async fn responses_stream_large_snapshots_retain_total_cap() {
        let event = json!({"type":"response.output_text.done","text":"x".repeat(MAX_STREAM_BUFFER_BYTES + 1)});
        let body = format!("data: {event}\n\n").repeat(32);
        assert!(body.len() > MAX_PROVIDER_RESPONSE_BYTES);
        let (tx, _rx) = tokio::sync::mpsc::channel(1);
        let error = read_responses_stream(snapshot_stream(body), &tx, None)
            .await
            .unwrap_err();
        assert!(
            error.failure.message.contains("stream exceeds size limit"),
            "{error:?}"
        );
    }

    #[tokio::test]
    async fn responses_stream_allows_large_terminal_snapshots() {
        let (tx, mut rx) = tokio::sync::mpsc::channel(1);
        let fragment = |body: String| {
            let chunks: Vec<_> = body
                .as_bytes()
                .chunks(4096)
                .map(bytes::Bytes::copy_from_slice)
                .map(Ok)
                .collect();
            futures::stream::iter(chunks)
        };
        let large = "x".repeat(crate::security::MAX_STREAM_BUFFER_BYTES);
        let body = format!(
            "data: {}\n\n",
            json!({"type":"response.completed","response":{"status":"completed","output":[{"type":"message","content":[{"type":"output_text","text":large}]}]}})
        );
        let response = read_responses_stream(fragment(body), &tx, None)
            .await
            .unwrap();
        assert_eq!(response.content.as_deref(), Some(large.as_str()));
        let body = format!(
            "data: {}\n\n",
            json!({"type":"response.output_text.delta","delta":large})
        );
        assert!(read_responses_stream(fragment(body), &tx, None)
            .await
            .is_err());
        assert!(rx.try_recv().is_err());
        let oversized = bytes::Bytes::from(vec![b' '; MAX_PROVIDER_RESPONSE_BYTES + 1]);
        let result = read_responses_stream(futures::stream::iter([Ok(oversized)]), &tx, None).await;
        assert!(result
            .unwrap_err()
            .failure
            .message
            .contains("stream exceeds size limit"));
    }

    #[test]
    fn responses_never_execute_invalid_or_incomplete_tool_arguments() {
        for arguments in ["{\"path\":", "[]", "null"] {
            let response = json!({"status":"completed","output":[{"type":"function_call","call_id":"call_a","name":"write_file","arguments":arguments}]});
            assert!(OpenAIResponsesProvider::parse_response(&response).is_err());
        }
        let response = json!({"status":"incomplete","output":[{"type":"function_call","call_id":"call_a","name":"write_file","arguments":"{}"}]});
        assert!(OpenAIResponsesProvider::parse_response(&response).is_err());
    }

    #[tokio::test]
    async fn responses_stream_accepts_json_body_despite_sse_headers() {
        let body = json!({"status":"completed","output":[{"type":"message","content":[{"type":"output_text","text":"fallback"}]}]}).to_string();
        let (url, capture) = crate::test_http::serve_capture(body).await;
        let provider = OpenAIResponsesProvider::new("", Some(&url), "test", 100, 0.0).unwrap();
        let mut stream = provider.chat_stream(&[], &[]).await.unwrap();
        let mut content = None;
        while let Some(chunk) = stream.recv().await {
            match chunk {
                StreamChunk::Done { response } => content = response.content,
                StreamChunk::Error { message } => panic!("{message}"),
                _ => {}
            }
        }
        assert_eq!(content.as_deref(), Some("fallback"));
        assert_eq!(capture.await.unwrap()["stream"], true);
    }

    #[tokio::test]
    async fn responses_stream_requests_sse_and_preserves_unicode_and_tools() {
        let terminal = json!({"status":"completed","output":[
            {"type":"reasoning","summary":[{"type":"summary_text","text":"检查工具参数"}]},
            {"type":"message","content":[{"type":"output_text","text":"你好🙂"}]},
            {"type":"function_call","call_id":"call_a","name":"read_file","arguments":"{\"path\":\"中文.txt\"}"},
            {"type":"function_call","call_id":"call_b","name":"grep","arguments":"{\"pattern\":\"x\"}"}],
            "usage":{"input_tokens":10,"output_tokens":5}});
        let body = format!(
            "data: {}\r\n\r\ndata: {}\r\n\r\ndata: {}\r\n\r\ndata: {}\r\n\r\n",
            json!({"type":"response.reasoning_summary_text.delta","delta":"检查工具参数"}),
            json!({"type":"response.function_call_arguments.delta","item_id":"call_a","delta":"{\"path\":"}),
            json!({"type":"response.output_text.delta","delta":"你好🙂"}),
            json!({"type":"response.completed","response":terminal})
        );
        let (url, capture) = crate::test_http::serve_capture(body).await;
        let provider = OpenAIResponsesProvider::new("", Some(&url), "test", 100, 0.0).unwrap();
        let mut stream = provider
            .chat_stream(&[ChatMessage::user("hello")], &[])
            .await
            .unwrap();
        let mut text = String::new();
        let mut summary = String::new();
        let mut done = None;
        while let Some(chunk) = stream.recv().await {
            match chunk {
                blockcell_core::types::StreamChunk::TextDelta { delta } => text.push_str(&delta),
                StreamChunk::SummaryDelta { delta } => summary.push_str(&delta),
                blockcell_core::types::StreamChunk::Done { response } => done = Some(response),
                StreamChunk::Activity => {}
                blockcell_core::types::StreamChunk::Error { message } => panic!("{message}"),
                _ => panic!("tools must only be delivered in the completed response"),
            }
        }
        assert_eq!(capture.await.unwrap()["stream"], true);
        assert_eq!(text, "你好🙂");
        assert_eq!(summary, "检查工具参数");
        let response = done.unwrap();
        assert!(response.reasoning_content.is_none());
        assert_eq!(response.tool_calls.len(), 2);
        assert_eq!(response.tool_calls[0].arguments["path"], "中文.txt");
        assert_eq!(response.finish_reason, "tool_calls");
        assert_eq!(response.usage["input_tokens"], 10);
    }

    #[tokio::test]
    async fn responses_stream_rejects_failed_empty_or_unfinished_events() {
        for body in [
            "data: {\"type\":\"response.created\"}\n\n",
            "data: {\"type\":\"response.output_text.delta\",\"delta\":\"partial\"}\n\n",
            "data: {\"type\":\"response.failed\",\"response\":{\"status\":\"failed\"}}\n\n",
            "data: {\"type\":\"response.completed\",\"response\":{\"status\":\"completed\",\"output\":[]}}\n\n",
        ] {
            let (url, server) = crate::test_http::serve(body.to_string()).await;
            let provider = OpenAIResponsesProvider::new("", Some(&url), "test", 100, 0.0).unwrap();
            let result = provider.chat_stream(&[], &[]).await;
            let mut failed = result.is_err();
            if let Ok(mut stream) = result {
                while let Some(chunk) = stream.recv().await {
                    assert!(!matches!(chunk, blockcell_core::types::StreamChunk::Done { .. }));
                    failed |= matches!(chunk, StreamChunk::RequestFailed { .. });
                }
            }
            server.await.unwrap();
            assert!(failed);
        }
    }

    #[test]
    fn recovers_sse_terminal_response_with_text() {
        let body = concat!(
            "event: response.completed\r\n",
            "data: {\"type\":\"response.completed\",\"response\":{\"status\":\"completed\",\r\n",
            "data: \"output\":[{\"type\":\"message\",\"content\":[{\"type\":\"output_text\",\"text\":\"你好\"}]}]}}\r\n\r\n",
        );
        let result = OpenAIResponsesProvider::parse_response_body(body).unwrap();
        assert_eq!(result.content.as_deref(), Some("你好"));
    }

    #[test]
    fn empty_sse_completion_is_retryable() {
        let body = "data: {\"type\":\"response.completed\",\"response\":{\"status\":\"completed\",\"output\":[],\"usage\":{\"input_tokens\":0,\"output_tokens\":0}}}\n\n";
        assert!(matches!(
            OpenAIResponsesProvider::parse_response_body(body),
            Err(Error::ProviderFailure(failure))
                if failure.kind == blockcell_core::FailureKind::ProviderUnavailable
                    && failure.code.as_deref() == Some("empty_response")
        ));
    }

    #[test]
    fn test_build_tools() {
        let tools = vec![json!({
            "type": "function",
            "function": {
                "name": "read_file",
                "description": "Read a file",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "path": { "type": "string" }
                    }
                }
            }
        })];
        let built = OpenAIResponsesProvider::build_tools(&tools);
        assert_eq!(built.len(), 1);
        assert_eq!(built[0]["type"], "function");
        assert_eq!(built[0]["name"], "read_file");
    }

    #[test]
    fn test_parse_response_message_and_tool_call() {
        let response = json!({
            "status": "completed",
            "output": [
                {
                    "type": "message",
                    "content": [
                        { "type": "output_text", "text": "hello" }
                    ]
                },
                {
                    "type": "function_call",
                    "call_id": "call_1",
                    "name": "read_file",
                    "arguments": "{\"path\":\"/tmp/a.txt\"}"
                }
            ],
            "usage": {"input_tokens": 1, "output_tokens": 2}
        });
        let parsed = OpenAIResponsesProvider::parse_response(&response).unwrap();
        assert_eq!(parsed.content.as_deref(), Some("hello"));
        assert_eq!(parsed.tool_calls.len(), 1);
        assert_eq!(parsed.tool_calls[0].name, "read_file");
        assert_eq!(parsed.tool_calls[0].arguments["path"], "/tmp/a.txt");
        assert_eq!(parsed.finish_reason, "tool_calls");
    }

    #[test]
    fn test_build_input_for_tool_result_requires_matching_function_call() {
        let messages = vec![ChatMessage::tool_result("call_1", "done")];
        let built = OpenAIResponsesProvider::build_input(&messages);
        assert!(built.is_empty());
    }

    #[test]
    fn test_build_input_for_tool_result_after_assistant_function_call() {
        let mut assistant = ChatMessage::assistant("");
        assistant.tool_calls = Some(vec![ToolCallRequest {
            id: "call_1".to_string(),
            name: "write_file".to_string(),
            arguments: json!({"path": "./story.txt", "content": "hello"}),
            thought_signature: None,
        }]);

        let messages = vec![assistant, ChatMessage::tool_result("call_1", "done")];
        let built = OpenAIResponsesProvider::build_input(&messages);

        assert_eq!(built.len(), 2);
        assert_eq!(built[0]["type"], "function_call");
        assert_eq!(built[0]["call_id"], "call_1");
        assert_eq!(built[1]["type"], "function_call_output");
        assert_eq!(built[1]["call_id"], "call_1");
        assert_eq!(built[1]["output"], "done");
    }

    #[test]
    fn test_build_input_preserves_multimodal_parts() {
        let messages = vec![ChatMessage {
            id: None,
            role: "user".to_string(),
            content: json!([
                { "type": "text", "text": "看看这张图" },
                {
                    "type": "image_url",
                    "image_url": {
                        "url": "data:image/png;base64,abcd",
                        "detail": "high"
                    }
                }
            ]),
            reasoning_content: None,
            tool_calls: None,
            tool_call_id: None,
            name: None,
        }];
        let built = OpenAIResponsesProvider::build_input(&messages);
        assert_eq!(built.len(), 1);
        let content = built[0]["content"].as_array().unwrap();
        assert_eq!(content.len(), 2);
        assert_eq!(content[0]["type"], "input_text");
        assert_eq!(content[0]["text"], "看看这张图");
        assert_eq!(content[1]["type"], "input_image");
        assert_eq!(content[1]["image_url"], "data:image/png;base64,abcd");
        assert_eq!(content[1]["detail"], "high");
    }

    #[test]
    fn test_content_to_input_parts_plain_text_fallback() {
        let parts = OpenAIResponsesProvider::content_to_input_parts(
            "user",
            &Value::String("hello".to_string()),
        );
        assert_eq!(parts.len(), 1);
        assert_eq!(parts[0]["type"], "input_text");
        assert_eq!(parts[0]["text"], "hello");
    }

    #[test]
    fn test_assistant_text_uses_output_text() {
        let parts = OpenAIResponsesProvider::content_to_input_parts(
            "assistant",
            &Value::String("hello back".to_string()),
        );
        assert_eq!(parts.len(), 1);
        assert_eq!(parts[0]["type"], "output_text");
        assert_eq!(parts[0]["text"], "hello back");
    }

    #[test]
    fn test_assistant_tool_calls_are_top_level_items() {
        let messages = vec![ChatMessage {
            id: None,
            role: "assistant".to_string(),
            content: Value::String("".to_string()),
            reasoning_content: None,
            tool_calls: Some(vec![ToolCallRequest {
                id: "call_1".to_string(),
                name: "read_file".to_string(),
                arguments: json!({"path": "/tmp/a.txt"}),
                thought_signature: Some("sig1".to_string()),
            }]),
            tool_call_id: None,
            name: None,
        }];

        let built = OpenAIResponsesProvider::build_input(&messages);
        assert_eq!(built.len(), 1);
        assert_eq!(built[0]["type"], "function_call");
        assert_eq!(built[0]["call_id"], "call_1");
        assert_eq!(built[0]["name"], "read_file");
        assert_eq!(built[0]["arguments"], "{\"path\":\"/tmp/a.txt\"}");
        assert!(built[0].get("thought_signature").is_none());
    }

    #[test]
    fn test_responses_request_includes_temperature() {
        let request = ResponsesRequest {
            stream: None,
            model: "gpt-5.5".to_string(),
            input: Vec::new(),
            tools: Vec::new(),
            max_output_tokens: 128,
            temperature: 0.7,
            prompt_cache_key: None,
        };

        let value = serde_json::to_value(request).unwrap();
        assert_eq!(value["temperature"], 0.7);
        assert_eq!(value["max_output_tokens"], 128);
    }
}
