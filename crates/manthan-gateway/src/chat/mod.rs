//! The web chat's API (`docs/specs/server-v1.md` § Web chat, api.md rows 156–182): conversations
//! with a message tree, answers streamed as `conversation` events, projects, artifacts, share
//! links, memory and chat settings.
//!
//! Access rules, for every route that opens a row:
//! - A row belongs to the person who made it, and, when it was made in an organisation, to that
//!   organisation. The caller's membership is checked live on every request, so someone who left
//!   or was removed gets 404 at once, even for their own rows.
//! - Owners and admins of the organisation (`OrgAction::ReadOrgContent`) may list, open and
//!   export everything made in it, also by people who left, by naming the org in
//!   `X-Manthan-Org`. Each such read of another person's row writes an `org.content.read` audit
//!   row. Only the author changes a row.

mod access;
mod answer;
mod conversations;
mod files;
pub mod mcp;
mod me;
mod projects;
mod retention;
pub mod run_code;
mod shares;
pub mod tools;
pub(crate) mod views;

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use axum::Router;
use axum::routing::{delete, get, post};
use manthan_flags::{EvalContext, FlagsExt as _};
use manthan_protocol::error::ErrorCode;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::AppState;
use crate::authz::Caller;
use crate::error::ApiError;

pub(crate) use access::{audit_read, making_in, org_file, reading_org, role_in};
pub use retention::{
    stop_stale_streams, sweep as retention_sweep, sweep_logged as retention_sweep_once_logged,
    sweep_once as retention_sweep_once,
};
pub use tools::{FetchSettings, SearxngSearch};

/// What the chat keeps in memory between requests: the answers being written (so `stop` can
/// end them) and the web search provider.
///
/// The running answers are kept per server process. With several replicas, a `stop` that finds
/// nothing here is passed to the replica writing the answer ([`crate::cluster::ClusterPeers`]).
/// [`Self::stop`] is also what that replica calls when asked.
pub struct ChatRuntime {
    running: Mutex<HashMap<Uuid, (u64, CancellationToken)>>,
    next: std::sync::atomic::AtomicU64,
    search: Option<Arc<dyn manthan_tools::web_search::WebSearchProvider>>,
    fetch: FetchSettings,
    /// The `run_code` sandbox; `None` = not set up.
    code: Option<run_code::CodeRuns>,
    /// Opens the secrets of MCP connectors.
    sealer: Arc<dyn manthan_auth::identity::SecretSealer>,
    /// `[chat.mcp]`.
    mcp: manthan_config::McpConfig,
    /// OAuth tokens of MCP connectors.
    tokens: mcp::TokenCache,
    /// Tool calls waiting for the person: (conversation, call id) → the answer.
    approvals: Mutex<HashMap<(Uuid, String), tokio::sync::oneshot::Sender<bool>>>,
}

/// One running answer: its conversation, its number and its stop token.
pub(crate) struct Running {
    conversation: Uuid,
    number: u64,
    pub(crate) token: CancellationToken,
}

impl ChatRuntime {
    /// No web search provider; page fetches as `fetch` says.
    #[must_use]
    pub fn new(fetch: FetchSettings) -> Self {
        Self {
            running: Mutex::default(),
            next: std::sync::atomic::AtomicU64::new(1),
            search: None,
            fetch,
            code: None,
            sealer: Arc::new(manthan_auth::sealer::NoSealer),
            mcp: manthan_config::McpConfig::default(),
            tokens: mcp::TokenCache::default(),
            approvals: Mutex::default(),
        }
    }

    /// With a code runner for `run_code`: `max_concurrent` runs at once, `per_user` per person.
    #[must_use]
    pub fn with_code_runner(
        mut self,
        runner: Arc<dyn manthan_tools::code_runner::CodeRunner>,
        max_concurrent: u32,
        per_user: u32,
    ) -> Self {
        self.code = Some(run_code::CodeRuns::new(runner, max_concurrent, per_user));
        self
    }

    /// With the sealer that opens MCP connector secrets (and seals new ones).
    #[must_use]
    pub fn with_sealer(mut self, sealer: Arc<dyn manthan_auth::identity::SecretSealer>) -> Self {
        self.sealer = sealer;
        self
    }

    /// With `[chat.mcp]`.
    #[must_use]
    pub fn with_mcp(mut self, config: manthan_config::McpConfig) -> Self {
        self.mcp = config;
        self
    }

    /// The sealer of connector secrets.
    pub(crate) fn sealer(&self) -> &dyn manthan_auth::identity::SecretSealer {
        &*self.sealer
    }

    /// The limits of one exchange with a connector.
    pub(crate) fn mcp_limits(&self) -> mcp::Limits {
        mcp::Limits::from_config(&self.mcp)
    }

    /// The endpoint of a connector, with its credentials.
    pub(crate) async fn mcp_endpoint(
        &self,
        row: &manthan_db::ConnectorRow,
    ) -> Result<mcp::Endpoint, String> {
        mcp::endpoint(row, &*self.sealer, &self.tokens, &self.mcp_limits()).await
    }

    /// Registers a tool call that waits for the person's answer.
    pub(crate) fn wait_for_approval(
        &self,
        conversation: Uuid,
        call: &str,
    ) -> tokio::sync::oneshot::Receiver<bool> {
        let (tx, rx) = tokio::sync::oneshot::channel();
        self.approvals
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert((conversation, call.to_owned()), tx);
        rx
    }

    /// The person's answer to a waiting call; false when none waits here.
    pub fn approve(&self, conversation: Uuid, call: &str, allow: bool) -> bool {
        let tx = self
            .approvals
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&(conversation, call.to_owned()));
        tx.is_some_and(|tx| tx.send(allow).is_ok())
    }

    /// Forgets a waiting call (answered elsewhere, timed out, stopped).
    pub(crate) fn forget_approval(&self, conversation: Uuid, call: &str) {
        self.approvals
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&(conversation, call.to_owned()));
    }

    /// With a web search provider (used while `web_search.provider` is not `off`).
    #[must_use]
    pub fn with_search(
        mut self,
        search: Arc<dyn manthan_tools::web_search::WebSearchProvider>,
    ) -> Self {
        self.search = Some(search);
        self
    }

    /// The web search provider set up on this server, if any (whether search is on for a
    /// caller is up to the flags).
    pub(crate) fn search(&self) -> Option<Arc<dyn manthan_tools::web_search::WebSearchProvider>> {
        self.search.clone()
    }

    /// Settings from the server config.
    #[must_use]
    pub fn from_config(config: &manthan_config::Config) -> Self {
        let c = &config.chat.run_code;
        let runner =
            manthan_tools::code_runner::ContainerRunner::new(run_code::sandbox_settings(c));
        let runtime = Self::new(FetchSettings::from_config(&config.chat))
            .with_code_runner(
                Arc::new(runner),
                c.max_concurrent,
                c.max_concurrent_per_user,
            )
            .with_mcp(config.chat.mcp.clone());
        match SearxngSearch::from_config(&config.web_search.searxng) {
            Some(search) => runtime.with_search(Arc::new(search)),
            None => runtime,
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<Uuid, (u64, CancellationToken)>> {
        self.running.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Registers the answer being written in a conversation; a previous one is stopped.
    pub(crate) fn start(&self, conversation: Uuid) -> Running {
        let token = CancellationToken::new();
        let number = self.next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        if let Some((_, old)) = self.lock().insert(conversation, (number, token.clone())) {
            old.cancel();
        }
        Running {
            conversation,
            number,
            token,
        }
    }

    /// Stops the answer being written; false when there is none on this server.
    pub fn stop(&self, conversation: Uuid) -> bool {
        self.lock().remove(&conversation).is_some_and(|(_, t)| {
            t.cancel();
            true
        })
    }

    /// The answer ended: forget it, unless a newer one took its place. `true` when it was
    /// still the conversation's latest here (so no newer answer took over its place).
    pub(crate) fn done(&self, running: &Running) -> bool {
        let mut map = self.lock();
        let latest = map
            .get(&running.conversation)
            .is_some_and(|(n, _)| *n == running.number);
        if latest {
            map.remove(&running.conversation);
        }
        latest
    }
}

impl std::fmt::Debug for ChatRuntime {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ChatRuntime")
            .field("running", &self.lock().len())
            .field("search", &self.search.as_ref().map(|s| s.name().to_owned()))
            .field("code", &self.code)
            .finish_non_exhaustive()
    }
}

/// 403 `feature_disabled` with `param` = the flag unless it is on.
pub(crate) fn require(on: bool, flag: &'static str) -> Result<(), ApiError> {
    if on {
        Ok(())
    } else {
        Err(ApiError::new(ErrorCode::FeatureDisabled).param(flag))
    }
}

/// A JWT caller with `features.web_chat_ui` on (and maintenance and email checks).
pub(crate) fn chat_caller(state: &AppState, caller: &Caller) -> Result<EvalContext, ApiError> {
    caller.jwt()?;
    let who = crate::v1::admit_caller(state, caller)?;
    require(
        state.flags.features_web_chat_ui(&EvalContext::default()),
        "features.web_chat_ui",
    )?;
    Ok(who)
}

/// Trimmed text without control characters (line breaks allowed when `multiline`), at most
/// `max` characters.
pub(crate) fn text(
    value: &str,
    max: usize,
    multiline: bool,
    param: &'static str,
) -> Result<String, ApiError> {
    let value = value.trim();
    let bad = value
        .chars()
        .any(|c| c.is_control() && !(multiline && matches!(c, '\n' | '\t' | '\r')));
    if bad || value.chars().count() > max {
        return Err(ApiError::new(ErrorCode::InvalidBody)
            .param(param)
            .message(format!(
                "`{param}` must be at most {max} characters, without control characters."
            )));
    }
    Ok(value.to_owned())
}

/// The chat routes.
pub fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/v1/conversations",
            get(conversations::list)
                .post(conversations::create)
                .delete(conversations::delete_all),
        )
        .route(
            "/v1/conversations/{conversation_id}",
            get(conversations::get)
                .patch(conversations::update)
                .delete(conversations::remove),
        )
        .route(
            "/v1/conversations/{conversation_id}/messages",
            post(answer::send),
        )
        .route(
            "/v1/conversations/{conversation_id}/messages/{message_id}/regenerate",
            post(answer::regenerate),
        )
        .route(
            "/v1/conversations/{conversation_id}/stop",
            post(answer::stop),
        )
        .route(
            "/v1/conversations/{conversation_id}/export",
            get(conversations::export),
        )
        .route(
            "/v1/conversations/{conversation_id}/artifacts",
            get(conversations::artifacts),
        )
        .route(
            "/v1/conversations/{conversation_id}/shares",
            get(shares::list).post(shares::create),
        )
        .route("/v1/shares/{share_id}", delete(shares::revoke))
        .route("/public/shares/{token}", get(shares::open))
        .route("/v1/projects", get(projects::list).post(projects::create))
        .route(
            "/v1/projects/{project_id}",
            get(projects::get)
                .patch(projects::update)
                .delete(projects::remove),
        )
        .route("/v1/projects/{project_id}/files", post(projects::add_file))
        .route(
            "/v1/projects/{project_id}/files/{file_id}",
            delete(projects::remove_file),
        )
        .route(
            "/v1/me/memory",
            get(me::memory).post(me::remember).delete(me::forget_all),
        )
        .route("/v1/me/memory/{memory_id}", delete(me::forget))
        .route(
            "/v1/conversations/{conversation_id}/tool-calls/{call_id}/approval",
            post(answer::approve),
        )
        .route(
            "/v1/me/chat-settings",
            get(me::settings).patch(me::update_settings),
        )
}
