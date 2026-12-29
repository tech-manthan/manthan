//! The real GitHub MCP server, read-only, run by hand:
//!
//! ```sh
//! MANTHAN_TEST_GITHUB_TOKEN_FILE=~/path/to/token MANTHAN_TEST_GITHUB_REPO=owner/repo \
//!   cargo test -p manthan-mcp --test github_live -- --ignored
//! ```
//!
//! Needs `github-mcp-server` on `PATH` (Homebrew) and a token file. The token is read here and
//! handed to the server's environment only; it is never printed. Only read-only tools are
//! called, and the server runs with `--read-only`.
#![allow(clippy::assert_is_empty)] // `assert!(x.is_empty())` reads plainly

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;
use manthan_agent_protocol::InputResponse;
use manthan_mcp::{
    ClientHandlers, McpConfig, McpConnector, McpContent, McpNotification, McpScope,
    McpServerConfig, RmcpConnector, SamplingRequest, ScopedServer,
};
use tokio_util::sync::CancellationToken;

struct Nobody;
#[async_trait]
impl ClientHandlers for Nobody {
    async fn elicit(&self, _: &str, _: String, _: serde_json::Value) -> InputResponse {
        InputResponse::Decline
    }
    async fn sample(&self, _: SamplingRequest) -> Result<String, String> {
        Err("sampling is off in this test".into())
    }
    fn roots(&self) -> Vec<PathBuf> {
        Vec::new()
    }
    fn notify(&self, _: &str, _: McpNotification) {}
}

fn text(r: &manthan_mcp::McpCallResult) -> String {
    r.content
        .iter()
        .filter_map(|c| match c {
            McpContent::Text { text } => Some(text.as_str()),
            McpContent::Resource { text, .. } => text.as_deref(),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[tokio::test]
#[ignore = "needs a GitHub token; run by hand"]
async fn the_real_github_server_read_only() {
    let token_file = std::env::var("MANTHAN_TEST_GITHUB_TOKEN_FILE")
        .expect("set MANTHAN_TEST_GITHUB_TOKEN_FILE");
    let repo = std::env::var("MANTHAN_TEST_GITHUB_REPO")
        .expect("set MANTHAN_TEST_GITHUB_REPO to owner/repo");
    let (owner, name) = repo
        .split_once('/')
        .expect("MANTHAN_TEST_GITHUB_REPO is owner/repo");
    let token = std::fs::read_to_string(&token_file).expect("the token file is readable");
    let token = token.trim().to_owned();
    assert!(!token.is_empty(), "the token file is empty");

    let server = ScopedServer {
        name: "github".into(),
        scope: McpScope::User,
        config: McpServerConfig::Stdio {
            command: "github-mcp-server".into(),
            args: vec!["stdio".into(), "--read-only".into()],
            env: BTreeMap::from([("GITHUB_PERSONAL_ACCESS_TOKEN".to_owned(), token)]),
            cwd: None,
        },
    };
    let connector = RmcpConnector::new(
        McpConfig {
            enabled: true,
            ..McpConfig::default()
        },
        std::env::temp_dir(),
    );
    let client = connector
        .connect(&server, Arc::new(Nobody))
        .await
        .expect("github-mcp-server starts");
    let tools = client.list_tools().await.expect("tools/list");
    for t in ["get_me", "get_file_contents", "list_issues"] {
        assert!(tools.iter().any(|x| x.name == t), "{t} is missing");
    }
    let none = CancellationToken::new;
    let me = client
        .call_tool("get_me", serde_json::json!({}), none())
        .await
        .expect("get_me");
    assert!(!me.is_error && text(&me).contains("login"));
    let readme = client
        .call_tool(
            "get_file_contents",
            serde_json::json!({"owner": owner, "repo": name, "path": "README.md"}),
            none(),
        )
        .await
        .expect("get_file_contents");
    assert!(
        !readme.is_error,
        "README.md of {repo}: {}",
        text(&readme).chars().take(200).collect::<String>()
    );
    let issues = client
        .call_tool(
            "list_issues",
            serde_json::json!({"owner": owner, "repo": name, "perPage": 1}),
            none(),
        )
        .await
        .expect("list_issues");
    assert!(!issues.is_error);
    client.close().await;
}
