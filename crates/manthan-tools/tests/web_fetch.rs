//! Tests for `web_fetch` against a local mock HTTP server (no outside network).

mod common;

use std::sync::Arc;
use std::time::Duration;

use common::{Project, golden, record, run};
use manthan_agent_protocol::ApprovalDetail;
use manthan_tools::web_fetch::{WebFetchTool, same_host_redirects};
use manthan_tools::{PermissionTarget, Tool, ToolError, ToolKind, ToolsConfig};
use serde_json::json;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpListener;

const PAGE: &str = "<!doctype html><html><head><title>T</title><style>p{color:red}</style>\
<script>alert('x')</script></head><body><h1>Title</h1><p>Some <b>bold</b> text and a \
<a href=\"/plain.txt\">link</a>.</p><ul><li>one</li><li>two</li></ul></body></html>";

/// Serves a fixed set of routes on 127.0.0.1 and returns the port.
async fn mock_server() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = listener.accept().await else {
                break;
            };
            tokio::spawn(async move {
                let mut buf = vec![0u8; 4096];
                let n = sock.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]).to_string();
                let path = req.split_whitespace().nth(1).unwrap_or("/").to_owned();
                let (status, headers, body): (&str, String, Vec<u8>) = match path.as_str() {
                    "/page.html" => (
                        "200 OK",
                        "Content-Type: text/html; charset=utf-8\r\n".into(),
                        PAGE.into(),
                    ),
                    "/plain.txt" => (
                        "200 OK",
                        "Content-Type: text/plain\r\n".into(),
                        b"just text\n".to_vec(),
                    ),
                    "/data.json" => (
                        "200 OK",
                        "Content-Type: application/json\r\n".into(),
                        br#"{"a":1}"#.to_vec(),
                    ),
                    "/big.txt" => (
                        "200 OK",
                        "Content-Type: text/plain\r\n".into(),
                        "0123456789".repeat(100).into_bytes(),
                    ),
                    "/image.png" => (
                        "200 OK",
                        "Content-Type: image/png\r\n".into(),
                        vec![0x89, b'P', b'N', b'G', 0, 0],
                    ),
                    "/untyped" => (
                        "200 OK",
                        String::new(),
                        b"<html><body><p>sniffed</p></body></html>".to_vec(),
                    ),
                    "/missing" => (
                        "404 Not Found",
                        "Content-Type: text/html\r\n".into(),
                        b"<h1>Not here</h1>".to_vec(),
                    ),
                    "/same-host" => ("302 Found", "Location: /plain.txt\r\n".into(), Vec::new()),
                    "/other-host" => (
                        "302 Found",
                        format!("Location: http://localhost:{port}/plain.txt\r\n"),
                        Vec::new(),
                    ),
                    "/slow" => {
                        tokio::time::sleep(Duration::from_secs(5)).await;
                        ("200 OK", String::new(), b"late".to_vec())
                    }
                    _ => ("404 Not Found", String::new(), Vec::new()),
                };
                let head = format!(
                    "HTTP/1.1 {status}\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = sock.write_all(head.as_bytes()).await;
                let _ = sock.write_all(&body).await;
                let _ = sock.shutdown().await;
            });
        }
    });
    port
}

fn tool() -> WebFetchTool {
    let client = reqwest::Client::builder()
        .no_proxy()
        .redirect(same_host_redirects())
        .build()
        .unwrap();
    WebFetchTool::with_client(client)
}

fn project() -> Project {
    let mut p = Project::new();
    p.ctx.config = Arc::new(ToolsConfig {
        web_fetch_max_bytes: 100,
        web_fetch_timeout_secs: 1,
        ..ToolsConfig::default()
    });
    p
}

#[tokio::test]
async fn fetch_golden_cases() {
    let port = mock_server().await;
    let p = project();
    let t = tool();
    let mut log = String::new();
    for path in [
        "/page.html",
        "/plain.txt",
        "/data.json",
        "/big.txt",
        "/image.png",
        "/untyped",
        "/missing",
        "/same-host",
        "/other-host",
    ] {
        let mut p = project();
        if path == "/page.html" {
            p.ctx.config = Arc::new(ToolsConfig {
                web_fetch_max_bytes: 10_000,
                ..ToolsConfig::default()
            });
        }
        let input = json!({"url": format!("http://127.0.0.1:{port}{path}")});
        let out = run(&t, &p, input.clone()).await;
        log.push_str(&record(&p, &input, &out));
        log.push_str("\n\n");
    }
    let _ = p;
    golden("web_fetch_cases", &log.replace(&port.to_string(), "<port>"));
}

#[tokio::test]
async fn slow_server_times_out() {
    let port = mock_server().await;
    let p = project();
    let result = tool()
        .run(
            json!({"url": format!("http://127.0.0.1:{port}/slow")}),
            p.ctx.clone(),
        )
        .await;
    assert!(matches!(result, Err(ToolError::Timeout(_))), "{result:?}");
}

#[tokio::test]
async fn cancellation_stops_a_fetch() {
    let port = mock_server().await;
    let p = project();
    let mut ctx = p.ctx.clone();
    ctx.config = Arc::new(ToolsConfig::default());
    let cancel = ctx.cancel.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(200)).await;
        cancel.cancel();
    });
    let result = tool()
        .run(json!({"url": format!("http://127.0.0.1:{port}/slow")}), ctx)
        .await;
    assert!(matches!(result, Err(ToolError::Cancelled)), "{result:?}");
}

#[tokio::test]
async fn target_and_preview_are_the_url() {
    let p = project();
    let t = tool();
    assert_eq!(t.kind(), ToolKind::Network);
    let input = json!({"url": "https://docs.example.org/a?b=c"});
    assert_eq!(
        t.permission_target(&input, &p.ctx).unwrap(),
        PermissionTarget::Url {
            url: "https://docs.example.org/a?b=c".into()
        }
    );
    assert_eq!(
        t.preview(&input, &p.ctx).await.unwrap(),
        Some(ApprovalDetail::Fetch {
            url: "https://docs.example.org/a?b=c".into()
        })
    );
    for bad in ["not a url", "file:///etc/passwd", "ftp://example.org/x"] {
        assert!(
            matches!(
                t.permission_target(&json!({"url": bad}), &p.ctx),
                Err(ToolError::InvalidInput(_))
            ),
            "{bad}"
        );
    }
}

#[test]
fn builds_its_own_client() {
    assert!(WebFetchTool::new().is_ok());
}

#[test]
fn urls_with_credentials_are_refused() {
    let p = project();
    for bad in [
        "https://docs.example.org@10.0.0.1/",
        "http://user:pw@example.org/",
    ] {
        assert!(
            matches!(
                tool().permission_target(&json!({"url": bad}), &p.ctx),
                Err(ToolError::InvalidInput(_))
            ),
            "{bad}"
        );
    }
}

#[test]
fn names_resolving_to_private_addresses_are_refused() {
    use manthan_tools::web_fetch::{check_resolved, is_non_public};
    let addr = |s: &str| std::net::SocketAddr::new(s.parse().unwrap(), 0);
    for ip in [
        "127.0.0.1",
        "10.1.2.3",
        "172.16.0.1",
        "192.168.1.1",
        "169.254.169.254",
        "100.64.0.1",
        "0.0.0.0",
        "::1",
        "fd00::1",
        "fe80::1",
        "::ffff:127.0.0.1",
        "::ffff:169.254.169.254",
    ] {
        assert!(is_non_public(ip.parse().unwrap()), "{ip}");
        let err = check_resolved("rebind.example.org", vec![addr("93.184.215.14"), addr(ip)])
            .unwrap_err();
        assert!(err.contains(ip.trim_start_matches("::ffff:")), "{err}");
    }
    for ip in ["93.184.215.14", "1.1.1.1", "2606:4700::1111"] {
        assert!(!is_non_public(ip.parse().unwrap()), "{ip}");
    }
    assert!(check_resolved("example.org", vec![addr("1.1.1.1")]).is_ok());
    assert!(check_resolved("localhost", vec![addr("127.0.0.1")]).is_ok());
    assert!(!ToolsConfig::default().web_fetch_allow_private_hosts);
}

#[tokio::test]
async fn the_default_client_still_fetches_literal_addresses() {
    // A literal address is shown in the target as it is, so it is not refused.
    let port = mock_server().await;
    let p = project();
    let t = WebFetchTool::new().unwrap();
    let out = t
        .run(
            json!({"url": format!("http://127.0.0.1:{port}/plain.txt")}),
            p.ctx.clone(),
        )
        .await
        .unwrap();
    assert!(out.content.contains("Status: 200"), "{}", out.content);
}
