//! `web_fetch`: GET a URL and return it as markdown (HTML) or text, with a size cap.
//!
//! Redirects are followed only within the same host, so a permission granted for one domain
//! never reaches another; a redirect elsewhere is reported to the model. A host name that
//! resolves to a loopback, private or link-local address is refused (unless
//! `tools.web_fetch_allow_private_hosts`), so an approved name cannot hide a request to
//! `127.0.0.1` or `169.254.169.254`; addresses written in the URL are shown in the target and
//! left to the permission engine. URLs with a user name or password are refused, so the
//! target cannot read like another host (`https://docs.example.org@10.0.0.1/`).

use std::fmt::Write as _;
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use manthan_agent_protocol::ApprovalDetail;
use reqwest::dns::{Addrs, Name, Resolve, Resolving};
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
    /// Refuses names that resolve to non-public addresses.
    client: reqwest::Client,
    /// Used when `tools.web_fetch_allow_private_hosts` is on.
    open_client: reqwest::Client,
}

impl WebFetchTool {
    /// A `web_fetch` tool with its own HTTP clients (system proxy settings apply; a proxy
    /// given by a name that resolves to a private address is refused like any other name).
    pub fn new() -> Result<Self, ToolError> {
        let build = |guard: bool| {
            let mut builder = reqwest::Client::builder()
                .redirect(same_host_redirects())
                .user_agent(concat!("manthan-agent/", env!("CARGO_PKG_VERSION")));
            if guard {
                builder = builder.dns_resolver(Arc::new(PublicOnly));
            }
            builder
                .build()
                .map_err(|e| ToolError::Internal(format!("cannot build the HTTP client: {e}")))
        };
        Ok(Self {
            client: build(true)?,
            open_client: build(false)?,
        })
    }

    /// A `web_fetch` tool using `client` for every call. The client should not follow
    /// redirects across hosts and should refuse names resolving to private addresses.
    pub fn with_client(client: reqwest::Client) -> Self {
        Self {
            open_client: client.clone(),
            client,
        }
    }
}

/// `true` for an address a public host name should never point at: loopback, private,
/// link-local (cloud metadata), carrier-grade NAT, unique-local, unspecified, multicast,
/// broadcast and documentation ranges, also inside IPv4-mapped IPv6 addresses.
pub fn is_non_public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let [a, b, ..] = v4.octets();
            v4.is_loopback()
                || v4.is_private()
                || v4.is_link_local()
                || v4.is_unspecified()
                || v4.is_broadcast()
                || v4.is_multicast()
                || v4.is_documentation()
                || a == 0
                || (a == 100 && (64..128).contains(&b))
                || (a == 198 && (b == 18 || b == 19))
                || a >= 240
        }
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return is_non_public(IpAddr::V4(v4));
            }
            let first = v6.segments()[0];
            v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                || (first & 0xfe00) == 0xfc00
                || (first & 0xffc0) == 0xfe80
                || first == 0x2001 && v6.segments()[1] == 0x0db8
        }
    }
}

/// The addresses `name` resolved to, or an error when one of them is not public (unless the
/// name is `localhost`, which says what it is).
pub fn check_resolved(name: &str, addrs: Vec<SocketAddr>) -> Result<Vec<SocketAddr>, String> {
    let name_lc = name.trim_end_matches('.').to_ascii_lowercase();
    if name_lc == "localhost" || name_lc.ends_with(".localhost") {
        return Ok(addrs);
    }
    if let Some(bad) = addrs.iter().find(|a| is_non_public(a.ip())) {
        return Err(format!(
            "{name} resolves to {}, a loopback, private or link-local address; web_fetch \
             refuses such names (tools.web_fetch_allow_private_hosts). Use the address itself \
             in the URL if you mean it.",
            bad.ip()
        ));
    }
    if addrs.is_empty() {
        return Err(format!("{name} has no addresses"));
    }
    Ok(addrs)
}

/// A resolver that refuses names pointing at non-public addresses ([`check_resolved`]).
struct PublicOnly;

impl Resolve for PublicOnly {
    fn resolve(&self, name: Name) -> Resolving {
        let name = name.as_str().to_owned();
        Box::pin(async move {
            let addrs: Vec<SocketAddr> =
                tokio::net::lookup_host((name.as_str(), 0)).await?.collect();
            let addrs = check_resolved(&name, addrs)?;
            Ok(Box::new(addrs.into_iter()) as Addrs)
        })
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
    if !url.username().is_empty() || url.password().is_some() {
        return Err(ToolError::InvalidInput(format!(
            "web_fetch: URLs with a user name or password are not supported ({raw:?}); the \
             host is {}.",
            url.host_str().unwrap_or_default()
        )));
    }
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
#[allow(clippy::too_many_lines)] // the fetch, its redirects and the body kinds in one place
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
            let client = if ctx.config.web_fetch_allow_private_hosts {
                &self.open_client
            } else {
                &self.client
            };
            let mut resp = match client.get(url.clone()).timeout(timeout).send().await {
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
                    images: Vec::new(),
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
                    if let Some(media) = ctx.media.clone() {
                        let name = final_url
                            .path_segments()
                            .and_then(|mut s| s.next_back())
                            .unwrap_or_default()
                            .to_owned();
                        let header = format!(
                            "URL: {final_url}\nStatus: {}\nContent-Type: {content_type}",
                            status.as_u16()
                        );
                        match media
                            .convert_body(body, &content_type, &name, ctx.cancel.clone())
                            .await
                        {
                            Some(Ok(converted)) => {
                                return crate::media::output(&header, converted, &ctx);
                            }
                            Some(Err(crate::media::MediaFailure::Cancelled)) => {
                                return Err(ToolError::Cancelled);
                            }
                            Some(Err(crate::media::MediaFailure::Message(m))) => {
                                return Ok(model_error(format!("Cannot read {final_url}: {m}")));
                            }
                            None => {
                                return Ok(model_error(format!(
                                    "{final_url} returned binary content ({content_type}); \
                                     web_fetch returns text, pictures and documents only."
                                )));
                            }
                        }
                    }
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
