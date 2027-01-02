//! The Agent Client Protocol adapter: the agent for editors that speak ACP (Zed, JetBrains IDEs,
//! Neovim and Emacs plugins), over JSON-RPC 2.0 on stdio.
//!
//! A second front end on the same engine as the app-server: [`server`] drives
//! `manthan_agent_core::Agent` threads with `Op`s and turns their events into `session/update`
//! notifications; [`translate`] maps content, tool calls, modes and history between the two
//! vocabularies; [`wire`] holds the ACP messages; [`engine`] is where the caller plugs in an
//! agent per session (the CLI builds one as `manthan` does, tests build one over fakes).
//!
//! Contract: `docs/specs/acp.md`.

pub mod engine;
pub mod server;
pub mod translate;
pub mod wire;

/// The ACP protocol version spoken.
pub const PROTOCOL_VERSION: u16 = 1;

/// The `agent-client-protocol-schema` release the wire types follow.
pub const SCHEMA_VERSION: &str = "1.26.1";

pub use engine::{Engine, EngineRequest, Engines, SlashCommand};
pub use server::{AcpDeps, AcpServer};
