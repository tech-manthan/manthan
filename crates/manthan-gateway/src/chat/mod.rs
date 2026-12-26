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
mod me;
mod projects;
mod retention;
mod shares;
pub mod tools;
mod views;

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
        }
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

    /// Settings from the server config.
    #[must_use]
    pub fn from_config(config: &manthan_config::Config) -> Self {
        let runtime = Self::new(FetchSettings::from_config(&config.chat));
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
            "/v1/me/chat-settings",
            get(me::settings).patch(me::update_settings),
        )
}
