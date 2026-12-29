//! The chat's server-side tools: `web_search` (through a [`WebSearchProvider`], SearXNG by
//! default) and `fetch_page` (one public web page as text, through the same address checks as
//! remote images). `run_code` is in [`super::run_code`], MCP connectors in [`super::mcp`].

use std::time::Duration;

use async_trait::async_trait;
use futures::StreamExt as _;
use manthan_config::{ChatConfig, SearxngConfig};
use manthan_protocol::openai::{FunctionDefinition, Tool};
use manthan_tools::web_search::{
    SearchError, SearchQuery, SearchResult, WebSearchProvider, validate_query,
};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

/// `web_search`.
pub const WEB_SEARCH: &str = "web_search";
/// `fetch_page`.
pub const FETCH_PAGE: &str = "fetch_page";

/// Limits of the `fetch_page` tool, from `[chat]`.
#[derive(Debug, Clone)]
pub struct FetchSettings {
    /// Private networks still allowed.
    pub allowed_networks: Vec<ipnet::IpNet>,
    /// Whole fetch.
    pub timeout: Duration,
    /// Largest body read.
    pub max_bytes: usize,
    /// Redirects followed.
    pub max_redirects: u32,
}

impl FetchSettings {
    /// From the server config.
    #[must_use]
    pub fn from_config(c: &ChatConfig) -> Self {
        Self {
            allowed_networks: c.fetch_allowed_networks.clone(),
            timeout: c.fetch_timeout,
            max_bytes: usize::try_from(c.fetch_max_bytes).unwrap_or(usize::MAX),
            max_redirects: c.fetch_max_redirects,
        }
    }
}

impl Default for FetchSettings {
    fn default() -> Self {
        Self::from_config(&ChatConfig::default())
    }
}

/// Text the model reads of one page, at most this many characters.
const PAGE_CHARS: usize = 20_000;

/// Fetches one page and returns it as Markdown-ish text.
///
/// # Errors
/// A message for the model and the person, without upstream details.
pub async fn fetch_page(settings: &FetchSettings, url: &str) -> Result<String, String> {
    let work = async {
        let mut url: url::Url = url
            .trim()
            .parse()
            .map_err(|_| "The page URL is not valid.".to_owned())?;
        for _ in 0..=settings.max_redirects {
            let response = crate::images::guarded_get(
                &settings.allowed_networks,
                &url,
                "text/html, text/plain, text/markdown;q=0.9",
                "page",
            )
            .await?;
            let status = response.status();
            if status.is_redirection() {
                url = response
                    .headers()
                    .get(http::header::LOCATION)
                    .and_then(|v| v.to_str().ok())
                    .and_then(|l| url.join(l).ok())
                    .ok_or_else(|| "The page redirects nowhere.".to_owned())?;
                continue;
            }
            if status != reqwest::StatusCode::OK {
                return Err(format!(
                    "The page could not be fetched (HTTP {}).",
                    status.as_u16()
                ));
            }
            return read_page(response, settings.max_bytes).await;
        }
        Err("The page redirects too often.".to_owned())
    };
    tokio::time::timeout(settings.timeout, work)
        .await
        .map_err(|_| "The page took too long to fetch.".to_owned())?
}

async fn read_page(response: reqwest::Response, max: usize) -> Result<String, String> {
    let kind = response
        .headers()
        .get(http::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(';').next())
        .map(|v| v.trim().to_ascii_lowercase())
        .unwrap_or_default();
    let html = matches!(kind.as_str(), "text/html" | "application/xhtml+xml");
    if !html && !kind.starts_with("text/") {
        return Err("Only web pages and text can be read.".to_owned());
    }
    let mut body = Vec::new();
    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|_| "The page could not be fetched.".to_owned())?;
        let room = max.saturating_sub(body.len());
        body.extend_from_slice(&chunk[..chunk.len().min(room)]);
        if body.len() >= max {
            break;
        }
    }
    let text = String::from_utf8_lossy(&body);
    let text = if html {
        htmd::HtmlToMarkdown::builder()
            .skip_tags(vec![
                "script", "style", "noscript", "iframe", "svg", "head", "nav", "footer", "form",
            ])
            .build()
            .convert(&text)
            .unwrap_or_default()
    } else {
        text.into_owned()
    };
    Ok(text.chars().take(PAGE_CHARS).collect())
}

/// A self-hosted SearXNG, reached at `web_search.searxng.base_url` (JSON output must be
/// enabled in its `settings.yml`).
pub struct SearxngSearch {
    base: url::Url,
    client: reqwest::Client,
}

impl SearxngSearch {
    /// `None` while `base_url` is empty or not a URL.
    #[must_use]
    pub fn from_config(c: &SearxngConfig) -> Option<Self> {
        let mut base: url::Url = c.base_url.trim().parse().ok()?;
        if !base.path().ends_with('/') {
            let path = format!("{}/", base.path());
            base.set_path(&path);
        }
        let client = reqwest::Client::builder()
            .timeout(c.timeout)
            .redirect(reqwest::redirect::Policy::none())
            .user_agent(concat!("Manthan/", env!("CARGO_PKG_VERSION")))
            .build()
            .ok()?;
        Some(Self { base, client })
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
        let url = self
            .base
            .join("search")
            .map_err(|_| SearchError::Unavailable("bad base URL".to_owned()))?;
        let mut url = url;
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
        let request = self.client.get(url).send();
        let response = tokio::select! {
            () = cancel.cancelled() => return Err(SearchError::Cancelled),
            r = request => r.map_err(|e| {
                SearchError::Unavailable(if e.is_timeout() { "timed out" } else { "unreachable" }.to_owned())
            })?,
        };
        let status = response.status();
        if status == reqwest::StatusCode::TOO_MANY_REQUESTS {
            let after = response
                .headers()
                .get(http::header::RETRY_AFTER)
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.trim().parse().ok());
            return Err(SearchError::RateLimited(after));
        }
        if !status.is_success() {
            return Err(SearchError::Unavailable(format!(
                "HTTP {}",
                status.as_u16()
            )));
        }
        let body: Value = tokio::select! {
            () = cancel.cancelled() => return Err(SearchError::Cancelled),
            body = response.json() => body.map_err(|e| {
                SearchError::Unavailable(if e.is_timeout() { "timed out" } else { "not JSON" }.to_owned())
            })?,
        };
        Ok(parse_searxng(&body, usize::from(query.limit)))
    }
}

/// The results of a SearXNG JSON answer; entries that are not http(s) pages are skipped.
#[must_use]
pub fn parse_searxng(body: &Value, limit: usize) -> Vec<SearchResult> {
    let text = |v: &Value, key: &str| v.get(key).and_then(Value::as_str).map(str::to_owned);
    body.get("results")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|r| {
            let url = text(r, "url")?;
            crate::images::is_remote(&url).then(|| SearchResult {
                title: text(r, "title").unwrap_or_default(),
                url,
                snippet: text(r, "content").unwrap_or_default(),
                published: text(r, "publishedDate"),
            })
        })
        .take(limit)
        .collect()
}

/// The OpenAI tool definition of a chat tool.
#[must_use]
pub fn definition(name: &str) -> Option<Tool> {
    let (description, parameters) = match name {
        WEB_SEARCH => (
            "Search the web. Use it for recent events or facts you are unsure of. Cite the URLs \
             of the results you use.",
            json!({
                "type": "object",
                "properties": {"query": {"type": "string", "description": "What to search for"}},
                "required": ["query"]
            }),
        ),
        FETCH_PAGE => (
            "Read one public web page and get its text.",
            json!({
                "type": "object",
                "properties": {"url": {"type": "string", "description": "http or https URL"}},
                "required": ["url"]
            }),
        ),
        super::run_code::RUN_CODE => super::run_code::definition(),
        _ => return None,
    };
    Some(Tool {
        tool_type: "function".to_owned(),
        function: Some(FunctionDefinition {
            name: name.to_owned(),
            description: Some(description.to_owned()),
            parameters: Some(parameters),
            strict: None,
        }),
    })
}

/// The search results as the model reads them.
#[must_use]
pub fn results_text(results: &[SearchResult]) -> String {
    if results.is_empty() {
        return "No results.".to_owned();
    }
    results
        .iter()
        .enumerate()
        .map(|(i, r)| format!("[{}] {}\n{}\n{}", i + 1, r.title, r.url, r.snippet))
        .collect::<Vec<_>>()
        .join("\n\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn searxng_results_keep_web_pages_only() {
        let body = json!({"results": [
            {"title": "A", "url": "https://a.example/x", "content": "alpha", "publishedDate": "2026-01-01"},
            {"title": "B", "url": "javascript:alert(1)", "content": "bad"},
            {"title": "C", "url": "http://c.example/", "content": "gamma"},
            {"title": "D", "url": "https://d.example/", "content": "delta"}
        ]});
        let r = parse_searxng(&body, 2);
        assert_eq!(r.len(), 2);
        assert_eq!(r[0].url, "https://a.example/x");
        assert_eq!(r[0].published.as_deref(), Some("2026-01-01"));
        assert_eq!(r[1].title, "C");
        assert_eq!(parse_searxng(&json!({}), 5), vec![]);
    }

    #[test]
    fn searxng_needs_a_base_url() {
        assert!(SearxngSearch::from_config(&SearxngConfig::default()).is_none());
        let c = SearxngConfig {
            base_url: "http://127.0.0.1:8888/searx".to_owned(),
            ..SearxngConfig::default()
        };
        let s = SearxngSearch::from_config(&c).unwrap();
        assert_eq!(s.base.join("search").unwrap().path(), "/searx/search");
    }

    #[tokio::test]
    async fn fetch_page_refuses_local_addresses() {
        let settings = FetchSettings::default();
        for url in [
            "http://127.0.0.1/",
            "http://[::1]/",
            "http://10.0.0.1/",
            "file:///etc/passwd",
            "http://user:pw@93.184.215.14/",
        ] {
            assert!(fetch_page(&settings, url).await.is_err(), "{url}");
        }
    }

    /// Each range the address checks refuse, written as a URL host. These are refused before
    /// any connection is made, so the test sends no traffic.
    #[tokio::test]
    async fn fetch_page_refuses_each_private_range() {
        let settings = FetchSettings::default();
        for (url, range) in [
            ("http://[64:ff9b::a00:1]/", "NAT64 of 10.0.0.1"),
            ("http://[64:ff9b::7f00:1]/", "NAT64 of 127.0.0.1"),
            ("http://[64:ff9b::a9fe:a9fe]/", "NAT64 of 169.254.169.254"),
            ("http://[2002:7f00:1::]/", "6to4 of 127.0.0.1"),
            ("http://[2002:c0a8:101::1]/", "6to4 of 192.168.1.1"),
            ("http://100.64.0.1/", "CGNAT"),
            ("http://100.100.100.100/", "CGNAT"),
            ("http://100.127.255.254/", "CGNAT"),
            ("http://[::ffff:127.0.0.1]/", "IPv4-mapped loopback"),
            ("http://[::ffff:10.0.0.1]/", "IPv4-mapped private"),
            ("http://[::ffff:169.254.169.254]/", "IPv4-mapped link-local"),
            ("http://[::ffff:100.64.0.1]/", "IPv4-mapped CGNAT"),
            ("http://169.254.169.254/latest/meta-data/", "link-local"),
            ("http://[fd12::1]/", "unique local"),
            ("http://[fe80::1]/", "IPv6 link-local"),
            ("http://localhost:9/", "a name that resolves to loopback"),
        ] {
            let err = fetch_page(&settings, url)
                .await
                .expect_err(&format!("{range}: {url}"));
            assert!(err.contains("private or local"), "{range}: {url}: {err}");
        }
    }

    /// Serves a page at `/ok` and a redirect to `to` at `/hop/{n}`, on loopback.
    async fn page_host(targets: Vec<String>) -> std::net::SocketAddr {
        use axum::extract::Path;
        use axum::routing::get;
        let app = axum::Router::new()
            .route(
                "/ok",
                get(|| async { ([("content-type", "text/plain")], "hello from the page") }),
            )
            .route(
                "/hop/{n}",
                get(move |Path(n): Path<usize>| {
                    let to = targets[n].clone();
                    async move { (http::StatusCode::FOUND, [("location", to)], "") }
                }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        addr
    }

    /// A page on an allowed network that redirects to a private address is refused at the
    /// redirect: every hop goes through the checks again.
    #[tokio::test]
    async fn fetch_page_refuses_a_redirect_to_a_private_address() {
        let targets = vec![
            "http://10.0.0.1/".to_owned(),
            "http://[64:ff9b::a00:1]/".to_owned(),
            "http://[2002:a00:1::]/".to_owned(),
            "http://100.64.0.1/".to_owned(),
            "http://[::ffff:192.168.1.1]/".to_owned(),
            "http://169.254.169.254/".to_owned(),
            "/ok".to_owned(),
        ];
        let addr = page_host(targets.clone()).await;
        let settings = FetchSettings {
            allowed_networks: vec!["127.0.0.0/8".parse().unwrap()],
            ..FetchSettings::default()
        };
        // The host itself is allowed, and a redirect within it is followed.
        let ok = fetch_page(&settings, &format!("http://{addr}/ok")).await;
        assert_eq!(ok.as_deref(), Ok("hello from the page"));
        let last = targets.len() - 1;
        let followed = fetch_page(&settings, &format!("http://{addr}/hop/{last}")).await;
        assert_eq!(followed.as_deref(), Ok("hello from the page"));
        // Without the allowance, the loopback host is refused too.
        let refused = fetch_page(&FetchSettings::default(), &format!("http://{addr}/ok")).await;
        assert!(refused.unwrap_err().contains("private or local"));
        for (n, to) in targets[..last].iter().enumerate() {
            let err = fetch_page(&settings, &format!("http://{addr}/hop/{n}"))
                .await
                .expect_err(to);
            assert!(err.contains("private or local"), "{to}: {err}");
        }
    }

    #[test]
    fn tools_have_definitions() {
        assert!(definition(WEB_SEARCH).is_some());
        assert!(definition(FETCH_PAGE).is_some());
        assert!(definition("run_code").is_some());
        assert!(definition("mcp").is_none());
    }
}
