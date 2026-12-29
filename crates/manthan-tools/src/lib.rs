//! Tools the model can call: the [`Tool`] trait and the built-in tools.
//!
//! Every tool declares its [`ToolKind`] (read-only tools run in parallel; the rest run in
//! order) and computes a [`PermissionTarget`] from its input, which the permission engine
//! checks before [`Tool::run`] is called. Large outputs are saved under
//! [`ToolContext::spill_dir`] and the model gets head + tail + a handle.
//!
//! Contract: `docs/specs/agent-interfaces.md` § Tools.

pub mod ask;
pub mod bash;
pub mod browser;
pub mod code_runner;
pub mod config;
pub mod edit;
pub mod glob;
pub mod grep;
mod input;
pub mod lsp;
pub mod media;
pub mod notebook;
pub mod output;
pub mod paths;
pub mod read;
pub mod search_tool;
pub mod sensitive;
pub mod state;
#[cfg(any(test, feature = "test-util"))]
pub mod testing;
pub mod todo;
pub mod web_fetch;
pub mod web_search;
pub mod write;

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
    /// The OS sandbox `bash` starts its shell in; `None` runs it unconfined (the sandbox is off,
    /// or the user approved running this command outside it).
    pub sandbox: Option<Arc<manthan_sandbox::CommandSandbox>>,
    /// Converts pictures, PDFs, Office files and other media for `read` and `web_fetch`
    /// (`None`: media input is off and binary files are refused).
    pub media: Option<Arc<dyn media::MediaHook>>,
    /// Shows `ask_user` questions to the user (`None`: nobody can answer).
    pub questions: Option<Arc<dyn ask::QuestionHook>>,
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

/// The built-in tools: `read`, `write`, `edit`, `glob`, `grep`, `bash`, `web_fetch`, `todo`,
/// and the ones switched on in `config`: `notebook_edit`, `ask_user`, `web_search` (SearXNG;
/// the server provider is added by the caller with [`search_tool::WebSearchTool::new`]), `lsp`
/// and `browser`. `read`, `write`, `edit` and `notebook_edit` share one [`state::FileState`].
/// `web_fetch` is left out only if its HTTP client cannot be built (the TLS backend failed to
/// initialise).
#[allow(clippy::needless_pass_by_value)] // the signature callers already use
pub fn builtin(config: Arc<ToolsConfig>) -> Vec<Arc<dyn Tool>> {
    let files = Arc::new(state::FileState::default());
    let mut tools: Vec<Arc<dyn Tool>> = vec![
        Arc::new(read::ReadTool::new(Arc::clone(&files))),
        Arc::new(write::WriteTool::new(Arc::clone(&files))),
        Arc::new(edit::EditTool::new(Arc::clone(&files))),
        Arc::new(glob::GlobTool),
        Arc::new(grep::GrepTool),
        Arc::new(bash::BashTool::new()),
    ];
    if let Ok(fetch) = web_fetch::WebFetchTool::new() {
        tools.push(Arc::new(fetch));
    }
    tools.push(Arc::new(todo::TodoTool));
    if config.lsp {
        let sessions = Arc::new(lsp::LspSessions::default());
        tools.push(Arc::new(lsp::LspTool::new(Arc::clone(&sessions))));
        tools.push(Arc::new(lsp::LspRenameTool::new(
            sessions,
            Arc::clone(&files),
        )));
    }
    if config.browser && !config.browser_cdp_url.trim().is_empty() {
        tools.push(Arc::new(browser::BrowserTool::new()));
    }
    if config.notebook_edit {
        tools.push(Arc::new(notebook::NotebookEditTool::new(files)));
    }
    if config.ask_user {
        tools.push(Arc::new(ask::AskUserTool));
    }
    if let Some(search) = search_tool::WebSearchTool::from_config(&config) {
        tools.push(Arc::new(search));
    }
    tools
}
