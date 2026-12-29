//! `browser`: controls a running Chrome over the Chrome DevTools Protocol (navigate,
//! screenshot, click, type, read text).
//!
//! The tool connects to `[tools] browser_cdp_url` (the `http://` DevTools address, whose
//! `/json/version` names the WebSocket, or the `ws://` URL itself), opens one tab of its own and
//! drives it with flat sessions. `navigate` has the page URL as its permission target, so each
//! new domain asks (`Browser(domain:...)` rules); the other actions target the page already open.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use base64::Engine as _;
use futures::{SinkExt as _, StreamExt as _};
use manthan_agent_protocol::ImagePart;
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::{broadcast, oneshot};
use tokio_tungstenite::tungstenite::Message;

use crate::output::{model_error, ok};
use crate::{PermissionTarget, Tool, ToolContext, ToolError, ToolKind, ToolOutput, input};

const DESCRIPTION: &str = "Control a web browser tab. action `navigate` opens `url`; \
`read_text` returns the page's visible text (or one element's, with `selector`); `click` clicks \
the element matching the CSS `selector`; `type` types `text` into it; `screenshot` returns a PNG \
of the page. Use it to check web apps you are building; use `web_fetch` to just read a page.";

type Pending = Arc<Mutex<HashMap<u64, oneshot::Sender<Result<Value, String>>>>>;
type Sink = futures::stream::SplitSink<
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>,
    Message,
>;

/// One DevTools connection with the tab the tool opened.
pub struct CdpSession {
    sink: tokio::sync::Mutex<Sink>,
    pending: Pending,
    events: broadcast::Sender<Value>,
    next_id: AtomicU64,
    session_id: Mutex<Option<String>>,
    closed: Arc<Mutex<bool>>,
    timeout: Duration,
}

/// The WebSocket URL for a configured endpoint.
async fn websocket_url(endpoint: &str, timeout: Duration) -> Result<String, String> {
    let endpoint = endpoint.trim();
    if endpoint.starts_with("ws://") || endpoint.starts_with("wss://") {
        return Ok(endpoint.to_owned());
    }
    let base =
        url::Url::parse(endpoint).map_err(|e| format!("`browser_cdp_url` is not a URL: {e}"))?;
    let version = base.join("/json/version").map_err(|e| e.to_string())?;
    let client = reqwest::Client::builder()
        .timeout(timeout)
        .no_proxy()
        .build()
        .map_err(|e| e.to_string())?;
    let body: Value = client
        .get(version)
        .send()
        .await
        .map_err(|_| {
            format!("No browser answers at {endpoint}; start Chrome with --remote-debugging-port.")
        })?
        .json()
        .await
        .map_err(|_| "The DevTools endpoint did not answer JSON.".to_owned())?;
    body.get("webSocketDebuggerUrl")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| "The DevTools endpoint names no webSocketDebuggerUrl.".to_owned())
}

impl CdpSession {
    /// Connects, opens a blank tab and attaches to it.
    ///
    /// # Errors
    /// A message for the model.
    pub async fn connect(endpoint: &str, timeout: Duration) -> Result<Arc<Self>, String> {
        let ws = websocket_url(endpoint, timeout).await?;
        let (stream, _) =
            tokio::time::timeout(timeout, tokio_tungstenite::connect_async(ws.as_str()))
                .await
                .map_err(|_| {
                    "The browser did not accept the DevTools connection in time.".to_owned()
                })?
                .map_err(|e| format!("Cannot connect to the browser: {e}"))?;
        let (sink, mut source) = stream.split();
        let (events, _) = broadcast::channel(256);
        let session = Arc::new(Self {
            sink: tokio::sync::Mutex::new(sink),
            pending: Arc::default(),
            events: events.clone(),
            next_id: AtomicU64::new(1),
            session_id: Mutex::default(),
            closed: Arc::default(),
            timeout,
        });
        let pending = Arc::clone(&session.pending);
        let closed = Arc::clone(&session.closed);
        tokio::spawn(async move {
            while let Some(Ok(message)) = source.next().await {
                let Message::Text(text) = message else {
                    continue;
                };
                let Ok(value) = serde_json::from_str::<Value>(&text) else {
                    continue;
                };
                if let Some(id) = value.get("id").and_then(Value::as_u64) {
                    let sender = pending
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .remove(&id);
                    if let Some(sender) = sender {
                        let answer = match value.get("error") {
                            Some(e) => Err(e
                                .get("message")
                                .and_then(Value::as_str)
                                .unwrap_or("error")
                                .to_owned()),
                            None => Ok(value.get("result").cloned().unwrap_or(Value::Null)),
                        };
                        let _ = sender.send(answer);
                    }
                } else {
                    let _ = events.send(value);
                }
            }
            *closed.lock().unwrap_or_else(PoisonError::into_inner) = true;
            pending
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clear();
        });
        let target = session
            .call("Target.createTarget", json!({"url": "about:blank"}), false)
            .await?;
        let target_id = target
            .get("targetId")
            .and_then(Value::as_str)
            .ok_or("The browser opened no tab.")?;
        let attached = session
            .call(
                "Target.attachToTarget",
                json!({"targetId": target_id, "flatten": true}),
                false,
            )
            .await?;
        let id = attached
            .get("sessionId")
            .and_then(Value::as_str)
            .ok_or("The browser did not attach to the tab.")?;
        *session
            .session_id
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(id.to_owned());
        session.call("Page.enable", json!({}), true).await?;
        Ok(session)
    }

    /// `true` once the connection has closed.
    pub fn is_closed(&self) -> bool {
        *self.closed.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Sends a command (to the tab when `in_tab`) and waits for its answer.
    ///
    /// # Errors
    /// A message for the model.
    pub async fn call(&self, method: &str, params: Value, in_tab: bool) -> Result<Value, String> {
        if self.is_closed() {
            return Err("The browser connection closed.".to_owned());
        }
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let mut message = json!({"id": id, "method": method, "params": params});
        if in_tab
            && let Some(session) = self
                .session_id
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone()
        {
            message["sessionId"] = Value::String(session);
        }
        let (tx, rx) = oneshot::channel();
        self.pending
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(id, tx);
        let sent = self
            .sink
            .lock()
            .await
            .send(Message::text(message.to_string()))
            .await;
        if sent.is_err() {
            self.pending
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .remove(&id);
            return Err("The browser connection closed.".to_owned());
        }
        match tokio::time::timeout(self.timeout, rx).await {
            Ok(Ok(Ok(v))) => Ok(v),
            Ok(Ok(Err(e))) => Err(format!("The browser refused {method}: {e}")),
            Ok(Err(_)) => Err("The browser connection closed.".to_owned()),
            Err(_) => {
                self.pending
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .remove(&id);
                Err(format!(
                    "The browser did not answer {method} within {:?}.",
                    self.timeout
                ))
            }
        }
    }

    /// Evaluates `expression` in the page and returns its value.
    async fn eval(&self, expression: &str) -> Result<Value, String> {
        let r = self
            .call(
                "Runtime.evaluate",
                json!({"expression": expression, "returnByValue": true, "awaitPromise": true}),
                true,
            )
            .await?;
        if let Some(e) = r.get("exceptionDetails") {
            let text = e
                .pointer("/exception/description")
                .or_else(|| e.get("text"))
                .and_then(Value::as_str)
                .unwrap_or("error");
            return Err(format!("The page script failed: {text}"));
        }
        Ok(r.pointer("/result/value").cloned().unwrap_or(Value::Null))
    }
}

/// What to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum BrowserAction {
    /// Open `url`.
    Navigate,
    /// A PNG of the page.
    Screenshot,
    /// Click `selector`.
    Click,
    /// Type `text` into `selector`.
    Type,
    /// The visible text of the page or of `selector`.
    ReadText,
}

/// Input of `browser`.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BrowserInput {
    /// `navigate`, `screenshot`, `click`, `type` or `read_text`.
    pub action: BrowserAction,
    /// For `navigate`: an http(s) URL.
    #[serde(default)]
    pub url: Option<String>,
    /// For `click`, `type` and `read_text`: a CSS selector.
    #[serde(default)]
    pub selector: Option<String>,
    /// For `type`: the text.
    #[serde(default)]
    pub text: Option<String>,
}

/// The `browser` tool.
pub struct BrowserTool {
    session: tokio::sync::Mutex<Option<Arc<CdpSession>>>,
    page: Mutex<Option<String>>,
}

impl Default for BrowserTool {
    fn default() -> Self {
        Self::new()
    }
}

impl BrowserTool {
    /// A tool with no connection yet (it connects on first use).
    pub fn new() -> Self {
        Self {
            session: tokio::sync::Mutex::new(None),
            page: Mutex::default(),
        }
    }

    async fn session(&self, ctx: &ToolContext) -> Result<Arc<CdpSession>, String> {
        let mut slot = self.session.lock().await;
        if let Some(s) = slot.as_ref().filter(|s| !s.is_closed()) {
            return Ok(Arc::clone(s));
        }
        if ctx.config.browser_cdp_url.trim().is_empty() {
            return Err("No browser is configured ([tools] browser_cdp_url).".to_owned());
        }
        let timeout = Duration::from_secs(ctx.config.browser_timeout_secs.max(1));
        let s = CdpSession::connect(&ctx.config.browser_cdp_url, timeout).await?;
        *slot = Some(Arc::clone(&s));
        *self.page.lock().unwrap_or_else(PoisonError::into_inner) = None;
        Ok(s)
    }

    fn current_page(&self) -> Option<String> {
        self.page
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    #[allow(clippy::too_many_lines)] // one arm per action
    async fn act(&self, input: &BrowserInput, ctx: &ToolContext) -> Result<ToolOutput, String> {
        let session = self.session(ctx).await?;
        let selector = || -> Result<String, String> {
            input
                .selector
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .ok_or_else(|| "This action needs `selector`.".to_owned())
        };
        match input.action {
            BrowserAction::Navigate => {
                let url = checked_url(input.url.as_deref())?;
                let mut loaded = session.events.subscribe();
                let r = session
                    .call("Page.navigate", json!({"url": url}), true)
                    .await?;
                if let Some(e) = r.get("errorText").and_then(Value::as_str) {
                    return Err(format!("The page did not load: {e}"));
                }
                let wait = Duration::from_secs(ctx.config.browser_timeout_secs.max(1));
                let _ = tokio::time::timeout(wait, async {
                    while let Ok(event) = loaded.recv().await {
                        if event.get("method").and_then(Value::as_str)
                            == Some("Page.loadEventFired")
                        {
                            break;
                        }
                    }
                })
                .await;
                let title = session.eval("document.title").await.unwrap_or(Value::Null);
                let at = session
                    .eval("location.href")
                    .await
                    .ok()
                    .and_then(|v| v.as_str().map(str::to_owned))
                    .unwrap_or(url);
                *self.page.lock().unwrap_or_else(PoisonError::into_inner) = Some(at.clone());
                Ok(ok(format!(
                    "Opened {at} (title: {}).",
                    title.as_str().unwrap_or("")
                )))
            }
            BrowserAction::Screenshot => {
                let r = session
                    .call("Page.captureScreenshot", json!({"format": "png"}), true)
                    .await?;
                let data = r
                    .get("data")
                    .and_then(Value::as_str)
                    .ok_or("The browser sent no screenshot.")?;
                let bytes = base64::engine::general_purpose::STANDARD
                    .decode(data)
                    .map_err(|_| "The screenshot is not base64.".to_owned())?;
                if !bytes.starts_with(b"\x89PNG") {
                    return Err("The screenshot is not a PNG.".to_owned());
                }
                let page = self
                    .current_page()
                    .unwrap_or_else(|| "about:blank".to_owned());
                let mut out = ok(format!(
                    "Screenshot of {page} ({} KB).",
                    bytes.len().div_ceil(1024)
                ));
                out.images.push(ImagePart {
                    media_type: "image/png".to_owned(),
                    data: data.to_owned(),
                    label: format!("screenshot of {page}"),
                });
                Ok(out)
            }
            BrowserAction::Click => {
                let sel = selector()?;
                let script = format!(
                    "(() => {{ const e = document.querySelector({}); if (!e) return false; e.scrollIntoView({{block: 'center'}}); e.click(); return true; }})()",
                    json!(sel)
                );
                if session.eval(&script).await? == Value::Bool(true) {
                    let at = session
                        .eval("location.href")
                        .await
                        .ok()
                        .and_then(|v| v.as_str().map(str::to_owned));
                    if let Some(at) = &at {
                        *self.page.lock().unwrap_or_else(PoisonError::into_inner) =
                            Some(at.clone());
                    }
                    Ok(ok(format!(
                        "Clicked {sel}; the page is {}.",
                        at.unwrap_or_default()
                    )))
                } else {
                    Err(format!("No element matches `{sel}`."))
                }
            }
            BrowserAction::Type => {
                let sel = selector()?;
                let text = input.text.clone().ok_or("`type` needs `text`.")?;
                let script = format!(
                    "(() => {{ const e = document.querySelector({}); if (!e) return false; e.focus(); return true; }})()",
                    json!(sel)
                );
                if session.eval(&script).await? != Value::Bool(true) {
                    return Err(format!("No element matches `{sel}`."));
                }
                session
                    .call("Input.insertText", json!({"text": text}), true)
                    .await?;
                Ok(ok(format!(
                    "Typed {} characters into {sel}.",
                    text.chars().count()
                )))
            }
            BrowserAction::ReadText => {
                let script = match input
                    .selector
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    Some(sel) => format!(
                        "(() => {{ const e = document.querySelector({}); return e ? e.innerText : null; }})()",
                        json!(sel)
                    ),
                    None => "document.body ? document.body.innerText : ''".to_owned(),
                };
                let value = session.eval(&script).await?;
                let Some(text) = value.as_str() else {
                    return Err(format!(
                        "No element matches `{}`.",
                        input.selector.as_deref().unwrap_or("")
                    ));
                };
                let max = usize::try_from(ctx.config.browser_max_text_chars).unwrap_or(usize::MAX);
                let count = text.chars().count();
                let mut shown: String = text.chars().take(max).collect();
                if count > max {
                    let _ = write!(shown, "\n[cut: {max} of {count} characters]");
                }
                Ok(ok(shown))
            }
        }
    }
}

/// An http(s) URL to navigate to; other schemes are refused.
fn checked_url(url: Option<&str>) -> Result<String, String> {
    let raw = url
        .map(str::trim)
        .filter(|u| !u.is_empty())
        .ok_or("`navigate` needs `url`.")?;
    let parsed = url::Url::parse(raw).map_err(|e| format!("`{raw}` is not a URL: {e}"))?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err(format!(
            "Only http and https pages can be opened, not `{}:`.",
            parsed.scheme()
        ));
    }
    Ok(parsed.to_string())
}

#[async_trait]
impl Tool for BrowserTool {
    fn name(&self) -> &'static str {
        "browser"
    }

    fn description(&self) -> &'static str {
        DESCRIPTION
    }

    fn input_schema(&self) -> Value {
        input::schema::<BrowserInput>()
    }

    fn kind(&self) -> ToolKind {
        ToolKind::Network
    }

    fn permission_target(
        &self,
        input: &Value,
        _ctx: &ToolContext,
    ) -> Result<PermissionTarget, ToolError> {
        let input: BrowserInput = input::parse("browser", input)?;
        let url = match input.action {
            BrowserAction::Navigate => input.url.unwrap_or_default().trim().to_owned(),
            _ => self
                .current_page()
                .unwrap_or_else(|| "about:blank".to_owned()),
        };
        Ok(PermissionTarget::Url { url })
    }

    async fn run(&self, input: Value, ctx: ToolContext) -> Result<ToolOutput, ToolError> {
        let input: BrowserInput = input::parse("browser", &input)?;
        tokio::select! {
            () = ctx.cancel.cancelled() => Err(ToolError::Cancelled),
            r = self.act(&input, &ctx) => Ok(r.unwrap_or_else(model_error)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_web_urls_open() {
        assert_eq!(
            checked_url(Some(" http://a.test ")).unwrap(),
            "http://a.test/"
        );
        assert!(
            checked_url(Some("file:///etc/passwd"))
                .unwrap_err()
                .contains("not `file:`")
        );
        assert!(checked_url(Some("javascript:alert(1)")).is_err());
        assert!(checked_url(None).is_err());
        assert!(checked_url(Some("::")).is_err());
    }
}
