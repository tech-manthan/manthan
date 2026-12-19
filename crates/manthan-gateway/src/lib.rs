//! axum routes, middleware and SSE streaming for the HTTP API.
//!
//! [`AppState`] is everything a handler can reach. Workstream 1.F builds the routes on it.

mod state;
#[cfg(test)]
mod testing;

pub use state::AppState;
