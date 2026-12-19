//! OpenAI-compatible wire types for `/v1/chat/completions`, `/v1/completions`,
//! `/v1/embeddings` and `/v1/models` (`docs/specs/api.md`).
//!
//! Shapes follow the OpenAI API reference (checked 2026-12-19). Responses keep unknown
//! fields in `extra` and pass them on. Requests keep unknown **top-level** fields in `extra`, which is
//! never serialized (see [`validate`]), and drop unknown nested fields.

pub mod chat;
pub mod common;
pub mod completions;
pub mod embeddings;
pub mod models;
pub mod validate;

pub use chat::*;
pub use common::*;
pub use completions::*;
pub use embeddings::*;
pub use models::*;
pub use validate::*;
