//! Manthan's own JSON API bodies: `/auth/*`, `/v1/me*`, `/v1/flags`, `/admin/*`, `/public/info`, health
//! (`docs/specs/api.md`). Timestamps are Unix seconds; durations are flag-syntax strings
//! (`"7d"`).

pub mod admin;
pub mod auth;
pub mod common;
pub mod flags;
pub mod me;
pub mod public;

pub use common::*;
