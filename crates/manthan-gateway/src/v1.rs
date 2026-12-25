//! The OpenAI-compatible routes (`docs/specs/api.md` § OpenAI-compatible routes).

use std::sync::Arc;
use std::time::Duration;

use axum::Json;
use axum::extract::State;
use axum::response::{IntoResponse, Response};
use futures::FutureExt as _;
use http::{HeaderMap, HeaderValue};
use manthan_auth::AuthMethod;
use manthan_backends::{Backend, BackendRequestCtx};
use manthan_db::{NewUsageEvent, UsageEndpoint, UsageStatus};
use manthan_flags::{EvalContext, FlagsExt as _};
use manthan_protocol::error::ErrorCode;
use manthan_protocol::ids::{ApiKeyId, RequestId};
use manthan_protocol::manthan::admin::ModelState;
use manthan_protocol::manthan::{ApiKeyScope, Priority};
use manthan_protocol::openai::{
    ChatCompletionRequest, ChatMessage, CompletionRequest, ContentPart, EmbeddingRequest,
    KnownContentPart, MessageContent, Model, ModelList, StreamOptions, TextOrTokens, Usage,
};
use manthan_router::{Admission, QueueTicket, RateLimitSnapshot, ResolvedModel};
use sha2::Digest as _;
use tokio_util::sync::CancellationToken;

use crate::AppState;
use crate::authz::Caller;
use crate::body::{ApiJson, ApiPath};
use crate::error::ApiError;
use crate::sse::{self, Fixed, StreamSettings};
use crate::usage::Recorder;

/// Everything decided before a request is queued.
pub(crate) struct Prepared {
    pub(crate) resolved: ResolvedModel,
    pub(crate) max_tokens: u32,
    pub(crate) priority: Priority,
    pub(crate) prompt_tokens: u32,
    pub(crate) headers: HeaderMap,
}

/// 503 `maintenance` while `ops.maintenance.enabled` is on.
pub(crate) fn maintenance(state: &AppState, who: &EvalContext) -> Result<(), ApiError> {
    if state.flags.ops_maintenance_enabled(who) {
        let message = state.flags.ops_maintenance_message(who);
        return Err(ApiError::new(ErrorCode::Maintenance).message(message));
    }
    Ok(())
}

/// Scope, maintenance and email checks common to the model routes.
pub(crate) fn admit_caller(state: &AppState, caller: &Caller) -> Result<EvalContext, ApiError> {
    caller.key_or_jwt(ApiKeyScope::Inference)?;
    let who = caller.who();
    maintenance(state, &who)?;
    if state.flags.auth_email_verification_required(&who) && !caller.principal.user.email_verified {
        return Err(ApiError::new(ErrorCode::EmailNotVerified));
    }
    Ok(who)
}

const fn rank(p: Priority) -> u8 {
    match p {
        Priority::Interactive => 0,
        Priority::Agent => 1,
        Priority::Batch => 2,
    }
}

/// `x-manthan-priority`, defaulting to the key's priority (JWT: interactive). A header above the
/// plan's maximum is refused while `ops.queue.reject_priority_overreach` is on, else clamped; a
/// default is always clamped, so a caller who asked for nothing is never refused.
fn priority(
    state: &AppState,
    caller: &Caller,
    headers: &HeaderMap,
    who: &EvalContext,
) -> Result<Priority, ApiError> {
    let default = match &caller.principal.via {
        AuthMethod::ApiKey(key) => key.priority,
        AuthMethod::AccessToken { .. } => Priority::Interactive,
    };
    let asked = match headers.get("x-manthan-priority").map(HeaderValue::to_str) {
        None => None,
        Some(Ok("interactive")) => Some(Priority::Interactive),
        Some(Ok("agent")) => Some(Priority::Agent),
        Some(Ok("batch")) => Some(Priority::Batch),
        Some(_) => {
            return Err(ApiError::new(ErrorCode::InvalidBody)
                .param("x-manthan-priority")
                .message("Priority must be interactive, agent or batch."));
        }
    };
    let max = caller.principal.user.plan.priority_max;
    let wanted = asked.unwrap_or(default);
    if rank(wanted) < rank(max) {
        if asked.is_some() && state.flags.ops_queue_reject_priority_overreach(who) {
            return Err(ApiError::new(ErrorCode::PriorityNotAllowed).param("x-manthan-priority"));
        }
        return Ok(max);
    }
    Ok(wanted)
}

/// What the request asks for, before model-dependent checks.
pub(crate) struct Ask<'a> {
    pub(crate) model: &'a str,
    pub(crate) capability: &'a str,
    pub(crate) max_tokens: Option<u32>,
    pub(crate) default_tokens: Option<u32>,
    pub(crate) prompt: &'a str,
    /// Tokens added to the count of `prompt` (template, images).
    pub(crate) overhead: u32,
}

/// Model resolution, capability, `max_tokens` cap and priority: no backend call, so nothing
/// here costs more than parsing. The prompt is estimated at 4 bytes a token until [`measure`].
pub(crate) fn prepare(
    state: &AppState,
    caller: &Caller,
    headers: &HeaderMap,
    who: &EvalContext,
    ask: &Ask<'_>,
) -> Result<Prepared, ApiError> {
    let plan = &caller.principal.user.plan;
    let resolved = state
        .router
        .resolve_model(ask.model, who, plan)
        .map_err(|code| ApiError::new(code).param("model"))?;
    if !resolved.capabilities.iter().any(|c| c == ask.capability) {
        return Err(ApiError::new(ErrorCode::UnsupportedParameter)
            .param("model")
            .message(format!("This model does not support `{}`.", ask.capability)));
    }
    let cap = resolved.max_output_tokens;
    if let Some(asked) = ask.max_tokens
        && asked > cap
    {
        return Err(ApiError::new(ErrorCode::MaxTokensTooLarge)
            .param("max_tokens")
            .message(format!("`max_tokens` may be at most {cap}.")));
    }
    let priority = priority(state, caller, headers, who)?;
    let prompt_tokens = estimate(ask.prompt).saturating_add(ask.overhead);
    let max_tokens = output_tokens(&resolved, ask, prompt_tokens);
    let mut headers = HeaderMap::new();
    if let Ok(name) = HeaderValue::from_str(&resolved.name) {
        headers.insert("x-manthan-model", name);
    }
    Ok(Prepared {
        resolved,
        max_tokens,
        priority,
        prompt_tokens,
        headers,
    })
}

fn estimate(text: &str) -> u32 {
    u32::try_from(text.len().div_ceil(4)).unwrap_or(u32::MAX)
}

/// `max_tokens`, or the default shrunk to the room the prompt leaves.
fn output_tokens(resolved: &ResolvedModel, ask: &Ask<'_>, prompt_tokens: u32) -> u32 {
    let cap = resolved.max_output_tokens;
    let room = resolved.max_context.saturating_sub(prompt_tokens);
    ask.max_tokens
        .unwrap_or_else(|| ask.default_tokens.unwrap_or(cap).min(cap).min(room))
}

/// After admission (a refused caller never reaches the tokenizer): the exact prompt count,
/// the final `max_tokens` and the context check.
pub(crate) async fn measure(
    state: &AppState,
    prep: &mut Prepared,
    ask: &Ask<'_>,
    recorder: &mut Recorder,
) -> Result<(), Response> {
    let prompt_tokens = count_tokens(state, &prep.resolved.name, ask.prompt)
        .await
        .saturating_add(ask.overhead);
    let max_tokens = output_tokens(&prep.resolved, ask, prompt_tokens);
    let empty = max_tokens == 0 && ask.max_tokens.is_none();
    let context = prep.resolved.max_context;
    if empty || u64::from(prompt_tokens) + u64::from(max_tokens) > u64::from(context) {
        let error = ApiError::new(ErrorCode::ContextLengthExceeded)
            .param("messages")
            .message(format!(
                "The prompt plus `max_tokens` exceeds the context of {context} tokens."
            ));
        recorder.rejected(error.code);
        return Err(with_headers(error.into_response(), prep.headers.clone()));
    }
    prep.prompt_tokens = prompt_tokens;
    prep.max_tokens = max_tokens;
    recorder.prompt_estimate(prompt_tokens);
    Ok(())
}

/// The exact count when the model is loaded; otherwise the estimate.
async fn count_tokens(state: &AppState, model: &str, text: &str) -> u32 {
    if state
        .models
        .state(model)
        .is_some_and(|r| r.state == ModelState::Ready)
        && let Ok(backend) = state.models.ensure_loaded(model).await
        && let Ok(count) = backend.count_tokens(text).await
    {
        return count;
    }
    estimate(text)
}

fn duration_text(d: Duration) -> String {
    let ms = d.as_millis();
    if ms < 1000 {
        return format!("{ms}ms");
    }
    let s = d.as_secs();
    let (h, m, s) = (s / 3600, s / 60 % 60, s % 60);
    match (h, m) {
        (0, 0) => format!("{s}s"),
        (0, _) => format!("{m}m{s}s"),
        _ => format!("{h}h{m}m{s}s"),
    }
}

fn rate_headers(headers: &mut HeaderMap, l: &RateLimitSnapshot) {
    let pairs = [
        ("x-ratelimit-limit-requests", l.limit_requests.to_string()),
        (
            "x-ratelimit-remaining-requests",
            l.remaining_requests.to_string(),
        ),
        (
            "x-ratelimit-reset-requests",
            duration_text(l.reset_requests),
        ),
        ("x-ratelimit-limit-tokens", l.limit_tokens.to_string()),
        (
            "x-ratelimit-remaining-tokens",
            l.remaining_tokens.to_string(),
        ),
        ("x-ratelimit-reset-tokens", duration_text(l.reset_tokens)),
    ];
    for (name, value) in pairs {
        if let Ok(value) = HeaderValue::from_str(&value) {
            headers.insert(name, value);
        }
    }
}

pub(crate) fn with_headers(mut response: Response, headers: HeaderMap) -> Response {
    response.headers_mut().extend(headers);
    response
}

fn key_id(caller: &Caller) -> Option<uuid::Uuid> {
    match &caller.principal.via {
        AuthMethod::ApiKey(key) => Some(key.id),
        AuthMethod::AccessToken { .. } => None,
    }
}

/// The usage event of a request, before it runs.
pub(crate) fn event(
    caller: &Caller,
    prep: &Prepared,
    scope: &crate::orgs::Scope,
    endpoint: UsageEndpoint,
    stream: bool,
) -> NewUsageEvent {
    NewUsageEvent {
        org_id: scope.org_id,
        team_id: scope.team_id,
        id: uuid::Uuid::now_v7(),
        request_id: caller.meta.request_id,
        user_id: caller.principal.user.id,
        api_key_id: key_id(caller),
        model_id: Some(prep.resolved.model_id),
        model_name: prep.resolved.name.clone(),
        requested_model: prep.resolved.requested.clone(),
        endpoint,
        stream,
        priority: prep.priority,
        status: UsageStatus::Ok,
        error_code: None,
        prompt_tokens: 0,
        completion_tokens: 0,
        cached_tokens: 0,
        queue_ms: 0,
        ttft_ms: None,
        duration_ms: 0,
        created_at: manthan_protocol::time::UnixMillis(0),
    }
}

fn admission(caller: &Caller, prep: &Prepared) -> Admission {
    Admission {
        request_id: caller.meta.request_id,
        user_id: caller.user_id(),
        api_key_id: key_id(caller).map(ApiKeyId::from_uuid),
        role: caller.principal.user.role,
        plan: caller.principal.user.plan.clone(),
        model: prep.resolved.name.clone(),
        priority: prep.priority,
        estimated_tokens: prep.prompt_tokens.saturating_add(prep.max_tokens),
    }
}

fn settings(state: &AppState, who: &EvalContext) -> StreamSettings {
    let f = &state.flags;
    StreamSettings {
        keepalive: f.streaming_keepalive_interval(who),
        queue_comments: f.streaming_queue_position_comments(who),
        idle: f.limits_upstream_idle_timeout(who),
        total: f.limits_request_timeout(who),
        stall: f.limits_stream_write_stall_timeout(who),
        grace: state.config.server.shutdown_grace,
        shutdown: state.shutdown.clone(),
        expose_cached: f.privacy_expose_cached_tokens(who),
    }
}

/// Tokens a chat template adds around each message (role markers), estimated.
const MESSAGE_OVERHEAD_TOKENS: u32 = 4;
/// Tokens an image costs in the prompt, estimated (vision encoders use a few hundred).
const IMAGE_TOKENS: u32 = 576;

/// The text of a chat prompt (messages, tool calls with their arguments, tool definitions) and
/// the tokens the template and images add on top (L4).
fn chat_text(req: &ChatCompletionRequest) -> (String, u32) {
    let mut text = String::new();
    let mut overhead = 0_u32;
    let mut add = |content: Option<&MessageContent>, overhead: &mut u32| match content {
        Some(MessageContent::Text(t)) => {
            text.push_str(t);
            text.push('\n');
        }
        Some(MessageContent::Parts(parts)) => {
            for part in parts {
                match part {
                    ContentPart::Known(KnownContentPart::Text { text: t }) => {
                        text.push_str(t);
                        text.push('\n');
                    }
                    ContentPart::Known(KnownContentPart::ImageUrl { .. }) => {
                        *overhead = overhead.saturating_add(IMAGE_TOKENS);
                    }
                    _ => {}
                }
            }
        }
        None => {}
    };
    for message in &req.messages {
        overhead = overhead.saturating_add(MESSAGE_OVERHEAD_TOKENS);
        match message {
            ChatMessage::System(m) | ChatMessage::Developer(m) => {
                add(Some(&m.content), &mut overhead);
            }
            ChatMessage::User(m) => add(Some(&m.content), &mut overhead),
            ChatMessage::Assistant(m) => {
                add(m.content.as_ref(), &mut overhead);
                for call in m.tool_calls.iter().flatten() {
                    add(
                        Some(&MessageContent::Text(format!(
                            "{} {}",
                            call.function.name, call.function.arguments
                        ))),
                        &mut overhead,
                    );
                }
            }
            ChatMessage::Tool(m) => add(Some(&m.content), &mut overhead),
        }
    }
    if let Some(tools) = &req.tools
        && let Ok(json) = serde_json::to_string(tools)
    {
        text.push_str(&json);
        text.push('\n');
    }
    (text, overhead)
}

fn prompt_of(prompt: &TextOrTokens) -> String {
    match serde_json::to_value(prompt) {
        Ok(serde_json::Value::String(s)) => s,
        Ok(serde_json::Value::Array(items)) => items
            .iter()
            .map(|i| i.as_str().map_or_else(|| i.to_string(), str::to_owned))
            .collect::<Vec<_>>()
            .join("\n"),
        Ok(other) => other.to_string(),
        Err(_) => String::new(),
    }
}

/// The OpenAI `user` field is logged only hashed.
fn log_user(user: Option<&String>) {
    if let Some(user) = user {
        let hash = sha2::Sha256::digest(user.as_bytes());
        let short = hash.iter().take(8).fold(String::new(), |mut s, b| {
            use std::fmt::Write as _;
            let _ = write!(s, "{b:02x}");
            s
        });
        tracing::debug!(user_hash = %short, "openai user field");
    }
}

/// Admits (429s answer with the rate-limit headers).
pub(crate) async fn admit(
    state: &AppState,
    caller: &Caller,
    scope: &crate::orgs::Scope,
    prep: &mut Prepared,
    recorder: &mut Recorder,
) -> Result<QueueTicket, Response> {
    let estimated = prep.prompt_tokens.saturating_add(prep.max_tokens);
    if let Err(error) = scope.check(state, estimated).await {
        recorder.rejected(error.code);
        return Err(with_headers(error.into_response(), prep.headers.clone()));
    }
    recorder.after(scope.on_finish(state));
    let result = state.router.admit(admission(caller, prep)).await;
    let limits = state
        .router
        .limits(caller.user_id(), &caller.principal.user.plan)
        .await;
    rate_headers(&mut prep.headers, &limits);
    result.map_err(|error| {
        let error = ApiError::from(error);
        recorder.rejected(error.code);
        with_headers(error.into_response(), prep.headers.clone())
    })
}

fn ctx(
    state: &AppState,
    request_id: RequestId,
    cancel: &CancellationToken,
    who: &EvalContext,
) -> BackendRequestCtx {
    BackendRequestCtx {
        request_id,
        cancel: cancel.clone(),
        deadline: tokio::time::Instant::now() + state.flags.limits_request_timeout(who),
    }
}

/// Waits for a slot without streaming, then runs `call` under `limits.request_timeout`.
pub(crate) async fn run_plain<T, F>(
    state: &AppState,
    caller: &Caller,
    who: &EvalContext,
    ticket: QueueTicket,
    recorder: &mut Recorder,
    call: F,
) -> Result<T, ApiError>
where
    F: FnOnce(
        Arc<dyn Backend>,
        BackendRequestCtx,
    )
        -> futures::future::BoxFuture<'static, Result<T, manthan_backends::BackendError>>,
{
    let lease = match ticket.ready().await {
        Ok(lease) => lease,
        Err(error) => {
            let error = ApiError::from(error);
            recorder.failed(error.code);
            return Err(error);
        }
    };
    recorder.dequeued();
    let backend = lease.backend.clone();
    recorder.lease(lease);
    let cancel = CancellationToken::new();
    let _abort = cancel.clone().drop_guard();
    let total = state.flags.limits_request_timeout(who);
    let context = ctx(state, caller.meta.request_id, &cancel, who);
    match tokio::time::timeout(total, call(backend, context)).await {
        Ok(Ok(answer)) => Ok(answer),
        Ok(Err(error)) => {
            let error = ApiError::from(error);
            recorder.failed(error.code);
            Err(error)
        }
        Err(_) => {
            recorder.failed(ErrorCode::BackendTimeout);
            Err(ApiError::new(ErrorCode::BackendTimeout))
        }
    }
}

/// Records the output, drops reasoning unless enabled, and gives every tool call an id.
fn tidy_choices(
    choices: &mut [manthan_protocol::openai::ChatChoice],
    reasoning: bool,
    recorder: &mut Recorder,
) {
    for choice in choices {
        recorder.produced(choice.message.content.as_deref().unwrap_or_default());
        if !reasoning {
            choice.message.reasoning_content = None;
        }
        for call in choice.message.tool_calls.iter_mut().flatten() {
            if call.id.is_empty() {
                call.id = call_id();
            }
        }
    }
}

/// `POST /v1/chat/completions`.
///
/// # Errors
/// As listed in api.md; for streams, before any byte is sent.
pub async fn chat(
    State(state): State<AppState>,
    headers: HeaderMap,
    caller: Caller,
    ApiJson(mut req): ApiJson<ChatCompletionRequest>,
) -> Result<Response, ApiError> {
    admit_caller(&state, &caller)?;
    let (caller, scope) = crate::orgs::scope(&state, caller, &headers).await?;
    let who = admit_caller(&state, &caller)?;
    req.validate()?;
    let extra = req.backend_params(&state.flags.api_extra_params_allowlist(&who))?;
    let (text, overhead) = chat_text(&req);
    let model = req.model.clone();
    let ask = Ask {
        model: &model,
        capability: "chat",
        max_tokens: req.effective_max_tokens(),
        default_tokens: None,
        prompt: &text,
        overhead,
    };
    let mut prep = prepare(&state, &caller, &headers, &who, &ask)?;
    crate::checks::chat(
        &req,
        state.flags.as_ref(),
        &who,
        &prep.resolved.capabilities,
    )?;
    log_user(req.user.as_ref());
    let log = caller.principal.user.prompt_logging;
    manthan_telemetry::log_prompt(log, &caller.meta.request_id, &text);
    let stream = req.is_stream();
    let include_usage = req.stream_options.as_ref().and_then(|o| o.include_usage) == Some(true);
    let event = event(&caller, &prep, &scope, UsageEndpoint::Chat, stream);
    let mut recorder = Recorder::new(&state, event, prep.prompt_tokens, log);
    let ticket = match admit(&state, &caller, &scope, &mut prep, &mut recorder).await {
        Ok(ticket) => ticket,
        Err(response) => return Ok(response),
    };
    if let Err(response) = measure(&state, &mut prep, &ask, &mut recorder).await {
        return Ok(response);
    }
    if let Err(error) = crate::images::inline_remote(&state, &who, &mut req).await {
        recorder.rejected(error.code);
        return Ok(with_headers(error.into_response(), prep.headers));
    }
    // The backend body comes from typed fields and `backend_params()` (config.md).
    req.extra = extra;
    req.model.clone_from(&prep.resolved.name);
    req.max_completion_tokens = None;
    req.max_tokens = Some(prep.max_tokens);
    if stream {
        req.stream_options = Some(StreamOptions {
            include_usage: Some(true),
        });
    }
    let reasoning = state.flags.features_reasoning_content(&who);
    if stream {
        let (request_id, who2, st) = (caller.meta.request_id, who.clone(), state.clone());
        let open: sse::Open<_> = Box::new(move |lease, cancel| {
            async move {
                let backend: Arc<dyn Backend> = lease.backend.clone();
                let context = ctx(&st, request_id, &cancel, &who2);
                let result = backend.chat_stream(req, context).await;
                (lease, result)
            }
            .boxed()
        });
        let fixed = Fixed {
            model: prep.resolved.name.clone(),
            ident: None,
            include_usage,
            reasoning,
            first: true,
        };
        let settings = settings(&state, &who);
        return Ok(sse::respond(
            ticket,
            open,
            fixed,
            settings,
            recorder,
            prep.headers,
        ));
    }
    let call = move |backend: Arc<dyn Backend>, context| {
        async move { backend.chat(req, context).await }.boxed()
    };
    let mut answer = match run_plain(&state, &caller, &who, ticket, &mut recorder, call).await {
        Ok(answer) => answer,
        Err(error) => return Ok(with_headers(error.into_response(), prep.headers)),
    };
    if let Some(usage) = &answer.usage {
        recorder.usage(usage);
    }
    tidy_choices(&mut answer.choices, reasoning, &mut recorder);
    answer.model.clone_from(&prep.resolved.name);
    answer.system_fingerprint = None;
    if !state.flags.privacy_expose_cached_tokens(&who)
        && let Some(usage) = &mut answer.usage
    {
        sse::hide_cached(usage);
    }
    recorder.succeeded();
    Ok(with_headers(Json(answer).into_response(), prep.headers))
}

/// `call_<24 random alphanumerics>`.
fn call_id() -> String {
    const CHARS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
    let bytes: [u8; 24] = rand::random();
    let tail: String = bytes
        .iter()
        .map(|b| char::from(CHARS[usize::from(*b) % CHARS.len()]))
        .collect();
    format!("call_{tail}")
}

/// `POST /v1/completions` (flag `features.legacy_completions`).
///
/// # Errors
/// As for chat.
pub async fn completions(
    State(state): State<AppState>,
    headers: HeaderMap,
    caller: Caller,
    ApiJson(mut req): ApiJson<CompletionRequest>,
) -> Result<Response, ApiError> {
    admit_caller(&state, &caller)?;
    let (caller, scope) = crate::orgs::scope(&state, caller, &headers).await?;
    let who = admit_caller(&state, &caller)?;
    if !state.flags.features_legacy_completions(&who) {
        return Err(ApiError::new(ErrorCode::FeatureDisabled).param("features.legacy_completions"));
    }
    req.validate()?;
    let extra = req.backend_params(&state.flags.api_extra_params_allowlist(&who))?;
    let text = prompt_of(&req.prompt);
    let model = req.model.clone();
    let ask = Ask {
        model: &model,
        capability: "completions",
        max_tokens: req.max_tokens,
        default_tokens: Some(16),
        prompt: &text,
        overhead: 0,
    };
    let mut prep = prepare(&state, &caller, &headers, &who, &ask)?;
    log_user(req.user.as_ref());
    let log = caller.principal.user.prompt_logging;
    manthan_telemetry::log_prompt(log, &caller.meta.request_id, &text);
    let stream = req.stream.unwrap_or(false);
    let include_usage = req.stream_options.as_ref().and_then(|o| o.include_usage) == Some(true);
    let event = event(&caller, &prep, &scope, UsageEndpoint::Completions, stream);
    let mut recorder = Recorder::new(&state, event, prep.prompt_tokens, log);
    let ticket = match admit(&state, &caller, &scope, &mut prep, &mut recorder).await {
        Ok(ticket) => ticket,
        Err(response) => return Ok(response),
    };
    if let Err(response) = measure(&state, &mut prep, &ask, &mut recorder).await {
        return Ok(response);
    }
    req.extra = extra;
    req.model.clone_from(&prep.resolved.name);
    req.max_tokens = Some(prep.max_tokens);
    if stream {
        req.stream_options = Some(StreamOptions {
            include_usage: Some(true),
        });
    }
    if stream {
        let (request_id, who2, st) = (caller.meta.request_id, who.clone(), state.clone());
        let open: sse::Open<_> = Box::new(move |lease, cancel| {
            async move {
                let backend: Arc<dyn Backend> = lease.backend.clone();
                let context = ctx(&st, request_id, &cancel, &who2);
                let result = backend.completion_stream(req, context).await;
                (lease, result)
            }
            .boxed()
        });
        let fixed = Fixed {
            model: prep.resolved.name.clone(),
            ident: None,
            include_usage,
            reasoning: false,
            first: true,
        };
        let settings = settings(&state, &who);
        return Ok(sse::respond(
            ticket,
            open,
            fixed,
            settings,
            recorder,
            prep.headers,
        ));
    }
    let call = move |backend: Arc<dyn Backend>, context| {
        async move { backend.completion(req, context).await }.boxed()
    };
    let mut answer = match run_plain(&state, &caller, &who, ticket, &mut recorder, call).await {
        Ok(answer) => answer,
        Err(error) => return Ok(with_headers(error.into_response(), prep.headers)),
    };
    if let Some(usage) = &answer.usage {
        recorder.usage(usage);
    }
    answer.model.clone_from(&prep.resolved.name);
    answer.system_fingerprint = None;
    if !state.flags.privacy_expose_cached_tokens(&who)
        && let Some(usage) = &mut answer.usage
    {
        sse::hide_cached(usage);
    }
    recorder.succeeded();
    Ok(with_headers(Json(answer).into_response(), prep.headers))
}

/// `POST /v1/embeddings` (flag `features.embeddings`).
///
/// # Errors
/// As for chat, without streaming.
pub async fn embeddings(
    State(state): State<AppState>,
    headers: HeaderMap,
    caller: Caller,
    ApiJson(mut req): ApiJson<EmbeddingRequest>,
) -> Result<Response, ApiError> {
    admit_caller(&state, &caller)?;
    let (caller, scope) = crate::orgs::scope(&state, caller, &headers).await?;
    let who = admit_caller(&state, &caller)?;
    if !state.flags.features_embeddings(&who) {
        return Err(ApiError::new(ErrorCode::FeatureDisabled).param("features.embeddings"));
    }
    req.validate()?;
    let text = prompt_of(&req.input);
    let model = req.model.clone();
    let ask = Ask {
        model: &model,
        capability: "embeddings",
        max_tokens: Some(0),
        default_tokens: Some(0),
        prompt: &text,
        overhead: 0,
    };
    let mut prep = prepare(&state, &caller, &headers, &who, &ask)?;
    log_user(req.user.as_ref());
    let event = event(&caller, &prep, &scope, UsageEndpoint::Embeddings, false);
    let mut recorder = Recorder::new(&state, event, prep.prompt_tokens, false);
    let ticket = match admit(&state, &caller, &scope, &mut prep, &mut recorder).await {
        Ok(ticket) => ticket,
        Err(response) => return Ok(response),
    };
    if let Err(response) = measure(&state, &mut prep, &ask, &mut recorder).await {
        return Ok(response);
    }
    req.model.clone_from(&prep.resolved.name);
    req.extra = manthan_protocol::ExtraFields::new();
    let call = move |backend: Arc<dyn Backend>, context| {
        async move { backend.embed(req, context).await }.boxed()
    };
    let mut answer = match run_plain(&state, &caller, &who, ticket, &mut recorder, call).await {
        Ok(answer) => answer,
        Err(error) => return Ok(with_headers(error.into_response(), prep.headers)),
    };
    recorder.usage(&Usage {
        prompt_tokens: answer.usage.prompt_tokens,
        completion_tokens: 0,
        total_tokens: answer.usage.total_tokens,
        prompt_tokens_details: None,
        completion_tokens_details: None,
        extra: manthan_protocol::ExtraFields::new(),
    });
    answer.model.clone_from(&prep.resolved.name);
    recorder.succeeded();
    Ok(with_headers(Json(answer).into_response(), prep.headers))
}

/// `GET /v1/models`.
///
/// # Errors
/// 401, 403 `insufficient_scope`.
pub async fn models(
    State(state): State<AppState>,
    headers: HeaderMap,
    caller: Caller,
) -> Result<Json<ModelList>, ApiError> {
    caller.key_or_jwt(ApiKeyScope::Inference)?;
    let (caller, _) = crate::orgs::scope(&state, caller, &headers).await?;
    Ok(Json(
        state
            .router
            .list_models(&caller.who(), &caller.principal.user.plan),
    ))
}

/// `GET /v1/models/{model}`: 404 for unknown and not allowed alike, so it cannot probe models.
///
/// # Errors
/// 404 `model_not_found`.
pub async fn model(
    State(state): State<AppState>,
    ApiPath(name): ApiPath<String>,
    headers: HeaderMap,
    caller: Caller,
) -> Result<Json<Model>, ApiError> {
    caller.key_or_jwt(ApiKeyScope::Inference)?;
    let (caller, _) = crate::orgs::scope(&state, caller, &headers).await?;
    let list = state
        .router
        .list_models(&caller.who(), &caller.principal.user.plan);
    list.data
        .into_iter()
        .find(|m| m.id == name)
        .map(Json)
        .ok_or_else(|| ApiError::new(ErrorCode::ModelNotFound).param("model"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// L4: tool definitions, tool-call arguments, images and per-message overhead are counted.
    #[test]
    fn chat_text_counts_tools_calls_images_and_overhead() {
        let req: ChatCompletionRequest = serde_json::from_value(serde_json::json!({
            "model": "m",
            "messages": [
                {"role": "user", "content": [
                    {"type": "text", "text": "look"},
                    {"type": "image_url", "image_url": {"url": "data:image/png;base64,AAAA"}}
                ]},
                {"role": "assistant", "content": null, "tool_calls": [{
                    "id": "call_1", "type": "function",
                    "function": {"name": "grep", "arguments": "{\"pattern\":\"SENTINEL_ARGS\"}"}
                }]},
                {"role": "tool", "tool_call_id": "call_1", "content": "found"}
            ],
            "tools": [{"type": "function", "function": {
                "name": "grep", "description": "SENTINEL_TOOL_DESCRIPTION",
                "parameters": {"type": "object"}
            }}]
        }))
        .unwrap();
        let (text, overhead) = chat_text(&req);
        assert!(text.contains("SENTINEL_ARGS"), "{text}");
        assert!(text.contains("SENTINEL_TOOL_DESCRIPTION"), "{text}");
        assert_eq!(overhead, 3 * MESSAGE_OVERHEAD_TOKENS + IMAGE_TOKENS);
    }
}
