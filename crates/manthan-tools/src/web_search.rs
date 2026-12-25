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
