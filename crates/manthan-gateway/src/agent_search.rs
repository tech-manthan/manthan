//! `POST /v1/agent/web_search` (`docs/specs/api.md` § Agent web search): the coding agent's
//! `web_search` tool searching through this server's provider (SearXNG by default), so people
//! need no search service of their own. The same flags as the chat's search tool decide:
//! nothing answers but 404 while `web_search.provider` is `off`, while
//! `chat.tools.web_search.enabled` is off for the caller, or while no provider is set up.
//!
//! Every search counts against the plan's requests per minute (its own window, beside the
//! model routes' one) and is refused once a monthly token quota or the organisation's budget
//! is used up, like a model request. The query text is never logged.

use std::time::{Duration, Instant};

use axum::Json;
use axum::extract::State;
use axum::response::{IntoResponse, Response};
use http::HeaderMap;
use manthan_auth::{AttemptDecision, AttemptKey, AttemptPolicy};
use manthan_flags::{EvalContext, FlagsExt as _, WebSearchKind};
use manthan_protocol::error::ErrorCode;
use manthan_tools::web_search::{SearchError, SearchQuery, SearchResult, validate_query};
use serde::{Deserialize, Serialize};

use crate::AppState;
use crate::authz::Caller;
use crate::body::ApiJson;
use crate::error::ApiError;
use crate::v1::admit_caller;

/// The window the plan's requests per minute count in.
const RATE_WINDOW: Duration = Duration::from_mins(1);
/// The throttle's name.
const RATE_SCOPE: &str = "agent_web_search_user";
/// Longest language tag accepted (BCP 47 tags in practice stay far below).
const MAX_LANGUAGE: usize = 35;

/// The body: one search, as the agent's `web_search` tool sends it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[schema(as = AgentWebSearchRequest)]
pub struct WebSearchRequest {
    /// What to look for (1–400 characters after trimming).
    pub q: String,
    /// Results wanted, 1–20; at most `web_search.max_results` are given. Default: that maximum.
    #[serde(default)]
    pub limit: Option<u8>,
    /// Language tag such as `en`; none = the provider's default.
    #[serde(default)]
    pub language: Option<String>,
    /// SafeSearch 0 (off) to 2 (strict). The server never searches less strictly than
    /// `web_search.safe_search`. Default: that level.
    #[serde(default)]
    pub safe: Option<u8>,
}

/// One result.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[schema(as = AgentWebSearchResult)]
pub struct WebSearchHit {
    /// Page title.
    pub title: String,
    /// `http` or `https` URL of the page.
    pub url: String,
    /// Short text from the page.
    pub snippet: String,
    /// Publication date if the provider knows it, ISO 8601.
    pub published: Option<String>,
}

/// The answer: `{"results": [...]}`, best first.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[schema(as = AgentWebSearchResults)]
pub struct WebSearchResults {
    /// At most the smaller of `limit` and `web_search.max_results`.
    pub results: Vec<WebSearchHit>,
}

impl From<SearchResult> for WebSearchHit {
    fn from(r: SearchResult) -> Self {
        Self {
            title: r.title,
            url: r.url,
            snippet: r.snippet,
            published: r.published,
        }
    }
}

/// `POST /v1/agent/web_search`.
///
/// # Errors
/// 401; 403 `insufficient_scope` (keys need `inference`), `email_not_verified`; 404 while search
/// is off for the caller; 400 `invalid_body` for a bad query; 429 `rate_limit_exceeded` (the
/// plan's requests per minute, or the provider's own limit) and `tokens_per_day_exceeded` (a
/// monthly quota or budget used up); 502 `upstream_error` when the provider fails; 504
/// `backend_timeout` when it takes longer than `web_search.searxng.timeout`; 503 during
/// shutdown.
pub async fn web_search(
    State(state): State<AppState>,
    headers: HeaderMap,
    caller: Caller,
    body: Result<ApiJson<WebSearchRequest>, ApiError>,
) -> Result<Response, ApiError> {
    admit_caller(&state, &caller)?;
    let (caller, scope) = crate::orgs::scope(&state, caller, &headers).await?;
    let who = admit_caller(&state, &caller)?;
    // Off answers 404 whatever the body, so a client learns nothing more than "not here".
    let provider = offered(&state, &who).ok_or_else(|| ApiError::new(ErrorCode::NotFound))?;
    let ApiJson(request) = body?;
    let query = query(&state, &who, request)?;
    throttle(&state, &caller)?;
    // A search spends no tokens, but none is made once a cap is reached.
    scope.check(&state, 1).await?;

    let started = Instant::now();
    let cancel = state.shutdown.child_token();
    let timeout = state.config.web_search.searxng.timeout;
    let outcome = tokio::time::timeout(timeout, provider.search(&query, &cancel))
        .await
        .unwrap_or_else(|_| Err(SearchError::Unavailable("timed out".to_owned())));
    let elapsed_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    match outcome {
        Ok(results) => {
            let results: Vec<WebSearchHit> = results
                .into_iter()
                .filter(|r| is_web(&r.url))
                .take(usize::from(query.limit))
                .map(WebSearchHit::from)
                .collect();
            tracing::info!(
                user_id = %caller.user_id(),
                provider = provider.name(),
                results = results.len(),
                elapsed_ms,
                "agent web search"
            );
            Ok(Json(WebSearchResults { results }).into_response())
        }
        Err(error) => {
            tracing::warn!(
                user_id = %caller.user_id(),
                provider = provider.name(),
                %error,
                elapsed_ms,
                "agent web search failed"
            );
            Err(refusal(&error))
        }
    }
}

/// The provider, while search is on for `who`.
fn offered(
    state: &AppState,
    who: &EvalContext,
) -> Option<std::sync::Arc<dyn manthan_tools::web_search::WebSearchProvider>> {
    let on = state.flags.web_search_provider(who) != WebSearchKind::Off
        && state.flags.chat_tools_web_search_enabled(who);
    on.then(|| state.chat.search()).flatten()
}

/// The query the provider gets: the limit capped by `web_search.max_results`, SafeSearch at
/// least `web_search.safe_search`.
fn query(
    state: &AppState,
    who: &EvalContext,
    request: WebSearchRequest,
) -> Result<SearchQuery, ApiError> {
    let max = u8::try_from(state.flags.web_search_max_results(who).clamp(1, 20)).unwrap_or(20);
    let floor = u8::try_from(state.flags.web_search_safe_search(who).min(2)).unwrap_or(2);
    let language = request
        .language
        .map(|l| l.trim().to_owned())
        .filter(|l| !l.is_empty());
    if let Some(tag) = &language
        && (tag.len() > MAX_LANGUAGE || !tag.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'))
    {
        return Err(invalid(
            "language",
            "The language must be a tag such as `en`.",
        ));
    }
    let asked = SearchQuery {
        q: request.q.trim().to_owned(),
        limit: request.limit.unwrap_or(max),
        language,
        safe: request.safe.unwrap_or(floor),
    };
    if let Err(SearchError::InvalidQuery(why)) = validate_query(&asked) {
        return Err(match why {
            "limit" => invalid("limit", "The limit must be between 1 and 20."),
            "safe" => invalid("safe", "SafeSearch must be 0, 1 or 2."),
            "too long" => invalid("q", "The query is longer than 400 characters."),
            _ => invalid("q", "The query is empty."),
        });
    }
    Ok(SearchQuery {
        limit: asked.limit.min(max),
        safe: asked.safe.max(floor),
        ..asked
    })
}

fn invalid(param: &str, message: &str) -> ApiError {
    ApiError::new(ErrorCode::InvalidBody)
        .param(param)
        .message(message)
}

/// At most the plan's requests per minute; a plan with 0 searches never.
fn throttle(state: &AppState, caller: &Caller) -> Result<(), ApiError> {
    let key = AttemptKey {
        scope: RATE_SCOPE,
        subject: caller.principal.user.id.to_string(),
    };
    let policy = AttemptPolicy::Window {
        max: caller.principal.user.plan.rpm,
        window: RATE_WINDOW,
    };
    if let AttemptDecision::Blocked { retry_after } = state.attempts.check(&key, &policy) {
        return Err(ApiError::new(ErrorCode::RateLimitExceeded)
            .message("Too many searches. Try again later.")
            .retry_after(Some(retry_after)));
    }
    state.attempts.record_failure(&key, &policy);
    Ok(())
}

/// The HTTP error of a failed search. Provider details stay in the log.
fn refusal(error: &SearchError) -> ApiError {
    match error {
        SearchError::Disabled => ApiError::new(ErrorCode::NotFound),
        SearchError::InvalidQuery(_) => invalid("q", "The search provider refused the query."),
        SearchError::RateLimited(after) => ApiError::new(ErrorCode::RateLimitExceeded)
            .param("web_search")
            .message("The search provider is rate limiting. Try again later.")
            .retry_after(Some(Duration::from_secs(after.unwrap_or(1).max(1)))),
        SearchError::Unavailable(why) if why == "timed out" => {
            ApiError::new(ErrorCode::BackendTimeout)
        }
        SearchError::Unavailable(_) => ApiError::new(ErrorCode::UpstreamError),
        SearchError::Cancelled => ApiError::new(ErrorCode::ShuttingDown),
    }
}

fn is_web(url: &str) -> bool {
    url::Url::parse(url).is_ok_and(|u| matches!(u.scheme(), "http" | "https"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_wire_types_match_the_agent_client() {
        // What the agent's `ServerSearch` sends parses here...
        let sent = SearchQuery {
            q: "rust".into(),
            limit: 5,
            language: Some("en".into()),
            safe: 2,
        };
        let parsed: WebSearchRequest =
            serde_json::from_value(serde_json::to_value(&sent).unwrap()).unwrap();
        assert_eq!(
            parsed,
            WebSearchRequest {
                q: "rust".into(),
                limit: Some(5),
                language: Some("en".into()),
                safe: Some(2),
            }
        );
        // ... and what this answers parses there.
        let answer = WebSearchResults {
            results: vec![
                WebSearchHit {
                    title: "T".into(),
                    url: "https://a.test/".into(),
                    snippet: "s".into(),
                    published: None,
                },
                WebSearchHit {
                    title: "U".into(),
                    url: "https://b.test/".into(),
                    snippet: String::new(),
                    published: Some("2026-01-01".into()),
                },
            ],
        };
        let value = serde_json::to_value(&answer).unwrap();
        let read: Vec<SearchResult> = serde_json::from_value(value["results"].clone()).unwrap();
        assert_eq!(read.len(), 2);
        assert_eq!(read[1].published.as_deref(), Some("2026-01-01"));
        assert_eq!(read[0].url, "https://a.test/");
    }

    #[test]
    fn a_bare_query_is_enough() {
        let parsed: WebSearchRequest = serde_json::from_str(r#"{"q": "x"}"#).unwrap();
        assert_eq!(parsed.limit, None);
        assert!(serde_json::from_str::<WebSearchRequest>(r#"{"limit": 3}"#).is_err());
        assert!(serde_json::from_str::<WebSearchRequest>(r#"{"q": "x", "limit": 300}"#).is_err());
    }

    #[test]
    fn provider_errors_become_http_errors() {
        let code = |e: SearchError| refusal(&e).code;
        assert_eq!(code(SearchError::Disabled), ErrorCode::NotFound);
        assert_eq!(code(SearchError::InvalidQuery("x")), ErrorCode::InvalidBody);
        assert_eq!(
            code(SearchError::RateLimited(None)),
            ErrorCode::RateLimitExceeded
        );
        assert_eq!(
            refusal(&SearchError::RateLimited(Some(9))).retry_after,
            Some(Duration::from_secs(9))
        );
        assert_eq!(
            code(SearchError::Unavailable("timed out".into())),
            ErrorCode::BackendTimeout
        );
        assert_eq!(
            code(SearchError::Unavailable("HTTP 500".into())),
            ErrorCode::UpstreamError
        );
        assert_eq!(code(SearchError::Cancelled), ErrorCode::ShuttingDown);
    }

    #[test]
    fn only_web_urls_pass() {
        assert!(is_web("https://a.test/x"));
        assert!(is_web("http://a.test/"));
        assert!(!is_web("javascript:alert(1)"));
        assert!(!is_web("file:///etc/passwd"));
        assert!(!is_web("not a url"));
    }
}
