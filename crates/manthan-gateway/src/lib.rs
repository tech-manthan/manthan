//! axum routes, middleware and SSE streaming for the HTTP API.
//!
//! [`AppState`] is everything a handler can reach; [`router`] is the whole API on it.

pub mod account;
pub mod admin;
pub mod admin_catalog;
pub mod admin_flags;
pub mod admin_models;
pub mod agent_policy;
pub mod agent_search;
mod app;
pub mod auth_routes;
pub mod authz;
pub mod body;
pub mod chat;
pub mod chat_ui;
pub mod checks;
pub mod client_ip;
pub mod cluster;
pub mod connectors;
pub mod docs;
pub mod edge;
pub mod error;
mod events;
pub mod extra_apis;
pub mod files_api;
pub mod health;
mod images;
pub mod me;
pub mod messages_api;
pub mod moderation;
pub mod openapi;
pub mod orgs;
pub mod planned;
pub mod public;
pub mod reports;
pub mod responses_api;
pub mod scim;
pub mod server;
pub mod signin_routes;
pub mod site;
pub mod sse;
mod state;
#[cfg(any(test, feature = "test-util"))]
pub mod testing;
pub mod ui;
pub mod upload;
pub mod usage;
pub mod v1;
pub mod workers;

pub use app::{ROUTES, router};
pub use error::ApiError;
pub use state::AppState;
