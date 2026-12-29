//! The `browser` tool against a fake DevTools server on 127.0.0.1 that serves two local
//! pages. Nothing leaves the machine.

#![allow(clippy::too_many_lines)] // the fake browser is one dispatch

use std::sync::{Arc, Mutex};

use futures::{SinkExt as _, StreamExt as _};
use manthan_agent_protocol::PermissionTarget;
use manthan_tools::browser::BrowserTool;
use manthan_tools::testing::context;
use manthan_tools::{Tool, ToolContext, ToolsConfig};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio_tungstenite::tungstenite::Message;

/// A 1x1 PNG.
const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==";

#[derive(Default)]
struct Page {
    url: String,
    typed: String,
    methods: Vec<String>,
}

fn text_of(url: &str) -> &'static str {
    if url.contains("/form") {
        "Sign up\nName:"
    } else {
        "Welcome home"
    }
}

/// Answers CDP like a browser would for our pages; `/json/version` over plain HTTP.
async fn fake_cdp() -> (String, Arc<Mutex<Page>>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let page = Arc::new(Mutex::new(Page {
        url: "about:blank".into(),
        ..Page::default()
    }));
    let state = Arc::clone(&page);
    tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = listener.accept().await else {
                return;
            };
            let mut peek = [0u8; 64];
            let n = sock.peek(&mut peek).await.unwrap_or(0);
            if String::from_utf8_lossy(&peek[..n]).starts_with("GET /json/version") {
                let mut buf = [0u8; 2048];
                let _ = sock.read(&mut buf).await;
                let body =
                    json!({"webSocketDebuggerUrl": format!("ws://{addr}/devtools/browser/fake")})
                        .to_string();
                let _ = sock.write_all(format!("HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n{body}", body.len()).as_bytes()).await;
                continue;
            }
            let state = Arc::clone(&state);
            tokio::spawn(async move {
                let Ok(mut ws) = tokio_tungstenite::accept_async(sock).await else {
                    return;
                };
                while let Some(Ok(Message::Text(text))) = ws.next().await {
                    let msg: Value = serde_json::from_str(&text).unwrap();
                    let id = msg["id"].clone();
                    let method = msg["method"].as_str().unwrap_or("").to_owned();
                    let p = &msg["params"];
                    let in_tab = msg.get("sessionId").and_then(Value::as_str) == Some("S1");
                    let mut event = None;
                    let reply = {
                        let mut page = state.lock().unwrap();
                        page.methods.push(method.clone());
                        match method.as_str() {
                            "Target.createTarget" => json!({"targetId": "T1"}),
                            "Target.attachToTarget" => json!({"sessionId": "S1"}),
                            _ if !in_tab => json!({"__error": "not attached"}),
                            "Page.enable" | "Input.insertText" => {
                                if method == "Input.insertText" {
                                    page.typed.push_str(p["text"].as_str().unwrap_or(""));
                                }
                                json!({})
                            }
                            "Page.navigate" => {
                                let url = p["url"].as_str().unwrap_or("").to_owned();
                                if url.contains("/down") {
                                    json!({"frameId": "F", "errorText": "net::ERR_CONNECTION_REFUSED"})
                                } else {
                                    page.url = url;
                                    event = Some(
                                        json!({"method": "Page.loadEventFired", "params": {}, "sessionId": "S1"}),
                                    );
                                    json!({"frameId": "F"})
                                }
                            }
                            "Page.captureScreenshot" => json!({"data": PNG}),
                            "Runtime.evaluate" => {
                                let e = p["expression"].as_str().unwrap_or("");
                                let value = if e == "document.title" {
                                    json!(if page.url.contains("/form") {
                                        "Form"
                                    } else {
                                        "Home"
                                    })
                                } else if e == "location.href" {
                                    json!(page.url)
                                } else if e.contains("innerText") && e.contains("querySelector") {
                                    if e.contains("#missing") {
                                        Value::Null
                                    } else {
                                        json!("Name:")
                                    }
                                } else if e.contains("innerText") {
                                    json!(text_of(&page.url))
                                } else if e.contains("throw") {
                                    return_exception()
                                } else if e.contains("#missing") {
                                    json!(false)
                                } else {
                                    if e.contains("e.click()") && e.contains("a#next") {
                                        page.url = page.url.replace("/home", "/form");
                                    }
                                    json!(true)
                                };
                                json!({"result": {"type": "x", "value": value}})
                            }
                            _ => json!({"__error": "unknown"}),
                        }
                    };
                    let answer = match reply.get("__error") {
                        Some(e) => json!({"id": id, "error": {"code": -32000, "message": e}}),
                        None => json!({"id": id, "result": reply}),
                    };
                    let _ = ws.send(Message::text(answer.to_string())).await;
                    if let Some(event) = event {
                        let _ = ws.send(Message::text(event.to_string())).await;
                    }
                }
            });
        }
    });
    (format!("http://{addr}"), page)
}

fn return_exception() -> Value {
    Value::Null
}

fn ctx(endpoint: &str, dir: &std::path::Path) -> ToolContext {
    let mut ctx = context(dir.to_path_buf());
    ctx.config = Arc::new(ToolsConfig {
        browser: true,
        browser_cdp_url: endpoint.into(),
        browser_timeout_secs: 5,
        browser_max_text_chars: 7,
        ..ToolsConfig::default()
    });
    ctx
}

#[tokio::test]
async fn navigate_read_click_type_and_screenshot() {
    let (endpoint, page) = fake_cdp().await;
    let dir = tempfile::tempdir().unwrap();
    let ctx = ctx(&endpoint, dir.path());
    let tool = BrowserTool::new();
    let home = format!("{endpoint}/home");
    assert_eq!(
        tool.permission_target(&json!({"action": "navigate", "url": home}), &ctx)
            .unwrap(),
        PermissionTarget::Url { url: home.clone() }
    );
    assert_eq!(
        tool.permission_target(&json!({"action": "read_text"}), &ctx)
            .unwrap(),
        PermissionTarget::Url {
            url: "about:blank".into()
        }
    );

    let out = tool
        .run(json!({"action": "navigate", "url": home}), ctx.clone())
        .await
        .unwrap();
    assert_eq!(out.content, format!("Opened {home} (title: Home)."));
    assert_eq!(
        tool.permission_target(&json!({"action": "click", "selector": "a"}), &ctx)
            .unwrap(),
        PermissionTarget::Url { url: home.clone() },
        "later actions target the open page"
    );

    let out = tool
        .run(json!({"action": "read_text"}), ctx.clone())
        .await
        .unwrap();
    assert_eq!(out.content, "Welcome\n[cut: 7 of 12 characters]");

    let out = tool
        .run(
            json!({"action": "click", "selector": "a#next"}),
            ctx.clone(),
        )
        .await
        .unwrap();
    assert_eq!(
        out.content,
        format!("Clicked a#next; the page is {endpoint}/form.")
    );
    let out = tool
        .run(
            json!({"action": "read_text", "selector": "label"}),
            ctx.clone(),
        )
        .await
        .unwrap();
    assert_eq!(out.content, "Name:");

    let out = tool
        .run(
            json!({"action": "type", "selector": "input", "text": "Ada"}),
            ctx.clone(),
        )
        .await
        .unwrap();
    assert_eq!(out.content, "Typed 3 characters into input.");
    assert_eq!(page.lock().unwrap().typed, "Ada");

    let out = tool
        .run(json!({"action": "screenshot"}), ctx.clone())
        .await
        .unwrap();
    assert_eq!(out.images.len(), 1);
    assert_eq!(out.images[0].media_type, "image/png");
    assert_eq!(out.images[0].data, PNG);
    assert!(
        out.content
            .starts_with(&format!("Screenshot of {endpoint}/form")),
        "{}",
        out.content
    );

    let methods = page.lock().unwrap().methods.clone();
    assert_eq!(
        &methods[..3],
        [
            "Target.createTarget",
            "Target.attachToTarget",
            "Page.enable"
        ],
        "one tab, attached once"
    );
    assert_eq!(
        methods
            .iter()
            .filter(|m| *m == "Target.createTarget")
            .count(),
        1,
        "the connection is reused"
    );
}

#[tokio::test]
async fn errors_are_answers_for_the_model() {
    let (endpoint, _) = fake_cdp().await;
    let dir = tempfile::tempdir().unwrap();
    let ctx = ctx(&endpoint, dir.path());
    let tool = BrowserTool::new();
    for (input, want) in [
        (
            json!({"action": "navigate", "url": "file:///etc/passwd"}),
            "Only http and https",
        ),
        (json!({"action": "navigate"}), "needs `url`"),
        (
            json!({"action": "navigate", "url": format!("{endpoint}/down")}),
            "ERR_CONNECTION_REFUSED",
        ),
        (
            json!({"action": "click", "selector": "#missing"}),
            "No element matches `#missing`",
        ),
        (json!({"action": "click"}), "needs `selector`"),
        (
            json!({"action": "type", "selector": "input"}),
            "needs `text`",
        ),
        (
            json!({"action": "read_text", "selector": "#missing"}),
            "No element matches",
        ),
    ] {
        let out = tool.run(input, ctx.clone()).await.unwrap();
        assert!(
            out.is_error && out.content.contains(want),
            "{want}: {}",
            out.content
        );
    }
    assert!(
        tool.run(json!({"action": "hover"}), ctx.clone())
            .await
            .is_err()
    );

    let nobody = self::ctx("http://127.0.0.1:1", dir.path());
    let out = BrowserTool::new()
        .run(json!({"action": "screenshot"}), nobody)
        .await
        .unwrap();
    assert!(
        out.is_error && out.content.contains("No browser answers"),
        "{}",
        out.content
    );
    let none = self::ctx("", dir.path());
    let out = BrowserTool::new()
        .run(json!({"action": "screenshot"}), none)
        .await
        .unwrap();
    assert!(
        out.is_error && out.content.contains("No browser is configured"),
        "{}",
        out.content
    );
}

#[test]
fn builtin_offers_browser_only_with_an_endpoint() {
    let has = |c: ToolsConfig| {
        manthan_tools::builtin(Arc::new(c))
            .iter()
            .any(|t| t.name() == "browser")
    };
    assert!(!has(ToolsConfig {
        browser: true,
        ..ToolsConfig::default()
    }));
    assert!(has(ToolsConfig {
        browser: true,
        browser_cdp_url: "http://127.0.0.1:9222".into(),
        ..ToolsConfig::default()
    }));
}
