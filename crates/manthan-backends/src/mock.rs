//! A backend without a model: deterministic output, for tests and for `backend = "mock"`.

use std::collections::VecDeque;
use std::fmt::Write as _;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use base64::Engine as _;
use futures::StreamExt as _;
use futures::stream::{self, BoxStream};
use manthan_protocol::ExtraFields;
use manthan_protocol::openai::{
    ChatChoice, ChatCompletion, ChatCompletionChunk, ChatCompletionRequest, ChatDelta, ChunkChoice,
    CompletionChoice, CompletionRequest, Embedding, EmbeddingRequest, EmbeddingResponse,
    EmbeddingUsage, EmbeddingVector, EncodingFormat, FinishReason, FunctionCall, FunctionCallDelta,
    ResponseMessage, TextCompletion, TextOrTokens, ToolCall, ToolCallDelta, Usage,
};

use manthan_protocol::openai::audio::{Transcription, TranscriptionSegment};
use manthan_protocol::openai::rerank::{RerankRequest, RerankResponse, RerankResult, RerankUsage};

use crate::{Backend, BackendError, BackendHealth, BackendRequestCtx, Capacity, TranscriptionJob};

/// Audio the mock pretends to hear: 16 kHz, 16-bit mono, so 32 000 bytes are one second.
const MOCK_AUDIO_BYTES_PER_SECOND: f64 = 32_000.0;

/// `created` of every response.
const CREATED: i64 = 1_797_638_400;
const DEFAULT_DIMENSIONS: u32 = 8;
/// Larger requests are cut to this, so a request cannot allocate without bound.
const MAX_DIMENSIONS: u32 = 4096;

/// What the mock answers. The default is 16 tokens, no delay, 4 slots.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MockBehaviour {
    /// Output tokens, sent one per chunk. Cut at the request's `max_tokens`, which makes the finish
    /// reason `length`.
    pub tokens: Vec<String>,
    /// Wait before each token and each tool-call fragment.
    pub latency: Duration,
    /// Called instead of answering with text, when the chat request offers tools.
    pub tool_calls: Vec<MockToolCall>,
    /// Injected failure.
    pub failure: Option<MockFailure>,
    /// Reported as `slots_total`. Not enforced: that is the router's job.
    pub slots: u32,
    /// Answer of [`Backend::health`].
    pub health: BackendHealth,
}

impl Default for MockBehaviour {
    fn default() -> Self {
        Self {
            tokens: (0..16).map(|i| format!("tok{i} ")).collect(),
            latency: Duration::ZERO,
            tool_calls: Vec::new(),
            failure: None,
            slots: 4,
            health: BackendHealth::Ready,
        }
    }
}

/// One tool call in the output.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MockToolCall {
    /// Function name.
    pub name: String,
    /// Sent unchanged, so it may be malformed (e.g. truncated JSON), as small models do.
    pub arguments: String,
}

/// An injected failure.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MockFailure {
    /// Tokens sent before the failure. 0 = the call itself fails, before any stream exists.
    pub after_tokens: u32,
    /// The error.
    pub error: BackendError,
}

/// Deterministic backend. Counts one token per whitespace-separated word.
#[derive(Debug)]
pub struct MockBackend {
    model: String,
    behaviour: Mutex<MockBehaviour>,
    busy: Arc<AtomicU32>,
}

impl MockBackend {
    /// The injected failure, the latency, cancellation and the deadline, for one-shot calls.
    async fn wait(&self, ctx: &BackendRequestCtx) -> Result<(), BackendError> {
        let behaviour = self.behaviour();
        if let Some(failure) = behaviour.failure {
            return Err(failure.error);
        }
        let _slot = Slot::take(&self.busy);
        tokio::select! {
            biased;
            () = ctx.cancel.cancelled() => Err(BackendError::Cancelled),
            () = tokio::time::sleep_until(ctx.deadline) => Err(BackendError::Timeout),
            () = tokio::time::sleep(behaviour.latency) => Ok(()),
        }
    }

    /// The default [`MockBehaviour`].
    pub fn new(model: impl Into<String>) -> Self {
        Self::with(model, MockBehaviour::default())
    }

    /// Answers as told.
    pub fn with(model: impl Into<String>, behaviour: MockBehaviour) -> Self {
        Self {
            model: model.into(),
            behaviour: Mutex::new(behaviour),
            busy: Arc::default(),
        }
    }

    /// Replaces the behaviour for requests that start from now on.
    pub fn set(&self, behaviour: MockBehaviour) {
        *self
            .behaviour
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = behaviour;
    }

    fn behaviour(&self) -> MockBehaviour {
        self.behaviour
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Starts an answer: takes a slot and plans the output.
    fn start(
        &self,
        max_tokens: Option<u32>,
        with_tools: bool,
        ctx: BackendRequestCtx,
    ) -> Result<Answer, BackendError> {
        let behaviour = self.behaviour();
        if let Some(MockFailure {
            after_tokens: 0,
            error,
        }) = behaviour.failure
        {
            return Err(error);
        }
        let mut steps = VecDeque::new();
        let finish = if with_tools && !behaviour.tool_calls.is_empty() {
            steps.extend(behaviour.tool_calls.iter().zip(0..).flat_map(tool_steps));
            FinishReason::ToolCalls
        } else {
            let cap = max_tokens.map_or(usize::MAX, |n| n as usize);
            steps.extend(behaviour.tokens.iter().take(cap).cloned().map(Step::Token));
            if behaviour.tokens.len() > cap {
                FinishReason::Length
            } else {
                FinishReason::Stop
            }
        };
        let completion_tokens = u32::try_from(steps.len()).unwrap_or(u32::MAX);
        steps.push_back(Step::Finish(finish));
        if let Some(MockFailure {
            after_tokens,
            error,
        }) = behaviour.failure
        {
            steps.truncate(after_tokens as usize);
            steps.push_back(Step::Fail(error));
        }
        Ok(Answer {
            steps,
            completion_tokens,
            latency: behaviour.latency,
            ctx,
            _slot: Slot::take(&self.busy),
        })
    }

    fn chunk(&self, include_usage: bool) -> ChatCompletionChunk {
        ChatCompletionChunk {
            id: "chatcmpl-mock".to_owned(),
            object: "chat.completion.chunk".to_owned(),
            created: CREATED,
            model: self.model.clone(),
            system_fingerprint: None,
            choices: vec![],
            usage: include_usage.then_some(None),
            extra: ExtraFields::new(),
        }
    }

    fn text(&self) -> TextCompletion {
        TextCompletion {
            id: "cmpl-mock".to_owned(),
            object: "text_completion".to_owned(),
            created: CREATED,
            model: self.model.clone(),
            system_fingerprint: None,
            choices: vec![],
            usage: None,
            extra: ExtraFields::new(),
        }
    }
}

/// Counts a busy slot for as long as it lives.
#[derive(Debug)]
struct Slot(Arc<AtomicU32>);

impl Slot {
    fn take(busy: &Arc<AtomicU32>) -> Self {
        busy.fetch_add(1, Ordering::SeqCst);
        Self(busy.clone())
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

#[derive(Clone, Debug)]
enum Step {
    Token(String),
    Tool(ToolCallDelta),
    Finish(FinishReason),
    Fail(BackendError),
}

/// The fragments of one call: id and name first, then the arguments in two halves.
fn tool_steps((call, index): (&MockToolCall, u32)) -> Vec<Step> {
    let fragment = |id, name, arguments: &str| {
        Step::Tool(ToolCallDelta {
            index,
            call_type: Option::is_some(&id).then(|| "function".to_owned()),
            id,
            function: Some(FunctionCallDelta {
                name,
                arguments: Some(arguments.to_owned()),
            }),
        })
    };
    let half = call.arguments.len() / 2;
    let middle = (half..=call.arguments.len())
        .find(|i| call.arguments.is_char_boundary(*i))
        .unwrap_or_default();
    let (head, tail) = call.arguments.split_at(middle);
    let mut steps = vec![fragment(
        Some(format!("call_mock{index}")),
        Some(call.name.clone()),
        "",
    )];
    let pieces = [head, tail].into_iter().filter(|p| !p.is_empty());
    steps.extend(pieces.map(|p| fragment(None, None, p)));
    steps
}

/// A running answer. Dropping it frees the slot.
#[derive(Debug)]
struct Answer {
    steps: VecDeque<Step>,
    completion_tokens: u32,
    latency: Duration,
    ctx: BackendRequestCtx,
    _slot: Slot,
}

impl Answer {
    /// The next step, or the error that ends the answer. `None` = complete.
    async fn next(&mut self) -> Option<Result<Step, BackendError>> {
        let step = self.steps.pop_front()?;
        let wait = async {
            let delayed = matches!(step, Step::Token(_) | Step::Tool(_));
            if delayed && !self.latency.is_zero() {
                tokio::time::sleep(self.latency).await;
            }
        };
        let interrupted = tokio::select! {
            biased;
            () = self.ctx.cancel.cancelled() => Some(BackendError::Cancelled),
            () = tokio::time::sleep_until(self.ctx.deadline) => Some(BackendError::Timeout),
            () = wait => None,
        };
        let result = match (interrupted, step) {
            (Some(error), _) | (None, Step::Fail(error)) => Err(error),
            (None, step) => Ok(step),
        };
        if result.is_err() {
            self.steps.clear();
        }
        Some(result)
    }

    fn usage(&self, prompt_tokens: u32) -> Usage {
        Usage {
            prompt_tokens: prompt_tokens.into(),
            completion_tokens: self.completion_tokens.into(),
            total_tokens: u64::from(prompt_tokens) + u64::from(self.completion_tokens),
            ..Usage::default()
        }
    }
}

fn words(text: &str) -> u32 {
    u32::try_from(text.split_whitespace().count()).unwrap_or(u32::MAX)
}

fn count_input(input: &TextOrTokens) -> u32 {
    let len = |n: usize| u32::try_from(n).unwrap_or(u32::MAX);
    match input {
        TextOrTokens::Text(text) => words(text),
        TextOrTokens::Texts(texts) => texts.iter().map(|t| words(t)).sum(),
        TextOrTokens::Tokens(tokens) => len(tokens.len()),
        TextOrTokens::TokenBatches(batches) => batches.iter().map(|b| len(b.len())).sum(),
    }
}

/// Words of the messages as JSON, which needs no case per message type.
fn count_prompt(req: &ChatCompletionRequest) -> u32 {
    serde_json::to_string(&req.messages).map_or(0, |json| words(&json))
}

#[async_trait]
impl Backend for MockBackend {
    fn model_name(&self) -> &str {
        &self.model
    }

    async fn chat(
        &self,
        req: ChatCompletionRequest,
        ctx: BackendRequestCtx,
    ) -> Result<ChatCompletion, BackendError> {
        let prompt = count_prompt(&req);
        let mut answer = self.start(req.effective_max_tokens(), req.tools.is_some(), ctx)?;
        let usage = answer.usage(prompt);
        let mut content = String::new();
        let mut calls: Vec<ToolCall> = Vec::new();
        let mut finish_reason = None;
        while let Some(step) = answer.next().await {
            match step? {
                Step::Token(token) => content.push_str(&token),
                Step::Tool(delta) => merge_call(&mut calls, delta),
                Step::Finish(reason) => finish_reason = Some(reason),
                Step::Fail(error) => return Err(error),
            }
        }
        Ok(ChatCompletion {
            id: "chatcmpl-mock".to_owned(),
            object: "chat.completion".to_owned(),
            created: CREATED,
            model: self.model.clone(),
            system_fingerprint: None,
            choices: vec![ChatChoice {
                index: 0,
                message: ResponseMessage {
                    role: "assistant".to_owned(),
                    content: calls.is_empty().then_some(content),
                    refusal: None,
                    tool_calls: (!calls.is_empty()).then_some(calls),
                    reasoning_content: None,
                    extra: ExtraFields::new(),
                },
                logprobs: None,
                finish_reason,
                extra: ExtraFields::new(),
            }],
            usage: Some(usage),
            service_tier: None,
            extra: ExtraFields::new(),
        })
    }

    async fn chat_stream(
        &self,
        req: ChatCompletionRequest,
        ctx: BackendRequestCtx,
    ) -> Result<BoxStream<'static, Result<ChatCompletionChunk, BackendError>>, BackendError> {
        let prompt = count_prompt(&req);
        let options = req.stream_options.as_ref();
        let include_usage = options.and_then(|o| o.include_usage) == Some(true);
        let answer = self.start(req.effective_max_tokens(), req.tools.is_some(), ctx)?;
        let template = self.chunk(include_usage);
        let last = ChatCompletionChunk {
            usage: Some(Some(answer.usage(prompt))),
            ..template.clone()
        };
        let mut first = true;
        Ok(steps(answer)
            .flat_map(move |step| {
                let finished = matches!(step, Ok(Step::Finish(_)));
                let mut out = vec![step.map(|step| {
                    let mut choice = chunk_choice(step);
                    if std::mem::take(&mut first) {
                        choice.delta.role = Some("assistant".to_owned());
                    }
                    ChatCompletionChunk {
                        choices: vec![choice],
                        ..template.clone()
                    }
                })];
                if finished && include_usage {
                    out.push(Ok(last.clone()));
                }
                stream::iter(out)
            })
            .boxed())
    }

    async fn completion(
        &self,
        req: CompletionRequest,
        ctx: BackendRequestCtx,
    ) -> Result<TextCompletion, BackendError> {
        let mut answer = self.start(req.max_tokens, false, ctx)?;
        let usage = answer.usage(count_input(&req.prompt));
        let mut choice = text_choice(String::new(), None);
        while let Some(step) = answer.next().await {
            match step? {
                Step::Token(token) => choice.text.push_str(&token),
                Step::Finish(reason) => choice.finish_reason = Some(reason),
                Step::Tool(_) | Step::Fail(_) => {}
            }
        }
        Ok(TextCompletion {
            choices: vec![choice],
            usage: Some(usage),
            ..self.text()
        })
    }

    async fn completion_stream(
        &self,
        req: CompletionRequest,
        ctx: BackendRequestCtx,
    ) -> Result<BoxStream<'static, Result<TextCompletion, BackendError>>, BackendError> {
        let options = req.stream_options.as_ref();
        let include_usage = options.and_then(|o| o.include_usage) == Some(true);
        let answer = self.start(req.max_tokens, false, ctx)?;
        let template = self.text();
        let last = TextCompletion {
            usage: Some(answer.usage(count_input(&req.prompt))),
            ..template.clone()
        };
        Ok(steps(answer)
            .flat_map(move |step| {
                let finished = matches!(step, Ok(Step::Finish(_)));
                let mut out = vec![step.map(|step| {
                    let choice = match step {
                        Step::Token(token) => text_choice(token, None),
                        Step::Finish(reason) => text_choice(String::new(), Some(reason)),
                        Step::Tool(_) | Step::Fail(_) => text_choice(String::new(), None),
                    };
                    TextCompletion {
                        choices: vec![choice],
                        ..template.clone()
                    }
                })];
                if finished && include_usage {
                    out.push(Ok(last.clone()));
                }
                stream::iter(out)
            })
            .boxed())
    }

    /// The same input always gives the same vector; different inputs almost always differ.
    async fn embed(
        &self,
        req: EmbeddingRequest,
        ctx: BackendRequestCtx,
    ) -> Result<EmbeddingResponse, BackendError> {
        let behaviour = self.behaviour();
        if let Some(failure) = behaviour.failure {
            return Err(failure.error);
        }
        let _slot = Slot::take(&self.busy);
        tokio::select! {
            biased;
            () = ctx.cancel.cancelled() => return Err(BackendError::Cancelled),
            () = tokio::time::sleep_until(ctx.deadline) => return Err(BackendError::Timeout),
            () = tokio::time::sleep(behaviour.latency) => {}
        }
        let inputs: Vec<Vec<u8>> = match &req.input {
            TextOrTokens::Text(text) => vec![text.clone().into_bytes()],
            TextOrTokens::Texts(texts) => texts.iter().map(|t| t.clone().into_bytes()).collect(),
            TextOrTokens::Tokens(tokens) => vec![token_bytes(tokens)],
            TextOrTokens::TokenBatches(batches) => batches.iter().map(|b| token_bytes(b)).collect(),
        };
        let dimensions = req.dimensions.unwrap_or(DEFAULT_DIMENSIONS);
        let base64 = req.encoding_format == Some(EncodingFormat::Base64);
        let data = inputs.iter().zip(0..).map(|(input, index)| {
            let vector = vector(input, dimensions.min(MAX_DIMENSIONS));
            Embedding {
                object: "embedding".to_owned(),
                index,
                embedding: if base64 {
                    let bytes: Vec<u8> = vector.iter().flat_map(|x| x.to_le_bytes()).collect();
                    let engine = base64::engine::general_purpose::STANDARD;
                    EmbeddingVector::Base64(engine.encode(bytes))
                } else {
                    EmbeddingVector::Float(vector.into_iter().map(f64::from).collect())
                },
                extra: ExtraFields::new(),
            }
        });
        let tokens = u64::from(count_input(&req.input));
        Ok(EmbeddingResponse {
            object: "list".to_owned(),
            data: data.collect(),
            model: self.model.clone(),
            usage: EmbeddingUsage {
                prompt_tokens: tokens,
                total_tokens: tokens,
                extra: ExtraFields::new(),
            },
            extra: ExtraFields::new(),
        })
    }

    /// Score = share of the query's words found in the document (lower case), so tests can
    /// predict the order.
    async fn rerank(
        &self,
        req: RerankRequest,
        ctx: BackendRequestCtx,
    ) -> Result<RerankResponse, BackendError> {
        self.wait(&ctx).await?;
        let query: Vec<String> = req
            .query
            .split_whitespace()
            .map(str::to_lowercase)
            .collect();
        let results = req.documents.iter().zip(0..).map(|(doc, index)| {
            let doc = doc.to_lowercase();
            let hits = query.iter().filter(|w| doc.contains(w.as_str())).count();
            #[allow(clippy::cast_precision_loss)] // word counts are small
            let relevance_score = hits as f64 / query.len().max(1) as f64;
            RerankResult {
                index,
                relevance_score,
                document: None,
            }
        });
        let total_tokens = u64::from(words(&req.query))
            + req
                .documents
                .iter()
                .map(|d| u64::from(words(d)))
                .sum::<u64>();
        Ok(RerankResponse {
            id: String::new(),
            model: self.model.clone(),
            results: results.collect(),
            usage: RerankUsage { total_tokens },
        })
    }

    /// "mock transcript of N bytes", one segment as long as the audio would play.
    async fn transcribe(
        &self,
        req: TranscriptionJob,
        ctx: BackendRequestCtx,
    ) -> Result<Transcription, BackendError> {
        self.wait(&ctx).await?;
        #[allow(clippy::cast_precision_loss)] // audio sizes are far below 2^52
        let duration = req.audio.len() as f64 / MOCK_AUDIO_BYTES_PER_SECOND;
        let text = format!("mock transcript of {} bytes", req.audio.len());
        Ok(Transcription {
            text: text.clone(),
            language: Some(req.language.unwrap_or_else(|| "english".to_owned())),
            duration: Some(duration),
            segments: Some(vec![TranscriptionSegment {
                id: 0,
                start: 0.0,
                end: duration,
                text,
            }]),
        })
    }

    async fn count_tokens(&self, text: &str) -> Result<u32, BackendError> {
        Ok(words(text))
    }

    async fn health(&self) -> BackendHealth {
        self.behaviour().health
    }

    fn capacity(&self) -> Capacity {
        Capacity {
            slots_total: self.behaviour().slots,
            slots_busy: self.busy.load(Ordering::SeqCst),
        }
    }
}

fn steps(answer: Answer) -> impl futures::Stream<Item = Result<Step, BackendError>> + Send {
    stream::unfold(answer, |mut answer| async move {
        answer.next().await.map(|step| (step, answer))
    })
}

fn chunk_choice(step: Step) -> ChunkChoice {
    let mut delta = ChatDelta {
        role: None,
        content: None,
        refusal: None,
        reasoning_content: None,
        tool_calls: None,
        extra: ExtraFields::new(),
    };
    let mut finish_reason = None;
    match step {
        Step::Token(token) => delta.content = Some(token),
        Step::Tool(call) => delta.tool_calls = Some(vec![call]),
        Step::Finish(reason) => finish_reason = Some(reason),
        Step::Fail(_) => {}
    }
    ChunkChoice {
        index: 0,
        delta,
        logprobs: None,
        finish_reason,
        extra: ExtraFields::new(),
    }
}

fn text_choice(text: String, finish_reason: Option<FinishReason>) -> CompletionChoice {
    CompletionChoice {
        text,
        index: 0,
        logprobs: None,
        finish_reason,
        extra: ExtraFields::new(),
    }
}

/// What a client does with the fragments: an `id` starts a call, the rest extend the last one.
fn merge_call(calls: &mut Vec<ToolCall>, delta: ToolCallDelta) {
    let function = delta.function.unwrap_or(FunctionCallDelta {
        name: None,
        arguments: None,
    });
    let arguments = function.arguments.unwrap_or_default();
    if let Some(id) = delta.id {
        calls.push(ToolCall {
            id,
            call_type: "function".to_owned(),
            function: FunctionCall {
                name: function.name.unwrap_or_default(),
                arguments,
            },
        });
    } else if let Some(call) = calls.last_mut() {
        let _ = write!(call.function.arguments, "{arguments}");
    }
}

fn token_bytes(tokens: &[u32]) -> Vec<u8> {
    tokens.iter().flat_map(|t| t.to_le_bytes()).collect()
}

/// FNV-1a of the input and the position, scaled to [-1, 1].
fn vector(input: &[u8], dimensions: u32) -> Vec<f32> {
    let hash = |seed: u32| {
        let bytes = seed.to_le_bytes().into_iter().chain(input.iter().copied());
        bytes.fold(0x811c_9dc5_u32, |h, b| {
            (h ^ u32::from(b)).wrapping_mul(0x0100_0193)
        })
    };
    (0..dimensions)
        .map(|i| {
            let [a, b, ..] = hash(i).to_be_bytes();
            f32::from(u16::from_be_bytes([a, b])) / 32_767.5 - 1.0
        })
        .collect()
}

#[cfg(test)]
#[path = "mock_tests.rs"]
mod tests;
