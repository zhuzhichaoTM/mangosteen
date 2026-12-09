use super::*;
use crate::openai::{ChatMessage, FinishReason, SamplingParams, SingleResponseParams, Usage};

fn target() -> BackendTarget {
    BackendTarget {
        host: "127.0.0.1".into(),
        port: 11435,
        model_id: "qwen2.5-7b-instruct:q4_k_m".into(),
        origin_label: "本地算力".into(),
        api_key: None,
        tls: false,
        tls_cert_path: None,
    }
}

fn chat_req(model: &str) -> ChatRequest {
    ChatRequest {
        model: model.into(),
        messages: vec![ChatMessage::user("hi")],
        stream: false,
        sampling: SamplingParams::default(),
        extra: Default::default(),
    }
}

#[test]
fn auto_model_is_replaced() {
    let n = normalize_chat(chat_req("auto"), &target()).unwrap();
    assert_eq!(n.model, "qwen2.5-7b-instruct:q4_k_m");
}

#[test]
fn empty_model_is_treated_as_auto() {
    let n = normalize_chat(chat_req("  "), &target()).unwrap();
    assert_eq!(n.model, "qwen2.5-7b-instruct:q4_k_m");
}

#[test]
fn explicit_model_is_preserved() {
    let n = normalize_chat(chat_req("my-own-model"), &target()).unwrap();
    assert_eq!(n.model, "my-own-model", "上层指定的模型名不应被改写");
}

#[test]
fn normalization_preserves_unknown_fields() {
    let mut r = chat_req("auto");
    r.extra.insert("logprobs".into(), serde_json::json!(true));
    r.extra.insert("custom".into(), serde_json::json!({"k": 1}));
    let n = normalize_chat(r, &target()).unwrap();
    assert_eq!(n.extra.get("logprobs").unwrap(), &serde_json::json!(true));
    assert_eq!(n.extra.get("custom").unwrap()["k"], 1);
}

#[test]
fn normalization_validates_sampling() {
    let mut r = chat_req("auto");
    r.sampling.temperature = Some(9.0);
    let e = normalize_chat(r, &target()).unwrap_err();
    assert!(matches!(e, MnError::BadRequest { .. }));
    assert!(e.to_string().contains("temperature"));
}

#[test]
fn empty_messages_rejected() {
    let mut r = chat_req("auto");
    r.messages.clear();
    assert!(normalize_chat(r, &target()).is_err());
}

#[test]
fn completion_normalization() {
    let r = CompletionRequest {
        model: "auto".into(),
        prompt: "hello".into(),
        stream: false,
        sampling: SamplingParams::default(),
        extra: Default::default(),
    };
    let n = normalize_completion(r, &target()).unwrap();
    assert_eq!(n.model, "qwen2.5-7b-instruct:q4_k_m");
}

#[test]
fn embedding_normalization_rejects_blank_input() {
    let r = EmbeddingRequest {
        model: "auto".into(),
        input: crate::openai::EmbeddingInput::Multiple(vec!["  ".into(), "".into()]),
    };
    assert!(normalize_embedding(r, &target()).is_err());

    let ok = EmbeddingRequest {
        model: "auto".into(),
        input: crate::openai::EmbeddingInput::Single("text".into()),
    };
    assert_eq!(
        normalize_embedding(ok, &target()).unwrap().model,
        "qwen2.5-7b-instruct:q4_k_m"
    );
}

#[test]
fn backend_target_urls() {
    let t = target();
    assert_eq!(t.base_url(), "http://127.0.0.1:11435");
    assert_eq!(t.openai_base_url(), "http://127.0.0.1:11435/v1");
    assert_eq!(
        t.url_for("/v1/chat/completions"),
        "http://127.0.0.1:11435/v1/chat/completions"
    );
    assert_eq!(
        t.url_for("chat/completions"),
        "http://127.0.0.1:11435/v1/chat/completions"
    );
}

#[test]
fn model_list_marks_origin() {
    let l = build_model_list(
        &[
            ("qwen2.5-7b:q4_k_m".into(), "local".into()),
            ("qwen2.5-32b:q4_k_m".into(), "cloud:autodl".into()),
        ],
        1_700_000_000,
    );
    assert_eq!(l.data.len(), 2);
    assert_eq!(l.data[0].owned_by, "local");
    assert_eq!(l.data[1].owned_by, "cloud:autodl");
    assert_eq!(l.object, "list");
}

#[test]
fn parses_valid_chat_response() {
    let r = ChatResponse::single(SingleResponseParams {
        id: "id1".to_string(),
        model: "m".to_string(),
        created: 0,
        content: "hello".to_string(),
        finish_reason: FinishReason::Stop,
        usage: Usage::new(3, 1),
    });
    let body = serde_json::to_string(&r).unwrap();
    let parsed = parse_chat_response(&body, 200).unwrap();
    assert_eq!(parsed.choices[0].message.content, "hello");
}

#[test]
fn upstream_error_is_normalized() {
    let body = r#"{"error":{"message":"context length exceeded","type":"invalid_request_error"}}"#;
    let e = parse_chat_response(body, 400).unwrap_err();
    let msg = e.to_string();
    assert!(msg.contains("context length exceeded"), "got {msg}");
    assert!(msg.contains("400"), "got {msg}");
    assert!(e.is_retryable(), "上游错误应可重试/降级");
}

#[test]
fn upstream_error_without_json_falls_back_to_body() {
    let e = parse_chat_response("gateway timeout", 504).unwrap_err();
    assert!(e.to_string().contains("gateway timeout"));
}

#[test]
fn malformed_success_body_is_reported() {
    let e = parse_chat_response("<html>", 200).unwrap_err();
    assert!(e.to_string().contains("不是合法"), "got {e}");
}

#[test]
fn embedding_response_parsing_and_errors() {
    let ok = r#"{"object":"list","data":[{"object":"embedding","embedding":[0.1],"index":0}],"model":"m","usage":{"prompt_tokens":1,"completion_tokens":0,"total_tokens":1}}"#;
    assert!(parse_embedding_response(ok, 200).is_ok());
    assert!(parse_embedding_response("{}", 500).is_err());
}

#[test]
fn error_payload_maps_status() {
    let (code, body) = error_payload(&MnError::bad_request("x"));
    assert_eq!(code, 400);
    assert_eq!(body.error.kind, "invalid_request_error");

    let (code, _) = error_payload(&MnError::ModelNotFound {
        path: std::path::PathBuf::from("/m"),
    });
    assert_eq!(code, 400);

    let (code, _) = error_payload(&MnError::InsufficientLocalResource { detail: "x".into() });
    assert_eq!(code, 503);
}

#[test]
fn request_ids_are_unique_and_prefixed() {
    let a = new_request_id("chatcmpl", 1);
    let b = new_request_id("chatcmpl", 2);
    assert!(a.starts_with("chatcmpl-"));
    assert_ne!(a, b);
}

/* ---- Anthropic 协议适配 ---- */

fn anthropic_req(
    system: Option<serde_json::Value>,
    messages: Vec<serde_json::Value>,
) -> crate::anthropic::MessagesRequest {
    crate::anthropic::MessagesRequest {
        model: "claude-3".to_string(),
        messages: messages
            .into_iter()
            .map(|m| serde_json::from_value(m).unwrap())
            .collect(),
        system,
        max_tokens: 64,
        stream: false,
        temperature: None,
        top_p: None,
        stop_sequences: None,
        metadata: None,
        extra: Default::default(),
    }
}

fn event_types(frames: &[String]) -> Vec<String> {
    frames
        .iter()
        .flat_map(|f| {
            f.lines()
                .filter_map(|l| l.strip_prefix("event: ").map(str::to_string))
                .collect::<Vec<_>>()
        })
        .collect()
}

#[test]
fn system_text_handles_string_and_array() {
    let arr = serde_json::json!([
        {"type": "text", "text": "a"},
        {"type": "text", "text": "b"}
    ]);
    assert_eq!(system_text(&Some(arr)), "a\nb");
    assert_eq!(system_text(&Some(serde_json::json!("solo"))), "solo");
    assert_eq!(system_text(&None), "");
}

/// Anthropic image / tool_result 块 → OpenAI 多模态内容（P0 适配）。
#[test]
fn anthropic_image_and_tool_result_blocks_translate() {
    // user：text + image(base64) → OpenAI content 块数组
    let req = anthropic_req(
        None,
        vec![serde_json::json!({
            "role": "user",
            "content": [
                {"type": "text", "text": "这是什么图？"},
                {"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": "AAA"}}
            ]
        })],
    );
    let out = normalize_anthropic_to_openai(&req, &target()).unwrap();
    let content = out.messages[0].content.as_array().unwrap();
    assert_eq!(content[0]["type"], "text");
    assert_eq!(content[1]["type"], "image_url");
    assert_eq!(content[1]["image_url"]["url"], "data:image/png;base64,AAA");

    // tool_result is_error 字符串 → role:tool + [错误] 前缀
    let req2 = anthropic_req(
        None,
        vec![
            serde_json::json!({"role": "assistant", "content": [
                {"type": "tool_use", "id": "t1", "name": "Bash", "input": {}}
            ]}),
            serde_json::json!({"role": "user", "content": [
                {"type": "tool_result", "tool_use_id": "t1", "is_error": true, "content": "boom"}
            ]}),
        ],
    );
    let out2 = normalize_anthropic_to_openai(&req2, &target()).unwrap();
    let tool_msg = out2
        .messages
        .iter()
        .find(|m| m.role == crate::openai::Role::Tool)
        .unwrap();
    assert_eq!(tool_msg.tool_call_id.as_deref(), Some("t1"));
    assert_eq!(tool_msg.content_text(), "[错误] boom");

    // tool_result 数组 content（无 is_error）→ 原样数组透传
    let req3 = anthropic_req(
        None,
        vec![
            serde_json::json!({"role": "assistant", "content": [
                {"type": "tool_use", "id": "t2", "name": "Read", "input": {}}
            ]}),
            serde_json::json!({"role": "user", "content": [
                {"type": "tool_result", "tool_use_id": "t2", "content": [
                    {"type": "text", "text": "file-body"}
                ]}
            ]}),
        ],
    );
    let out3 = normalize_anthropic_to_openai(&req3, &target()).unwrap();
    let tool_msg3 = out3
        .messages
        .iter()
        .find(|m| m.role == crate::openai::Role::Tool)
        .unwrap();
    assert_eq!(tool_msg3.content_text(), "file-body");
}

/// Anthropic thinking → reasoning_effort 适配（Claude Code 简单问答提速）。
#[test]
fn anthropic_thinking_maps_to_reasoning_effort() {
    let base = anthropic_req(
        None,
        vec![serde_json::json!({"role": "user", "content": "hi"})],
    );

    // 缺省 thinking（Anthropic 默认 disabled）→ low
    let out = normalize_anthropic_to_openai(&base, &target()).unwrap();
    assert_eq!(out.sampling.reasoning_effort.as_deref(), Some("low"));

    // disabled → low
    let mut req = base.clone();
    req.extra
        .insert("thinking".into(), serde_json::json!({"type": "disabled"}));
    let out = normalize_anthropic_to_openai(&req, &target()).unwrap();
    assert_eq!(out.sampling.reasoning_effort.as_deref(), Some("low"));

    // enabled + 预算分档
    for (budget, want) in [(2000u64, "low"), (8000, "medium"), (32000, "xhigh")] {
        let mut req = base.clone();
        req.extra.insert(
            "thinking".into(),
            serde_json::json!({"type": "enabled", "budget_tokens": budget}),
        );
        let out = normalize_anthropic_to_openai(&req, &target()).unwrap();
        assert_eq!(
            out.sampling.reasoning_effort.as_deref(),
            Some(want),
            "budget {budget}"
        );
    }
}

#[test]
fn anthropic_tools_map_to_openai() {
    let mut req = anthropic_req(
        None,
        vec![serde_json::json!({"role": "user", "content": "hi"})],
    );
    req.extra.insert(
        "tools".into(),
        serde_json::json!([
            {"name": "get_time", "description": "d", "input_schema": {"type": "object"}}
        ]),
    );
    let out = normalize_anthropic_to_openai(&req, &target()).unwrap();
    let tools = out.extra.get("tools").unwrap().as_array().unwrap();
    assert_eq!(tools[0]["type"], "function");
    assert_eq!(tools[0]["function"]["name"], "get_time");
    assert_eq!(tools[0]["function"]["parameters"]["type"], "object");
}

#[test]
fn anthropic_tool_choice_maps() {
    let mut req = anthropic_req(
        None,
        vec![serde_json::json!({"role": "user", "content": "hi"})],
    );
    req.extra
        .insert("tool_choice".into(), serde_json::json!({"type": "any"}));
    let out = normalize_anthropic_to_openai(&req, &target()).unwrap();
    assert_eq!(out.extra.get("tool_choice").unwrap(), "required");

    req.extra.insert(
        "tool_choice".into(),
        serde_json::json!({"type": "tool", "name": "get_time"}),
    );
    let out = normalize_anthropic_to_openai(&req, &target()).unwrap();
    assert_eq!(out.extra["tool_choice"]["function"]["name"], "get_time");
}

#[test]
fn anthropic_tool_use_and_result_convert() {
    let messages = vec![
        serde_json::json!({"role": "user", "content": "run ls"}),
        serde_json::json!({
            "role": "assistant",
            "content": [{"type": "tool_use", "id": "t1", "name": "Bash", "input": {"cmd": "ls"}}]
        }),
        serde_json::json!({
            "role": "user",
            "content": [{"type": "tool_result", "tool_use_id": "t1", "content": "file.txt"}]
        }),
    ];
    let req = anthropic_req(None, messages);
    let out = normalize_anthropic_to_openai(&req, &target()).unwrap();

    let assistant = out
        .messages
        .iter()
        .find(|m| m.role == crate::openai::Role::Assistant)
        .unwrap();
    let tc = assistant.tool_calls.as_ref().unwrap();
    assert_eq!(tc[0].id, "t1");
    assert_eq!(tc[0].function.name, "Bash");
    assert_eq!(tc[0].function.arguments, r#"{"cmd":"ls"}"#);

    let tool_msg = out
        .messages
        .iter()
        .find(|m| m.role == crate::openai::Role::Tool)
        .unwrap();
    assert_eq!(tool_msg.tool_call_id.as_deref(), Some("t1"));
    assert_eq!(tool_msg.content, "file.txt");
}

#[test]
fn openai_tool_calls_to_anthropic_response() {
    let body = serde_json::json!({
        "choices": [{
            "index": 0,
            "message": {
                "role": "assistant",
                "content": null,
                "tool_calls": [{
                    "id": "t1", "type": "function",
                    "function": {"name": "Bash", "arguments": "{\"cmd\":\"ls\"}"}
                }]
            },
            "finish_reason": "tool_calls"
        }],
        "usage": {"prompt_tokens": 5, "completion_tokens": 3}
    })
    .to_string();
    let resp = parse_openai_to_anthropic_response(&body, 200, "qwen").unwrap();
    assert_eq!(resp.stop_reason.as_deref(), Some("tool_use"));
    let tool_use = resp
        .content
        .iter()
        .find_map(|b| match b {
            crate::anthropic::ContentBlock::ToolUse { id, name, input } => Some((id, name, input)),
            _ => None,
        })
        .unwrap();
    assert_eq!(tool_use.0, "t1");
    assert_eq!(tool_use.1, "Bash");
    assert_eq!(tool_use.2["cmd"], "ls");
}

#[test]
fn translator_text_stream_order() {
    let mut t = AnthropicStreamTranslator::new("qwen");
    let mut frames = Vec::new();
    frames.extend(t.push(r#"{"choices":[{"delta":{"role":"assistant"}}]}"#));
    frames.extend(t.push(r#"{"choices":[{"delta":{"content":"He"}}]}"#));
    frames.extend(t.push(r#"{"choices":[{"delta":{"content":"llo"}}]}"#));
    frames.extend(t.push(r#"{"choices":[{"delta":{},"finish_reason":"stop"}]}"#));
    frames.extend(t.finish());

    let types = event_types(&frames);
    assert_eq!(types[0], "message_start");
    assert_eq!(types[1], "content_block_start");
    assert_eq!(types[2], "content_block_delta");
    assert_eq!(types[3], "content_block_delta");
    assert_eq!(types[4], "content_block_stop");
    assert_eq!(types[5], "message_delta");
    assert_eq!(types[6], "message_stop");

    let joined = frames.join("");
    assert!(!joined.contains("[DONE]"), "Anthropic 流不得含 [DONE]");
    assert!(joined.contains("\"stop_reason\":\"end_turn\""));
    assert!(joined.contains("\"text\":\"He\""));
}

#[test]
fn translator_tool_stream_order() {
    let mut t = AnthropicStreamTranslator::new("qwen");
    let mut frames = Vec::new();
    frames.extend(t.push(r#"{"choices":[{"delta":{"role":"assistant"}}]}"#));
    frames.extend(t.push(
            r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"id":"t1","type":"function","function":{"name":"Bash","arguments":""}}]}}]}"#,
        ));
    frames.extend(t.push(
            r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"{\"cmd\":"}}]}}]}"#,
        ));
    frames.extend(t.push(
            r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"\"ls\"}"}}]}}]}"#,
        ));
    frames.extend(t.push(r#"{"choices":[{"delta":{},"finish_reason":"tool_calls"}]}"#));
    frames.extend(t.finish());

    let types = event_types(&frames);
    assert_eq!(types[0], "message_start");
    assert!(types.contains(&"content_block_start".to_string()));
    assert!(types.contains(&"content_block_delta".to_string()));
    assert!(types.contains(&"content_block_stop".to_string()));
    assert_eq!(types.last().unwrap(), "message_stop");

    let joined = frames.join("");
    assert!(!joined.contains("[DONE]"));
    assert!(joined.contains("\"type\":\"tool_use\""));
    assert!(joined.contains("input_json_delta"));
    assert!(joined.contains("\"stop_reason\":\"tool_use\""));
    // 参数分片累积
    assert!(joined.contains(r#"\"cmd\":"#));
    assert!(joined.contains(r#"\"ls\"}"#));
}

#[test]
fn translator_text_then_tool_does_not_interleave() {
    let mut t = AnthropicStreamTranslator::new("qwen");
    let mut frames = Vec::new();
    frames.extend(t.push(r#"{"choices":[{"delta":{"content":"hi"}}]}"#));
    frames.extend(t.push(
            r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"id":"t1","type":"function","function":{"name":"Bash","arguments":"{}"}}]}}]}"#,
        ));
    frames.extend(t.finish());

    // 文本块必须在工具块之前关闭：content_block_stop 出现在第二个
    // content_block_start 之前。
    let joined = frames.join("");
    let first_start = joined.find("event: content_block_start").unwrap();
    let stop = joined[first_start..]
        .find("event: content_block_stop")
        .unwrap()
        + first_start;
    let second_start = joined[first_start + 1..]
        .find("event: content_block_start")
        .unwrap()
        + first_start
        + 1;
    assert!(stop < second_start, "文本块必须先于工具块关闭");
}

#[test]
fn anthropic_error_envelope_has_top_level_type() {
    let e = crate::anthropic::AnthropicErrorResponse::bad_request("x");
    let v = serde_json::to_value(&e).unwrap();
    assert_eq!(v["type"], "error");
    assert_eq!(v["error"]["type"], "invalid_request_error");
}
