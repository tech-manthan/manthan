//! Round-trip tests against JSON samples in `tests/fixtures/`.
//!
//! * `openai/`: real samples from the `OpenAI` API reference (`OpenAPI` spec `x-oaiMeta` examples,
//!   fetched 2026-12-19), unchanged.
//! * `constructed/`: shapes the reference has no example for (streamed tool calls, `json_schema`,
//!   llama-server extras, mid-stream errors), written to the documented shape.
//! * `manthan/`: Manthan API bodies from `docs/specs/api.md`.
//!
//! Round trip = parse to the typed struct, serialize back, compare as JSON values with `null` and
//! absent treated as equal and numbers compared as `f64` (`0` vs `0.0`). See the crate docs.

use std::path::{Path, PathBuf};

use manthan_protocol::error::{DeviceTokenError, ErrorBody, ErrorCode};
use manthan_protocol::manthan::ListPage;
use manthan_protocol::manthan::admin::AdminModel;
use manthan_protocol::manthan::auth::{DeviceCodeResponse, DeviceLookupResponse, TokenResponse};
use manthan_protocol::manthan::flags::{ClientFlags, FlagView};
use manthan_protocol::manthan::me::{CreatedApiKey, CreatedInvite};
use manthan_protocol::manthan::public::PublicInfo;
use manthan_protocol::openai::{
    ChatCompletion, ChatCompletionChunk, ChatCompletionRequest, ChatMessage, CompletionRequest,
    ContentPart, EmbeddingRequest, EmbeddingResponse, EmbeddingVector, FinishReason,
    KnownContentPart, MessageContent, Model, ModelList, ResponseFormat, TextCompletion,
    TextOrTokens, ToolChoice,
};
use manthan_protocol::sse::{SseFrame, StreamEvent, decode_data, parse_sse};
use pretty_assertions::assert_eq;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

fn fixture_path(rel: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(rel)
}

fn read(rel: &str) -> String {
    std::fs::read_to_string(fixture_path(rel)).unwrap_or_else(|e| panic!("{rel}: {e}"))
}

/// Drops `null` object members and turns every number into an `f64`.
fn normalize(v: Value) -> Value {
    match v {
        Value::Object(map) => Value::Object(
            map.into_iter()
                .filter(|(_, v)| !v.is_null())
                .map(|(k, v)| (k, normalize(v)))
                .collect(),
        ),
        Value::Array(items) => Value::Array(items.into_iter().map(normalize).collect()),
        Value::Number(n) => serde_json::json!(n.as_f64().expect("finite number")),
        other => other,
    }
}

fn round_trip_value<T: DeserializeOwned + Serialize>(original: &Value, what: &str) -> T {
    let typed: T =
        serde_json::from_value(original.clone()).unwrap_or_else(|e| panic!("{what}: {e}"));
    let back: Value = serde_json::from_str(&serde_json::to_string(&typed).unwrap()).unwrap();
    assert_eq!(normalize(original.clone()), normalize(back), "{what}");
    typed
}

fn round_trip<T: DeserializeOwned + Serialize>(rel: &str) -> T {
    let original: Value = serde_json::from_str(&read(rel)).unwrap_or_else(|e| panic!("{rel}: {e}"));
    round_trip_value(&original, rel)
}

#[test]
fn openai_chat_requests() {
    let basic: ChatCompletionRequest = round_trip("openai/chat_basic.request.json");
    assert!(matches!(basic.messages[0], ChatMessage::Developer(_)));

    let image: ChatCompletionRequest = round_trip("openai/chat_image.request.json");
    let ChatMessage::User(user) = &image.messages[0] else {
        panic!("user")
    };
    let MessageContent::Parts(parts) = &user.content else {
        panic!("parts")
    };
    assert!(matches!(
        parts[1],
        ContentPart::Known(KnownContentPart::ImageUrl { .. })
    ));
    assert_eq!(image.effective_max_tokens(), Some(300));

    let tools: ChatCompletionRequest = round_trip("openai/chat_tools.request.json");
    assert_eq!(
        tools.tools.as_ref().unwrap()[0]
            .function
            .as_ref()
            .unwrap()
            .name,
        "get_current_weather"
    );
    assert!(matches!(tools.tool_choice, Some(ToolChoice::Mode(_))));
    assert_eq!(tools.reasoning_effort.as_deref(), Some("none"));

    let logprobs: ChatCompletionRequest = round_trip("openai/chat_logprobs.request.json");
    assert_eq!(logprobs.top_logprobs, Some(2));

    let stream: ChatCompletionRequest = round_trip("openai/chat_stream.request.json");
    assert!(stream.is_stream());
}

#[test]
fn openai_chat_responses() {
    let basic: ChatCompletion = round_trip("openai/chat_basic.response.json");
    assert_eq!(basic.choices[0].finish_reason, Some(FinishReason::Stop));
    assert!(
        basic.choices[0].message.extra.contains_key("annotations"),
        "unknown field kept"
    );
    assert_eq!(basic.usage.as_ref().unwrap().total_tokens, 29);

    round_trip::<ChatCompletion>("openai/chat_image.response.json");

    let tools: ChatCompletion = round_trip("openai/chat_tools.response.json");
    assert_eq!(
        tools.choices[0].finish_reason,
        Some(FinishReason::ToolCalls)
    );
    assert_eq!(tools.choices[0].message.content, None);
    assert_eq!(
        tools.choices[0].message.tool_calls.as_ref().unwrap()[0].id,
        "call_abc123"
    );

    let lp: ChatCompletion = round_trip("openai/chat_logprobs.response.json");
    let content = lp.choices[0]
        .logprobs
        .as_ref()
        .unwrap()
        .content
        .as_ref()
        .unwrap();
    assert_eq!(content[0].token, "Hello");
}

#[test]
fn openai_chat_stream() {
    let frames = parse_sse(&read("openai/chat_stream.sse"));
    assert_eq!(frames.last(), Some(&SseFrame::Done));
    let mut text = String::new();
    let mut chunks = 0;
    for frame in &frames {
        if let SseFrame::Data(data) = frame {
            let original: Value = serde_json::from_str(data).unwrap();
            let chunk: ChatCompletionChunk = round_trip_value(&original, "chat_stream chunk");
            text.push_str(chunk.choices[0].delta.content.as_deref().unwrap_or(""));
            chunks += 1;
        }
    }
    assert_eq!(chunks, 3);
    assert_eq!(text, "Hello");
    // The reference example contains a comment line; it must parse as a comment.
    assert!(frames.iter().any(|f| matches!(f, SseFrame::Comment(_))));
}

#[test]
fn openai_completions_embeddings_models() {
    let req: CompletionRequest = round_trip("openai/completions_basic.request.json");
    assert_eq!(req.prompt, TextOrTokens::Text("Say this is a test".into()));
    round_trip::<CompletionRequest>("openai/completions_stream.request.json");
    round_trip::<TextCompletion>("openai/completions_basic.response.json");
    let chunk: TextCompletion = round_trip("openai/completions_stream.chunk.json");
    assert_eq!(chunk.choices[0].finish_reason, None);

    round_trip::<EmbeddingRequest>("openai/embeddings_basic.request.json");
    let emb: EmbeddingResponse = round_trip("openai/embeddings_basic.response.json");
    assert!(matches!(emb.data[0].embedding, EmbeddingVector::Float(ref v) if v.len() == 3));

    let list: ModelList = round_trip("openai/models_list.response.json");
    assert_eq!(list.data.len(), 3);
    let one: Model = round_trip("openai/models_retrieve.response.json");
    assert!(one.extra.contains_key("shutdown_date"));
}

#[test]
fn constructed_requests() {
    let mut body: Value =
        serde_json::from_str(&read("constructed/chat_json_schema.request.json")).unwrap();
    let js: ChatCompletionRequest = serde_json::from_value(body.clone()).unwrap();
    for key in ["top_k", "some_future_param"] {
        body.as_object_mut().unwrap().remove(key);
    }
    let known: ChatCompletionRequest = round_trip_value(&body, "known fields");
    assert_eq!(known.response_format, js.response_format);
    let Some(ResponseFormat::JsonSchema { json_schema }) = &js.response_format else {
        panic!()
    };
    assert_eq!(json_schema.name, "calendar_event");
    assert!(
        js.extra.contains_key("top_k"),
        "llama.cpp param kept for the allowlist"
    );
    assert!(
        js.extra.contains_key("some_future_param"),
        "unknown future param tolerated"
    );
    let Value::Object(forwarded) = serde_json::to_value(&js).unwrap() else {
        panic!()
    };
    assert!(
        !forwarded.contains_key("top_k"),
        "extra is never serialized"
    );

    let rt: ChatCompletionRequest = round_trip("constructed/chat_tool_roundtrip.request.json");
    let ChatMessage::Assistant(a) = &rt.messages[2] else {
        panic!("assistant")
    };
    assert!(a.content.is_none() && a.tool_calls.is_some());
    assert!(matches!(rt.messages[3], ChatMessage::Tool(_)));
    assert!(matches!(rt.tool_choice, Some(ToolChoice::Named(_))));

    let toks: CompletionRequest = round_trip("constructed/completions_tokens.request.json");
    assert_eq!(toks.prompt.len(), 1);
    let multi: EmbeddingRequest = round_trip("constructed/embeddings_multi.request.json");
    assert_eq!(multi.input.len(), 2);
}

#[test]
fn unsupported_content_part_keeps_only_its_type() {
    let v = serde_json::json!({"model":"m","messages":[{"role":"user","content":[
        {"type":"input_audio","input_audio":{"data":"x"}}]}]});
    let req: ChatCompletionRequest = serde_json::from_value(v).unwrap();
    let ChatMessage::User(u) = &req.messages[0] else {
        panic!()
    };
    let MessageContent::Parts(p) = &u.content else {
        panic!()
    };
    assert_eq!(
        p[0],
        ContentPart::Unsupported {
            part_type: "input_audio".into()
        }
    );
}

#[test]
fn constructed_responses() {
    let llama: ChatCompletion = round_trip("constructed/llama_server_chat.response.json");
    assert!(llama.extra.contains_key("timings"));
    assert!(llama.choices[0].message.reasoning_content.is_some());
    let b64: EmbeddingResponse = round_trip("constructed/embeddings_base64.response.json");
    assert!(matches!(b64.data[0].embedding, EmbeddingVector::Base64(_)));
    round_trip::<ModelList>("manthan/models_with_alias.json");
}

#[test]
fn streamed_tool_calls_with_usage() {
    let frames = parse_sse(&read("constructed/chat_stream_tool_calls.sse"));
    assert_eq!(frames.last(), Some(&SseFrame::Done));
    let mut args = String::new();
    let mut finish = None;
    let mut usage = None;
    for frame in &frames {
        let SseFrame::Data(data) = frame else {
            continue;
        };
        let original: Value = serde_json::from_str(data).unwrap();
        let chunk: ChatCompletionChunk = round_trip_value(&original, "tool chunk");
        // `normalize` hides nulls, so check the tri-state `usage` exactly: absent stays absent,
        // `"usage": null` stays `null`.
        let back: Value = serde_json::to_value(&chunk).unwrap();
        assert_eq!(
            back.get("usage").map(Value::is_null),
            original.get("usage").map(Value::is_null)
        );
        if let Some(Some(u)) = chunk.usage {
            assert!(chunk.choices.is_empty(), "usage chunk has no choices");
            usage = Some(u.total_tokens);
        }
        for c in &chunk.choices {
            for tc in c.delta.tool_calls.iter().flatten() {
                args.push_str(
                    tc.function
                        .as_ref()
                        .and_then(|f| f.arguments.as_deref())
                        .unwrap_or(""),
                );
            }
            if c.finish_reason.is_some() {
                finish.clone_from(&c.finish_reason);
            }
        }
    }
    assert_eq!(args, r#"{"city":"Pune"}"#);
    assert_eq!(finish, Some(FinishReason::ToolCalls));
    assert_eq!(usage, Some(96));
}

#[test]
fn mid_stream_error() {
    let frames = parse_sse(&read("constructed/chat_stream_error.sse"));
    assert!(
        !frames.contains(&SseFrame::Done),
        "no [DONE] after an error"
    );
    let SseFrame::Data(data) = frames.last().unwrap() else {
        panic!()
    };
    match decode_data::<ChatCompletionChunk>(data).unwrap() {
        StreamEvent::Error(body) => {
            let code = ErrorCode::from_code(body.error.code.as_deref().unwrap()).unwrap();
            assert!(ErrorCode::MID_STREAM.contains(&code));
        }
        StreamEvent::Chunk(_) => panic!("expected error"),
    }
}

#[test]
fn always_present_fields_are_serialized() {
    let chunk: ChatCompletionChunk = serde_json::from_str(
        r#"{"id":"c","object":"chat.completion.chunk","created":1,"model":"m","choices":[{"index":0,"delta":{"content":"x"}}]}"#,
    )
    .unwrap();
    let v = serde_json::to_value(&chunk).unwrap();
    let choice = &v["choices"][0];
    assert!(choice.as_object().unwrap().contains_key("finish_reason"));
    assert!(choice.as_object().unwrap().contains_key("logprobs"));
}

#[test]
fn error_bodies() {
    let e: ErrorBody = round_trip("constructed/error_invalid_api_key.json");
    assert_eq!(e.error.code.as_deref(), Some("invalid_api_key"));
    // OpenAI's own style (type invalid_request_error for a 404) still parses.
    round_trip::<ErrorBody>("constructed/error_openai_style.json");
    let d: DeviceTokenError = round_trip("manthan/device_token_error.json");
    assert_eq!(d.error.as_str(), "authorization_pending");
}

#[test]
fn manthan_bodies() {
    let t: TokenResponse = round_trip("manthan/token_response.json");
    assert!(t.refresh_token.is_none() && t.csrf_token.is_some());
    round_trip::<CreatedApiKey>("manthan/created_api_key.json");
    round_trip::<CreatedInvite>("manthan/created_invite.json");
    round_trip::<DeviceCodeResponse>("manthan/device_code_response.json");
    round_trip::<DeviceLookupResponse>("manthan/device_lookup.json");
    round_trip::<ClientFlags>("manthan/client_flags.json");
    let f: FlagView = round_trip("manthan/flag_view.json");
    assert_eq!(f.rules.unwrap()[0].condition.percent, Some(2500));
    round_trip::<ListPage<AdminModel>>("manthan/admin_model_list.json");
    let p: PublicInfo = round_trip("manthan/public_info.json");
    assert_eq!(p.models.map(|m| m.len()), Some(2));
}

/// Every code in `docs/specs/errors.md` exists in `ErrorCode` with the same status and type,
/// and every `ErrorCode` is documented.
#[test]
fn error_codes_match_spec() {
    let spec = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/specs/errors.md"),
    )
    .unwrap();
    let mut documented = Vec::new();
    for line in spec.lines() {
        let cells: Vec<&str> = line.split('|').map(str::trim).collect();
        // `| status | type | `code` | when |` rows split into 6 cells.
        if cells.len() != 6 || !cells[1].chars().all(|c| c.is_ascii_digit()) || cells[1].is_empty()
        {
            continue;
        }
        let status: u16 = cells[1].parse().unwrap();
        let code = cells[3].trim_matches('`');
        let known =
            ErrorCode::from_code(code).unwrap_or_else(|| panic!("{code} missing in ErrorCode"));
        assert_eq!(known.status(), status, "{code} status");
        assert_eq!(known.error_type().as_str(), cells[2], "{code} type");
        documented.push(known);
    }
    for code in ErrorCode::ALL {
        assert!(
            documented.contains(code),
            "{} not documented in errors.md",
            code.as_str()
        );
    }
}
