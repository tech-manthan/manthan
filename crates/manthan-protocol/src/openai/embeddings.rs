//! `POST /v1/embeddings`.

use serde::{Deserialize, Serialize};

use super::common::TextOrTokens;
use crate::{ExtraFields, bounded};

open_enum! {
    /// `encoding_format`.
    pub enum EncodingFormat {
        /// JSON array of floats (default).
        Float => "float",
        /// Base64 of little-endian f32 values.
        Base64 => "base64",
    }
}

/// Embeddings request.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(remote = "Self")]
pub struct EmbeddingRequest {
    /// Model name or alias.
    pub model: String,
    /// Inputs (at most 2048).
    pub input: TextOrTokens,
    /// Output encoding.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub encoding_format: Option<EncodingFormat>,
    /// Output dimensions (only for models that support it).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dimensions: Option<u32>,
    /// End-user identifier.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user: Option<String>,
    /// Unknown fields. **Never serialized** (R1-2): the only way to the backend is
    /// `backend_params()`, which applies the allow-list and checks values.
    #[serde(skip)]
    #[cfg_attr(feature = "openapi", schema(ignore))]
    pub extra: ExtraFields,
}

bounded::request_body!(EmbeddingRequest);

/// Embeddings response.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct EmbeddingResponse {
    /// `list`.
    pub object: String,
    /// One embedding per input.
    pub data: Vec<Embedding>,
    /// Resolved model name.
    pub model: String,
    /// Token usage.
    pub usage: EmbeddingUsage,
    /// Unknown fields.
    #[serde(flatten)]
    #[cfg_attr(feature = "openapi", schema(ignore))]
    pub extra: ExtraFields,
}

/// One embedding.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Embedding {
    /// `embedding`.
    pub object: String,
    /// Index of the input.
    pub index: u32,
    /// The vector.
    pub embedding: EmbeddingVector,
    /// Unknown fields.
    #[serde(flatten)]
    #[cfg_attr(feature = "openapi", schema(ignore))]
    pub extra: ExtraFields,
}

/// Vector as floats or base64.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(untagged)]
pub enum EmbeddingVector {
    /// `encoding_format: float`. `f64` so backend/OpenAI digits pass through unchanged
    /// (real samples carry more digits than `f32` holds).
    Float(Vec<f64>),
    /// `encoding_format: base64`.
    Base64(String),
}

/// Embeddings usage.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct EmbeddingUsage {
    /// Input tokens.
    pub prompt_tokens: u64,
    /// Same as `prompt_tokens`.
    pub total_tokens: u64,
    /// Unknown fields.
    #[serde(flatten)]
    #[cfg_attr(feature = "openapi", schema(ignore))]
    pub extra: ExtraFields,
}
