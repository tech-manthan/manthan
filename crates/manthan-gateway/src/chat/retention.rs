//! `chat.retention`: chats not changed for that long are deleted, with their messages,
//! artifacts and links. One pass is one call, so a cluster can let one node run it.

use std::time::Duration;

use manthan_flags::{EvalContext, FlagsExt as _};
use manthan_protocol::time::UnixMillis;

use crate::AppState;

/// One retention pass; returns how many chats went. Nothing happens while `chat.retention` is
/// 0 (chats are kept until their owner deletes them).
///
/// # Errors
/// The repository failed.
pub async fn sweep_once(state: &AppState) -> Result<u64, manthan_db::RepoError> {
    let keep = state.flags.chat_retention(&EvalContext::default());
    if keep.is_zero() {
        return Ok(0);
    }
    let now = state.clock.now();
    let keep = i64::try_from(keep.as_millis()).unwrap_or(i64::MAX);
    let before = UnixMillis(now.0.saturating_sub(keep));
    state.repos.chat.delete_older_than(before).await
}

/// One round of the chat's clean-up, for a job that runs on one server of a cluster at a time:
/// chats past `chat.retention`, then answers still `streaming` after `limits.request_timeout`.
pub async fn sweep_logged(state: &AppState) {
    match sweep_once(state).await {
        Ok(0) => {}
        Ok(n) => tracing::info!(deleted = n, "chats past their retention deleted"),
        Err(error) => tracing::warn!(%error, "chat retention sweep failed"),
    }
    let limit = state.flags.limits_request_timeout(&EvalContext::default());
    if let Err(error) = stop_stale_streams(state, limit).await {
        tracing::warn!(%error, "could not mark cut-off chat answers");
    }
}

/// Runs [`sweep_once`] every `every` until shutdown, and marks answers older than
/// `limits.request_timeout` that are still `streaming` as failed (their server stopped).
pub async fn sweep(state: AppState, every: Duration) {
    loop {
        tokio::select! {
            () = state.shutdown.cancelled() => return,
            () = tokio::time::sleep(every) => {}
        }
        match sweep_once(&state).await {
            Ok(0) => {}
            Ok(n) => tracing::info!(deleted = n, "chats past their retention deleted"),
            Err(error) => tracing::warn!(%error, "chat retention sweep failed"),
        }
        let limit = state.flags.limits_request_timeout(&EvalContext::default());
        if let Err(error) = stop_stale_streams(&state, limit).await {
            tracing::warn!(%error, "could not mark cut-off chat answers");
        }
    }
}

/// At startup: answers that were being written when the server stopped are marked failed
/// (`shutting_down`), so they do not look as if they were still coming. Answers started in the
/// last `grace` are left alone, for other servers of a cluster that are still writing them.
///
/// # Errors
/// The repository failed.
pub async fn stop_stale_streams(
    state: &AppState,
    grace: Duration,
) -> Result<u64, manthan_db::RepoError> {
    let now = state.clock.now();
    let grace = i64::try_from(grace.as_millis()).unwrap_or(i64::MAX);
    state
        .repos
        .chat
        .stop_stale_streams(UnixMillis(now.0.saturating_sub(grace)))
        .await
}
