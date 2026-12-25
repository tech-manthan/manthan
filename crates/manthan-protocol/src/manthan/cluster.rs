//! Inference workers and the cluster view: `/internal/workers/*`, `/admin/workers*`,
//! `/admin/cluster` (`docs/specs/server-v1.md` § Cluster mode and workers).

use serde::{Deserialize, Serialize};

use crate::ids::WorkerId;

wire_enum! {
    /// The engine a worker runs.
    pub enum WorkerEngine {
        /// llama.cpp `llama-server`.
        LlamaServer,
        /// vLLM.
        Vllm,
        /// SGLang.
        Sglang,
    }
}

wire_enum! {
    /// A worker's state.
    pub enum WorkerState {
        /// Takes requests.
        Ready,
        /// Finishes what it has, takes nothing new.
        Draining,
        /// Silent past `ops.workers.heartbeat_timeout`, or reported down.
        Down,
    }
}

/// `POST /internal/workers/register`, with the worker token as bearer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct RegisterWorker {
    /// Unique name.
    pub name: String,
    /// Engine.
    pub engine: WorkerEngine,
    /// Where the server reaches the worker's OpenAI-compatible API. Must match the allow-list in
    /// config `cluster.workers.allowed_base_urls`.
    pub base_url: String,
    /// Model names it serves (matched against the model registry).
    pub models: Vec<String>,
    /// Engine version, for the admin view.
    #[serde(default)]
    pub version: Option<String>,
    /// Requests it can run at once.
    #[serde(default)]
    pub max_concurrency: Option<u32>,
}

/// 200 from `POST /internal/workers/register`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct RegisteredWorker {
    /// `wrk_…`.
    pub worker_id: WorkerId,
    /// Send a heartbeat this often.
    pub heartbeat_interval_secs: u32,
}

/// `POST /internal/workers/heartbeat`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct WorkerHeartbeat {
    /// From registration.
    pub worker_id: WorkerId,
    /// The worker's own view.
    pub status: WorkerState,
    /// Models loaded now.
    pub models: Vec<String>,
    /// Requests running.
    pub active: u32,
    /// Requests waiting inside the engine.
    pub queued: u32,
    /// KV cache in use, 0–1, if the engine reports it.
    #[serde(default)]
    pub kv_cache_usage: Option<f64>,
    /// KV cache blocks in all, if the engine reports them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kv_blocks_total: Option<u64>,
    /// Free KV cache blocks: with `kv_block_size`, how many more prompt tokens fit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kv_blocks_free: Option<u64>,
    /// Tokens per KV cache block (16 when unset).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kv_block_size: Option<u32>,
    /// Requests it can run at once, if changed since registration.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_concurrency: Option<u32>,
    /// LoRA adapters loaded, by the name requests use.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub loras: Vec<String>,
}

/// A worker as admins see it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Worker {
    /// `wrk_…`.
    pub id: WorkerId,
    /// Always `worker`.
    pub object: String,
    /// Name.
    pub name: String,
    /// Engine.
    pub engine: WorkerEngine,
    /// Its API base URL.
    pub base_url: String,
    /// State.
    pub status: WorkerState,
    /// Models.
    pub models: Vec<String>,
    /// Requests running at the last heartbeat.
    pub active: u32,
    /// Requests waiting inside the engine at the last heartbeat.
    #[serde(default)]
    pub queued: u32,
    /// KV cache in use at the last heartbeat, 0–1.
    #[serde(default)]
    pub kv_cache_usage: Option<f64>,
    /// LoRA adapters loaded.
    #[serde(default)]
    pub loras: Vec<String>,
    /// Ready and heard from within `ops.workers.heartbeat_timeout`: gets requests.
    #[serde(default)]
    pub routable: bool,
    /// Engine version.
    #[serde(default)]
    pub version: Option<String>,
    /// Unix seconds.
    pub registered_at: i64,
    /// Unix seconds.
    #[serde(default)]
    pub last_seen_at: Option<i64>,
}

/// One server replica.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ClusterNode {
    /// Stable id of the replica (config `cluster.node_id` or generated at start).
    pub node_id: String,
    /// Server version.
    pub version: String,
    /// Unix seconds.
    pub last_seen_at: i64,
    /// Background jobs this replica leads (retention, budget alerts, worker sweeps, ...).
    pub leads: Vec<String>,
}

/// `GET /admin/cluster`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ClusterStatus {
    /// Always `cluster`.
    pub object: String,
    /// The replica that answered.
    pub node_id: String,
    /// `single` or `cluster`.
    pub mode: String,
    /// `memory` or `valkey`.
    pub shared_store: String,
    /// The shared store answers.
    pub shared_store_ok: bool,
    /// Replicas seen in the last minute.
    pub nodes: Vec<ClusterNode>,
}
