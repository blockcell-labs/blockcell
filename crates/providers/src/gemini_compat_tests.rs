use crate::{create_provider, test_http, Provider};
use blockcell_core::config::{provider_preset, ApiType};
use blockcell_core::types::{ChatMessage, LLMResponse, StreamChunk};
use blockcell_core::Config;
use serde_json::{json, Value};
use std::time::Duration;

const MODEL: &str = "gemini-compat-fixture";
const BASE: &str = "https://generativelanguage.googleapis.com/v1beta/openai";

#[test]
fn gemini_defaults_to_openai_compatibility() {
    let preset = provider_preset("gemini").unwrap();
    assert_eq!(preset.api_type, ApiType::OpenAI);
    assert_eq!(preset.api_base, BASE);
    let config = Config::default();
    assert_eq!(config.providers["gemini"].api_type, ApiType::OpenAI);
    assert_eq!(config.providers["gemini"].api_base.as_deref(), Some(BASE));
}

pub(crate) fn local_provider(origin: &str) -> Box<dyn Provider> {
    let mut config = Config::default();
    let gemini = config.providers.get_mut("gemini").unwrap();
    let base = gemini.api_base.as_deref().unwrap();
    assert_eq!(base, BASE);
    let path = base
        .strip_prefix("https://generativelanguage.googleapis.com")
        .unwrap();
    gemini.api_base = Some(format!("{origin}{path}"));
    gemini.api_key = "gemini-fixture".into();
    gemini.proxy = Some(String::new());
    create_provider(&config, &format!("gemini/{MODEL}"), None).unwrap()
}

fn check_request((headers, body): (String, Value), tools: &[Value], stream: bool) -> Value {
    assert_eq!(
        headers.lines().next(),
        Some("POST /v1beta/openai/chat/completions HTTP/1.1")
    );
    assert!(headers
        .lines()
        .any(|line| line.eq_ignore_ascii_case("authorization: Bearer gemini-fixture")));
    assert!(!headers.to_ascii_lowercase().contains("x-goog-api-key:"));
    assert_eq!(body["model"], MODEL);
    assert_eq!(body["tools"].as_array().unwrap().as_slice(), tools);
    assert_eq!(body["tool_choice"], "auto");
    assert_eq!(body["stream"].as_bool().unwrap_or(false), stream);
    if stream {
        assert_eq!(body["stream_options"]["include_usage"], true);
    }
    assert!(body.get("contents").is_none());
    assert!(body.get("generationConfig").is_none());
    body
}

async fn chat(
    provider: &dyn Provider,
    messages: &[ChatMessage],
    tools: &[Value],
    stream: bool,
) -> LLMResponse {
    if !stream {
        return provider.chat(messages, tools).await.unwrap();
    }
    let mut stream = provider.chat_stream(messages, tools).await.unwrap();
    let mut text = String::new();
    loop {
        match tokio::time::timeout(Duration::from_secs(5), stream.recv())
            .await
            .unwrap()
            .expect("missing Done")
        {
            StreamChunk::TextDelta { delta } => text.push_str(&delta),
            StreamChunk::Done { response } => {
                assert_eq!(text, response.content.as_deref().unwrap_or_default());
                return response;
            }
            StreamChunk::Error { message } => panic!("{message}"),
            _ => {}
        }
    }
}

#[tokio::test]
async fn gemini_chat_tool_signature_round_trips_into_next_request() {
    signed_tool_round_trip(false).await;
}

#[tokio::test]
async fn gemini_streamed_tool_signature_survives_argument_deltas_and_replay() {
    signed_tool_round_trip(true).await;
}

async fn signed_tool_round_trip(stream: bool) {
    let tools = [json!({"type":"function","function":{
        "name":"lookup","parameters":{"type":"object","properties":{"code":{"type":"string"}},"required":["code"]}
    }})];
    let parts = json!([
        {"type":"text","text":"Look up the code in this image"},
        {"type":"image_url","image_url":{"url":"data:image/png;base64,iVBORw0KGgo="}}
    ]);
    let mut messages = vec![
        ChatMessage::system("Read labels"),
        ChatMessage {
            content: parts.clone(),
            ..ChatMessage::user("")
        },
    ];
    let signature = "AbCd+/42Ef==";
    let call = json!({
        "id":"call_42","type":"function",
        "function":{"name":"lookup","arguments":r#"{"code":"A1"}"#},
        "extra_content":{"google":{"thought_signature":signature}}
    });
    let usage = json!({"prompt_tokens":17,"completion_tokens":5,"total_tokens":22});
    let body = if stream {
        let mut first = call.clone();
        first["index"] = json!(0);
        first["function"]["arguments"] = json!("{\"code\":");
        let last = json!({"index":0,"function":{"arguments":"\"A1\"}"}});
        format!(
            "data: {}\n\ndata: {}\n\ndata: {}\n\ndata: [DONE]\n\n",
            json!({"choices":[{"delta":{"tool_calls":[first]}}]}),
            json!({"choices":[{"delta":{"tool_calls":[last]},"finish_reason":"tool_calls"}]}),
            json!({"choices":[],"usage":usage})
        )
    } else {
        json!({
            "choices":[{"message":{"role":"assistant","content":null,"tool_calls":[call]},"finish_reason":"tool_calls"}],
            "usage":usage
        }).to_string()
    };
    let (origin, capture) = test_http::serve_request(body).await;
    let provider = local_provider(&origin);
    let response = chat(provider.as_ref(), &messages, &tools, stream).await;
    let request = check_request(capture.await.unwrap(), &tools, stream);
    assert_eq!(request["messages"][0]["role"], "system");
    assert_eq!(request["messages"][0]["content"], "Read labels");
    assert_eq!(request["messages"][1]["role"], "user");
    assert_eq!(request["messages"][1]["content"], parts);
    assert_eq!(response.usage, usage);
    assert_eq!(response.finish_reason, "tool_calls");
    assert_eq!(response.tool_calls.len(), 1);
    let tool = &response.tool_calls[0];
    assert_eq!(tool.id, "call_42");
    assert_eq!(tool.name, "lookup");
    assert_eq!(tool.arguments, json!({"code":"A1"}));
    assert_eq!(tool.thought_signature.as_deref(), Some(signature));
    let restored: blockcell_core::types::ToolCallRequest =
        serde_json::from_value(json!(tool)).unwrap();
    assert_eq!(restored.thought_signature.as_deref(), Some(signature));
    let result = ChatMessage::tool_result(&tool.id, "blue");
    messages.push(ChatMessage {
        tool_calls: Some(response.tool_calls),
        ..ChatMessage::assistant("")
    });
    messages.push(result);

    let usage = json!({"prompt_tokens":29,"completion_tokens":2,"total_tokens":31,"prompt_tokens_details":{"cached_tokens":8}});
    let body = if stream {
        format!(
            "data: {}\n\ndata: {}\n\ndata: {}\n\ndata: [DONE]\n\n",
            json!({"choices":[{"delta":{"content":"蓝"}}]}),
            json!({"choices":[{"delta":{"content":"色"},"finish_reason":"stop"}]}),
            json!({"choices":[],"usage":usage})
        )
    } else {
        json!({
            "choices":[{"message":{"role":"assistant","content":"蓝色"},"finish_reason":"stop"}],
            "usage":usage
        })
        .to_string()
    };
    let (origin, capture) = test_http::serve_request(body).await;
    let provider = local_provider(&origin);
    let answer = chat(provider.as_ref(), &messages, &tools, stream).await;
    let request = check_request(capture.await.unwrap(), &tools, stream);
    let history = request["messages"].as_array().unwrap();
    assert_eq!(history.len(), 4);
    assert_eq!(history[1]["content"], parts);
    assert_eq!(history[2]["role"], "assistant");
    assert_eq!(
        history[2]["tool_calls"][0]["extra_content"]["google"]["thought_signature"],
        signature
    );
    assert_eq!(history[2]["tool_calls"], json!([call]));
    assert_eq!(history[3]["role"], "tool");
    assert_eq!(history[3]["tool_call_id"], "call_42");
    assert_eq!(history[3]["content"], "blue");
    assert_eq!(answer.content.as_deref(), Some("蓝色"));
    assert_eq!(answer.finish_reason, "stop");
    assert_eq!(answer.usage["prompt_tokens"], 29);
    assert_eq!(answer.usage["completion_tokens"], 2);
    assert_eq!(answer.usage["total_tokens"], 31);
    assert_eq!(answer.usage["cache_read_input_tokens"], 8);
}
