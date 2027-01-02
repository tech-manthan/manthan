//! The rmcp client against the scripted server: in-process, as a real stdio process, over
//! streamable HTTP and legacy SSE, with every request the server can make of us.
#![allow(clippy::assert_is_empty)] // `assert!(x.is_empty())` reads plainly

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use manthan_agent_protocol::{InputResponse, McpServerState};
use manthan_mcp::client::Offers;
use manthan_mcp::testing::http::FakeHttpServer;
use manthan_mcp::testing::server::{FakeKind, FakeServer, PNG_1X1, connect_in_process};
use manthan_mcp::{
    ClientHandlers, McpClient, McpConfig, McpConnector, McpContent, McpError, McpNotification,
    McpScope, McpServerConfig, RmcpConnector, SamplingRequest, ScopedServer,
};
use serde_json::json;
use tokio_util::sync::CancellationToken;

#[derive(Default)]
struct Recorder {
    notes: Mutex<Vec<(String, McpNotification)>>,
    asked: Mutex<Vec<(String, String, serde_json::Value)>>,
    sampled: Mutex<Vec<SamplingRequest>>,
}

#[async_trait]
impl ClientHandlers for Recorder {
    async fn elicit(
        &self,
        server: &str,
        message: String,
        schema: serde_json::Value,
    ) -> InputResponse {
        self.asked
            .lock()
            .unwrap()
            .push((server.to_owned(), message, schema));
        InputResponse::Accept {
            content: json!({"colour": "teal"}),
        }
    }
    async fn sample(&self, request: SamplingRequest) -> Result<String, String> {
        self.sampled.lock().unwrap().push(request);
        Ok("hi there".to_owned())
    }
    fn roots(&self) -> Vec<PathBuf> {
        vec![
            PathBuf::from("/work/app"),
            PathBuf::from("/work/shared lib"),
        ]
    }
    fn notify(&self, server: &str, notification: McpNotification) {
        self.notes
            .lock()
            .unwrap()
            .push((server.to_owned(), notification));
    }
}

const ALL: Offers = Offers {
    sampling: true,
    elicitation: true,
};

fn text(r: &manthan_mcp::McpCallResult) -> String {
    r.content
        .iter()
        .filter_map(|c| match c {
            McpContent::Text { text } => Some(text.clone()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("|")
}

async fn in_process(
    offers: Offers,
) -> (manthan_mcp::client::RmcpClient, Arc<Recorder>, FakeServer) {
    let rec = Arc::new(Recorder::default());
    let server = FakeServer::new(FakeKind::Scripted);
    let client = connect_in_process(server.clone(), "fake", rec.clone(), offers)
        .await
        .unwrap();
    (client, rec, server)
}

#[tokio::test]
async fn tools_results_and_errors() {
    let (client, _rec, _server) = in_process(ALL).await;
    assert_eq!(client.state(), McpServerState::Ready);
    let tools = client.list_tools().await.unwrap();
    assert!(
        tools
            .iter()
            .any(|t| t.name == "echo" && t.annotations.read_only && t.server == "fake")
    );
    let none = CancellationToken::new;
    let r = client
        .call_tool("echo", json!({"text": "hello"}), none())
        .await
        .unwrap();
    assert_eq!(text(&r), "hello");
    let r = client
        .call_tool("add", json!({"a": 2, "b": 3}), none())
        .await
        .unwrap();
    assert_eq!(r.structured, Some(json!({"sum": 5.0})));
    let r = client.call_tool("image", json!({}), none()).await.unwrap();
    assert_eq!(
        r.content[1],
        McpContent::Image {
            mime_type: "image/png".into(),
            data: PNG_1X1.into()
        }
    );
    let r = client.call_tool("fail", json!({}), none()).await.unwrap();
    assert!(r.is_error);
    let e = client
        .call_tool("nope", json!({}), none())
        .await
        .unwrap_err();
    assert!(matches!(e, McpError::Protocol { .. }), "{e:?}");
    client.close().await;
    assert_eq!(client.state(), McpServerState::Failed);
    client.close().await; // twice is fine
}

#[tokio::test]
async fn cancellation_reaches_the_server() {
    let (client, _rec, server) = in_process(ALL).await;
    let cancel = CancellationToken::new();
    let c2 = cancel.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(200)).await;
        c2.cancel();
    });
    let e = client
        .call_tool("slow", json!({"ms": 20_000}), cancel)
        .await
        .unwrap_err();
    assert_eq!(e, McpError::Cancelled);
    for _ in 0..50 {
        if server.log.cancelled.load(Ordering::SeqCst) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(
        server.log.cancelled.load(Ordering::SeqCst),
        "the server never saw notifications/cancelled"
    );
}

#[tokio::test]
async fn elicitation_sampling_roots_and_progress() {
    let (client, rec, _server) = in_process(ALL).await;
    let none = CancellationToken::new;
    let r = client.call_tool("ask", json!({}), none()).await.unwrap();
    assert!(
        text(&r).contains("teal") && text(&r).contains("accept"),
        "{}",
        text(&r)
    );
    let asked = rec.asked.lock().unwrap().clone();
    assert_eq!(asked[0].0, "fake");
    assert_eq!(asked[0].1, "Which colour?");
    assert_eq!(asked[0].2["required"], json!(["colour"]));

    let r = client.call_tool("sample", json!({}), none()).await.unwrap();
    assert_eq!(text(&r), "model said: hi there");
    let s = rec.sampled.lock().unwrap()[0].clone();
    assert_eq!(
        (s.server.as_str(), s.system.as_deref(), s.max_tokens),
        ("fake", Some("Be brief"), 50)
    );
    assert_eq!(s.messages, [("user".to_owned(), "Say hi".to_owned())]);

    let r = client.call_tool("roots", json!({}), none()).await.unwrap();
    assert_eq!(text(&r), "file:///work/app file:///work/shared%20lib");

    let r = client
        .call_tool("progress", json!({}), none())
        .await
        .unwrap();
    if text(&r) == "progress sent" {
        tokio::time::sleep(Duration::from_millis(100)).await;
        let notes = rec.notes.lock().unwrap().clone();
        assert!(notes.iter().any(|(s, n)| s == "fake" && matches!(n, McpNotification::Progress { total: Some(t), .. } if (*t - 2.0).abs() < f64::EPSILON)), "{notes:?}");
    } else {
        panic!("the client sent no progress token: {}", text(&r));
    }
}

#[tokio::test]
async fn sampling_and_elicitation_are_refused_when_off() {
    let (client, rec, _server) = in_process(Offers {
        sampling: false,
        elicitation: false,
    })
    .await;
    let none = CancellationToken::new;
    let r = client.call_tool("sample", json!({}), none()).await.unwrap();
    assert!(
        r.is_error && text(&r).contains("sampling failed"),
        "{}",
        text(&r)
    );
    let r = client.call_tool("ask", json!({}), none()).await;
    // A server may refuse to elicit from a client without the capability; either way the
    // user is never asked.
    if let Ok(r) = r {
        assert!(!text(&r).contains("teal"));
    }
    assert!(rec.asked.lock().unwrap().is_empty() && rec.sampled.lock().unwrap().is_empty());
}

#[tokio::test]
async fn list_changed_refreshes_the_tool_cache() {
    let (client, rec, _server) = in_process(ALL).await;
    let before = client.list_tools().await.unwrap();
    assert!(!before.iter().any(|t| t.name == "extra"));
    // Cached: the same list without asking again.
    assert_eq!(client.list_tools().await.unwrap(), before);
    client
        .call_tool("change", json!({}), CancellationToken::new())
        .await
        .unwrap();
    for _ in 0..50 {
        if rec
            .notes
            .lock()
            .unwrap()
            .iter()
            .any(|(_, n)| *n == McpNotification::ToolsChanged)
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let after = client.list_tools().await.unwrap();
    assert!(
        after.iter().any(|t| t.name == "extra"),
        "list-changed did not refresh"
    );
}

#[tokio::test]
async fn resources_and_prompts() {
    let (client, _rec, _server) = in_process(ALL).await;
    let resources = client.list_resources().await.unwrap();
    assert_eq!(resources[0].uri, "note://readme");
    assert_eq!(resources[0].mime_type.as_deref(), Some("text/plain"));
    assert_eq!(
        client.read_resource("note://readme").await.unwrap(),
        "hello from a resource"
    );
    assert!(
        client
            .read_resource("note://logo")
            .await
            .unwrap()
            .starts_with("[binary resource note://logo (image/png)")
    );
    assert!(client.read_resource("note://none").await.is_err());
    let prompts = client.list_prompts().await.unwrap();
    assert_eq!(prompts[0].name, "review");
    assert!(prompts[0].arguments[0].required && !prompts[0].arguments[1].required);
    let mut args = serde_json::Map::new();
    args.insert("file".into(), json!("src/lib.rs"));
    args.insert("focus".into(), json!(42));
    assert_eq!(
        client.get_prompt("review", args).await.unwrap(),
        "Review the file src/lib.rs. Focus on 42."
    );
    assert!(
        client
            .get_prompt("review", serde_json::Map::new())
            .await
            .is_err()
    );
}

fn fake_bin() -> String {
    env!("CARGO_BIN_EXE_manthan-mcp-fake").to_owned()
}

fn stdio(name: &str, args: &[&str]) -> ScopedServer {
    ScopedServer {
        name: name.to_owned(),
        scope: McpScope::User,
        config: McpServerConfig::Stdio {
            command: "${FAKE_BIN}".to_owned(),
            args: args.iter().map(|s| (*s).to_owned()).collect(),
            env: BTreeMap::new(),
            cwd: None,
        },
    }
}

fn connector() -> RmcpConnector {
    let bin = fake_bin();
    RmcpConnector::new(
        McpConfig {
            enabled: true,
            sampling: true,
            ..McpConfig::default()
        },
        std::env::temp_dir(),
    )
    .with_env(Arc::new(move |n| (n == "FAKE_BIN").then(|| bin.clone())))
}

#[tokio::test]
async fn a_stdio_process_is_started_and_killed() {
    let rec: Arc<dyn ClientHandlers> = Arc::new(Recorder::default());
    let client = connector()
        .connect(&stdio("proc", &["scripted"]), rec.clone())
        .await
        .unwrap();
    let r = client
        .call_tool(
            "echo",
            json!({"text": "over stdio"}),
            CancellationToken::new(),
        )
        .await
        .unwrap();
    assert_eq!(text(&r), "over stdio");
    let r = client
        .call_tool("sample", json!({}), CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(text(&r), "model said: hi there");
    client.close().await;
    assert_eq!(client.state(), McpServerState::Failed);

    // A program that is not an MCP server fails within the startup timeout.
    let quick = RmcpConnector::new(
        McpConfig {
            enabled: true,
            startup_timeout_secs: 1,
            ..McpConfig::default()
        },
        std::env::temp_dir(),
    );
    let cat = ScopedServer {
        config: McpServerConfig::Stdio {
            command: "sleep".into(),
            args: vec!["30".into()],
            env: BTreeMap::new(),
            cwd: None,
        },
        ..stdio("cat", &[])
    };
    let e = quick.connect(&cat, rec.clone()).await.err().unwrap();
    assert!(e.to_string().contains("no answer to initialize"), "{e}");
    let missing = ScopedServer {
        config: McpServerConfig::Stdio {
            command: "${NOT_SET_ANYWHERE}".into(),
            args: vec![],
            env: BTreeMap::new(),
            cwd: None,
        },
        ..stdio("m", &[])
    };
    let e = quick.connect(&missing, rec).await.err().unwrap();
    assert!(e.to_string().contains("NOT_SET_ANYWHERE"), "{e}");
}

#[tokio::test]
async fn the_recorded_github_server_answers_read_only_calls() {
    let rec: Arc<dyn ClientHandlers> = Arc::new(Recorder::default());
    let client = connector()
        .connect(&stdio("github", &["github"]), rec)
        .await
        .unwrap();
    let tools = client.list_tools().await.unwrap();
    let names: Vec<_> = tools.iter().map(|t| t.name.as_str()).collect();
    assert!(
        names.contains(&"get_me") && names.contains(&"get_file_contents"),
        "{names:?}"
    );
    assert!(
        tools
            .iter()
            .find(|t| t.name == "get_me")
            .unwrap()
            .annotations
            .read_only
    );
    assert!(
        !tools
            .iter()
            .find(|t| t.name == "create_issue")
            .unwrap()
            .annotations
            .read_only
    );
    let none = CancellationToken::new;
    let me = client.call_tool("get_me", json!({}), none()).await.unwrap();
    assert!(text(&me).contains("octo-tester"));
    let file = client
        .call_tool(
            "get_file_contents",
            json!({"owner": "octo-tester", "repo": "manthan-fixture", "path": "README.md"}),
            none(),
        )
        .await
        .unwrap();
    assert!(
        matches!(&file.content[1], McpContent::Resource { text: Some(t), .. } if t.contains("Hello from the fixture"))
    );
    let missing = client
        .call_tool(
            "get_file_contents",
            json!({"owner": "octo-tester", "repo": "missing", "path": "README.md"}),
            none(),
        )
        .await
        .unwrap();
    assert!(missing.is_error && text(&missing).contains("404"));
    let unrecorded = client
        .call_tool("list_issues", json!({"owner": "x", "repo": "y"}), none())
        .await
        .unwrap();
    assert!(unrecorded.is_error);
    client.close().await;
}

fn http(name: &str, url: String, kind: &str) -> ScopedServer {
    let config = if kind == "sse" {
        McpServerConfig::Sse {
            url,
            headers: BTreeMap::new(),
        }
    } else {
        McpServerConfig::Http {
            url,
            headers: BTreeMap::new(),
            oauth: None,
        }
    };
    ScopedServer {
        name: name.to_owned(),
        scope: McpScope::Project,
        config,
    }
}

#[tokio::test]
async fn streamable_http_and_legacy_sse() {
    let fake = FakeHttpServer::start(false).await.unwrap();
    let rec: Arc<dyn ClientHandlers> = Arc::new(Recorder::default());
    let c = connector();
    let client = c
        .connect(
            &http("web", format!("{}/mcp", fake.base()), "http"),
            rec.clone(),
        )
        .await
        .unwrap();
    let r = client
        .call_tool("echo", json!({"text": "a"}), CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(text(&r), "http says a");
    assert_eq!(client.list_tools().await.unwrap()[0].name, "echo");
    client.close().await;

    let client = c
        .connect(
            &http("old", format!("{}/sse", fake.base()), "sse"),
            rec.clone(),
        )
        .await
        .unwrap();
    let r = client
        .call_tool("echo", json!({"text": "b"}), CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(text(&r), "http says b");
    client.close().await;
    assert_eq!(fake.with(|s| s.calls), 2);

    // Static headers are sent, `${VAR}` filled in.
    let with_header = ScopedServer {
        config: McpServerConfig::Http {
            url: format!("{}/mcp", fake.base()),
            headers: BTreeMap::from([("Authorization".into(), "Bearer ${FAKE_BIN:-x}".into())]),
            oauth: None,
        },
        ..http("h", String::new(), "http")
    };
    let client = c.connect(&with_header, rec.clone()).await.unwrap();
    client.close().await;
    let filled = format!("Bearer {}", fake_bin());
    assert!(fake.with(|s| s.seen_auth.iter().any(|a| *a == filled)));

    let e = c
        .connect(&http("down", "http://127.0.0.1:9/mcp".into(), "sse"), rec)
        .await
        .err()
        .unwrap();
    assert!(matches!(e, McpError::Connect { .. }), "{e:?}");
}
