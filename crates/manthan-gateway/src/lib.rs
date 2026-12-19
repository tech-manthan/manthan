//! axum routes, middleware and SSE streaming for the HTTP API.
//!
//! [`AppState`] is everything a handler can reach. Workstream 1.F builds the routes on it.

mod state;
#[cfg(any(test, feature = "test-util"))]
pub mod testing;

pub use state::AppState;
