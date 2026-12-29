//! OpenAI Chat Completions adapters: Manthan Server, OpenAI, and any OpenAI-compatible endpoint
//! (Ollama, vLLM, llama-server, OpenRouter, ...). The wire types are `manthan-protocol`'s.
//!
//! Request mapping: the system blocks become one `system` message (chat templates of local
//! models accept only one, first); `tool_result` blocks become `tool` messages in order, before
//! any text of the same user message; assistant `reasoning` goes back as `reasoning_content`
//! (Manthan Server and compatible endpoints only; OpenAI drops it).
//!
//! Stream mapping: `delta.content` → `text_delta`, `delta.reasoning_content` (or `reasoning`)
//! → `reasoning_delta`, `delta.tool_calls[i]` fragments → `tool_call_start`/`_delta`/`_end` per
//! `index` (an id unique to the stream is made up when the server sends none; a new id at an index already in use
//! starts a new call, for servers that number each chunk's calls from 0), the final usage chunk → `usage`
//! (`input_tokens` = `prompt_tokens` − cached), `finish_reason` → `stop` once `[DONE]` (or the
//! end of the body) arrives, so usage comes first. A `stop` finish after tool calls is reported
//! as `tool_use` (some servers send `stop` there).

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use manthan_agent_protocol::{ToolCallId, Usage};
use manthan_protocol::openai::{
    AssistantMessage, ChatCompletionChunk, ChatCompletionRequest, ChatMessage, ContentPart,
    FinishReason, FunctionCall, FunctionDefinition, ImageUrl, InstructionMessage, KnownContentPart,
    MessageContent, ModelList, StreamOptions, Tool, ToolCall, ToolChoice as WireToolChoice,
    ToolChoiceMode, ToolMessage, UserMessage,
};
use manthan_protocol::sse::{StreamEvent, decode_data};
use reqwest::Method;
use serde_json::Value;

use crate::caps::{self, CapsCache, Reported};
use crate::http::{self, ErrorDetail, EventDecoder, Http, Payload};
use crate::think::{Piece, ThinkSplitter};
use crate::{
    ChatRequest, ContentBlock, ModelCapabilities, ModelInfo, ModelProvider, PromptCache,
    ProviderConfig, ProviderError, ProviderEvent, ProviderStream, ReasoningEffort, Role,
    StopReason, TokenCount, ToolChoice, Transcription, TranscriptionRequest,
};

/// Which OpenAI-format server this is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Flavor {
    /// Manthan Server: `/v1/models` carries capabilities, `/v1/tokenize` counts exactly.
    Manthan,
    /// OpenAI itself: `max_completion_tokens`, no `reasoning_content` in requests.
    OpenAi,
    /// Anything else speaking the format.
    Compatible,
}

/// An OpenAI-format provider.
pub(crate) struct OpenAiProvider {
    name: String,
    flavor: Flavor,
    config: ProviderConfig,
    http: Http,
    caps: CapsCache,
    /// The server answered 404/405 to the tokenize endpoint: estimate from now on.
    no_tokenizer: AtomicBool,
}

impl OpenAiProvider {
    pub(crate) fn new(name: &str, flavor: Flavor, config: &ProviderConfig, http: Http) -> Self {
        Self {
            name: name.to_owned(),
            flavor,
            config: config.clone(),
            http,
            caps: CapsCache::default(),
            no_tokenizer: AtomicBool::new(false),
        }
    }

    async fn model_list(&self) -> Result<ModelList, ProviderError> {
        let value: Value = self.http.json(Method::GET, "models", None, None).await?;
        model_list_of(value)
    }

    /// Manthan Server: the caller's plan caps output tokens; best effort.
    async fn plan_output_cap(&self) -> Option<u64> {
        let me: Value = self.http.json(Method::GET, "me", None, None).await.ok()?;
        me.pointer("/plan/max_output_tokens")
            .and_then(Value::as_u64)
    }
}

#[async_trait]
impl ModelProvider for OpenAiProvider {
    fn name(&self) -> &str {
        &self.name
    }

    async fn list_models(&self) -> Result<Vec<ModelInfo>, ProviderError> {
        let list = self.model_list().await?;
        Ok(list
            .data
            .into_iter()
            .map(|m| {
                let reported = reported_of(&m);
                let capabilities =
                    caps::resolve(&self.name, &m.id, &self.config, &reported, prompt_cache()).ok();
                ModelInfo {
                    id: m.id,
                    capabilities,
                }
            })
            .collect())
    }

    async fn capabilities(&self, model: &str) -> Result<ModelCapabilities, ProviderError> {
        if let Some(caps) = self.caps.get(model) {
            return Ok(caps);
        }
        let mut reported = Reported::default();
        if self.flavor == Flavor::Manthan {
            let list = self.model_list().await?;
            let entry = list
                .data
                .iter()
                .find(|m| m.id == model)
                .ok_or_else(|| ProviderError::UnknownModel(model.to_owned()))?;
            reported = reported_of(entry);
            reported.max_output_tokens = self.plan_output_cap().await;
        }
        let caps = caps::resolve(&self.name, model, &self.config, &reported, prompt_cache())?;
        self.caps.put(model, &caps);
        Ok(caps)
    }

    async fn stream_chat(&self, request: ChatRequest) -> Result<ProviderStream, ProviderError> {
        if !request.tools.is_empty()
            && let Some(caps) = self.caps.get(&request.model)
            && !caps.tool_calling
        {
            return Err(ProviderError::Unsupported(format!(
                "{} does not support tool calling",
                request.model
            )));
        }
        let body = to_wire(self.flavor, &request)?;
        let body = serde_json::to_value(&body)
            .map_err(|e| ProviderError::InvalidRequest(format!("request: {e}")))?;
        let response = self
            .http
            .send(
                Method::POST,
                "chat/completions",
                Some(&body),
                Some(&request.model),
            )
            .await?;
        Ok(http::event_stream(
            response,
            ChunkDecoder::new(self.config.think_tags),
        ))
    }

    async fn embed(&self, model: &str, inputs: &[String]) -> Result<Vec<Vec<f32>>, ProviderError> {
        if inputs.is_empty() {
            return Ok(Vec::new());
        }
        let body = serde_json::json!({
            "model": model,
            "input": inputs,
            "encoding_format": "float",
        });
        let value = self
            .http
            .json::<Value>(Method::POST, "embeddings", Some(&body), Some(model))
            .await?;
        embeddings_of(&value, inputs.len())
    }

    async fn count_tokens(&self, request: &ChatRequest) -> Result<TokenCount, ProviderError> {
        if self.flavor != Flavor::Manthan || self.no_tokenizer.load(Ordering::Relaxed) {
            return Ok(caps::estimate(request));
        }
        let wire = to_wire(self.flavor, request)?;
        let body = serde_json::json!({
            "model": wire.model,
            "messages": wire.messages,
            "tools": wire.tools,
        });
        // No model name for errors here: a 404 means the route is missing, not the model.
        match self
            .http
            .json::<Value>(Method::POST, "tokenize", Some(&body), None)
            .await
        {
            Ok(value) => {
                let tokens = value
                    .get("prompt_tokens")
                    .and_then(Value::as_u64)
                    .ok_or_else(|| {
                        ProviderError::Protocol("tokenize: no `prompt_tokens` in the answer".into())
                    })?;
                Ok(TokenCount {
                    tokens,
                    exact: true,
                })
            }
            // No tokenize route on this server (yet): estimate, and stop asking.
            Err(ProviderError::InvalidRequest(m))
                if m.starts_with("HTTP 404") || m.starts_with("HTTP 405") =>
            {
                self.no_tokenizer.store(true, Ordering::Relaxed);
                tracing::debug!(provider = %self.name, "no tokenize endpoint; estimating");
                Ok(caps::estimate(request))
            }
            Err(e) => Err(e),
        }
    }

    async fn transcribe(
        &self,
        request: TranscriptionRequest,
    ) -> Result<Transcription, ProviderError> {
        let mut fields = vec![
            ("model", request.model.as_str()),
            ("response_format", "verbose_json"),
        ];
        if let Some(language) = &request.language {
            fields.push(("language", language.as_str()));
        }
        let (content_type, body) = multipart(
            &fields,
            (
                "file",
                &request.file_name,
                "application/octet-stream",
                &request.audio,
            ),
        );
        let response = self
            .http
            .send_payload(
                Method::POST,
                "audio/transcriptions",
                &Payload::Bytes {
                    content_type,
                    bytes: bytes::Bytes::from(body),
                },
                Some(&request.model),
            )
            .await?;
        let text = http::read_body(response, MAX_TRANSCRIPT_BODY).await?;
        serde_json::from_str::<Transcription>(&text)
            .map_err(|e| ProviderError::Protocol(format!("invalid transcription answer: {e}")))
    }
}

/// Most bytes of a transcription answer read.
const MAX_TRANSCRIPT_BODY: usize = 16 * 1024 * 1024;

/// A `multipart/form-data` body of text fields and one file, with a boundary that does not
/// occur in the data.
pub(crate) fn multipart(
    fields: &[(&str, &str)],
    file: (&str, &str, &str, &[u8]),
) -> (String, Vec<u8>) {
    let (field, file_name, content_type, data) = file;
    let mut seed: u64 = 0x9e37_79b9_7f4a_7c15 ^ data.len() as u64;
    let boundary = loop {
        seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
        let candidate = format!("manthan-{seed:016x}");
        if !data
            .windows(candidate.len())
            .any(|w| w == candidate.as_bytes())
        {
            break candidate;
        }
    };
    let clean = |s: &str| s.replace(['"', '\r', '\n'], "_");
    let mut body = Vec::with_capacity(data.len() + 512);
    for (name, value) in fields {
        body.extend_from_slice(
            format!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"{}\"\r\n\r\n{value}\r\n",
                clean(name)
            )
            .as_bytes(),
        );
    }
    body.extend_from_slice(
        format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"{}\"; filename=\"{}\"\r\nContent-Type: {}\r\n\r\n",
            clean(field),
            clean(file_name),
            clean(content_type)
        )
        .as_bytes(),
    );
    body.extend_from_slice(data);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    (format!("multipart/form-data; boundary={boundary}"), body)
}

/// The vectors of an embeddings answer, in input order; anything malformed is a protocol error.
/// Values become `f32`, which keeps what matters for cosine similarity.
#[allow(clippy::cast_possible_truncation)]
fn embeddings_of(value: &Value, inputs: usize) -> Result<Vec<Vec<f32>>, ProviderError> {
    let bad = |what: &str| ProviderError::Protocol(format!("embeddings: {what}"));
    let data = value
        .get("data")
        .and_then(Value::as_array)
        .ok_or_else(|| bad("no `data` list in the answer"))?;
    if data.len() != inputs {
        return Err(bad(&format!("{} vectors for {inputs} inputs", data.len())));
    }
    let mut out: Vec<Option<Vec<f32>>> = vec![None; inputs];
    for (n, entry) in data.iter().enumerate() {
        let index = entry
            .get("index")
            .and_then(Value::as_u64)
            .and_then(|i| usize::try_from(i).ok())
            .unwrap_or(n);
        let vector: Vec<f32> = entry
            .get("embedding")
            .and_then(Value::as_array)
            .ok_or_else(|| bad("an entry without an `embedding` list"))?
            .iter()
            .map(|v| {
                v.as_f64()
                    .filter(|f| f.is_finite())
                    .map(|f| f as f32)
                    .ok_or_else(|| bad("a value that is not a finite number"))
            })
            .collect::<Result<_, _>>()?;
        if vector.is_empty() {
            return Err(bad("an empty vector"));
        }
        let slot = out
            .get_mut(index)
            .ok_or_else(|| bad(&format!("index {index} out of range")))?;
        if slot.replace(vector).is_some() {
            return Err(bad(&format!("index {index} twice")));
        }
    }
    out.into_iter()
        .map(|v| v.ok_or_else(|| bad("a missing index")))
        .collect()
}

fn prompt_cache() -> PromptCache {
    PromptCache::AutomaticPrefix
}

/// Capabilities from a `/v1/models` entry (Manthan's `manthan` extension; others report none).
fn reported_of(model: &manthan_protocol::openai::Model) -> Reported {
    let Some(ext) = &model.manthan else {
        return Reported::default();
    };
    let has = |c: &str| ext.capabilities.iter().any(|x| x == c);
    Reported {
        context_window: ext.max_context.map(u64::from),
        vision: Some(has("vision")),
        tool_calling: Some(has("tools")),
        reasoning: Some(has("reasoning")),
        ..Reported::default()
    }
}

/// Builds the wire request.
pub(crate) fn to_wire(
    flavor: Flavor,
    request: &ChatRequest,
) -> Result<ChatCompletionRequest, ProviderError> {
    let mut messages = Vec::with_capacity(request.messages.len() + 1);
    if !request.system.is_empty() {
        messages.push(ChatMessage::System(InstructionMessage {
            content: MessageContent::Text(request.system.join("\n\n")),
            name: None,
        }));
    }
    for message in &request.messages {
        match message.role {
            Role::User => user_messages(message, &mut messages),
            Role::Assistant => messages.push(assistant_message(flavor, message)?),
        }
    }
    let tools = (!request.tools.is_empty()).then(|| {
        request
            .tools
            .iter()
            .map(|t| Tool {
                tool_type: "function".into(),
                function: Some(FunctionDefinition {
                    name: t.name.clone(),
                    description: Some(t.description.clone()),
                    parameters: Some(t.input_schema.clone()),
                    strict: None,
                }),
            })
            .collect()
    });
    let tool_choice = tools.as_ref().map(|_| {
        WireToolChoice::Mode(match request.tool_choice {
            ToolChoice::Auto => ToolChoiceMode::Auto,
            ToolChoice::None => ToolChoiceMode::None,
            ToolChoice::Required => ToolChoiceMode::Required,
        })
    });
    let max = request
        .max_output_tokens
        .map(|n| u32::try_from(n).unwrap_or(u32::MAX));
    let (max_completion_tokens, max_tokens) = match flavor {
        Flavor::OpenAi => (max, None),
        Flavor::Manthan | Flavor::Compatible => (None, max),
    };
    Ok(ChatCompletionRequest {
        model: request.model.clone(),
        messages,
        max_completion_tokens,
        max_tokens,
        temperature: request.temperature.map(f64::from),
        top_p: None,
        n: None,
        stop: None,
        stream: Some(true),
        stream_options: Some(StreamOptions {
            include_usage: Some(true),
        }),
        presence_penalty: None,
        frequency_penalty: None,
        seed: None,
        logprobs: None,
        top_logprobs: None,
        logit_bias: None,
        tools,
        tool_choice,
        parallel_tool_calls: None,
        response_format: None,
        user: None,
        reasoning_effort: request.reasoning.map(|r| {
            match r {
                ReasoningEffort::Low => "low",
                ReasoningEffort::Medium => "medium",
                ReasoningEffort::High => "high",
            }
            .to_owned()
        }),
        extra: manthan_protocol::ExtraFields::new(),
    })
}

fn user_messages(message: &crate::Message, out: &mut Vec<ChatMessage>) {
    // Tool results become `tool` messages; text and images after them one `user` message
    // (parts when it holds an image, so their order is kept).
    let mut parts: Vec<ContentPart> = Vec::new();
    let mut text = Vec::new();
    let mut has_image = false;
    for block in &message.content {
        match block {
            ContentBlock::ToolResult {
                id,
                content,
                is_error,
            } => out.push(ChatMessage::Tool(ToolMessage {
                content: MessageContent::Text(if *is_error && !content.starts_with("Error") {
                    format!("Error: {content}")
                } else {
                    content.clone()
                }),
                tool_call_id: id.0.clone(),
            })),
            ContentBlock::Text { text: t } if !t.is_empty() => {
                text.push(t.as_str());
                parts.push(ContentPart::Known(KnownContentPart::Text {
                    text: t.clone(),
                }));
            }
            ContentBlock::Image { media_type, data } => {
                has_image = true;
                parts.push(ContentPart::Known(KnownContentPart::ImageUrl {
                    image_url: ImageUrl {
                        url: format!("data:{media_type};base64,{data}"),
                        detail: None,
                    },
                }));
            }
            _ => {}
        }
    }
    if has_image {
        out.push(ChatMessage::User(UserMessage {
            content: MessageContent::Parts(parts),
            name: None,
        }));
    } else if !text.is_empty() {
        out.push(ChatMessage::User(UserMessage {
            content: MessageContent::Text(text.join("\n\n")),
            name: None,
        }));
    }
}

fn assistant_message(
    flavor: Flavor,
    message: &crate::Message,
) -> Result<ChatMessage, ProviderError> {
    let mut text = String::new();
    let mut reasoning = String::new();
    let mut calls = Vec::new();
    for block in &message.content {
        match block {
            ContentBlock::Text { text: t } => text.push_str(t),
            ContentBlock::Reasoning { text: t, .. } => reasoning.push_str(t),
            ContentBlock::ToolUse { id, name, input } => calls.push(ToolCall {
                id: id.0.clone(),
                call_type: "function".into(),
                function: FunctionCall {
                    name: name.clone(),
                    arguments: serde_json::to_string(input)
                        .map_err(|e| ProviderError::InvalidRequest(format!("tool input: {e}")))?,
                },
            }),
            _ => {}
        }
    }
    Ok(ChatMessage::Assistant(AssistantMessage {
        content: (!text.is_empty() || calls.is_empty()).then_some(MessageContent::Text(text)),
        name: None,
        refusal: None,
        tool_calls: (!calls.is_empty()).then_some(calls),
        reasoning_content: (flavor != Flavor::OpenAi && !reasoning.is_empty()).then_some(reasoning),
    }))
}

/// One tool call being assembled.
#[derive(Default)]
struct ToolState {
    id: Option<String>,
    name: Option<String>,
    started: bool,
    ended: bool,
    /// Argument text that arrived before the name.
    pending: String,
}

/// Normalises `chat.completion.chunk`s.
#[derive(Default)]
pub(crate) struct ChunkDecoder {
    /// Tool calls by position in the response (the emitted `index`).
    tools: BTreeMap<u32, ToolState>,
    /// The position of the call each wire `index` currently feeds.
    slots: BTreeMap<u32, u32>,
    /// Prefix of made-up tool call ids (unique per stream), for servers that send none.
    id_prefix: String,
    finish: Option<StopReason>,
    usage: Option<Usage>,
    finished: bool,
    /// Splits `<think>…</think>` out of the answer text (`think_tags`); `None` when off.
    think: Option<ThinkSplitter>,
}

/// Streams started by this process, so made-up tool call ids never repeat within it.
static STREAMS: AtomicU64 = AtomicU64::new(0);

impl ChunkDecoder {
    fn new(think_tags: bool) -> Self {
        let millis = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_millis());
        let stream = STREAMS.fetch_add(1, Ordering::Relaxed);
        Self {
            id_prefix: format!("call_{millis:x}{stream:x}_"),
            think: think_tags.then(ThinkSplitter::new),
            ..Self::default()
        }
    }

    fn start_ready(&mut self, index: u32, out: &mut Vec<ProviderEvent>) {
        let Some(tool) = self.tools.get_mut(&index) else {
            return;
        };
        if tool.started || tool.ended {
            return;
        }
        let Some(name) = tool.name.clone() else {
            return;
        };
        tool.started = true;
        out.push(ProviderEvent::ToolCallStart {
            index,
            id: ToolCallId(
                tool.id
                    .clone()
                    .unwrap_or_else(|| format!("{}{index}", self.id_prefix)),
            ),
            name,
        });
        let pending = std::mem::take(&mut tool.pending);
        if !pending.is_empty() {
            out.push(ProviderEvent::ToolCallDelta {
                index,
                json: pending,
            });
        }
    }

    /// The position of the call a fragment with wire index `wire` and `id` belongs to. A wire
    /// index seen for the first time, or one that arrives with a different id than its call has
    /// (servers that number each chunk's calls from 0, such as Ollama's compatibility layer),
    /// starts a new call at the next position and ends the open ones.
    fn slot(
        &mut self,
        wire: u32,
        id: Option<&str>,
        out: &mut Vec<ProviderEvent>,
    ) -> Result<u32, ProviderError> {
        if let Some(&slot) = self.slots.get(&wire) {
            let same_call = match (id, self.tools.get(&slot).and_then(|t| t.id.as_deref())) {
                (Some(new), Some(old)) => new == old,
                _ => true,
            };
            if same_call {
                return Ok(slot);
            }
        }
        let next = u32::try_from(self.tools.len()).unwrap_or(u32::MAX);
        self.end_tools(Some(next), out)?;
        self.slots.insert(wire, next);
        Ok(next)
    }

    /// Ends open tool calls with an index below `below` (all with `None`).
    fn end_tools(
        &mut self,
        below: Option<u32>,
        out: &mut Vec<ProviderEvent>,
    ) -> Result<(), ProviderError> {
        for (&index, tool) in &mut self.tools {
            if below.is_some_and(|b| index >= b) || tool.ended {
                continue;
            }
            if !tool.started {
                return Err(ProviderError::Protocol(format!(
                    "tool call {index} has no function name"
                )));
            }
            tool.ended = true;
            out.push(ProviderEvent::ToolCallEnd { index });
        }
        Ok(())
    }

    /// Answer text, with `<think>…</think>` at its start given out as reasoning.
    fn text(&mut self, text: &str, out: &mut Vec<ProviderEvent>) {
        match &mut self.think {
            Some(splitter) => {
                let pieces = splitter.push(text);
                push_pieces(pieces, out);
            }
            None => out.push(ProviderEvent::TextDelta { text: text.into() }),
        }
    }

    /// Ends the answer; `closed`: the connection closed without `[DONE]`.
    fn finish(&mut self, out: &mut Vec<ProviderEvent>, closed: bool) -> Result<(), ProviderError> {
        if let Some(splitter) = &mut self.think {
            push_pieces(splitter.finish(), out);
        }
        let Some(reason) = self.finish.take() else {
            // Cut off: the connection closed early, as when the network drops, so it may work
            // when tried again. A `[DONE]` without any finish reason is a server that does not
            // follow the protocol.
            return Err(if closed {
                ProviderError::Unavailable(
                    "the connection closed before the answer was complete (the stream had no finish_reason)".into(),
                )
            } else {
                ProviderError::Protocol("the stream ended with [DONE] but no finish_reason".into())
            });
        };
        self.end_tools(None, out)?;
        if let Some(usage) = self.usage.take() {
            out.push(ProviderEvent::Usage { usage });
        }
        out.push(ProviderEvent::Stop { reason });
        self.finished = true;
        Ok(())
    }
}

/// Reads a `/models` answer. Only `data[].id` is needed: compatible servers that leave out
/// `object`, `created` or `owned_by` (or send the list without its `object`) are read too.
fn model_list_of(mut value: Value) -> Result<ModelList, ProviderError> {
    if let Some(list) = value.as_object_mut() {
        list.entry("object").or_insert_with(|| Value::from("list"));
        if let Some(Value::Array(models)) = list.get_mut("data") {
            for model in models.iter_mut().filter_map(Value::as_object_mut) {
                model
                    .entry("object")
                    .or_insert_with(|| Value::from("model"));
                model.entry("created").or_insert_with(|| Value::from(0));
                model.entry("owned_by").or_insert_with(|| Value::from(""));
            }
        }
    }
    serde_json::from_value(value)
        .map_err(|e| ProviderError::Protocol(format!("invalid JSON from models: {e}")))
}

fn push_pieces(pieces: Vec<Piece>, out: &mut Vec<ProviderEvent>) {
    for piece in pieces {
        out.push(match piece {
            Piece::Reasoning(text) => ProviderEvent::ReasoningDelta { text },
            Piece::Text(text) => ProviderEvent::TextDelta { text },
        });
    }
}

fn stop_reason(reason: &FinishReason, saw_tools: bool) -> StopReason {
    match reason {
        FinishReason::Stop if saw_tools => StopReason::ToolUse,
        FinishReason::Stop => StopReason::EndTurn,
        FinishReason::Length => StopReason::MaxTokens,
        FinishReason::ToolCalls | FinishReason::FunctionCall => StopReason::ToolUse,
        FinishReason::ContentFilter => StopReason::ContentFilter,
        FinishReason::Other(other) => StopReason::Other {
            reason: other.clone(),
        },
    }
}

fn usage_of(usage: &manthan_protocol::openai::Usage) -> Usage {
    let cached = usage
        .prompt_tokens_details
        .as_ref()
        .and_then(|d| d.cached_tokens)
        .unwrap_or(0);
    Usage {
        input_tokens: usage.prompt_tokens.saturating_sub(cached),
        output_tokens: usage.completion_tokens,
        cache_read_tokens: cached,
        cache_write_tokens: 0,
    }
}

/// Most characters of an unreadable stream event quoted in its error.
const QUOTED_CHUNK_CHARS: usize = 80;

/// The error for a stream event that is not a chunk: what the parser said and the start of
/// what came, so the person can see what the server sent. Not retried: the same server sends
/// the same thing again.
pub(crate) fn unreadable(data: &str, e: &serde_json::Error) -> ProviderError {
    let mut quoted: String = data.chars().take(QUOTED_CHUNK_CHARS).collect();
    if data.chars().count() > QUOTED_CHUNK_CHARS {
        quoted.push('…');
    }
    ProviderError::Protocol(format!(
        "the server sent a stream event that could not be read ({e}): {quoted:?}"
    ))
}

impl EventDecoder for ChunkDecoder {
    fn data(&mut self, json: &str, out: &mut Vec<ProviderEvent>) -> Result<(), ProviderError> {
        let chunk: ChatCompletionChunk = match decode_data(json) {
            Ok(StreamEvent::Chunk(chunk)) => chunk,
            Ok(StreamEvent::Error(body)) => {
                let detail =
                    ErrorDetail::from_value(&serde_json::to_value(&body.error).unwrap_or_default());
                return Err(http::classify(None, &detail, None, None));
            }
            Err(e) => return Err(unreadable(json, &e)),
        };
        if let Some(Some(usage)) = &chunk.usage {
            self.usage = Some(usage_of(usage));
        }
        for choice in chunk.choices.iter().filter(|c| c.index == 0) {
            let delta = &choice.delta;
            let reasoning = delta
                .reasoning_content
                .as_deref()
                .or_else(|| delta.extra.get("reasoning").and_then(Value::as_str));
            if let Some(text) = reasoning.filter(|t| !t.is_empty()) {
                out.push(ProviderEvent::ReasoningDelta { text: text.into() });
            }
            if let Some(text) = delta.content.as_ref().filter(|t| !t.is_empty()) {
                self.text(text, out);
            }
            if let Some(text) = delta.refusal.as_ref().filter(|t| !t.is_empty()) {
                out.push(ProviderEvent::TextDelta { text: text.clone() });
            }
            for call in delta.tool_calls.iter().flatten() {
                let id = call.id.as_ref().filter(|id| !id.is_empty());
                let index = self.slot(call.index, id.map(String::as_str), out)?;
                let tool = self.tools.entry(index).or_default();
                if tool.ended {
                    return Err(ProviderError::Protocol(format!(
                        "tool call {index} continued after a later one started"
                    )));
                }
                if let Some(id) = id {
                    tool.id.get_or_insert_with(|| id.clone());
                }
                let function = call.function.clone().unwrap_or_default();
                if let Some(name) = function.name.filter(|n| !n.is_empty()) {
                    tool.name.get_or_insert(name);
                }
                let args = function.arguments.unwrap_or_default();
                let started = tool.started;
                if !started {
                    tool.pending.push_str(&args);
                }
                self.start_ready(index, out);
                if started && !args.is_empty() {
                    out.push(ProviderEvent::ToolCallDelta { index, json: args });
                }
            }
            if let Some(reason) = &choice.finish_reason {
                self.finish = Some(stop_reason(reason, !self.tools.is_empty()));
            }
        }
        Ok(())
    }

    fn done(&mut self, out: &mut Vec<ProviderEvent>) -> Result<(), ProviderError> {
        self.finish(out, false)
    }

    fn eof(&mut self, out: &mut Vec<ProviderEvent>) -> Result<(), ProviderError> {
        if self.finished {
            return Ok(());
        }
        self.finish(out, true)
    }

    fn finished(&self) -> bool {
        self.finished
    }
}
