//! A scripted MCP server on stdio, for tests: `manthan-mcp-fake [scripted|github]`.

use manthan_mcp::testing::server::{FakeKind, serve_stdio};

#[tokio::main(flavor = "current_thread")]
async fn main() {
    let kind = match std::env::args().nth(1).as_deref() {
        Some("github") => FakeKind::GitHub,
        _ => FakeKind::Scripted,
    };
    if let Err(e) = serve_stdio(kind).await {
        eprintln!("manthan-mcp-fake: {e}");
        std::process::exit(1);
    }
}
