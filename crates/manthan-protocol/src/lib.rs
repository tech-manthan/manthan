//! Shared wire types: OpenAI-compatible requests and responses, error bodies, public IDs, SSE
//! framing and the Manthan JSON API bodies.
//!
//! This crate holds **types only** (plus tiny encode/parse helpers and the shared `Clock`). It is the Rust form of the
//! contracts in `docs/specs/` (`api.md`, `streaming.md`, `errors.md`, `db-schema.md`).
//!
//! # Unknown fields
//! OpenAI-compatible types keep unknown JSON fields in an `extra` map (`#[serde(flatten)]`), so a
//! newer SDK's new parameters and a backend's additional response fields (for example
//! llama-server `timings`) are tolerated and round-trip unchanged. `null` and an absent field are
//! treated as equivalent for optional fields; fields that OpenAI always emits (`finish_reason`,
//! `logprobs`, assistant `content`, error `code`/`param`) are always serialized, as `null` when
//! empty. String enums that OpenAI may extend (finish reasons, error types, ...) are "open": an
//! unknown value is kept as `Other(String)` instead of failing.

// Docs name products (OpenAI, TypeID, UUIDv7, DeepSeek) that are not code identifiers.
#![allow(clippy::doc_markdown)]

#[macro_use]
mod macros;

pub mod error;
pub mod ids;
pub mod manthan;
pub mod openai;
pub mod sse;
pub mod time;

/// JSON object map used for unknown fields (`extra`).
pub type ExtraFields = serde_json::Map<String, serde_json::Value>;
