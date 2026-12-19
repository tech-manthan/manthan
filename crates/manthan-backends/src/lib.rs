//! The Backend trait, the llama-server sidecar manager and a mock backend for tests.
//!
//! The traits are the contract of `docs/specs/interfaces.md` § Backends. Workstream 1.D implements
//! the llama-server and OpenAI-compatible backends and the manager. [`MockBackend`] is complete: it
//! also serves models configured with `backend = "mock"`.

mod backend;
mod manager;
mod mock;
mod sidecar;
#[cfg(feature = "test-util")]
pub mod testing;

pub use backend::{Backend, BackendError, BackendHealth, BackendRequestCtx, Capacity};
pub use manager::ModelManager;
pub use mock::{MockBackend, MockBehaviour, MockFailure, MockToolCall};
pub use sidecar::{SidecarSpec, validate_env_passthrough, validate_extra_args};
