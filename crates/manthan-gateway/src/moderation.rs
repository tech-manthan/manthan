//! The moderation hook: while flag `abuse.moderation.enabled` is on, the newest user turn of every
//! chat request (`/v1/chat/completions`, `/v1/responses`, `/v1/messages` and the web chat) is sent
//! to the OpenAI-compatible `/v1/moderations` endpoint of config `abuse.moderation` before the
//! request reaches a model. A flagged prompt is refused with 400 `content_flagged`; when the check
//! cannot be made, the request is refused with 503 `moderation_unavailable`, or let through when
//! `abuse.moderation.fail_open` is on. Each refusal is counted as a refused request in usage and
//! written to the audit log as `moderation.flagged` (the categories, never the text).

use std::time::Duration;

use axum::response::{IntoResponse as _, Response};
use manthan_config::{ModerationConfig, Secret};
use manthan_flags::{EvalContext, FlagsExt as _};
use manthan_protocol::error::ErrorCode;
use manthan_protocol::openai::{
    ChatCompletionRequest, ChatMessage, ContentPart, KnownContentPart, MessageContent,
};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::AppState;
use crate::authz::Caller;
use crate::error::ApiError;
use crate::usage::Recorder;

/// Most characters sent in one check; longer turns are checked by their start and end.
pub const MAX_INPUT_CHARS: usize = 32_000;

/// Largest answer read from the endpoint.
const MAX_ANSWER_BYTES: usize = 1024 * 1024;

/// The configured endpoint, or none.
pub struct Moderator {
    client: reqwest::Client,
    url: Option<url::Url>,
    key: Option<Secret<String>>,
    model: String,
    timeout: Duration,
}

/// What the endpoint said.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    /// Nothing flagged.
    Clean,
    /// Flagged, with the names of the categories that were true.
    Flagged(Vec<String>),
}

/// Why no verdict came back. The text goes to the log only.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unavailable(pub String);

#[derive(Deserialize)]
struct Answer {
    results: Vec<Outcome>,
}

#[derive(Deserialize)]
struct Outcome {
    flagged: bool,
    #[serde(default)]
    categories: serde_json::Map<String, Value>,
}

impl Moderator {
    /// An endpoint at `url` (empty = none), with an optional bearer key.
    ///
    /// # Panics
    /// Never: building a client without TLS options cannot fail.
    #[must_use]
    pub fn new(url: &str, key: Option<Secret<String>>, model: &str, timeout: Duration) -> Self {
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap_or_default();
        Self {
            client,
            url: url::Url::parse(url).ok(),
            key: key.filter(|k| !k.expose().is_empty()),
            model: model.to_owned(),
            timeout,
        }
    }

    /// From config `abuse.moderation`; the key comes from the environment variable it names.
    #[must_use]
    pub fn from_config(c: &ModerationConfig) -> Self {
        let key = c
            .api_key_env
            .as_deref()
            .and_then(|name| std::env::var(name).ok())
            .map(Secret::new);
        Self::new(&c.url, key, &c.model, c.timeout)
    }

    /// No endpoint: every check is [`Unavailable`].
    #[must_use]
    pub fn none() -> Self {
        Self::new("", None, "", Duration::from_secs(3))
    }

    /// Asks the endpoint about `inputs`.
    ///
    /// # Errors
    /// [`Unavailable`] when no endpoint is set up, it cannot be reached, times out, answers
    /// with an error status, or with a body of another shape.
    pub async fn check(&self, inputs: &[String]) -> Result<Verdict, Unavailable> {
        let url = self
            .url
            .clone()
            .ok_or_else(|| Unavailable("abuse.moderation.url is not set".to_owned()))?;
        let mut body = json!({ "input": inputs });
        if !self.model.is_empty() {
            body["model"] = Value::String(self.model.clone());
        }
        let mut request = self.client.post(url).timeout(self.timeout).json(&body);
        if let Some(key) = &self.key {
            request = request.bearer_auth(key.expose());
        }
        let mut response = request
            .send()
            .await
            .map_err(|e| Unavailable(format!("request failed: {e}")))?;
        let status = response.status();
        if !status.is_success() {
            return Err(Unavailable(format!("endpoint answered {status}")));
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|e| Unavailable(format!("reading the answer failed: {e}")))?
        {
            if bytes.len() + chunk.len() > MAX_ANSWER_BYTES {
                return Err(Unavailable("answer too large".to_owned()));
            }
            bytes.extend_from_slice(&chunk);
        }
        let answer: Answer = serde_json::from_slice(&bytes)
            .map_err(|_| Unavailable("answer is not a moderation result".to_owned()))?;
        if answer.results.is_empty() {
            return Err(Unavailable("answer has no results".to_owned()));
        }
        let mut categories: Vec<String> = Vec::new();
        let mut flagged = false;
        for r in &answer.results {
            flagged |= r.flagged;
            for (name, value) in &r.categories {
                if value.as_bool() == Some(true) && !categories.contains(name) {
                    categories.push(name.clone());
                }
            }
        }
        categories.sort();
        Ok(if flagged {
            Verdict::Flagged(categories)
        } else {
            Verdict::Clean
        })
    }
}

fn content_text(content: Option<&MessageContent>) -> String {
    match content {
        Some(MessageContent::Text(t)) => t.clone(),
        Some(MessageContent::Parts(parts)) => parts
            .iter()
            .filter_map(|p| match p {
                ContentPart::Known(KnownContentPart::Text { text }) => Some(text.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n"),
        None => String::new(),
    }
}

/// The user messages after the last assistant message: what the person just sent.
#[must_use]
pub fn newest_turn(req: &ChatCompletionRequest) -> Vec<String> {
    let mut texts: Vec<String> = req
        .messages
        .iter()
        .rev()
        .take_while(|m| !matches!(m, ChatMessage::Assistant(_)))
        .filter_map(|m| match m {
            ChatMessage::User(u) => Some(content_text(Some(&u.content))),
            _ => None,
        })
        .collect();
    texts.reverse();
    limit(texts)
}

/// [`newest_turn`] of the web chat's model messages (`{"role", "content"}` objects).
#[must_use]
pub fn newest_turn_of(messages: &[Value]) -> Vec<String> {
    let mut texts: Vec<String> = messages
        .iter()
        .rev()
        .take_while(|m| m["role"] != "assistant")
        .filter(|m| m["role"] == "user")
        .map(|m| match &m["content"] {
            Value::String(s) => s.clone(),
            Value::Array(parts) => parts
                .iter()
                .filter(|p| p["type"] == "text")
                .filter_map(|p| p["text"].as_str())
                .collect::<Vec<_>>()
                .join("\n"),
            _ => String::new(),
        })
        .collect();
    texts.reverse();
    limit(texts)
}

/// Drops empty texts and keeps the total under [`MAX_INPUT_CHARS`]: a long text keeps its start
/// and its end, where instructions usually sit.
fn limit(texts: Vec<String>) -> Vec<String> {
    let texts: Vec<String> = texts.into_iter().filter(|t| !t.trim().is_empty()).collect();
    let each = MAX_INPUT_CHARS / texts.len().max(1);
    texts
        .into_iter()
        .map(|t| {
            let n = t.chars().count();
            if n <= each {
                t
            } else {
                let half = each / 2;
                let head: String = t.chars().take(half).collect();
                let tail: String = t.chars().skip(n - half).collect();
                format!("{head}\n{tail}")
            }
        })
        .collect()
}

/// Checks `texts` while the hook is on. A refusal is recorded (usage, audit, metric) and comes
/// back as the finished response.
///
/// # Errors
/// The refusal: 400 `content_flagged` or 503 `moderation_unavailable`.
pub(crate) async fn screen(
    state: &AppState,
    caller: &Caller,
    texts: &[String],
    recorder: &mut Recorder,
) -> Result<(), ApiError> {
    let global = EvalContext::default();
    if !state.flags.abuse_moderation_enabled(&global) || texts.is_empty() {
        return Ok(());
    }
    let verdict = state.moderation.check(texts).await;
    let (refusal, categories) = match verdict {
        Ok(Verdict::Clean) => {
            metrics::counter!("manthan_moderation_checks_total", "result" => "clean").increment(1);
            return Ok(());
        }
        Ok(Verdict::Flagged(categories)) => {
            metrics::counter!("manthan_moderation_checks_total", "result" => "flagged")
                .increment(1);
            (ApiError::new(ErrorCode::ContentFlagged), categories)
        }
        Err(Unavailable(why)) => {
            metrics::counter!("manthan_moderation_checks_total", "result" => "unavailable")
                .increment(1);
            if state.flags.abuse_moderation_fail_open(&global) {
                tracing::warn!(reason = %why, "moderation check failed; letting the request through");
                return Ok(());
            }
            tracing::warn!(reason = %why, "moderation check failed; refusing the request");
            let error = ApiError::new(ErrorCode::ModerationUnavailable)
                .retry_after(Some(Duration::from_secs(5)));
            recorder.rejected(error.code);
            return Err(error);
        }
    };
    recorder.rejected(refusal.code);
    let event = manthan_telemetry::AuditEvent {
        actor: caller.principal.actor(),
        action: "moderation.flagged",
        target_kind: "user",
        target_id: caller.user_id().to_string(),
        outcome: manthan_db::Outcome::Failure,
        ip: caller.meta.ip,
        user_agent: Some(caller.meta.user_agent.clone()),
        request_id: Some(caller.meta.request_id),
        details: json!({ "categories": categories }),
    };
    if let Err(error) = state.audit.record(event).await {
        tracing::error!(%error, user = %caller.user_id(), "audit entry of a flagged prompt lost");
    }
    Err(refusal)
}

/// [`screen`] for handlers that answer with a finished response.
///
/// # Errors
/// The refusal as a response with `headers`.
pub(crate) async fn screen_response(
    state: &AppState,
    caller: &Caller,
    texts: &[String],
    recorder: &mut Recorder,
    headers: &http::HeaderMap,
) -> Result<(), Response> {
    screen(state, caller, texts, recorder)
        .await
        .map_err(|e| crate::v1::with_headers(e.into_response(), headers.clone()))
}
