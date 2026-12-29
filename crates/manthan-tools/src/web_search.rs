//! Web search behind one trait, so the provider is a setting (`docs/specs/server-v1.md`
//! § Tools in chat). The default provider is a self-hosted SearXNG reached over HTTP (a separate
//! service, not linked in); API providers can be added the same way. Nothing searches unless an
//! admin turns web search on, and the server's own `web_search` tool and the agent's both call
//! through this trait. Tests use `testing::FakeWebSearch`.

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

/// One search.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchQuery {
    /// What to look for, as the model wrote it (at most 400 characters).
    pub q: String,
    /// Results wanted, 1–20.
    pub limit: u8,
    /// BCP 47 language tag, e.g. `en`; `None` = the provider's default.
    #[serde(default)]
    pub language: Option<String>,
    /// SafeSearch level 0 (off) to 2 (strict); the admin setting caps it.
    pub safe: u8,
}

/// One result.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchResult {
    /// Page title.
    pub title: String,
    /// `http` or `https` URL of the page.
    pub url: String,
    /// Short text from the page, as the provider gives it.
    pub snippet: String,
    /// Publication date if known, ISO 8601.
    #[serde(default)]
    pub published: Option<String>,
}

/// Why a search failed. Messages carry no API keys.
#[derive(thiserror::Error, Debug, Clone, PartialEq, Eq)]
pub enum SearchError {
    /// Web search is off, or no provider is configured.
    #[error("web search is not enabled")]
    Disabled,
    /// The query is empty or too long.
    #[error("invalid query: {0}")]
    InvalidQuery(&'static str),
    /// The provider refused for rate limits; retry after this many seconds if known.
    #[error("the search provider is rate limiting")]
    RateLimited(Option<u64>),
    /// Unreachable, timed out or answered with an error.
    #[error("search provider unavailable: {0}")]
    Unavailable(String),
    /// Cancelled by the caller.
    #[error("cancelled")]
    Cancelled,
}

/// A web search provider.
#[async_trait]
pub trait WebSearchProvider: Send + Sync + 'static {
    /// The provider's name for logs and the admin UI (`searxng`, ...).
    fn name(&self) -> &str;
    /// Runs one search. Stops promptly when `cancel` fires.
    async fn search(
        &self,
        query: &SearchQuery,
        cancel: &CancellationToken,
    ) -> Result<Vec<SearchResult>, SearchError>;
}

/// Checks a query before it leaves the server.
///
/// # Errors
/// `InvalidQuery` for an empty or over-long query or a limit outside 1–20.
pub fn validate_query(query: &SearchQuery) -> Result<(), SearchError> {
    let q = query.q.trim();
    if q.is_empty() {
        return Err(SearchError::InvalidQuery("empty"));
    }
    if q.chars().count() > 400 {
        return Err(SearchError::InvalidQuery("too long"));
    }
    if !(1..=20).contains(&query.limit) {
        return Err(SearchError::InvalidQuery("limit"));
    }
    if query.safe > 2 {
        return Err(SearchError::InvalidQuery("safe"));
    }
    Ok(())
}

/// A self-hosted SearXNG at `base` (its JSON output must be on in `settings.yml`).
pub struct SearxngSearch {
    base: url::Url,
    client: reqwest::Client,
}

fn base_url(raw: &str) -> Option<url::Url> {
    let mut base: url::Url = raw.trim().parse().ok()?;
    if !matches!(base.scheme(), "http" | "https") {
        return None;
    }
    if !base.path().ends_with('/') {
        let path = format!("{}/", base.path());
        base.set_path(&path);
    }
    Some(base)
}

fn client(timeout: std::time::Duration) -> Option<reqwest::Client> {
    reqwest::Client::builder()
        .timeout(timeout)
        .redirect(reqwest::redirect::Policy::none())
        .user_agent(concat!("Manthan/", env!("CARGO_PKG_VERSION")))
        .build()
        .ok()
}

async fn send(
    request: reqwest::RequestBuilder,
    cancel: &CancellationToken,
) -> Result<serde_json::Value, SearchError> {
    let response = tokio::select! {
        () = cancel.cancelled() => return Err(SearchError::Cancelled),
        r = request.send() => r.map_err(|e| SearchError::Unavailable(if e.is_timeout() { "timed out" } else { "unreachable" }.to_owned()))?,
    };
    let status = response.status();
    if status == reqwest::StatusCode::TOO_MANY_REQUESTS {
        let after = response
            .headers()
            .get(reqwest::header::RETRY_AFTER)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.trim().parse().ok());
        return Err(SearchError::RateLimited(after));
    }
    if status == reqwest::StatusCode::NOT_FOUND || status == reqwest::StatusCode::FORBIDDEN {
        return Err(SearchError::Disabled);
    }
    if !status.is_success() {
        return Err(SearchError::Unavailable(format!(
            "HTTP {}",
            status.as_u16()
        )));
    }
    tokio::select! {
        () = cancel.cancelled() => Err(SearchError::Cancelled),
        body = response.json() => body.map_err(|_| SearchError::Unavailable("not JSON".to_owned())),
    }
}

fn is_web(url: &str) -> bool {
    url::Url::parse(url).is_ok_and(|u| matches!(u.scheme(), "http" | "https"))
}

/// The results of a SearXNG JSON answer; entries that are not http(s) pages are skipped.
#[must_use]
pub fn parse_searxng(body: &serde_json::Value, limit: usize) -> Vec<SearchResult> {
    let Some(items) = body.get("results").and_then(serde_json::Value::as_array) else {
        return Vec::new();
    };
    let text = |v: &serde_json::Value, k: &str| {
        v.get(k)
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default()
            .trim()
            .to_owned()
    };
    items
        .iter()
        .filter(|r| is_web(&text(r, "url")))
        .take(limit)
        .map(|r| SearchResult {
            title: text(r, "title"),
            url: text(r, "url"),
            snippet: text(r, "content"),
            published: r
                .get("publishedDate")
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned),
        })
        .collect()
}

impl SearxngSearch {
    /// `None` when `base_url` is empty or not an http(s) URL.
    #[must_use]
    pub fn new(base_url_text: &str, timeout: std::time::Duration) -> Option<Self> {
        Some(Self {
            base: base_url(base_url_text)?,
            client: client(timeout)?,
        })
    }
}

#[async_trait]
impl WebSearchProvider for SearxngSearch {
    fn name(&self) -> &'static str {
        "searxng"
    }

    async fn search(
        &self,
        query: &SearchQuery,
        cancel: &CancellationToken,
    ) -> Result<Vec<SearchResult>, SearchError> {
        validate_query(query)?;
        let mut url = self
            .base
            .join("search")
            .map_err(|_| SearchError::Unavailable("bad base URL".to_owned()))?;
        {
            let mut pairs = url.query_pairs_mut();
            pairs
                .append_pair("q", query.q.trim())
                .append_pair("format", "json")
                .append_pair("safesearch", &query.safe.to_string());
            if let Some(language) = &query.language {
                pairs.append_pair("language", language);
            }
        }
        let body = send(self.client.get(url), cancel).await?;
        Ok(parse_searxng(&body, usize::from(query.limit)))
    }
}

/// The search of a Manthan Server: `POST <base>/v1/agent/web_search` with the query as JSON and
/// the user's API key; the answer is `{"results": [SearchResult, ...]}`. A server that does not
/// offer search answers 404 (shown as "not enabled").
pub struct ServerSearch {
    base: url::Url,
    api_key: String,
    client: reqwest::Client,
}

impl ServerSearch {
    /// Path under the server's base URL.
    pub const PATH: &'static str = "v1/agent/web_search";

    /// `None` when `base_url` is not an http(s) URL.
    #[must_use]
    pub fn new(base_url_text: &str, api_key: String, timeout: std::time::Duration) -> Option<Self> {
        Some(Self {
            base: base_url(base_url_text)?,
            api_key,
            client: client(timeout)?,
        })
    }
}

#[async_trait]
impl WebSearchProvider for ServerSearch {
    fn name(&self) -> &'static str {
        "server"
    }

    async fn search(
        &self,
        query: &SearchQuery,
        cancel: &CancellationToken,
    ) -> Result<Vec<SearchResult>, SearchError> {
        validate_query(query)?;
        let url = self
            .base
            .join(Self::PATH)
            .map_err(|_| SearchError::Unavailable("bad base URL".to_owned()))?;
        let mut request = self.client.post(url).json(query);
        if !self.api_key.is_empty() {
            request = request.bearer_auth(&self.api_key);
        }
        let body = send(request, cancel).await?;
        let results = body
            .get("results")
            .cloned()
            .and_then(|r| serde_json::from_value::<Vec<SearchResult>>(r).ok())
            .ok_or_else(|| SearchError::Unavailable("unexpected answer".to_owned()))?;
        Ok(results
            .into_iter()
            .filter(|r| is_web(&r.url))
            .take(usize::from(query.limit))
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn queries_are_bounded() {
        let query = |q: &str, limit| SearchQuery {
            q: q.into(),
            limit,
            language: None,
            safe: 1,
        };
        assert_eq!(validate_query(&query("rust", 5)), Ok(()));
        assert!(validate_query(&query("  ", 5)).is_err());
        assert!(validate_query(&query("rust", 0)).is_err());
        assert!(validate_query(&query(&"x".repeat(401), 5)).is_err());
    }
}
