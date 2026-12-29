//! `notebook_edit`, `web_search` and `ask_user` run as the agent runs them. Web search talks to
//! a local fake HTTP server only.

use std::sync::{Arc, Mutex, PoisonError};

use async_trait::async_trait;
use manthan_agent_protocol::{InputResponse, PermissionTarget};
use manthan_tools::ask::{AskUserTool, Question, QuestionHook};
use manthan_tools::notebook::NotebookEditTool;
use manthan_tools::search_tool::WebSearchTool;
use manthan_tools::state::FileState;
use manthan_tools::testing::context;
use manthan_tools::web_search::{
    SearchError, SearchQuery, SearxngSearch, ServerSearch, WebSearchProvider,
};
use manthan_tools::{Tool, ToolsConfig, builtin};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio_util::sync::CancellationToken;

/// Serves `answers` in order (status, body), one per connection; records each request.
async fn fake_http(answers: Vec<(u16, String)>) -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = Arc::clone(&seen);
    tokio::spawn(async move {
        for (status, body) in answers {
            let Ok((mut sock, _)) = listener.accept().await else {
                return;
            };
            let mut buf = vec![0u8; 16 * 1024];
            let mut got = Vec::new();
            loop {
                let n = sock.read(&mut buf).await.unwrap_or(0);
                got.extend_from_slice(&buf[..n]);
                let text = String::from_utf8_lossy(&got).to_string();
                if n == 0
                    || text.find("\r\n\r\n").is_some_and(|h| {
                        let len = text
                            .lines()
                            .find_map(|l| {
                                l.to_ascii_lowercase()
                                    .strip_prefix("content-length:")
                                    .map(|v| v.trim().parse::<usize>().unwrap_or(0))
                            })
                            .unwrap_or(0);
                        got.len() >= h + 4 + len
                    })
                {
                    break;
                }
            }
            log.lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(String::from_utf8_lossy(&got).to_string());
            let reply = format!(
                "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\nretry-after: 7\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = sock.write_all(reply.as_bytes()).await;
        }
    });
    (base, seen)
}

fn query(q: &str) -> SearchQuery {
    SearchQuery {
        q: q.into(),
        limit: 2,
        language: Some("en".into()),
        safe: 1,
    }
}

#[tokio::test]
async fn searxng_provider_sends_the_query_and_parses_results() {
    let body = json!({"results": [
        {"title": "Rust", "url": "https://www.rust-lang.org/", "content": "A language", "publishedDate": "2026-01-02"},
        {"title": "Bad", "url": "javascript:alert(1)", "content": "x"},
        {"title": "Book", "url": "https://doc.rust-lang.org/book/", "content": "The book"},
        {"title": "Third", "url": "https://c.test/", "content": "cut by limit"}
    ]})
    .to_string();
    let (base, seen) = fake_http(vec![(200, body)]).await;
    let provider =
        SearxngSearch::new(&format!("{base}/searx"), std::time::Duration::from_secs(5)).unwrap();
    let results = provider
        .search(&query("rust lang"), &CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(
        results.iter().map(|r| r.url.as_str()).collect::<Vec<_>>(),
        [
            "https://www.rust-lang.org/",
            "https://doc.rust-lang.org/book/"
        ]
    );
    assert_eq!(results[0].published.as_deref(), Some("2026-01-02"));
    let request = seen.lock().unwrap()[0].clone();
    assert!(
        request.starts_with("GET /searx/search?q=rust+lang&format=json&safesearch=1&language=en "),
        "{request}"
    );
}

#[tokio::test]
async fn provider_errors_map_to_search_errors() {
    let (base, _) = fake_http(vec![
        (429, "{}".into()),
        (500, "{}".into()),
        (200, "not json".into()),
        (404, "{}".into()),
    ])
    .await;
    let p = SearxngSearch::new(&base, std::time::Duration::from_secs(5)).unwrap();
    let c = CancellationToken::new();
    assert_eq!(
        p.search(&query("a"), &c).await,
        Err(SearchError::RateLimited(Some(7)))
    );
    assert_eq!(
        p.search(&query("a"), &c).await,
        Err(SearchError::Unavailable("HTTP 500".into()))
    );
    assert_eq!(
        p.search(&query("a"), &c).await,
        Err(SearchError::Unavailable("not JSON".into()))
    );
    assert_eq!(p.search(&query("a"), &c).await, Err(SearchError::Disabled));
    assert!(matches!(
        p.search(&query(" "), &c).await,
        Err(SearchError::InvalidQuery(_))
    ));
    let cancelled = CancellationToken::new();
    cancelled.cancel();
    assert_eq!(
        p.search(&query("a"), &cancelled).await,
        Err(SearchError::Cancelled)
    );
    let closed =
        SearxngSearch::new("http://127.0.0.1:1", std::time::Duration::from_secs(2)).unwrap();
    assert!(matches!(
        closed.search(&query("a"), &c).await,
        Err(SearchError::Unavailable(_))
    ));
}

#[tokio::test]
async fn server_provider_posts_json_with_the_key() {
    let body = json!({"results": [{"title": "T", "url": "https://a.test/", "snippet": "s"}, {"title": "F", "url": "file:///etc/passwd", "snippet": ""}]}).to_string();
    let (base, seen) = fake_http(vec![(200, body), (200, "{\"other\": 1}".into())]).await;
    let p = ServerSearch::new(&base, "mk-test".into(), std::time::Duration::from_secs(5)).unwrap();
    let c = CancellationToken::new();
    let results = p.search(&query("q"), &c).await.unwrap();
    assert_eq!(results.len(), 1, "non-web URLs dropped");
    let request = seen.lock().unwrap()[0].clone();
    assert!(
        request.starts_with("POST /v1/agent/web_search "),
        "{request}"
    );
    assert!(
        request
            .to_ascii_lowercase()
            .contains("authorization: bearer mk-test")
    );
    assert!(request.contains("\"q\":\"q\""));
    assert_eq!(
        p.search(&query("q"), &c).await,
        Err(SearchError::Unavailable("unexpected answer".into()))
    );
}

#[tokio::test]
async fn web_search_tool_targets_the_provider_and_renders() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = context(dir.path().to_path_buf());
    let fake = Arc::new(manthan_tools::testing::FakeWebSearch::new(vec![
        manthan_tools::web_search::SearchResult {
            title: "Hit".into(),
            url: "https://hit.test/".into(),
            snippet: "found".into(),
            published: None,
        },
    ]));
    let tool = WebSearchTool::new(fake.clone(), "https://search.example/");
    assert_eq!(
        tool.permission_target(&json!({"query": "x"}), &ctx)
            .unwrap(),
        PermissionTarget::Url {
            url: "https://search.example/".into()
        }
    );
    assert!(tool.permission_target(&json!({"q": "x"}), &ctx).is_err());
    let out = tool
        .run(json!({"query": " hit ", "limit": 50}), ctx.clone())
        .await
        .unwrap();
    assert!(
        !out.is_error && out.content.contains("1. Hit\n   https://hit.test/"),
        "{}",
        out.content
    );
    assert_eq!(fake.queries()[0].limit, 20, "limit clamped");
    assert_eq!(fake.queries()[0].q, "hit");
    let out = tool.run(json!({"query": ""}), ctx).await.unwrap();
    assert!(
        out.is_error && out.content.contains("refused"),
        "{}",
        out.content
    );
}

fn notebook() -> String {
    let nb = json!({"cells": [
        {"cell_type": "code", "id": "a1", "metadata": {}, "execution_count": 1, "outputs": [], "source": ["x = 1\n", "x"]}
    ], "metadata": {"kernelspec": {"name": "python3"}}, "nbformat": 4, "nbformat_minor": 5});
    let mut out = Vec::new();
    let mut ser = serde_json::Serializer::with_formatter(
        &mut out,
        serde_json::ser::PrettyFormatter::with_indent(b" "),
    );
    serde::Serialize::serialize(&nb, &mut ser).unwrap();
    String::from_utf8(out).unwrap() + "\n"
}

#[tokio::test]
async fn notebook_edit_writes_previews_and_refuses() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("n.ipynb");
    std::fs::write(&path, notebook()).unwrap();
    std::fs::write(dir.path().join("a.py"), "x").unwrap();
    let ctx = context(dir.path().to_path_buf());
    let tool = NotebookEditTool::new(Arc::new(FileState::default()));
    let input = json!({"notebook_path": "n.ipynb", "cell": "a1", "new_source": "y = 2"});
    match tool.permission_target(&input, &ctx).unwrap() {
        PermissionTarget::Paths { paths, access } => {
            assert_eq!(access, manthan_agent_protocol::PathAccess::Write);
            assert!(paths[0].ends_with("n.ipynb"));
        }
        other => panic!("{other:?}"),
    }
    let preview = tool.preview(&input, &ctx).await.unwrap();
    let Some(manthan_agent_protocol::ApprovalDetail::FileChange { diff, .. }) = preview else {
        panic!("{preview:?}")
    };
    assert!(diff.contains("-x = 1") && diff.contains("+y = 2"), "{diff}");
    let out = tool.run(input, ctx.clone()).await.unwrap();
    assert_eq!(out.content, "Replaced cell 0 in n.ipynb.");
    let written: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(written["cells"][0]["source"], json!(["y = 2"]));
    assert_eq!(written["metadata"]["kernelspec"]["name"], "python3");
    for (input, want) in [
        (
            json!({"notebook_path": "a.py", "cell": "0", "new_source": ""}),
            "not a notebook",
        ),
        (
            json!({"notebook_path": "gone.ipynb", "cell": "0"}),
            "does not exist",
        ),
        (
            json!({"notebook_path": "n.ipynb", "cell": "zz"}),
            "No cell `zz`",
        ),
    ] {
        let out = tool.run(input, ctx.clone()).await.unwrap();
        assert!(
            out.is_error && out.content.contains(want),
            "{}",
            out.content
        );
    }
    assert!(
        tool.run(json!({"path": "n.ipynb"}), ctx).await.is_err(),
        "schema errors are input errors"
    );
}

struct Answer(InputResponse, Mutex<Vec<Question>>);

#[async_trait]
impl QuestionHook for Answer {
    async fn ask(&self, question: Question, _cancel: &CancellationToken) -> InputResponse {
        self.1
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(question);
        self.0.clone()
    }
}

#[tokio::test]
async fn ask_user_goes_through_the_hook() {
    let dir = tempfile::tempdir().unwrap();
    let mut ctx = context(dir.path().to_path_buf());
    let tool = AskUserTool;
    assert_eq!(
        tool.permission_target(&json!({"question": "q"}), &ctx)
            .unwrap(),
        PermissionTarget::None
    );
    let out = tool
        .run(json!({"question": "Which?"}), ctx.clone())
        .await
        .unwrap();
    assert!(
        out.is_error && out.content.contains("Nobody can answer"),
        "no hook: {}",
        out.content
    );
    let hook = Arc::new(Answer(
        InputResponse::Accept {
            content: json!("tabs"),
        },
        Mutex::default(),
    ));
    ctx.questions = Some(hook.clone());
    let out = tool
        .run(
            json!({"question": "Tabs or spaces?", "options": ["tabs", "spaces"]}),
            ctx.clone(),
        )
        .await
        .unwrap();
    assert_eq!(out.content, "The user answered: tabs");
    let asked = hook.1.lock().unwrap()[0].clone();
    assert_eq!(
        (
            asked.message.as_str(),
            asked.options.len(),
            asked.call_id.0.as_str()
        ),
        ("Tabs or spaces?", 2, "call_test")
    );
    let out = tool
        .run(json!({"question": ""}), ctx.clone())
        .await
        .unwrap();
    assert!(out.is_error);
    ctx.cancel.cancel();
    assert!(matches!(
        tool.run(json!({"question": "q"}), ctx).await,
        Err(manthan_tools::ToolError::Cancelled)
    ));
}

#[test]
fn builtin_offers_the_new_tools_only_when_switched_on() {
    let names = |c: ToolsConfig| {
        builtin(Arc::new(c))
            .iter()
            .map(|t| t.name().to_owned())
            .collect::<Vec<_>>()
    };
    let off = names(ToolsConfig::default());
    for name in ["notebook_edit", "ask_user", "web_search", "lsp", "browser"] {
        assert!(
            !off.iter().any(|n| n == name),
            "{name} must be off by default"
        );
    }
    let on = names(ToolsConfig {
        notebook_edit: true,
        ask_user: true,
        web_search: true,
        web_search_url: "http://127.0.0.1:9".into(),
        ..ToolsConfig::default()
    });
    for name in ["notebook_edit", "ask_user", "web_search"] {
        assert!(on.iter().any(|n| n == name), "{name} missing from {on:?}");
    }
}
