//! Anthropic Messages API adapter (`POST messages`, `POST messages/count_tokens`, `GET models`),
//! raw HTTP against the documented wire format (API version [`API_VERSION`]; a configured
//! `anthropic-version` header replaces it).
//!
//! Request mapping: `system` → text blocks; `tools` → `{name, description, input_schema}`;
//! `reasoning` blocks → `thinking` blocks with their signature (blocks without one are dropped:
//! the API rejects them); `tool_result` → `{tool_use_id, content, is_error}`. Empty text is
//! dropped (the API requires non-empty text), and so is a message left empty. `temperature` is
//! not sent: this API version rejects sampling parameters. `max_tokens` is required, so without
//! `max_output_tokens` the model's output cap is sent. `reasoning: Some(effort)` sends
//! `thinking: {type: adaptive, display: summarized}` and `output_config.effort`.
//! `ToolChoice::Required` becomes `tool_choice: {type: any}`, which the current Claude models
//! (Opus 5.5, Sonnet 5.5, Fable 5.1 and later) and any request with thinking on reject with a 400
//! (`InvalidRequest`): use `Auto` with those models.
//!
//! Prompt caching: each [`CachePoint`] puts `cache_control: {type: ephemeral}` on the last tool,
//! the last system block, or the last block of message `index`; at most four (the API's limit),
//! keeping the ones furthest into the prompt.
//!
//! Stream mapping: `text_delta` → `text_delta`; `thinking_delta` → `reasoning_delta` (empty ones
//! skipped), `signature_delta` → `reasoning_signature`; a `tool_use` block → `tool_call_start`,
//! its `input_json_delta`s → `tool_call_delta`, its `content_block_stop` → `tool_call_end`, with
//! tool calls numbered 0, 1, ... in order; `message_start`/`message_delta` usage → `usage`
//! (cumulative; `input_tokens` = uncached input + cache writes); `message_stop` → `stop` with the
//! `message_delta` stop reason (`refusal` → `content_filter`, `model_context_window_exceeded` →
//! `max_tokens`). `ping` and unknown events are ignored; an `error` event ends the stream.
//! `redacted_thinking` and server-tool blocks are skipped (`ContentBlock` cannot carry them).

use std::collections::HashMap;

use async_trait::async_trait;
use manthan_agent_protocol::{ToolCallId, Usage};
use reqwest::Method;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::caps::{self, CapsCache, Reported};
use crate::http::{self, ErrorDetail, EventDecoder, Http};
use crate::{
    CachePoint, ChatRequest, ContentBlock, ModelCapabilities, ModelInfo, ModelProvider,
    PromptCache, ProviderConfig, ProviderError, ProviderEvent, ProviderStream, ReasoningEffort,
    Role, StopReason, TokenCount, ToolChoice,
};

/// The `anthropic-version` this adapter's wire format follows.
pub const API_VERSION: &str = "2026-10-21";
/// The API accepts at most this many `cache_control` breakpoints per request.
const MAX_BREAKPOINTS: usize = 4;
/// Page size for `GET models`.
const PAGE: u32 = 1000;

/// The Anthropic provider.
pub(crate) struct AnthropicProvider {
    name: String,
    config: ProviderConfig,
    http: Http,
    caps: CapsCache,
}

impl AnthropicProvider {
    pub(crate) fn new(name: &str, config: &ProviderConfig, http: Http) -> Self {
        Self {
            name: name.to_owned(),
            config: config.clone(),
            http,
            caps: CapsCache::default(),
        }
    }

    fn resolve(&self, info: &WireModel) -> Result<ModelCapabilities, ProviderError> {
        caps::resolve(
            &self.name,
            &info.id,
            &self.config,
            &info.reported(),
            if self.config.prompt_cache {
                PromptCache::Breakpoints
            } else {
                PromptCache::None
            },
        )
    }
}

/// A `GET models` entry (only the fields used).
#[derive(Debug, Deserialize)]
struct WireModel {
    id: String,
    #[serde(default)]
    max_input_tokens: Option<u64>,
    #[serde(default)]
    max_tokens: Option<u64>,
    #[serde(default)]
    capabilities: Option<Value>,
}

impl WireModel {
    fn reported(&self) -> Reported {
        let supported = |path: &str| {
            self.capabilities
                .as_ref()
                .and_then(|c| c.pointer(path))
                .and_then(Value::as_bool)
        };
        Reported {
            context_window: self.max_input_tokens.filter(|&n| n > 0),
            max_output_tokens: self.max_tokens.filter(|&n| n > 0),
            vision: supported("/image_input/supported"),
            tool_calling: Some(true),
            parallel_tool_calls: Some(true),
            reasoning: supported("/thinking/supported"),
        }
    }
}

#[derive(Debug, Deserialize)]
struct ModelPage {
    data: Vec<WireModel>,
    #[serde(default)]
    has_more: bool,
    #[serde(default)]
    last_id: Option<String>,
}

#[async_trait]
impl ModelProvider for AnthropicProvider {
    fn name(&self) -> &str {
        &self.name
    }

    async fn list_models(&self) -> Result<Vec<ModelInfo>, ProviderError> {
        let mut out = Vec::new();
        let mut after: Option<String> = None;
        loop {
            let path = match &after {
                Some(id) => format!("models?limit={PAGE}&after_id={id}"),
                None => format!("models?limit={PAGE}"),
            };
            let page: ModelPage = self.http.json(Method::GET, &path, None, None).await?;
            for model in &page.data {
                let capabilities = self.resolve(model).ok();
                if let Some(caps) = &capabilities {
                    self.caps.put(&model.id, caps);
                }
                out.push(ModelInfo {
                    id: model.id.clone(),
                    capabilities,
                });
            }
            match page.last_id {
                Some(last) if page.has_more && !page.data.is_empty() => after = Some(last),
                _ => return Ok(out),
            }
        }
    }

    async fn capabilities(&self, model: &str) -> Result<ModelCapabilities, ProviderError> {
        if let Some(caps) = self.caps.get(model) {
            return Ok(caps);
        }
        let path = format!("models/{}", url_segment(model));
        let info: WireModel = self
            .http
            .json(Method::GET, &path, None, Some(model))
            .await?;
        let caps = self.resolve(&info)?;
        self.caps.put(model, &caps);
        Ok(caps)
    }

    async fn stream_chat(&self, request: ChatRequest) -> Result<ProviderStream, ProviderError> {
        let max_tokens = match request.max_output_tokens {
            Some(n) => n,
            None => self.capabilities(&request.model).await?.max_output_tokens,
        };
        let mut body = to_wire(&request, self.config.prompt_cache);
        body["max_tokens"] = json!(max_tokens);
        body["stream"] = json!(true);
        let response = self
            .http
            .send(Method::POST, "messages", Some(&body), Some(&request.model))
            .await?;
        Ok(http::event_stream(response, EventMapper::default()))
    }

    async fn count_tokens(&self, request: &ChatRequest) -> Result<TokenCount, ProviderError> {
        let body = to_wire(request, self.config.prompt_cache);
        let count: Count = self
            .http
            .json(
                Method::POST,
                "messages/count_tokens",
                Some(&body),
                Some(&request.model),
            )
            .await?;
        Ok(TokenCount {
            tokens: count.input_tokens,
            exact: true,
        })
    }
}

#[derive(Deserialize)]
struct Count {
    input_tokens: u64,
}

/// Percent-encodes a path segment (model ids are plain, but never trust that).
fn url_segment(text: &str) -> String {
    text.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                char::from(b).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// The request body without `max_tokens` and `stream` (so `count_tokens` can use it as is).
pub(crate) fn to_wire(request: &ChatRequest, prompt_cache: bool) -> Value {
    let cache = |v: &mut Value| {
        v["cache_control"] = json!({"type": "ephemeral"});
    };
    let points = if prompt_cache {
        breakpoints(request)
    } else {
        Vec::new()
    };

    let mut tools: Vec<Value> = request
        .tools
        .iter()
        .map(|t| {
            json!({
                "name": t.name,
                "description": t.description,
                "input_schema": t.input_schema,
            })
        })
        .collect();
    if points.contains(&CachePoint::Tools)
        && let Some(last) = tools.last_mut()
    {
        cache(last);
    }

    let mut system: Vec<Value> = request
        .system
        .iter()
        .filter(|s| !s.is_empty())
        .map(|s| json!({"type": "text", "text": s}))
        .collect();
    if points.contains(&CachePoint::System)
        && let Some(last) = system.last_mut()
    {
        cache(last);
    }

    let mut messages = Vec::with_capacity(request.messages.len());
    for (index, message) in request.messages.iter().enumerate() {
        let mut content: Vec<Value> = message.content.iter().filter_map(block).collect();
        if content.is_empty() {
            continue;
        }
        if points.contains(&CachePoint::Message { index })
            && let Some(last) = content.last_mut()
        {
            cache(last);
        }
        let role = match message.role {
            Role::User => "user",
            Role::Assistant => "assistant",
        };
        messages.push(json!({"role": role, "content": content}));
    }

    let mut body = json!({
        "model": request.model,
        "messages": messages,
    });
    if !system.is_empty() {
        body["system"] = Value::Array(system);
    }
    if !tools.is_empty() {
        body["tools"] = Value::Array(tools);
        body["tool_choice"] = match request.tool_choice {
            ToolChoice::Auto => json!({"type": "auto"}),
            ToolChoice::None => json!({"type": "none"}),
            ToolChoice::Required => json!({"type": "any"}),
        };
    }
    if let Some(effort) = request.reasoning {
        body["thinking"] = json!({"type": "adaptive", "display": "summarized"});
        body["output_config"] = json!({"effort": match effort {
            ReasoningEffort::Low => "low",
            ReasoningEffort::Medium => "medium",
            ReasoningEffort::High => "high",
        }});
    }
    if request.temperature.is_some() {
        tracing::debug!("temperature is not sent to the Anthropic Messages API");
    }
    body
}

/// The request's cache points in prompt order (tools, system, messages), deduplicated, invalid
/// message indexes dropped, at most [`MAX_BREAKPOINTS`] (the last ones).
fn breakpoints(request: &ChatRequest) -> Vec<CachePoint> {
    let rank = |p: &CachePoint| match p {
        CachePoint::Tools => 0,
        CachePoint::System => 1,
        CachePoint::Message { index } => 2 + index,
    };
    let mut points: Vec<CachePoint> = request
        .cache_points
        .iter()
        .copied()
        .filter(|p| match p {
            CachePoint::Tools => !request.tools.is_empty(),
            CachePoint::System => request.system.iter().any(|s| !s.is_empty()),
            CachePoint::Message { index } => *index < request.messages.len(),
        })
        .collect();
    points.sort_by_key(rank);
    points.dedup();
    let skip = points.len().saturating_sub(MAX_BREAKPOINTS);
    points.split_off(skip)
}

fn block(block: &ContentBlock) -> Option<Value> {
    Some(match block {
        ContentBlock::Text { text } if text.is_empty() => return None,
        ContentBlock::Text { text } => json!({"type": "text", "text": text}),
        ContentBlock::Reasoning {
            text,
            signature: Some(signature),
        } => json!({"type": "thinking", "thinking": text, "signature": signature}),
        ContentBlock::ToolUse { id, name, input } => {
            json!({"type": "tool_use", "id": id.0, "name": name, "input": input})
        }
        ContentBlock::Image { media_type, data } => json!({
            "type": "image",
            "source": {"type": "base64", "media_type": media_type, "data": data},
        }),
        ContentBlock::ToolResult {
            id,
            content,
            is_error,
        } => {
            let mut v = json!({"type": "tool_result", "tool_use_id": id.0, "content": content});
            if *is_error {
                v["is_error"] = json!(true);
            }
            v
        }
        _ => return None,
    })
}

#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Event {
    MessageStart {
        message: StartMessage,
    },
    ContentBlockStart {
        index: u32,
        content_block: Value,
    },
    ContentBlockDelta {
        index: u32,
        delta: Value,
    },
    ContentBlockStop {
        index: u32,
    },
    MessageDelta {
        delta: MessageDeltaBody,
        #[serde(default)]
        usage: Option<WireUsage>,
    },
    MessageStop,
    Error {
        error: Value,
    },
    #[serde(other)]
    Other,
}

#[derive(Debug, Deserialize)]
struct StartMessage {
    #[serde(default)]
    usage: Option<WireUsage>,
}

#[derive(Debug, Deserialize)]
struct MessageDeltaBody {
    #[serde(default)]
    stop_reason: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[allow(clippy::struct_field_names)] // the API's field names
struct WireUsage {
    #[serde(default)]
    input_tokens: Option<u64>,
    #[serde(default)]
    output_tokens: Option<u64>,
    #[serde(default)]
    cache_creation_input_tokens: Option<u64>,
    #[serde(default)]
    cache_read_input_tokens: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Block {
    Text,
    Thinking,
    Tool(u32),
    Skipped,
}

/// Normalises Messages API stream events.
#[derive(Default)]
pub(crate) struct EventMapper {
    blocks: HashMap<u32, Block>,
    next_tool: u32,
    /// Raw counters, merged as `message_start`/`message_delta` report them.
    uncached: u64,
    output: u64,
    cache_write: u64,
    cache_read: u64,
    stop: Option<StopReason>,
    finished: bool,
}

impl EventMapper {
    fn merge(&mut self, usage: &WireUsage) -> ProviderEvent {
        if let Some(n) = usage.input_tokens {
            self.uncached = n;
        }
        if let Some(n) = usage.output_tokens {
            self.output = n;
        }
        if let Some(n) = usage.cache_creation_input_tokens {
            self.cache_write = n;
        }
        if let Some(n) = usage.cache_read_input_tokens {
            self.cache_read = n;
        }
        ProviderEvent::Usage {
            usage: Usage {
                input_tokens: self.uncached + self.cache_write,
                output_tokens: self.output,
                cache_read_tokens: self.cache_read,
                cache_write_tokens: self.cache_write,
            },
        }
    }
}

fn stop_reason(reason: &str) -> StopReason {
    match reason {
        "end_turn" => StopReason::EndTurn,
        "tool_use" => StopReason::ToolUse,
        "max_tokens" | "model_context_window_exceeded" => StopReason::MaxTokens,
        "stop_sequence" => StopReason::StopSequence,
        "refusal" => StopReason::ContentFilter,
        other => StopReason::Other {
            reason: other.to_owned(),
        },
    }
}

fn str_of(v: &Value, key: &str) -> Option<String> {
    v.get(key).and_then(Value::as_str).map(str::to_owned)
}

impl EventMapper {
    fn block_start(
        &mut self,
        index: u32,
        content_block: &Value,
        out: &mut Vec<ProviderEvent>,
    ) -> Result<(), ProviderError> {
        let kind = content_block.get("type").and_then(Value::as_str);
        let block = match kind {
            Some("text") => {
                if let Some(text) = str_of(content_block, "text").filter(|t| !t.is_empty()) {
                    out.push(ProviderEvent::TextDelta { text });
                }
                Block::Text
            }
            Some("thinking") => {
                if let Some(text) = str_of(content_block, "thinking").filter(|t| !t.is_empty()) {
                    out.push(ProviderEvent::ReasoningDelta { text });
                }
                Block::Thinking
            }
            Some("tool_use") => {
                let tool = self.next_tool;
                self.next_tool += 1;
                let id = str_of(content_block, "id").ok_or_else(|| {
                    ProviderError::Protocol("tool_use block without an id".into())
                })?;
                let name = str_of(content_block, "name").ok_or_else(|| {
                    ProviderError::Protocol("tool_use block without a name".into())
                })?;
                out.push(ProviderEvent::ToolCallStart {
                    index: tool,
                    id: ToolCallId(id),
                    name,
                });
                // Normally `{}` with the input streamed after; a non-empty input here
                // arrived whole.
                if let Some(input) = content_block
                    .get("input")
                    .filter(|i| i.as_object().is_some_and(|o| !o.is_empty()))
                {
                    out.push(ProviderEvent::ToolCallDelta {
                        index: tool,
                        json: input.to_string(),
                    });
                }
                Block::Tool(tool)
            }
            _ => Block::Skipped,
        };
        self.blocks.insert(index, block);
        Ok(())
    }

    fn block_delta(&mut self, index: u32, delta: &Value, out: &mut Vec<ProviderEvent>) {
        let block = self.blocks.get(&index).copied().unwrap_or(Block::Skipped);
        match (block, delta.get("type").and_then(Value::as_str)) {
            (Block::Text, Some("text_delta")) => {
                if let Some(text) = str_of(delta, "text").filter(|t| !t.is_empty()) {
                    out.push(ProviderEvent::TextDelta { text });
                }
            }
            (Block::Thinking, Some("thinking_delta")) => {
                if let Some(text) = str_of(delta, "thinking").filter(|t| !t.is_empty()) {
                    out.push(ProviderEvent::ReasoningDelta { text });
                }
            }
            (Block::Thinking, Some("signature_delta")) => {
                if let Some(signature) = str_of(delta, "signature") {
                    out.push(ProviderEvent::ReasoningSignature { signature });
                }
            }
            (Block::Tool(tool), Some("input_json_delta")) => {
                if let Some(json) = str_of(delta, "partial_json").filter(|j| !j.is_empty()) {
                    out.push(ProviderEvent::ToolCallDelta { index: tool, json });
                }
            }
            _ => {}
        }
    }
}

impl EventDecoder for EventMapper {
    fn data(&mut self, json: &str, out: &mut Vec<ProviderEvent>) -> Result<(), ProviderError> {
        let event: Event =
            serde_json::from_str(json).map_err(|e| crate::openai::unreadable(json, &e))?;
        match event {
            Event::MessageStart { message } => {
                if let Some(usage) = message.usage {
                    out.push(self.merge(&usage));
                }
            }
            Event::ContentBlockStart {
                index,
                content_block,
            } => self.block_start(index, &content_block, out)?,
            Event::ContentBlockDelta { index, delta } => self.block_delta(index, &delta, out),
            Event::ContentBlockStop { index } => {
                if let Some(Block::Tool(tool)) = self.blocks.get(&index) {
                    out.push(ProviderEvent::ToolCallEnd { index: *tool });
                }
            }
            Event::MessageDelta { delta, usage } => {
                if let Some(reason) = delta.stop_reason {
                    self.stop = Some(stop_reason(&reason));
                }
                if let Some(usage) = usage {
                    out.push(self.merge(&usage));
                }
            }
            Event::MessageStop => {
                let reason = self.stop.take().unwrap_or(StopReason::Other {
                    reason: "missing stop_reason".into(),
                });
                out.push(ProviderEvent::Stop { reason });
                self.finished = true;
            }
            Event::Error { error } => {
                return Err(http::classify(
                    None,
                    &ErrorDetail::from_value(&error),
                    None,
                    None,
                ));
            }
            Event::Other => {}
        }
        Ok(())
    }

    fn done(&mut self, _out: &mut Vec<ProviderEvent>) -> Result<(), ProviderError> {
        Ok(())
    }

    fn eof(&mut self, _out: &mut Vec<ProviderEvent>) -> Result<(), ProviderError> {
        if self.finished {
            Ok(())
        } else {
            Err(ProviderError::Unavailable(
                "the connection closed before the answer was complete (the stream had no message_stop)".into(),
            ))
        }
    }

    fn finished(&self) -> bool {
        self.finished
    }
}
