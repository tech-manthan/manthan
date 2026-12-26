//! The Backend trait, the llama-server sidecar manager and a mock backend for tests.
//!
//! The traits are the contract of `docs/specs/interfaces.md` § Backends. This crate implements
//! the llama-server and OpenAI-compatible backends and the manager. [`MockBackend`] is complete: it
//! also serves models configured with `backend = "mock"`.

mod args;
mod backend;
mod body;
mod client;
mod extra;
mod files;
mod http;
mod log;
mod manager;
mod mock;
mod pool;
mod process;
pub mod routing;
mod sidecar;
mod sidecar_manager;
mod sse;
#[cfg(feature = "test-util")]
pub mod testing;
pub mod think;
pub mod tool_calls;

pub use args::{
    validate_env_passthrough, validate_extra_args, validate_gpu_args, validate_whisper_args,
};
pub use backend::{
    Backend, BackendError, BackendHealth, BackendRequestCtx, Capacity, TranscriptionJob,
};
pub use files::{ModelFileError, check_model_path, resolve_model_path};
pub use http::{LlamaServerBackend, OpenAiCompatBackend, WhisperBackend, backend_http_client};
pub use manager::ModelManager;
pub use mock::{MockBackend, MockBehaviour, MockFailure, MockToolCall};
pub use pool::{
    AFFINITY_PREFIX_BYTES, WorkerDirectory, WorkerPool, WorkerReport, WorkerView, chat_prefix,
    retryable,
};
pub use sidecar::{Engine, SidecarLaunch, SidecarSpec, SidecarSpecError};
pub use sidecar_manager::{ManagerError, SidecarManager};
