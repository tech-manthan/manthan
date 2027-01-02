//! Where the adapter gets an agent for each session.
//!
//! Each ACP session can name its own working directory and MCP servers, and the permission
//! engine, project settings and trust depend on the project. So the adapter asks an
//! [`Engines`] for an [`Engine`] per session; the CLI builds one the way `manthan` does for
//! that folder, tests build one over fakes.

use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;
use manthan_agent_core::Agent;
use manthan_agent_protocol::{ModelRef, PermissionMode};
use manthan_mcp::ScopedServer;

/// What a session needs.
#[derive(Debug, Clone, PartialEq)]
pub struct EngineRequest {
    /// Working directory (absolute, a directory).
    pub cwd: PathBuf,
    /// Project root: the git work tree containing `cwd`, else `cwd`.
    pub project_root: PathBuf,
    /// MCP servers the client sent, already translated (scope `local`).
    pub mcp_servers: Vec<ScopedServer>,
}

/// A slash command the session offers (besides the adapter's own).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SlashCommand {
    /// Name without the slash.
    pub name: String,
    /// What it does.
    pub description: String,
    /// What to type after it (`None`: no argument).
    pub hint: Option<String>,
}

/// An agent for one session, with what the client may choose.
#[derive(Clone)]
pub struct Engine {
    /// The engine.
    pub agent: Arc<dyn Agent>,
    /// The model new sessions use (`None`: none configured).
    pub model: Option<ModelRef>,
    /// Models the client may switch to (the current one is always offered too).
    pub models: Vec<ModelRef>,
    /// The mode new sessions start in.
    pub mode: PermissionMode,
    /// The modes that may be chosen.
    pub modes: Vec<PermissionMode>,
    /// Custom commands.
    pub commands: Vec<SlashCommand>,
    /// Problems worth showing once (a provider that could not be built, ...).
    pub warnings: Vec<String>,
}

impl std::fmt::Debug for Engine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Engine")
            .field("model", &self.model)
            .field("models", &self.models)
            .field("mode", &self.mode)
            .field("modes", &self.modes)
            .field("commands", &self.commands)
            .finish_non_exhaustive()
    }
}

/// Builds an [`Engine`] per session.
#[async_trait]
pub trait Engines: Send + Sync + 'static {
    /// The engine for a session. The error is shown to the user as is.
    async fn engine(&self, request: EngineRequest) -> Result<Engine, String>;
}
