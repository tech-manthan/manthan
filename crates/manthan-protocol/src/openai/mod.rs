//! OpenAI-compatible wire types for `/v1/chat/completions`, `/v1/completions`,
//! `/v1/embeddings` and `/v1/models` (`docs/specs/api.md`).
//!
//! Shapes follow the OpenAI API reference (checked 2026-12-19). Every object keeps unknown fields
//! in `extra`.

pub mod chat;
pub mod common;
pub mod completions;
pub mod embeddings;
pub mod models;

pub use chat::*;
pub use common::*;
pub use completions::*;
pub use embeddings::*;
pub use models::*;
