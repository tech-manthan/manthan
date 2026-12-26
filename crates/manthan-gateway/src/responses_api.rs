//! `POST /v1/responses`, `GET` and `DELETE /v1/responses/{response_id}`: the OpenAI Responses
//! shape, translated onto the chat path (`docs/specs/server-v1.md` § Responses). A stored
//! response keeps the whole conversation, so `previous_response_id` continues it; only its owner
//! can read, continue or delete it, until `api.responses.store_ttl` has passed.

use std::sync::Arc;

use axum::Json;
use axum::extract::State;
use axum::response::{IntoResponse, Response};
use http::HeaderMap;
use manthan_db::{RepoError, ResponseRepo, StoredResponseRow, UsageEndpoint};
use manthan_flags::{EvalContext, FlagsExt as _};
use manthan_protocol::error::ErrorCode;
use manthan_protocol::manthan::ApiKeyScope;
use manthan_protocol::openai::responses::{
    CreateResponse, ResponseDeleted, ResponseObject, ResponseUsage,
};
use manthan_protocol::openai::{
    ChatCompletion, ChatCompletionChunk, ChatCompletionRequest, FinishReason, Usage,
};
use manthan_protocol::sse::SseFrame;
use manthan_protocol::time::{Clock, UnixMillis};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::AppState;
use crate::authz::Caller;
use crate::body::{ApiJson, ApiPath};
use crate::error::ApiError;
use crate::events::{self, Dialect, Events, Translate, event, random_id};
use crate::sse;
use crate::v1::{ChatOutcome, run_chat, with_headers};

/// The Responses stream dialect.
pub(crate) struct OpenAiResponses;

impl Dialect for OpenAiResponses {
    fn error(error: &ApiError) -> SseFrame {
        let body = error.body().error;
        event(
            "error",
            &json!({
                "type": "error",
                "sequence_number": 0,
                "code": body.code,
                "message": body.message,
                "param": body.param,
            }),
        )
    }
}

fn invalid(param: &str, message: &str) -> ApiError {
    ApiError::new(ErrorCode::InvalidBody)
        .param(param.to_owned())
        .message(message)
}

/// `resp_<32 hex>` ↔ the row id.
fn public_id(id: Uuid) -> String {
    format!("resp_{}", id.simple())
}

fn row_id(public: &str) -> Option<Uuid> {
    let hex = public.strip_prefix("resp_")?;
    (hex.len() == 32)
        .then(|| Uuid::try_parse(hex).ok())
        .flatten()
}

fn not_found(param: &str) -> ApiError {
    ApiError::new(ErrorCode::NotFound)
        .param(param.to_owned())
        .message("No such response.")
}

/// The chat content of a Responses message.
fn content(value: &Value, param: &str) -> Result<Value, ApiError> {
    let parts = match value {
        Value::String(s) => return Ok(Value::String(s.clone())),
        Value::Array(parts) => parts,
        _ => return Err(invalid(param, "`content` must be a string or parts.")),
    };
    let mut out = Vec::new();
    for part in parts {
        match part["type"].as_str().unwrap_or_default() {
            "input_text" | "output_text" | "text" => {
                out.push(json!({"type": "text", "text": part["text"]}));
            }
            "input_image" => {
                let url = part["image_url"]
                    .as_str()
                    .ok_or_else(|| invalid(param, "`input_image` needs `image_url`."))?;
                out.push(json!({"type": "image_url", "image_url": {"url": url}}));
            }
            "refusal" => out.push(json!({"type": "text", "text": part["refusal"]})),
            kind => {
                return Err(invalid(
                    param,
                    &format!("Parts of type `{kind}` are not supported."),
                ));
            }
        }
    }
    if out.iter().all(|p| p["type"] == "text") {
        let text: Vec<&str> = out.iter().filter_map(|p| p["text"].as_str()).collect();
        return Ok(Value::String(text.join("\n")));
    }
    Ok(Value::Array(out))
}

/// The chat messages of `input`.
fn input_messages(input: &Value) -> Result<Vec<Value>, ApiError> {
    let items = match input {
        Value::String(s) => return Ok(vec![json!({"role": "user", "content": s})]),
        Value::Array(items) => items,
        _ => return Err(invalid("input", "`input` must be a string or items.")),
    };
    let mut out: Vec<Value> = Vec::new();
    for (i, item) in items.iter().enumerate() {
        let param = format!("input[{i}]");
        let kind = item["type"]
            .as_str()
            .unwrap_or(if item.get("role").is_some() {
                "message"
            } else {
                ""
            });
        match kind {
            "message" => {
                let role = item["role"].as_str().unwrap_or_default();
                if !matches!(role, "user" | "assistant" | "system" | "developer") {
                    return Err(invalid(&format!("{param}.role"), "Unknown role."));
                }
                let content = content(&item["content"], &format!("{param}.content"))?;
                out.push(json!({"role": role, "content": content}));
            }
            "function_call" => {
                let call = json!({
                    "id": item["call_id"],
                    "type": "function",
                    "function": {"name": item["name"], "arguments": item["arguments"]},
                });
                match out.last_mut() {
                    Some(last)
                        if last["role"] == "assistant" && last.get("tool_calls").is_some() =>
                    {
                        if let Some(calls) = last["tool_calls"].as_array_mut() {
                            calls.push(call);
                        }
                    }
                    _ => out
                        .push(json!({"role": "assistant", "content": null, "tool_calls": [call]})),
                }
            }
            "function_call_output" => {
                let output = match &item["output"] {
                    Value::String(s) => s.clone(),
                    other => other.to_string(),
                };
                out.push(
                    json!({"role": "tool", "tool_call_id": item["call_id"], "content": output}),
                );
            }
            "reasoning" | "item_reference" => {}
            other => {
                return Err(invalid(
                    &param,
                    &format!("Input items of type `{other}` are not supported."),
                ));
            }
        }
    }
    Ok(out)
}

/// The chat messages of the answer, to keep with the conversation.
fn answer_messages(output: &[Value]) -> Vec<Value> {
    let mut text = Vec::new();
    let mut calls = Vec::new();
    for item in output {
        match item["type"].as_str() {
            Some("message") => {
                for part in item["content"].as_array().into_iter().flatten() {
                    if let Some(t) = part["text"].as_str() {
                        text.push(t.to_owned());
                    }
                }
            }
            Some("function_call") => calls.push(json!({
                "id": item["call_id"],
                "type": "function",
                "function": {"name": item["name"], "arguments": item["arguments"]},
            })),
            _ => {}
        }
    }
    if text.is_empty() && calls.is_empty() {
        return Vec::new();
    }
    let mut m = json!({"role": "assistant", "content": (!text.is_empty()).then(|| text.join(""))});
    if !calls.is_empty() {
        m["tool_calls"] = Value::Array(calls);
    }
    vec![m]
}

/// The chat request, and the conversation without instructions (kept with a stored response).
fn to_chat(
    req: &CreateResponse,
    history: Vec<Value>,
) -> Result<(ChatCompletionRequest, Vec<Value>), ApiError> {
    let mut conversation = history;
    conversation.extend(input_messages(&req.input)?);
    let mut messages = Vec::new();
    if let Some(instructions) = &req.instructions {
        messages.push(json!({"role": "system", "content": instructions}));
    }
    messages.extend(conversation.iter().cloned());
    let mut chat = json!({
        "model": req.model,
        "messages": messages,
        "stream": req.stream.unwrap_or(false),
        "max_tokens": req.max_output_tokens,
        "temperature": req.temperature,
        "top_p": req.top_p,
    });
    if let Some(Value::Array(tools)) = &req.tools {
        let mut out = Vec::new();
        for (i, tool) in tools.iter().enumerate() {
            if tool["type"] != "function" {
                return Err(ApiError::new(ErrorCode::UnsupportedParameter)
                    .param(format!("tools[{i}].type"))
                    .message("Only function tools are supported."));
            }
            out.push(json!({"type": "function", "function": {
                "name": tool["name"],
                "description": tool["description"],
                "parameters": tool["parameters"],
                "strict": tool["strict"],
            }}));
        }
        chat["tools"] = Value::Array(out);
    }
    if let Some(choice) = &req.tool_choice {
        chat["tool_choice"] = match choice {
            Value::String(_) => choice.clone(),
            _ if choice["type"] == "function" => {
                json!({"type": "function", "function": {"name": choice["name"]}})
            }
            _ => return Err(invalid("tool_choice", "Unknown `tool_choice`.")),
        };
    }
    if let Some(format) = req.text.as_ref().map(|t| &t["format"]) {
        match format["type"].as_str() {
            None | Some("text") => {}
            Some("json_object") => chat["response_format"] = json!({"type": "json_object"}),
            Some("json_schema") => {
                chat["response_format"] = json!({"type": "json_schema", "json_schema": {
                    "name": format["name"],
                    "description": format["description"],
                    "schema": format["schema"],
                    "strict": format["strict"],
                }});
            }
            Some(_) => return Err(invalid("text.format.type", "Unknown `text.format`.")),
        }
    }
    let chat = serde_json::from_value(clean(chat)).map_err(|e| invalid("input", &e.to_string()))?;
    Ok((chat, conversation))
}

fn clean(value: Value) -> Value {
    match value {
        Value::Object(map) => Value::Object(
            map.into_iter()
                .filter(|(_, v)| !v.is_null())
                .map(|(k, v)| (k, clean(v)))
                .collect(),
        ),
        Value::Array(items) => Value::Array(items.into_iter().map(clean).collect()),
        other => other,
    }
}

fn usage_of(usage: Option<&Usage>) -> Option<ResponseUsage> {
    usage.map(|u| ResponseUsage {
        input_tokens: u.prompt_tokens,
        output_tokens: u.completion_tokens,
        total_tokens: u.prompt_tokens + u.completion_tokens,
    })
}

fn message_item(id: &str, text: &str, status: &str) -> Value {
    json!({
        "type": "message",
        "id": id,
        "status": status,
        "role": "assistant",
        "content": [{"type": "output_text", "text": text, "annotations": []}],
    })
}

fn call_item(id: &str, call_id: &str, name: &str, arguments: &str, status: &str) -> Value {
    json!({
        "type": "function_call",
        "id": id,
        "call_id": call_id,
        "name": name,
        "arguments": arguments,
        "status": status,
    })
}

/// What every response of one request shares.
#[derive(Clone)]
struct Head {
    id: Uuid,
    created_at: i64,
    model: String,
    previous: Option<String>,
    metadata: Option<Value>,
}

impl Head {
    fn object(
        &self,
        status: &str,
        output: Vec<Value>,
        usage: Option<ResponseUsage>,
    ) -> ResponseObject {
        ResponseObject {
            id: public_id(self.id),
            object: "response".to_owned(),
            created_at: self.created_at,
            status: status.to_owned(),
            model: self.model.clone(),
            output,
            previous_response_id: self.previous.clone(),
            incomplete_details: (status == "incomplete")
                .then(|| json!({"reason": "max_output_tokens"})),
            error: None,
            usage,
            metadata: self.metadata.clone(),
        }
    }
}

fn from_chat(head: &Head, answer: &ChatCompletion) -> ResponseObject {
    let choice = answer.choices.first();
    let mut output = Vec::new();
    if let Some(text) = choice.and_then(|c| c.message.content.as_deref())
        && !text.is_empty()
    {
        output.push(message_item(&random_id("msg"), text, "completed"));
    }
    for call in choice
        .and_then(|c| c.message.tool_calls.as_ref())
        .into_iter()
        .flatten()
    {
        output.push(call_item(
            &random_id("fc"),
            &call.id,
            &call.function.name,
            &call.function.arguments,
            "completed",
        ));
    }
    let status = match choice.and_then(|c| c.finish_reason.as_ref()) {
        Some(FinishReason::Length) => "incomplete",
        _ => "completed",
    };
    head.object(status, output, usage_of(answer.usage.as_ref()))
}

/// Where a finished response is kept, when `store` is on.
#[derive(Clone)]
struct Keep {
    repo: Arc<dyn ResponseRepo>,
    clock: Arc<dyn Clock>,
    user_id: Uuid,
    org_id: Option<Uuid>,
    previous: Option<Uuid>,
    conversation: Vec<Value>,
    ttl_ms: i64,
}

impl Keep {
    async fn put(&self, head: &Head, response: &ResponseObject) -> Result<(), RepoError> {
        let now = self.clock.now();
        let mut conversation = self.conversation.clone();
        conversation.extend(answer_messages(&response.output));
        let row = StoredResponseRow {
            id: head.id,
            user_id: self.user_id,
            org_id: self.org_id,
            previous_id: self.previous,
            model: head.model.clone(),
            body: json!({"response": response, "conversation": conversation}),
            created_at: now,
            expires_at: UnixMillis(now.0.saturating_add(self.ttl_ms)),
        };
        self.repo.put(row).await.map(|_| ())
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Open {
    None,
    Text,
    Tool(u32),
}

/// Chat chunks → Responses events.
struct Stream {
    head: Head,
    keep: Option<Keep>,
    seq: u64,
    started: bool,
    open: Open,
    item_id: String,
    text: String,
    call: (String, String, String),
    output: Vec<Value>,
    stop: Option<FinishReason>,
    usage: Option<Usage>,
}

impl Stream {
    fn new(head: Head, keep: Option<Keep>) -> Self {
        Self {
            head,
            keep,
            seq: 0,
            started: false,
            open: Open::None,
            item_id: String::new(),
            text: String::new(),
            call: Default::default(),
            output: Vec::new(),
            stop: None,
            usage: None,
        }
    }

    fn emit(&mut self, out: &mut Vec<SseFrame>, kind: &str, mut data: Value) {
        data["type"] = json!(kind);
        data["sequence_number"] = json!(self.seq);
        self.seq += 1;
        out.push(event(kind, &data));
    }

    fn start(&mut self, out: &mut Vec<SseFrame>) {
        if self.started {
            return;
        }
        self.started = true;
        let response = self.head.object("in_progress", Vec::new(), None);
        self.emit(out, "response.created", json!({"response": response}));
        self.emit(out, "response.in_progress", json!({"response": response}));
    }

    fn close(&mut self, out: &mut Vec<SseFrame>) {
        let index = self.output.len();
        match self.open {
            Open::None => return,
            Open::Text => {
                let (id, text) = (self.item_id.clone(), std::mem::take(&mut self.text));
                let part = json!({"type": "output_text", "text": text, "annotations": []});
                self.emit(
                    out,
                    "response.output_text.done",
                    json!({
                        "item_id": id, "output_index": index, "content_index": 0, "text": text,
                    }),
                );
                self.emit(
                    out,
                    "response.content_part.done",
                    json!({
                        "item_id": id, "output_index": index, "content_index": 0, "part": part,
                    }),
                );
                let item = message_item(&id, &text, "completed");
                self.emit(
                    out,
                    "response.output_item.done",
                    json!({"output_index": index, "item": item}),
                );
                self.output.push(item);
            }
            Open::Tool(_) => {
                let id = self.item_id.clone();
                let (call_id, name, args) = std::mem::take(&mut self.call);
                self.emit(
                    out,
                    "response.function_call_arguments.done",
                    json!({
                        "item_id": id, "output_index": index, "arguments": args,
                    }),
                );
                let item = call_item(&id, &call_id, &name, &args, "completed");
                self.emit(
                    out,
                    "response.output_item.done",
                    json!({"output_index": index, "item": item}),
                );
                self.output.push(item);
            }
        }
        self.open = Open::None;
    }
}

impl Translate for Stream {
    fn chunk(&mut self, chunk: &ChatCompletionChunk) -> Vec<SseFrame> {
        let mut out = Vec::new();
        self.start(&mut out);
        if let Some(Some(usage)) = &chunk.usage {
            self.usage = Some(usage.clone());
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
                self.item_id = random_id("msg");
                let id = self.item_id.clone();
                let index = self.output.len();
                let item = json!({"type": "message", "id": id, "status": "in_progress", "role": "assistant", "content": []});
                self.emit(
                    &mut out,
                    "response.output_item.added",
                    json!({"output_index": index, "item": item}),
                );
                self.emit(
                    &mut out,
                    "response.content_part.added",
                    json!({
                        "item_id": id, "output_index": index, "content_index": 0,
                        "part": {"type": "output_text", "text": "", "annotations": []},
                    }),
                );
            }
            self.text.push_str(text);
            let (id, index) = (self.item_id.clone(), self.output.len());
            self.emit(
                &mut out,
                "response.output_text.delta",
                json!({
                    "item_id": id, "output_index": index, "content_index": 0, "delta": text,
                }),
            );
        }
        for call in choice.delta.tool_calls.iter().flatten() {
            if self.open != Open::Tool(call.index) {
                self.close(&mut out);
                self.open = Open::Tool(call.index);
                self.item_id = random_id("fc");
                let call_id = call.id.clone().unwrap_or_else(|| random_id("call"));
                let name = call
                    .function
                    .as_ref()
                    .and_then(|f| f.name.clone())
                    .unwrap_or_default();
                self.call = (call_id.clone(), name.clone(), String::new());
                let item = call_item(&self.item_id, &call_id, &name, "", "in_progress");
                let index = self.output.len();
                self.emit(
                    &mut out,
                    "response.output_item.added",
                    json!({"output_index": index, "item": item}),
                );
            }
            if let Some(args) = call.function.as_ref().and_then(|f| f.arguments.as_deref())
                && !args.is_empty()
            {
                self.call.2.push_str(args);
                let (id, index) = (self.item_id.clone(), self.output.len());
                self.emit(
                    &mut out,
                    "response.function_call_arguments.delta",
                    json!({
                        "item_id": id, "output_index": index, "delta": args,
                    }),
                );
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
        let status = if matches!(self.stop, Some(FinishReason::Length)) {
            "incomplete"
        } else {
            "completed"
        };
        let response = self
            .head
            .object(status, self.output.clone(), usage_of(self.usage.as_ref()));
        if let Some(keep) = self.keep.take() {
            let (head, response) = (self.head.clone(), response.clone());
            tokio::spawn(async move {
                if let Err(error) = keep.put(&head, &response).await {
                    tracing::warn!(%error, "storing a streamed response");
                }
            });
        }
        let kind = if status == "completed" {
            "response.completed"
        } else {
            "response.incomplete"
        };
        self.emit(&mut out, kind, json!({"response": response}));
        out
    }
}

/// 403 `feature_disabled` while `features.responses_api` is off for the caller.
fn enabled(state: &AppState, who: &EvalContext) -> Result<(), ApiError> {
    if state.flags.features_responses_api(who) {
        Ok(())
    } else {
        Err(ApiError::new(ErrorCode::FeatureDisabled).param("features.responses_api"))
    }
}

fn ttl_ms(state: &AppState, who: &EvalContext) -> i64 {
    let ttl = state.flags.api_responses_store_ttl(who);
    i64::try_from(ttl.as_millis()).unwrap_or(i64::MAX)
}

/// `POST /v1/responses`.
///
/// # Errors
/// The chat errors; 404 `not_found` for a `previous_response_id` that is not the caller's or
/// expired.
pub async fn create(
    State(state): State<AppState>,
    headers: HeaderMap,
    caller: Caller,
    ApiJson(req): ApiJson<CreateResponse>,
) -> Result<Response, ApiError> {
    caller.key_or_jwt(ApiKeyScope::Inference)?;
    let who = caller.who();
    enabled(&state, &who)?;
    let user_id = caller.principal.user.id;
    let now = state.clock.now();
    let (previous, history) = match &req.previous_response_id {
        None => (None, Vec::new()),
        Some(public) => {
            let id = row_id(public).ok_or_else(|| not_found("previous_response_id"))?;
            let row = match state.repos.responses.get(user_id, id, now).await {
                Ok(row) => row,
                Err(RepoError::NotFound) => return Err(not_found("previous_response_id")),
                Err(error) => return Err(error.into()),
            };
            let history = row.body["conversation"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            (Some(id), history)
        }
    };
    let (chat, conversation) = to_chat(&req, history)?;
    let head = Head {
        id: Uuid::now_v7(),
        created_at: now.as_secs(),
        model: req.model.clone(),
        previous: req.previous_response_id.clone(),
        metadata: req.metadata.clone(),
    };
    let keep = req.store.unwrap_or(true).then(|| Keep {
        repo: state.repos.responses.clone(),
        clock: state.clock.clone(),
        user_id,
        org_id: None,
        previous,
        conversation,
        ttl_ms: ttl_ms(&state, &who),
    });
    Ok(
        match run_chat(&state, &headers, caller, chat, UsageEndpoint::Responses).await {
            Err(response) => response,
            Ok(ChatOutcome::Plain { answer, headers }) => {
                let head = Head {
                    model: answer.model.clone(),
                    ..head
                };
                let response = from_chat(&head, &answer);
                if let Some(keep) = keep
                    && let Err(error) = keep.put(&head, &response).await
                {
                    tracing::warn!(%error, "storing a response");
                }
                with_headers(Json(response).into_response(), headers)
            }
            Ok(ChatOutcome::Stream(stream)) => {
                let s = *stream;
                let head = Head {
                    model: s.fixed.model.clone(),
                    ..head
                };
                let open = s.open;
                let open: sse::Open<Events<OpenAiResponses>> = Box::new(move |lease, cancel| {
                    Box::pin(async move {
                        let (lease, result) = open(lease, cancel).await;
                        let result =
                            result.map(|inner| events::translate(inner, Stream::new(head, keep)));
                        (lease, result)
                    })
                });
                sse::respond(s.ticket, open, s.fixed, s.settings, s.recorder, s.headers)
            }
        },
    )
}

async fn stored(
    state: &AppState,
    caller: &Caller,
    id: &str,
) -> Result<StoredResponseRow, ApiError> {
    caller.key_or_jwt(ApiKeyScope::Inference)?;
    enabled(state, &caller.who())?;
    let id = row_id(id).ok_or_else(|| not_found("response_id"))?;
    let now = state.clock.now();
    match state
        .repos
        .responses
        .get(caller.principal.user.id, id, now)
        .await
    {
        Ok(row) => Ok(row),
        Err(RepoError::NotFound) => Err(not_found("response_id")),
        Err(error) => Err(error.into()),
    }
}

/// `GET /v1/responses/{response_id}`.
///
/// # Errors
/// 404 unless the caller stored it and it has not expired.
pub async fn get(
    State(state): State<AppState>,
    caller: Caller,
    ApiPath(id): ApiPath<String>,
) -> Result<Json<Value>, ApiError> {
    let row = stored(&state, &caller, &id).await?;
    Ok(Json(row.body["response"].clone()))
}

/// `DELETE /v1/responses/{response_id}`.
///
/// # Errors
/// As [`get`].
pub async fn delete(
    State(state): State<AppState>,
    caller: Caller,
    ApiPath(id): ApiPath<String>,
) -> Result<Json<ResponseDeleted>, ApiError> {
    let row = stored(&state, &caller, &id).await?;
    match state
        .repos
        .responses
        .delete(caller.principal.user.id, row.id)
        .await
    {
        Ok(()) | Err(RepoError::NotFound) => {}
        Err(error) => return Err(error.into()),
    }
    Ok(Json(ResponseDeleted {
        id: public_id(row.id),
        object: "response".to_owned(),
        deleted: true,
    }))
}

/// Deletes expired stored responses every hour, until shutdown.
pub fn spawn_purge(state: &AppState) {
    let state = state.clone();
    tokio::spawn(async move {
        loop {
            tokio::select! {
                () = state.shutdown.cancelled() => return,
                () = tokio::time::sleep(std::time::Duration::from_secs(3600)) => {}
            }
            if let Err(error) = state.repos.responses.purge_expired(state.clock.now()).await {
                tracing::warn!(%error, "purging stored responses");
            }
        }
    });
}
