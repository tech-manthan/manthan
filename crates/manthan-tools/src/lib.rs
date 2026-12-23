//! Tools the model can call: the [`Tool`] trait and the built-in tools (workstream 2.B).
//!
//! Every tool declares its [`ToolKind`] (read-only tools run in parallel; the rest run in
//! order) and computes a [`PermissionTarget`] from its input, which the permission engine
//! checks before [`Tool::run`] is called. Large outputs are saved under
//! [`ToolContext::spill_dir`] and the model gets head + tail + a handle.
//!
//! Contract: `docs/specs/agent-interfaces.md` § Tools.

pub mod config;
#[cfg(any(test, feature = "test-util"))]
pub mod testing;

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use manthan_agent_protocol::{ApprovalDetail, ThreadId, TodoItem, ToolCallId};
pub use manthan_agent_protocol::{PathAccess, PermissionTarget, ToolKind, ToolOutput, ToolSpec};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

pub use config::ToolsConfig;

/// What a tool run may use. Built by the agent core per call.
#[derive(Clone)]
pub struct ToolContext {
    /// Thread.
    pub thread_id: ThreadId,
    /// Call.
    pub call_id: ToolCallId,
    /// Project root (absolute).
    pub project_root: PathBuf,
    /// Current directory of the session (absolute; `bash` keeps its own across calls).
    pub cwd: PathBuf,
    /// Where large outputs are saved (per session, owner-only, under `~/.manthan`).
    pub spill_dir: PathBuf,
    /// Cancelled on interrupt; tools stop promptly and return `ToolError::Cancelled`.
    pub cancel: CancellationToken,
    /// Live output for display (`ItemDelta::ToolOutput`); `None` when nobody listens.
    pub progress: Option<mpsc::UnboundedSender<String>>,
    /// The session's plan list (`todo` tool).
    pub todos: Arc<Mutex<Vec<TodoItem>>>,
    /// Tool settings from config.
    pub config: Arc<ToolsConfig>,
}

/// Failures that are not an answer for the model. Errors the model can act on (no such file,
/// non-unique match) are `Ok(ToolOutput { is_error: true, .. })` instead.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ToolError {
    /// The input does not match the schema; the message is sent to the model.
    #[error("invalid input: {0}")]
    InvalidInput(String),
    /// Interrupted.
    #[error("cancelled")]
    Cancelled,
    /// Ran longer than its timeout.
    #[error("timed out after {0:?}")]
    Timeout(std::time::Duration),
    /// The environment failed (PTY could not start, spill dir unwritable, ...).
    #[error("{0}")]
    Internal(String),
}

/// One tool. Shared as `Arc<dyn Tool>`; must not block the async runtime (file and process
/// work goes to `spawn_blocking` or tokio).
#[async_trait]
pub trait Tool: Send + Sync + 'static {
    /// Unique name the model calls it by (`read`, `bash`, ...).
    fn name(&self) -> &str;

    /// Description written for the model (versioned with the prompts, tuned against evals).
    fn description(&self) -> &str;

    /// JSON Schema of the input object.
    fn input_schema(&self) -> serde_json::Value;

    /// Effect kind; fixed per tool.
    fn kind(&self) -> ToolKind;

    /// `true` when the tool changes nothing, so it may run in parallel with other reads.
    fn is_read_only(&self) -> bool {
        self.kind() == ToolKind::Read
    }

    /// What this call touches, from its input (paths made absolute against `ctx.cwd`).
    fn permission_target(
        &self,
        input: &serde_json::Value,
        ctx: &ToolContext,
    ) -> Result<PermissionTarget, ToolError>;

    /// The exact effect for an approval prompt (command, diff, URL). `None`: show the input.
    async fn preview(
        &self,
        _input: &serde_json::Value,
        _ctx: &ToolContext,
    ) -> Result<Option<ApprovalDetail>, ToolError> {
        Ok(None)
    }

    /// Runs the call. Only called after the permission engine allowed it.
    async fn run(
        &self,
        input: serde_json::Value,
        ctx: ToolContext,
    ) -> Result<ToolOutput, ToolError>;

    /// The spec sent to the model.
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: self.name().to_owned(),
            description: self.description().to_owned(),
            input_schema: self.input_schema(),
        }
    }
}

/// Pre-approved dependencies this crate's workstream will use
/// (`docs/specs/agent-interfaces.md` § Dependencies). Referenced so `Cargo.lock` already holds
/// them; delete a line once the crate uses that dependency for real.
mod reserved_deps {
    use globset as _;
    use grep_matcher as _;
    use grep_regex as _;
    use grep_searcher as _;
    use htmd as _;
    use ignore as _;
    use portable_pty as _;
    use reqwest as _;
    use schemars as _;
    use similar as _;
    use strip_ansi_escapes as _;
    use url as _;
}
