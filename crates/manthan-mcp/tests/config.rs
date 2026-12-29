//! MCP config files.
#![allow(clippy::assert_is_empty)] // `assert!(x.is_empty())` reads plainly

use manthan_mcp::testing::FakeMcpClient;
use manthan_mcp::{McpClient, McpConfig, McpFile, McpServerConfig};
use tokio_util::sync::CancellationToken;

#[test]
fn types_are_inferred_and_checked() {
    let file = McpFile::parse(
        r#"{"mcpServers": {
            "fs": {"command": "mcp-fs", "args": ["--root", "."], "env": {"LOG": "1"}},
            "tracker": {"type": "http", "url": "https://mcp.example.org/mcp", "headers": {"Authorization": "Bearer ${TRACKER_TOKEN}"}},
            "old": {"type": "sse", "url": "https://legacy.example.org/sse"},
            "plain": {"url": "https://plain.example.org/mcp"}
        }}"#,
    )
    .unwrap();
    assert!(matches!(
        file.mcp_servers["fs"],
        McpServerConfig::Stdio { .. }
    ));
    assert!(matches!(
        file.mcp_servers["tracker"],
        McpServerConfig::Http { .. }
    ));
    assert!(matches!(
        file.mcp_servers["old"],
        McpServerConfig::Sse { .. }
    ));
    assert!(matches!(
        file.mcp_servers["plain"],
        McpServerConfig::Http { .. }
    ));
    // Round trip writes the type explicitly.
    let text = serde_json::to_string(&file).unwrap();
    assert_eq!(McpFile::parse(&text).unwrap(), file);
}

#[test]
fn bad_files_are_refused() {
    for bad in [
        r#"{"mcpServers": {"x": {"type": "stdio"}}}"#,
        r#"{"mcpServers": {"x": {"type": "http"}}}"#,
        r#"{"mcpServers": {"x": {"type": "ws", "url": "wss://x.example.org"}}}"#,
        r#"{"mcpServers": {"x": {"command": "a", "url": "https://x.example.org"}}}"#,
        r#"{"mcpServers": {"a__b": {"command": "a"}}}"#,
        r#"{"mcpServers": {"x": {"command": "a", "bogus": 1}}}"#,
        r#"{"servers": {}}"#,
    ] {
        assert!(McpFile::parse(bad).is_err(), "{bad}");
    }
}

#[test]
fn config_defaults_are_off() {
    let c = McpConfig::default();
    assert!(!c.enabled && !c.sampling);
}

#[tokio::test]
async fn fake_client_records_calls() {
    let client = FakeMcpClient::with_tools("tracker", &["list_issues"]);
    let out = client
        .call_tool(
            "list_issues",
            serde_json::json!({"state": "open"}),
            CancellationToken::new(),
        )
        .await
        .unwrap();
    assert!(!out.is_error);
    assert_eq!(client.calls().len(), 1);
    assert!(
        client
            .call_tool("nope", serde_json::json!({}), CancellationToken::new())
            .await
            .is_err()
    );
}
