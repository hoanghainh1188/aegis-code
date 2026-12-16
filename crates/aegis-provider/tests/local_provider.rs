use aegis_provider::{
    CachePlan, ContentBlock, LocalModelProvider, LocalProtocol, Message, ModelProvider, Request,
    StopReason,
};
use serde_json::json;
use wiremock::matchers::{body_partial_json, header, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn test_request() -> Request {
    Request {
        model: "qwen2.5-coder-32b".into(),
        max_tokens: 2048,
        effort: None,
        system: vec!["You are an expert coder.".into()],
        tools: vec![],
        messages: vec![Message::user_text("Fix issue in parser.rs")],
        cache: CachePlan::default(),
    }
}

#[tokio::test]
async fn openai_protocol_sends_chat_completions_and_decodes_response() {
    let server = MockServer::start().await;

    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .and(header("authorization", "Bearer test-local-key"))
        .and(body_partial_json(json!({
            "model": "qwen2.5-coder-32b",
            "messages": [
                {
                    "role": "system",
                    "content": "You are an expert coder."
                },
                {
                    "role": "user",
                    "content": "Fix issue in parser.rs"
                }
            ]
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": "chatcmpl-local-42",
            "object": "chat.completion",
            "model": "qwen2.5-coder-32b",
            "choices": [
                {
                    "index": 0,
                    "message": {
                        "role": "assistant",
                        "content": "Here is the fix for parser.rs"
                    },
                    "finish_reason": "stop"
                }
            ],
            "usage": {
                "prompt_tokens": 120,
                "completion_tokens": 45,
                "total_tokens": 165
            }
        })))
        .expect(1)
        .mount(&server)
        .await;

    let provider = LocalModelProvider::new(
        server.uri(),
        Some("test-local-key".into()),
        LocalProtocol::OpenAi,
    )
    .unwrap();

    let response = provider.send(&test_request()).await.unwrap();

    assert_eq!(response.id, "chatcmpl-local-42");
    assert_eq!(response.model, "qwen2.5-coder-32b");
    assert_eq!(response.stop_reason, Some(StopReason::EndTurn));
    assert_eq!(
        response.content,
        vec![ContentBlock::text("Here is the fix for parser.rs")]
    );
    assert_eq!(response.usage.input_tokens, 120);
    assert_eq!(response.usage.output_tokens, 45);
}

#[tokio::test]
async fn openai_protocol_handles_tool_use_and_tool_results() {
    let server = MockServer::start().await;

    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": "chatcmpl-tool-call",
            "object": "chat.completion",
            "model": "qwen2.5-coder-32b",
            "choices": [
                {
                    "index": 0,
                    "message": {
                        "role": "assistant",
                        "content": null,
                        "tool_calls": [
                            {
                                "id": "call_123",
                                "type": "function",
                                "function": {
                                    "name": "search_symbol",
                                    "arguments": "{\"query\":\"Parser\"}"
                                }
                            }
                        ]
                    },
                    "finish_reason": "tool_calls"
                }
            ],
            "usage": {
                "prompt_tokens": 200,
                "completion_tokens": 30
            }
        })))
        .expect(1)
        .mount(&server)
        .await;

    let provider = LocalModelProvider::new(server.uri(), None, LocalProtocol::OpenAi).unwrap();
    let response = provider.send(&test_request()).await.unwrap();

    assert_eq!(response.stop_reason, Some(StopReason::ToolUse));
    assert_eq!(
        response.content,
        vec![ContentBlock::ToolUse {
            id: "call_123".into(),
            name: "search_symbol".into(),
            input: json!({"query": "Parser"}),
        }]
    );
}

#[tokio::test]
async fn anthropic_protocol_delegates_to_claude_messages_endpoint() {
    let server = MockServer::start().await;

    Mock::given(method("POST"))
        .and(path("/v1/messages"))
        .and(header("x-api-key", "local-anthropic-key"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": "msg_local_1",
            "type": "message",
            "role": "assistant",
            "model": "qwen2.5-coder-32b",
            "content": [
                {
                    "type": "text",
                    "text": "Fixed via Anthropic Messages endpoint."
                }
            ],
            "stop_reason": "end_turn",
            "usage": {
                "input_tokens": 100,
                "output_tokens": 20
            }
        })))
        .expect(1)
        .mount(&server)
        .await;

    let provider = LocalModelProvider::new(
        server.uri(),
        Some("local-anthropic-key".into()),
        LocalProtocol::Anthropic,
    )
    .unwrap();

    let response = provider.send(&test_request()).await.unwrap();
    assert_eq!(response.id, "msg_local_1");
    assert_eq!(response.stop_reason, Some(StopReason::EndTurn));
    assert_eq!(
        response.content,
        vec![ContentBlock::text("Fixed via Anthropic Messages endpoint.")]
    );
}

fn reply(usage: serde_json::Value) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(json!({
        "id": "chatcmpl-local",
        "model": "qwen2.5-coder-32b",
        "choices": [
            {
                "index": 0,
                "message": { "role": "assistant", "content": "ok" },
                "finish_reason": "stop"
            }
        ],
        "usage": usage
    }))
}

// #222: OpenAI counts cached tokens in `prompt_tokens`; `input_tokens` is
// only the uncached rest, as with the Messages API.
#[tokio::test]
async fn openai_protocol_does_not_count_cached_tokens_as_input_too() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(reply(json!({
            "prompt_tokens": 1000,
            "completion_tokens": 50,
            "prompt_tokens_details": { "cached_tokens": 800 }
        })))
        .expect(1)
        .mount(&server)
        .await;

    let provider = LocalModelProvider::new(server.uri(), None, LocalProtocol::OpenAi).unwrap();
    let usage = provider.send(&test_request()).await.unwrap().usage;

    assert_eq!(usage.input_tokens, 200);
    assert_eq!(usage.cache_read_input_tokens, 800);
    assert_eq!(usage.output_tokens, 50);
}

// #222: a `tool` message has no error flag, so a failed call says so in
// its text.
#[tokio::test]
async fn openai_protocol_marks_failed_tool_results() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(reply(
            json!({ "prompt_tokens": 10, "completion_tokens": 1 }),
        ))
        .expect(1)
        .mount(&server)
        .await;

    let mut request = test_request();
    request.messages.push(Message::assistant(vec![
        ContentBlock::ToolUse {
            id: "call_ok".into(),
            name: "open".into(),
            input: json!({ "file": "parser.rs" }),
        },
        ContentBlock::ToolUse {
            id: "call_bad".into(),
            name: "open".into(),
            input: json!({ "file": "missing.rs" }),
        },
    ]));
    request.messages.push(Message::user(vec![
        ContentBlock::ToolResult {
            tool_use_id: "call_ok".into(),
            content: "fn parse() {}".into(),
            is_error: false,
        },
        ContentBlock::ToolResult {
            tool_use_id: "call_bad".into(),
            content: "no such file: missing.rs".into(),
            is_error: true,
        },
    ]));

    let provider = LocalModelProvider::new(server.uri(), None, LocalProtocol::OpenAi).unwrap();
    provider.send(&request).await.unwrap();

    let sent = server.received_requests().await.unwrap();
    let body: serde_json::Value = serde_json::from_slice(&sent[0].body).unwrap();
    let tools: Vec<_> = body["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|m| m["role"] == "tool")
        .map(|m| {
            (
                m["tool_call_id"].as_str().unwrap(),
                m["content"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        tools,
        [
            ("call_ok", "fn parse() {}"),
            ("call_bad", "Error: no such file: missing.rs"),
        ]
    );
}

/// #871: printed with `{:?}`, the provider keeps its API key to itself,
/// over either protocol.
#[test]
fn debug_output_leaves_the_api_key_out() {
    for protocol in [LocalProtocol::OpenAi, LocalProtocol::Anthropic] {
        let provider = LocalModelProvider::new(
            "http://127.0.0.1:8080",
            Some("local-sekret-871".into()),
            protocol,
        )
        .unwrap();
        let printed = format!("{provider:?}");
        assert!(!printed.contains("local-sekret-871"), "{printed}");
        assert!(printed.contains("<redacted>"), "{printed}");
    }
}
