//! `manthan`: the coding agent's command-line client (workstream 2.F).
//!
//! Phase 2.0 stub: prints the version. 2.F adds the TUI, `manthan exec`, `manthan login`,
//! `logout` and `status` (`docs/specs/agent-interfaces.md` § CLI).

/// Pre-approved dependencies this crate's workstream will use
/// (`docs/specs/agent-interfaces.md` § Dependencies). Referenced so `Cargo.lock` already holds
/// them; delete a line once the crate uses that dependency for real.
mod reserved_deps {
    use clap as _;
    use crossterm as _;
    use figment as _;
    use futures as _;
    use manthan_agent_core as _;
    use pulldown_cmark as _;
    use ratatui as _;
    use reqwest as _;
    use serde as _;
    use serde_json as _;
    use similar as _;
    use thiserror as _;
    use tokio as _;
    use toml as _;
    use tracing as _;
    use tracing_subscriber as _;
    use url as _;
}

fn main() {
    println!("manthan {}", env!("CARGO_PKG_VERSION"));
}
