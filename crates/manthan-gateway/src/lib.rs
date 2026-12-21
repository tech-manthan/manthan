//! axum routes, middleware and SSE streaming for the HTTP API.
//!
//! [`AppState`] is everything a handler can reach; [`router`] is the whole API on it.

mod app;
pub mod authz;
pub mod body;
pub mod client_ip;
pub mod edge;
pub mod error;
pub mod health;
pub mod site;
mod state;
#[cfg(any(test, feature = "test-util"))]
pub mod testing;

pub use app::{ROUTES, router};
pub use error::ApiError;
pub use state::AppState;
