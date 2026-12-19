//! Layered configuration: defaults → `manthan.toml` → `MANTHAN_*` env → CLI (ADR-0009).
//!
//! Phase 1.0 fixes the shared shapes: [`Secret`], flag-syntax durations and the typed config tree
//! ([`Config`]). Loading, validation and derived URLs are workstream 1.A. The key reference is
//! `docs/specs/config.md`.

pub mod duration;
pub mod schema;
mod secret;

pub use schema::*;
pub use secret::Secret;
