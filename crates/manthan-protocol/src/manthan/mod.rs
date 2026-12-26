//! Manthan's own JSON API bodies: `/auth/*`, `/v1/me*`, `/v1/flags`, `/admin/*`, `/public/info`, health
//! (`docs/specs/api.md`), and the contracts of sign-in methods, organisations, SCIM, the web
//! chat, workers and reports (`docs/specs/server-v1.md`). Timestamps are Unix seconds; durations
//! are flag-syntax strings (`"7d"`).

pub mod admin;
pub mod auth;
pub mod chat;
pub mod cluster;
pub mod common;
pub mod connectors;
pub mod flags;
pub mod me;
pub mod orgs;
pub mod public;
pub mod reports;
pub mod scim;
pub mod signin;

pub use common::*;
