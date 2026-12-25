//! `POST /v1/messages`: the Anthropic Messages shape, translated onto the chat path
//! (`docs/specs/server-v1.md` § Messages). Errors use the Anthropic error body, with the Manthan
//! code in `x-manthan-error-code`; `x-api-key` is accepted in place of `Authorization`.

use axum::Json;
use axum::body::Body;
use axum::extract::{Request, State};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use http::{HeaderMap, HeaderValue, header};
use manthan_db::UsageEndpoint;
use manthan_flags::FlagsExt as _;
use manthan_protocol::anthropic::messages::{
    MessagesError, MessagesErrorDetail, MessagesRequest, MessagesResponse, MessagesUsage,
};
use manthan_protocol::error::ErrorCode;
use manthan_protocol::openai::{
    ChatCompletion, ChatCompletionChunk, ChatCompletionRequest, FinishReason,
};
use manthan_protocol::sse::SseFrame;
use serde_json::{Map, Value, json};

use crate::AppState;
use crate::authz::Caller;
use crate::body::ApiJson;
use crate::error::ApiError;
use crate::events::{self, Dialect, Events, Translate, arguments, event, random_id};
use crate::sse;
use crate::v1::{ChatOutcome, run_chat, with_headers};

/// The Anthropic error type of a status.
fn error_type(status: u16) -> &'static str {
    match status {
        400 | 405 | 415 | 422 => "invalid_request_error",
        401 => "authentication_error",
        403 => "permission_error",
        404 => "not_found_error",
        413 => "request_too_large",
        429 => "rate_limit_error",
        503 | 529 => "overloaded_error",
        _ => "api_error",
    }
}

fn error_body(error: &ApiError) -> MessagesError {
    MessagesError {
        kind: "error".to_owned(),
        error: MessagesErrorDetail {
            kind: error_type(error.code.status()).to_owned(),
            message: error.body().error.message,
        },
    }
}

/// Route layer: `x-api-key` becomes the bearer when `Authorization` is missing, and every error
/// answer gets the Anthropic body.
pub async fn layer(mut req: Request, next: Next) -> Response {
    let headers = req.headers_mut();
    if !headers.contains_key(header::AUTHORIZATION)
        && let Some(key) = headers.get("x-api-key").and_then(|v| v.to_str().ok())
        && let Ok(value) = HeaderValue::from_str(&format!("Bearer {}", key.trim()))
    {
        headers.insert(header::AUTHORIZATION, value);
    }
    let response = next.run(req).await;
    let Some(error) = response.extensions().get::<ApiError>().cloned() else {
        return response;
    };
    let (mut parts, _) = response.into_parts();
    let body = serde_json::to_vec(&error_body(&error)).unwrap_or_default();
    if let Ok(code) = HeaderValue::from_str(error.code.as_str()) {
        parts.headers.insert("x-manthan-error-code", code);
    }
    parts.headers.remove(header::CONTENT_LENGTH);
    Response::from_parts(parts, Body::from(body))
}

/// The Messages stream dialect.
pub(crate) struct Anthropic;

impl Dialect for Anthropic {
    fn error(error: &ApiError) -> SseFrame {
        event(
            "error",
            &serde_json::to_value(error_body(error)).unwrap_or_default(),
        )
    }
}

fn invalid(param: &str, message: &str) -> ApiError {
    ApiError::new(ErrorCode::InvalidBody)
        .param(param.to_owned())
        .message(message)
}

/// The text of a string or of text blocks.
fn text_of(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Array(blocks) => blocks
            .iter()
            .filter_map(|b| b["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

/// An image block as a chat image part.
fn image(block: &Value) -> Option<Value> {
    let source = &block["source"];
    let url = match source["type"].as_str()? {
        "base64" => format!(
            "data:{};base64,{}",
            source["media_type"].as_str()?,
            source["data"].as_str()?
        ),
        "url" => source["url"].as_str()?.to_owned(),
        _ => return None,
    };
    Some(json!({"type": "image_url", "image_url": {"url": url}}))
}

/// The chat messages of one Anthropic turn.
fn turn(index: usize, role: &str, content: &Value, out: &mut Vec<Value>) -> Result<(), ApiError> {
    let param = format!("messages[{index}].content");
    let blocks = match content {
        Value::String(s) => {
            out.push(json!({"role": role, "content": s}));
            return Ok(());
        }
        Value::Array(blocks) => blocks,
        _ => return Err(invalid(&param, "`content` must be a string or blocks.")),
    };
    let mut parts = Vec::new();
    let mut calls = Vec::new();
    for block in blocks {
        match (role, block["type"].as_str().unwrap_or_default()) {
            (_, "text") => parts.push(json!({"type": "text", "text": block["text"]})),
            ("user", "image") => parts.push(
                image(block)
                    .ok_or_else(|| invalid(&param, "This image source is not supported."))?,
            ),
            ("user", "tool_result") => {
                let id = block["tool_use_id"].as_str().unwrap_or_default();
                let mut text = text_of(&block["content"]);
                if block["is_error"].as_bool() == Some(true) {
                    text = format!("Error: {text}");
                }
                out.push(json!({"role": "tool", "tool_call_id": id, "content": text}));
            }
            ("assistant", "tool_use") => calls.push(json!({
                "id": block["id"],
                "type": "function",
                "function": {
                    "name": block["name"],
                    "arguments": serde_json::to_string(&block["input"]).unwrap_or_default(),
                },
            })),
            ("assistant", "thinking" | "redacted_thinking") => {}
            (_, kind) => {
                return Err(invalid(
                    &param,
                    &format!("Blocks of type `{kind}` are not supported here."),
                ));
            }
        }
    }
    let text_only = parts.iter().all(|p| p["type"] == "text");
    let content = if role == "assistant" || text_only {
        let text: Vec<&str> = parts.iter().filter_map(|p| p["text"].as_str()).collect();
        (!text.is_empty()).then(|| Value::String(text.join("\n")))
    } else {
        Some(Value::Array(parts))
    };
    if role == "assistant" {
        if content.is_some() || !calls.is_empty() {
            let mut m = json!({"role": "assistant", "content": content});
            if !calls.is_empty() {
                m["tool_calls"] = Value::Array(calls);
            }
            out.push(m);
        }
    } else if let Some(content) = content {
        out.push(json!({"role": "user", "content": content}));
    }
    Ok(())
}

/// The chat request of a Messages request.
pub(crate) fn to_chat(req: &MessagesRequest) -> Result<ChatCompletionRequest, ApiError> {
    let mut messages = Vec::new();
    if let Some(system) = &req.system {
        let text = text_of(system);
        if !text.is_empty() {
            messages.push(json!({"role": "system", "content": text}));
        }
    }
    for (i, m) in req.messages.iter().enumerate() {
        if m.role != "user" && m.role != "assistant" {
            return Err(invalid(
                &format!("messages[{i}].role"),
                "`role` must be user or assistant.",
            ));
        }
        turn(i, &m.role, &m.content, &mut messages)?;
    }
    let mut chat = json!({
        "model": req.model,
        "messages": messages,
        "max_tokens": req.max_tokens,
        "stream": req.stream.unwrap_or(false),
    });
    if let Some(t) = req.temperature {
        chat["temperature"] = json!(t);
    }
    if let Some(p) = req.top_p {
        chat["top_p"] = json!(p);
    }
    if let Some(stop) = &req.stop_sequences
        && !stop.is_empty()
    {
        chat["stop"] = json!(stop);
    }
    if let Some(Value::Array(tools)) = &req.tools {
        let mut out = Vec::new();
        for (i, tool) in tools.iter().enumerate() {
            if tool["type"].as_str().is_some_and(|t| t != "custom") {
                return Err(ApiError::new(ErrorCode::UnsupportedParameter)
                    .param(format!("tools[{i}].type"))
                    .message("Only custom tools are supported."));
            }
            out.push(json!({"type": "function", "function": {
                "name": tool["name"],
                "description": tool["description"],
                "parameters": tool["input_schema"],
            }}));
        }
        chat["tools"] = Value::Array(out);
    }
    if let Some(choice) = &req.tool_choice {
        chat["tool_choice"] = match choice["type"].as_str() {
            Some("auto") => json!("auto"),
            Some("any") => json!("required"),
            Some("none") => json!("none"),
            Some("tool") => json!({"type": "function", "function": {"name": choice["name"]}}),
            _ => return Err(invalid("tool_choice", "Unknown `tool_choice`.")),
        };
        if choice["disable_parallel_tool_use"].as_bool() == Some(true) {
            chat["parallel_tool_calls"] = json!(false);
        }
    }
    if let Some(user) = req.metadata.as_ref().and_then(|m| m["user_id"].as_str()) {
        chat["user"] = json!(user);
    }
    serde_json::from_value(clean(chat)).map_err(|e| invalid("messages", &e.to_string()))
}

/// Drops `null` members, so optional chat fields stay unset.
fn clean(value: Value) -> Value {
    match value {
        Value::Object(map) => Value::Object(
            map.into_iter()
                .filter(|(_, v)| !v.is_null())
                .map(|(k, v)| (k, clean(v)))
                .collect::<Map<_, _>>(),
        ),
        Value::Array(items) => Value::Array(items.into_iter().map(clean).collect()),
        other => other,
    }
}

fn stop_reason(reason: Option<&FinishReason>) -> &'static str {
    match reason {
        Some(FinishReason::Length) => "max_tokens",
        Some(FinishReason::ToolCalls | FinishReason::FunctionCall) => "tool_use",
        _ => "end_turn",
    }
}

/// The Messages answer of a chat answer.
pub(crate) fn from_chat(answer: &ChatCompletion) -> MessagesResponse {
    let mut content = Vec::new();
    let choice = answer.choices.first();
    if let Some(text) = choice.and_then(|c| c.message.content.as_deref())
        && !text.is_empty()
    {
        content.push(json!({"type": "text", "text": text}));
    }
    for call in choice
        .and_then(|c| c.message.tool_calls.as_ref())
        .into_iter()
        .flatten()
    {
        content.push(json!({
            "type": "tool_use",
            "id": call.id,
            "name": call.function.name,
            "input": arguments(&call.function.arguments),
        }));
    }
    let usage = answer.usage.as_ref();
    MessagesResponse {
        id: random_id("msg"),
        kind: "message".to_owned(),
        role: "assistant".to_owned(),
        model: answer.model.clone(),
        content,
        stop_reason: Some(stop_reason(choice.and_then(|c| c.finish_reason.as_ref())).to_owned()),
        stop_sequence: None,
        usage: MessagesUsage {
            input_tokens: usage.map_or(0, |u| u.prompt_tokens),
            output_tokens: usage.map_or(0, |u| u.completion_tokens),
        },
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Open {
    None,
    Text,
    Tool(u32),
}

/// Chat chunks → Messages events.
pub(crate) struct Stream {
    model: String,
    started: bool,
    block: usize,
    open: Open,
    stop: Option<FinishReason>,
    usage: (u64, u64),
}

impl Stream {
    pub(crate) fn new(model: &str) -> Self {
        Self {
            model: model.to_owned(),
            started: false,
            block: 0,
            open: Open::None,
            stop: None,
            usage: (0, 0),
        }
    }

    fn close(&mut self, out: &mut Vec<SseFrame>) {
        if self.open != Open::None {
            out.push(event(
                "content_block_stop",
                &json!({"type": "content_block_stop", "index": self.block}),
            ));
            self.block += 1;
            self.open = Open::None;
        }
    }

    fn start(&mut self, out: &mut Vec<SseFrame>) {
        if !self.started {
            self.started = true;
            out.push(event(
                "message_start",
                &json!({"type": "message_start", "message": {
                    "id": random_id("msg"),
                    "type": "message",
                    "role": "assistant",
                    "model": self.model,
                    "content": [],
                    "stop_reason": null,
                    "stop_sequence": null,
                    "usage": {"input_tokens": 0, "output_tokens": 0},
                }}),
            ));
        }
    }
}

impl Translate for Stream {
    fn chunk(&mut self, chunk: &ChatCompletionChunk) -> Vec<SseFrame> {
        let mut out = Vec::new();
        self.start(&mut out);
        if let Some(Some(usage)) = &chunk.usage {
            self.usage = (usage.prompt_tokens, usage.completion_tokens);
        }
        let Some(choice) = chunk.choices.first() else {
            return out;
        };
        if let Some(text) = choice.delta.content.as_deref()
            && !text.is_empty()
        {
            if self.open != Open::Text {
                self.close(&mut out);
                self.open = Open::Text;
                out.push(event(
                    "content_block_start",
                    &json!({
                        "type": "content_block_start",
                        "index": self.block,
                        "content_block": {"type": "text", "text": ""},
                    }),
                ));
            }
            out.push(event(
                "content_block_delta",
                &json!({
                    "type": "content_block_delta",
                    "index": self.block,
                    "delta": {"type": "text_delta", "text": text},
                }),
            ));
        }
        for call in choice.delta.tool_calls.iter().flatten() {
            if self.open != Open::Tool(call.index) {
                self.close(&mut out);
                self.open = Open::Tool(call.index);
                let name = call.function.as_ref().and_then(|f| f.name.clone());
                out.push(event(
                    "content_block_start",
                    &json!({
                        "type": "content_block_start",
                        "index": self.block,
                        "content_block": {
                            "type": "tool_use",
                            "id": call.id.clone().unwrap_or_else(|| random_id("toolu")),
                            "name": name.unwrap_or_default(),
                            "input": {},
                        },
                    }),
                ));
            }
            if let Some(args) = call.function.as_ref().and_then(|f| f.arguments.as_deref())
                && !args.is_empty()
            {
                out.push(event(
                    "content_block_delta",
                    &json!({
                        "type": "content_block_delta",
                        "index": self.block,
                        "delta": {"type": "input_json_delta", "partial_json": args},
                    }),
                ));
            }
        }
        if choice.finish_reason.is_some() {
            self.stop.clone_from(&choice.finish_reason);
        }
        out
    }

    fn finish(&mut self) -> Vec<SseFrame> {
        let mut out = Vec::new();
        self.start(&mut out);
        self.close(&mut out);
        out.push(event(
            "message_delta",
            &json!({
                "type": "message_delta",
                "delta": {"stop_reason": stop_reason(self.stop.as_ref()), "stop_sequence": null},
                "usage": {"input_tokens": self.usage.0, "output_tokens": self.usage.1},
            }),
        ));
        out.push(event("message_stop", &json!({"type": "message_stop"})));
        out
    }
}

/// `POST /v1/messages` (flag `features.anthropic_messages`).
///
/// # Errors
/// The chat errors, in the Anthropic body (see [`layer`]).
pub async fn messages(
    State(state): State<AppState>,
    headers: HeaderMap,
    caller: Caller,
    ApiJson(req): ApiJson<MessagesRequest>,
) -> Result<Response, ApiError> {
    if !state.flags.features_anthropic_messages(&caller.who()) {
        return Err(ApiError::new(ErrorCode::FeatureDisabled).param("features.anthropic_messages"));
    }
    let chat = to_chat(&req)?;
    Ok(
        match run_chat(&state, &headers, caller, chat, UsageEndpoint::Messages).await {
            Err(response) => response,
            Ok(ChatOutcome::Plain { answer, headers }) => {
                with_headers(Json(from_chat(&answer)).into_response(), headers)
            }
            Ok(ChatOutcome::Stream(stream)) => {
                let s = *stream;
                let model = s.fixed.model.clone();
                let open = s.open;
                let open: sse::Open<Events<Anthropic>> = Box::new(move |lease, cancel| {
                    Box::pin(async move {
                        let (lease, result) = open(lease, cancel).await;
                        let result =
                            result.map(|inner| events::translate(inner, Stream::new(&model)));
                        (lease, result)
                    })
                });
                sse::respond(s.ticket, open, s.fixed, s.settings, s.recorder, s.headers)
            }
        },
    )
}
