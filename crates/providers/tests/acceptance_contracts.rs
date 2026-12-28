//! R2 wire contracts: real protocol adapters against bounded loopback HTTP peers.
use blockcell_core::types::{ChatMessage, StreamChunk};
use blockcell_providers::{OpenAIProvider, Provider};
use serde_json::{json, Value};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

async fn peer(status: &str, body: String) -> (String, tokio::task::JoinHandle<Value>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let status = status.to_owned();
    let task = tokio::spawn(async move {
        tokio::time::timeout(Duration::from_secs(8), async {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut raw = Vec::new();
            let mut buffer = [0; 2048];
            let (start, len) = loop {
                let n = socket.read(&mut buffer).await.unwrap();
                assert_ne!(n, 0, "request ended early");
                raw.extend_from_slice(&buffer[..n]);
                assert!(raw.len() < 128 * 1024);
                if let Some(end) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                    let headers = String::from_utf8_lossy(&raw[..end]);
                    assert!(headers.starts_with("POST /chat/completions HTTP/1.1"));
                    let len = headers.lines().find_map(|line| {
                        let (key, value) = line.split_once(':')?;
                        key.eq_ignore_ascii_case("content-length")
                            .then(|| value.trim().parse::<usize>().unwrap())
                    }).unwrap();
                    if raw.len() >= end + 4 + len { break (end + 4, len); }
                }
            };
            let request = serde_json::from_slice(&raw[start..start + len]).unwrap();
            let headers = format!("HTTP/1.1 {status}\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nRetry-After: 2\r\nConnection: close\r\n\r\n", body.len());
            socket.write_all(headers.as_bytes()).await.unwrap();
            socket.write_all(body.as_bytes()).await.unwrap();
            socket.shutdown().await.unwrap();
            // A successful response must not trigger a second paid request.
            assert!(tokio::time::timeout(Duration::from_millis(100), listener.accept()).await.is_err(), "unexpected retry/fallback HTTP request");
            request
        }).await.expect("wire fixture deadline")
    });
    (base, task)
}

fn tools() -> Vec<Value> {
    vec![
        json!({"type":"function","function":{"name":"lookup","description":"Lookup a key","parameters":{"type":"object","properties":{"key":{"type":"string"}},"required":["key"]}}}),
    ]
}

fn messages() -> Vec<ChatMessage> {
    serde_json::from_value(json!([
        {"role":"system","content":"Contract 系统"},
        {"role":"user","content":"lookup"},
        {"role":"assistant","content":"","tool_calls":[{"id":"prior-call","name":"lookup","arguments":{"key":"old"}}]},
        {"role":"tool","tool_call_id":"prior-call","content":"result:旧值"}
    ])).unwrap()
}

fn assert_request(request: &Value, stream: bool) {
    assert_eq!(request["model"], "contract-model");
    assert_eq!(request["max_tokens"], 128);
    assert_eq!(request["temperature"], 0.25);
    assert_eq!(request["tools"], json!(tools()));
    assert_eq!(request["tool_choice"], "auto");
    assert_eq!(
        request["messages"],
        serde_json::to_value(messages()).unwrap()
    );
    if stream {
        assert_eq!(request["stream"], true);
        assert_eq!(request["stream_options"]["include_usage"], true);
    }
}

fn assert_response(response: &blockcell_core::types::LLMResponse) {
    assert_eq!(response.content.as_deref(), Some("你好"));
    assert_eq!(response.finish_reason, "tool_calls");
    assert_eq!(response.tool_calls.len(), 1);
    assert_eq!(response.tool_calls[0].id, "next-call");
    assert_eq!(response.tool_calls[0].name, "lookup");
    assert_eq!(response.tool_calls[0].arguments, json!({"key":"新"}));
    assert_eq!(response.usage["prompt_tokens"], 11);
    assert_eq!(response.usage["completion_tokens"], 7);
    assert_eq!(response.usage["total_tokens"], 18);
}

#[tokio::test]
async fn nonstream_request_tool_result_and_usage_match_fixed_wire_contract() {
    let body = json!({"choices":[{"message":{"role":"assistant","content":"你好","tool_calls":[{"id":"next-call","type":"function","function":{"name":"lookup","arguments":"{\"key\":\"新\"}"}}]},"finish_reason":"tool_calls"}],"usage":{"prompt_tokens":11,"completion_tokens":7,"total_tokens":18}}).to_string();
    let (base, task) = peer("200 OK", body).await;
    let provider =
        OpenAIProvider::new("fixture", Some(&base), "contract-model", 128, 0.25).unwrap();
    let response = provider.chat(&messages(), &tools()).await.unwrap();
    assert_response(&response);
    assert_request(&task.await.unwrap(), false);
}

#[tokio::test]
async fn stream_matches_nonstream_tool_result_and_emits_one_terminal_usage() {
    let events = [
        json!({"choices":[{"delta":{"content":"你好","tool_calls":[{"index":0,"id":"next-call","type":"function","function":{"name":"lookup","arguments":"{\"key\":"}}]}}]}),
        json!({"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"\"新\"}"}}]},"finish_reason":"tool_calls"}]}),
        json!({"choices":[],"usage":{"prompt_tokens":11,"completion_tokens":7,"total_tokens":18}}),
    ];
    let body = events
        .iter()
        .map(|event| format!("data: {event}\n\n"))
        .collect::<String>()
        + "data: [DONE]\n\n";
    let (base, task) = peer("200 OK", body).await;
    let provider =
        OpenAIProvider::new("fixture", Some(&base), "contract-model", 128, 0.25).unwrap();
    let mut rx = provider.chat_stream(&messages(), &tools()).await.unwrap();
    let (mut terminal, mut text, mut starts) = (0, String::new(), Vec::new());
    tokio::time::timeout(Duration::from_secs(8), async {
        while let Some(chunk) = rx.recv().await {
            match chunk {
                StreamChunk::Done { response } => {
                    terminal += 1;
                    assert_response(&response);
                }
                StreamChunk::Error { message } => panic!("{message}"),
                StreamChunk::TextDelta { delta } => text.push_str(&delta),
                StreamChunk::ToolCallStart { id, name, .. } => starts.push((id, name)),
                _ => {}
            }
        }
    })
    .await
    .unwrap();
    assert_eq!(
        terminal, 1,
        "usage is owned by the unique terminal response"
    );
    assert_eq!(text, "你好");
    assert_eq!(starts, vec![("next-call".into(), "lookup".into())]);
    assert_request(&task.await.unwrap(), true);
}

#[tokio::test]
async fn rate_limit_is_reported_once_without_hidden_protocol_retry() {
    let (base, task) = peer("429 Too Many Requests", "quota exceeded".into()).await;
    let provider =
        OpenAIProvider::new("fixture", Some(&base), "contract-model", 128, 0.25).unwrap();
    let error = provider.chat(&messages(), &tools()).await.unwrap_err();
    assert_eq!(
        blockcell_providers::ProviderPool::classify_failure(&error),
        blockcell_providers::CallResult::RateLimit
    );
    let blockcell_core::Error::ProviderFailure(failure) = error else {
        panic!("HTTP failure lost its structured classification");
    };
    assert_eq!(failure.status, Some(429));
    assert_eq!(failure.retry_after_ms, Some(2000));
    assert_request(&task.await.unwrap(), false);
}
