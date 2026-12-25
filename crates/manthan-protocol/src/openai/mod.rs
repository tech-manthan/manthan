//! OpenAI-compatible wire types for `/v1/chat/completions`, `/v1/completions`,
//! `/v1/embeddings` and `/v1/models` (`docs/specs/api.md`), and the contracts of `/v1/rerank`,
//! `/v1/audio/transcriptions`, `/v1/files` and `/v1/responses` (`docs/specs/server-v1.md`).
//!
//! Shapes follow the OpenAI API reference (checked 2026-12-19). Responses keep unknown
//! fields in `extra` and pass them on. Requests keep unknown **top-level** fields in `extra`, which is
//! never serialized (see [`validate`]), and drop unknown nested fields.

pub mod audio;
pub mod chat;
pub mod common;
pub mod completions;
pub mod embeddings;
pub mod files;
pub mod models;
pub mod rerank;
pub mod responses;
pub mod validate;

pub use chat::*;
pub use common::*;
pub use completions::*;
pub use embeddings::*;
pub use models::*;
pub use validate::*;
