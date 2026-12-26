//! What the gateway needs from the other replicas of a cluster: `GET /admin/cluster`, and "stop"
//! on a web chat answer that another replica writes.
//!
//! The server plugs in a [`ClusterPeers`] ([`crate::AppState::cluster`]); without one (tests) the
//! gateway is one server on its own.

use std::time::Duration;

use async_trait::async_trait;
use axum::Json;
use axum::extract::State;
use manthan_protocol::manthan::cluster::ClusterStatus;
use uuid::Uuid;

use crate::AppState;
use crate::admin::Admin;

/// The other replicas, as far as this one can tell.
#[async_trait]
pub trait ClusterPeers: Send + Sync + 'static {
    /// The answer of `GET /admin/cluster`.
    async fn status(&self) -> ClusterStatus;

    /// This replica started writing an answer in `conversation`, for at most `ttl`: an answer
    /// another replica still writes there stops, as on one server.
    async fn answer_started(&self, conversation: Uuid, ttl: Duration) {
        let _ = (conversation, ttl);
    }

    /// This replica's answer in `conversation` ended.
    async fn answer_finished(&self, conversation: Uuid) {
        let _ = conversation;
    }

    /// Asks the replica writing an answer in `conversation` to stop it; `false` when no other
    /// replica writes one.
    async fn stop_answer(&self, conversation: Uuid) -> bool {
        let _ = conversation;
        false
    }
}

/// The status of a server without [`ClusterPeers`]: one replica, in-memory counters.
fn alone(state: &AppState) -> ClusterStatus {
    let node_id = if state.config.cluster.node_id.is_empty() {
        "local".to_owned()
    } else {
        state.config.cluster.node_id.clone()
    };
    ClusterStatus {
        object: "cluster".to_owned(),
        node_id: node_id.clone(),
        mode: "single".to_owned(),
        shared_store: "memory".to_owned(),
        shared_store_ok: true,
        nodes: vec![manthan_protocol::manthan::cluster::ClusterNode {
            node_id,
            version: env!("CARGO_PKG_VERSION").to_owned(),
            last_seen_at: state.clock.now().as_secs(),
            leads: Vec::new(),
        }],
    }
}

/// `GET /admin/cluster`: the replicas seen in the last minute with the jobs each leads, and
/// whether the shared store answers.
pub async fn status(State(state): State<AppState>, Admin(_caller): Admin) -> Json<ClusterStatus> {
    Json(match &state.cluster {
        Some(peers) => peers.status().await,
        None => alone(&state),
    })
}

/// Tells the other replicas that an answer starts here (in the background).
pub(crate) fn answer_started(state: &AppState, conversation: Uuid, ttl: Duration) {
    if let Some(peers) = state.cluster.clone() {
        tokio::spawn(async move { peers.answer_started(conversation, ttl).await });
    }
}

/// Tells the other replicas that the answer here ended (in the background).
pub(crate) fn answer_finished(state: &AppState, conversation: Uuid) {
    if let Some(peers) = state.cluster.clone() {
        tokio::spawn(async move { peers.answer_finished(conversation).await });
    }
}

/// Stops the answer being written in `conversation`, here or on another replica.
pub(crate) async fn stop_answer(state: &AppState, conversation: Uuid) -> bool {
    if state.chat.stop(conversation) {
        return true;
    }
    match &state.cluster {
        Some(peers) => peers.stop_answer(conversation).await,
        None => false,
    }
}
