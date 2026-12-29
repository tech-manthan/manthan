//! The client against the reference MCP server (`@modelcontextprotocol/server-everything`).
//! The CI job named `mcp` installs a pinned version and sets `MANTHAN_TEST_MCP_EVERYTHING` to
//! its program; without that variable the test does nothing, so local runs need no Node.

#![allow(clippy::assert_is_empty)] // `assert!(!x.is_empty())` reads plainly

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;
use manthan_agent_protocol::InputResponse;
use manthan_mcp::{
    ClientHandlers, McpConfig, McpConnector, McpNotification, McpScope, McpServerConfig,
    RmcpConnector, SamplingRequest, ScopedServer,
};
use serde_json::json;
use tokio_util::sync::CancellationToken;

struct Declines;

#[async_trait]
impl ClientHandlers for Declines {
    async fn elicit(&self, _: &str, _: String, _: serde_json::Value) -> InputResponse {
        InputResponse::Decline
    }
    async fn sample(&self, _: SamplingRequest) -> Result<String, String> {
        Err("declined".into())
    }
    fn roots(&self) -> Vec<PathBuf> {
        vec![std::env::temp_dir()]
    }
    fn notify(&self, _: &str, _: McpNotification) {}
}

#[tokio::test]
async fn the_reference_server_works() {
    let Ok(program) = std::env::var("MANTHAN_TEST_MCP_EVERYTHING") else {
        return;
    };
    let server = ScopedServer {
        name: "everything".into(),
        scope: McpScope::User,
        config: McpServerConfig::Stdio {
            command: program,
            args: vec!["stdio".into()],
            env: BTreeMap::new(),
            cwd: None,
        },
    };
    let config = McpConfig {
        enabled: true,
        startup_timeout_secs: 60,
        ..McpConfig::default()
    };
    let client = RmcpConnector::new(config, std::env::temp_dir())
        .connect(&server, Arc::new(Declines))
        .await
        .expect("the reference server starts");
    let tools = client.list_tools().await.unwrap();
    assert!(
        tools.iter().any(|t| t.name == "echo"),
        "{:?}",
        tools.iter().map(|t| &t.name).collect::<Vec<_>>()
    );
    let r = client
        .call_tool(
            "echo",
            json!({"message": "from manthan"}),
            CancellationToken::new(),
        )
        .await
        .unwrap();
    assert!(!r.is_error);
    assert!(format!("{:?}", r.content).contains("from manthan"));
    let resources = client.list_resources().await.unwrap();
    assert!(!resources.is_empty());
    let text = client.read_resource(&resources[0].uri).await.unwrap();
    assert!(!text.is_empty());
    let prompts = client.list_prompts().await.unwrap();
    assert!(!prompts.is_empty());
    client.close().await;
}
