//! `POST /v1/rerank`: scores documents against a query with a reranker model (the shape used by
//! Jina, Cohere v2 and llama.cpp's `/v1/rerank`).

use serde::{Deserialize, Serialize};

/// Rerank request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct RerankRequest {
    /// A model with the `rerank` capability.
    pub model: String,
    /// The query.
    pub query: String,
    /// Texts to score (at most 1000).
    pub documents: Vec<String>,
    /// Return only the best `top_n` (default all).
    #[serde(default)]
    pub top_n: Option<u32>,
    /// Include the text in each result (default `false`).
    #[serde(default)]
    pub return_documents: Option<bool>,
}

/// The text of a scored document.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct RerankDocument {
    /// Text.
    pub text: String,
}

/// One scored document.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct RerankResult {
    /// Position in `documents`.
    pub index: u32,
    /// Higher is more relevant.
    pub relevance_score: f64,
    /// With `return_documents`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub document: Option<RerankDocument>,
}

/// Token use of a rerank.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct RerankUsage {
    /// Tokens read.
    pub total_tokens: u64,
}

/// Rerank response, best first.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct RerankResponse {
    /// `rerank-…`.
    pub id: String,
    /// Public model name.
    pub model: String,
    /// Results.
    pub results: Vec<RerankResult>,
    /// Usage.
    pub usage: RerankUsage,
}
