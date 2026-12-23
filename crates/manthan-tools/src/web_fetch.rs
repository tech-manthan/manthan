//! `web_fetch`: GET a URL and return it as markdown (HTML) or text, with a size cap.
//!
//! Redirects are followed only within the same host, so a permission granted for one domain
//! never reaches another; a redirect elsewhere is reported to the model.

use std::fmt::Write as _;
use std::time::Duration;

use async_trait::async_trait;
use manthan_agent_protocol::ApprovalDetail;
use reqwest::redirect::Policy;
use schemars::JsonSchema;
use serde::Deserialize;
use url::Url;

use crate::output::{finish, model_error};
use crate::{PermissionTarget, Tool, ToolContext, ToolError, ToolKind, ToolOutput, input};

const DESCRIPTION: &str = "Fetch a web page or file over HTTP(S) and return its content: HTML \
is converted to markdown, text and JSON are returned as they are, binary content is refused. \
Large pages are cut. Redirects to another host are not followed; the result names the new URL \
so you can fetch it.";

/// Most same-host redirects followed.
const MAX_REDIRECTS: usize = 10;

/// Input of `web_fetch`.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct WebFetchInput {
    /// Absolute `http://` or `https://` URL.
    pub url: String,
}

/// The `web_fetch` tool.
#[derive(Debug, Clone)]
pub struct WebFetchTool {
    client: reqwest::Client,
}

impl WebFetchTool {
    /// A `web_fetch` tool with its own HTTP client (system proxy settings apply).
    pub fn new() -> Result<Self, ToolError> {
        let client = reqwest::Client::builder()
            .redirect(same_host_redirects())
            .user_agent(concat!("manthan-agent/", env!("CARGO_PKG_VERSION")))
            .build()
            .map_err(|e| ToolError::Internal(format!("cannot build the HTTP client: {e}")))?;
        Ok(Self { client })
    }

    /// A `web_fetch` tool using `client`. The client should not follow redirects across hosts.
    pub fn with_client(client: reqwest::Client) -> Self {
        Self { client }
    }
}

/// Redirect policy: follow within the first URL's host, stop otherwise.
pub fn same_host_redirects() -> Policy {
    Policy::custom(|attempt| {
        let first = attempt.previous().first().cloned();
        if attempt.previous().len() > MAX_REDIRECTS {
            return attempt.error("too many redirects");
        }
        let same = first.is_some_and(|f| {
            f.host_str() == attempt.url().host_str()
                && f.port_or_known_default() == attempt.url().port_or_known_default()
        });
        if same {
            attempt.follow()
        } else {
            attempt.stop()
        }
    })
}

fn parse_url(raw: &str) -> Result<Url, ToolError> {
    let url = Url::parse(raw.trim())
        .map_err(|e| ToolError::InvalidInput(format!("web_fetch: invalid URL {raw:?}: {e}")))?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err(ToolError::InvalidInput(format!(
            "web_fetch: only http and https URLs are supported, not {}:",
            url.scheme()
        )));
    }
    Ok(url)
}

/// HTML to markdown, without scripts, styles and other non-content tags.
pub fn html_to_markdown(html: &str) -> String {
    let converter = htmd::HtmlToMarkdown::builder()
        .skip_tags(vec![
            "script", "style", "noscript", "svg", "head", "iframe", "template",
        ])
        .build();
    converter
        .convert(html)
        .unwrap_or_else(|_| html.to_owned())
        .trim()
        .to_owned()
}

/// Kind of body, from the `Content-Type` header (or a sniff when absent).
enum Body {
    Html,
    Text,
    Binary,
}

fn body_kind(content_type: &str, bytes: &[u8]) -> Body {
    let ct = content_type.to_ascii_lowercase();
    if ct.contains("html") {
        Body::Html
    } else if ct.starts_with("text/")
        || ct.contains("json")
        || ct.contains("xml")
        || ct.contains("javascript")
        || ct.contains("yaml")
        || ct.contains("toml")
    {
        Body::Text
    } else if ct.is_empty() && !bytes[..bytes.len().min(8192)].contains(&0) {
        let head = String::from_utf8_lossy(&bytes[..bytes.len().min(1024)]).to_ascii_lowercase();
        if head.contains("<html") || head.contains("<!doctype html") {
            Body::Html
        } else {
            Body::Text
        }
    } else {
        Body::Binary
    }
}

#[async_trait]
impl Tool for WebFetchTool {
    fn name(&self) -> &'static str {
        "web_fetch"
    }

    fn description(&self) -> &'static str {
        DESCRIPTION
    }

    fn input_schema(&self) -> serde_json::Value {
        input::schema::<WebFetchInput>()
    }

    fn kind(&self) -> ToolKind {
        ToolKind::Network
    }

    fn permission_target(
        &self,
        input: &serde_json::Value,
        _ctx: &ToolContext,
    ) -> Result<PermissionTarget, ToolError> {
        let input: WebFetchInput = input::parse("web_fetch", input)?;
        let url = parse_url(&input.url)?;
        Ok(PermissionTarget::Url {
            url: url.to_string(),
        })
    }

    async fn preview(
        &self,
        input: &serde_json::Value,
        _ctx: &ToolContext,
    ) -> Result<Option<ApprovalDetail>, ToolError> {
        let input: WebFetchInput = input::parse("web_fetch", input)?;
        Ok(Some(ApprovalDetail::Fetch {
            url: parse_url(&input.url)?.to_string(),
        }))
    }

    async fn run(
        &self,
        input: serde_json::Value,
        ctx: ToolContext,
    ) -> Result<ToolOutput, ToolError> {
        let input: WebFetchInput = input::parse("web_fetch", &input)?;
        let url = parse_url(&input.url)?;
        let timeout = Duration::from_secs(ctx.config.web_fetch_timeout_secs);
        let max = usize::try_from(ctx.config.web_fetch_max_bytes).unwrap_or(usize::MAX);
        let fetch = async {
            let mut resp = match self.client.get(url.clone()).timeout(timeout).send().await {
                Ok(r) => r,
                Err(e) if e.is_timeout() => return Err(ToolError::Timeout(timeout)),
                Err(e) => {
                    return Ok(model_error(format!(
                        "Fetching {url} failed: {}",
                        error_chain(&e)
                    )));
                }
            };
            let status = resp.status();
            let final_url = resp.url().clone();
            if status.is_redirection() {
                let location = resp
                    .headers()
                    .get(reqwest::header::LOCATION)
                    .and_then(|v| v.to_str().ok())
                    .and_then(|l| final_url.join(l).ok());
                return Ok(ToolOutput {
                    content: match location {
                        Some(to) => format!(
                            "{url} redirects to {to}, on another host. Call web_fetch with that \
                             URL to follow it."
                        ),
                        None => format!("{url} answered {status} without a usable Location."),
                    },
                    is_error: false,
                    truncation: None,
                });
            }
            let content_type = resp
                .headers()
                .get(reqwest::header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                .unwrap_or_default()
                .to_owned();
            let mut body = Vec::new();
            let mut cut = false;
            loop {
                match resp.chunk().await {
                    Ok(Some(chunk)) => {
                        let room = max.saturating_sub(body.len());
                        if chunk.len() > room {
                            body.extend_from_slice(&chunk[..room]);
                            cut = true;
                            break;
                        }
                        body.extend_from_slice(&chunk);
                    }
                    Ok(None) => break,
                    Err(e) if e.is_timeout() => return Err(ToolError::Timeout(timeout)),
                    Err(e) => {
                        return Ok(model_error(format!(
                            "Reading {url} failed: {}",
                            error_chain(&e)
                        )));
                    }
                }
            }
            let text = match body_kind(&content_type, &body) {
                Body::Binary => {
                    return Ok(model_error(format!(
                        "{final_url} returned binary content ({content_type}, {} bytes); \
                         web_fetch returns text only.",
                        body.len()
                    )));
                }
                Body::Html => html_to_markdown(&String::from_utf8_lossy(&body)),
                Body::Text => String::from_utf8_lossy(&body).into_owned(),
            };
            let mut out = format!("URL: {final_url}\nStatus: {}\n", status.as_u16());
            if !content_type.is_empty() {
                let _ = writeln!(out, "Content-Type: {content_type}");
            }
            if cut {
                let _ = writeln!(out, "[Body cut at {max} bytes.]");
            }
            out.push('\n');
            out.push_str(text.trim_end());
            out.push('\n');
            finish(out, !status.is_success(), &ctx)
        };
        tokio::select! {
            () = ctx.cancel.cancelled() => Err(ToolError::Cancelled),
            result = fetch => result,
        }
    }
}

/// The error and its sources, for the model.
fn error_chain(e: &dyn std::error::Error) -> String {
    let mut msg = e.to_string();
    let mut source = e.source();
    while let Some(s) = source {
        let _ = write!(msg, ": {s}");
        source = s.source();
    }
    msg
}
