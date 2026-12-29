//! `web_search`: the agent's web search, through a [`WebSearchProvider`] chosen in config.
//!
//! The permission target is the provider's URL, so `WebSearch(domain:search.example)` rules
//! match the host the query goes to.

use std::fmt::Write as _;
use std::sync::Arc;

use async_trait::async_trait;
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::Value;

use crate::config::{ToolsConfig, WebSearchProviderKind};
use crate::output::{model_error, ok};
use crate::web_search::{SearchError, SearchQuery, SearchResult, SearxngSearch, WebSearchProvider};
use crate::{PermissionTarget, Tool, ToolContext, ToolError, ToolKind, ToolOutput, input};

const DESCRIPTION: &str = "Search the web. Returns titles, URLs and short snippets; use \
`web_fetch` on a result to read the page. Use it for current information or documentation you do \
not know; prefer the project's own files for questions about this code.";

/// Input of `web_search`.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WebSearchInput {
    /// What to search for.
    pub query: String,
    /// Results wanted (1 to 20; default from config).
    #[serde(default)]
    pub limit: Option<u8>,
    /// Language tag such as `en`.
    #[serde(default)]
    pub language: Option<String>,
}

/// The `web_search` tool.
pub struct WebSearchTool {
    provider: Arc<dyn WebSearchProvider>,
    endpoint: String,
}

impl WebSearchTool {
    /// A tool asking `provider`; `endpoint` is the URL the permission engine sees.
    pub fn new(provider: Arc<dyn WebSearchProvider>, endpoint: impl Into<String>) -> Self {
        Self {
            provider,
            endpoint: endpoint.into(),
        }
    }

    /// The SearXNG tool from config: `None` while the switch is off, the provider is not
    /// `searxng` (the server provider needs the session's API key, so the caller builds it) or
    /// the URL is empty.
    pub fn from_config(config: &ToolsConfig) -> Option<Self> {
        if !config.web_search || config.web_search_provider != WebSearchProviderKind::Searxng {
            return None;
        }
        let timeout = std::time::Duration::from_secs(config.web_search_timeout_secs.max(1));
        let provider = SearxngSearch::new(&config.web_search_url, timeout)?;
        Some(Self::new(Arc::new(provider), config.web_search_url.trim()))
    }
}

/// Results as the model reads them.
pub fn render(query: &str, results: &[SearchResult]) -> String {
    if results.is_empty() {
        return format!("No results for \"{query}\".");
    }
    let mut out = format!("Results for \"{query}\":\n");
    for (i, r) in results.iter().enumerate() {
        let _ = write!(out, "\n{}. {}\n   {}\n", i + 1, r.title.trim(), r.url);
        if let Some(date) = &r.published {
            let _ = writeln!(out, "   Published: {date}");
        }
        let snippet: String = r
            .snippet
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .chars()
            .take(400)
            .collect();
        if !snippet.is_empty() {
            let _ = writeln!(out, "   {snippet}");
        }
    }
    out
}

fn explain(e: &SearchError) -> String {
    match e {
        SearchError::Disabled => "Web search is not enabled on the search provider.".to_owned(),
        SearchError::InvalidQuery(why) => format!(
            "The query was refused ({why}): give 1 to 400 characters and a limit of 1 to 20."
        ),
        SearchError::RateLimited(Some(s)) => {
            format!("The search provider is rate limiting; try again in {s} seconds.")
        }
        SearchError::RateLimited(None) => {
            "The search provider is rate limiting; try again later.".to_owned()
        }
        SearchError::Unavailable(why) => format!("The search provider is unavailable ({why})."),
        SearchError::Cancelled => "Cancelled.".to_owned(),
    }
}

#[async_trait]
impl Tool for WebSearchTool {
    fn name(&self) -> &'static str {
        "web_search"
    }

    fn description(&self) -> &'static str {
        DESCRIPTION
    }

    fn input_schema(&self) -> Value {
        input::schema::<WebSearchInput>()
    }

    fn kind(&self) -> ToolKind {
        ToolKind::Network
    }

    fn permission_target(
        &self,
        input: &Value,
        _ctx: &ToolContext,
    ) -> Result<PermissionTarget, ToolError> {
        let _: WebSearchInput = input::parse("web_search", input)?;
        Ok(PermissionTarget::Url {
            url: self.endpoint.clone(),
        })
    }

    async fn run(&self, input: Value, ctx: ToolContext) -> Result<ToolOutput, ToolError> {
        let input: WebSearchInput = input::parse("web_search", &input)?;
        let limit = input
            .limit
            .unwrap_or(ctx.config.web_search_max_results)
            .clamp(1, 20);
        let query = SearchQuery {
            q: input.query.trim().to_owned(),
            limit,
            language: input
                .language
                .map(|l| l.trim().to_owned())
                .filter(|l| !l.is_empty()),
            safe: ctx.config.web_search_safe.min(2),
        };
        match self.provider.search(&query, &ctx.cancel).await {
            Ok(results) => Ok(ok(render(&query.q, &results))),
            Err(SearchError::Cancelled) => Err(ToolError::Cancelled),
            Err(e) => Ok(model_error(explain(&e))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rendering() {
        assert_eq!(render("x", &[]), "No results for \"x\".");
        let r = SearchResult {
            title: " T ".into(),
            url: "https://a.test/".into(),
            snippet: "one\n  two".into(),
            published: Some("2026-01-01".into()),
        };
        let text = render("x", &[r]);
        assert!(
            text.contains("1. T\n   https://a.test/\n   Published: 2026-01-01\n   one two"),
            "{text}"
        );
    }

    #[test]
    fn from_config_needs_switch_provider_and_url() {
        let mut c = ToolsConfig::default();
        assert!(WebSearchTool::from_config(&c).is_none());
        c.web_search = true;
        assert!(WebSearchTool::from_config(&c).is_none());
        c.web_search_url = "ftp://x".into();
        assert!(WebSearchTool::from_config(&c).is_none());
        c.web_search_url = "http://127.0.0.1:9/searx".into();
        assert!(WebSearchTool::from_config(&c).is_some());
        c.web_search_provider = WebSearchProviderKind::Server;
        assert!(WebSearchTool::from_config(&c).is_none());
    }

    #[test]
    fn errors_are_explained() {
        assert!(explain(&SearchError::RateLimited(Some(3))).contains("3 seconds"));
        assert!(explain(&SearchError::Disabled).contains("not enabled"));
    }
}
