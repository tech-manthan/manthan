//! `GET /v1/models` and `GET /v1/models/{model}`.

use serde::{Deserialize, Serialize};

use crate::ExtraFields;

/// List of models.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ModelList {
    /// `list`.
    pub object: String,
    /// Models and aliases the caller may use.
    pub data: Vec<Model>,
}

/// A model entry.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Model {
    /// Model name or alias (what clients send as `model`).
    pub id: String,
    /// `model`.
    pub object: String,
    /// Unix seconds.
    pub created: i64,
    /// Owner shown to clients.
    pub owned_by: String,
    /// Manthan extension (ignored by SDKs).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manthan: Option<ModelExtension>,
    /// Unknown fields (e.g. OpenAI `shutdown_date`).
    #[serde(flatten)]
    #[cfg_attr(feature = "openapi", schema(ignore))]
    pub extra: ExtraFields,
}

/// `manthan` extension object on a model entry.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ModelExtension {
    /// Set when this entry is an alias.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alias_of: Option<String>,
    /// Capabilities (`chat`, `completions`, `embeddings`, `tools`, `vision`, `json_schema`, `reasoning`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub capabilities: Vec<String>,
    /// Effective context cap for the caller.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_context: Option<u32>,
    /// `ready` | `loading` | `unloaded` | `error`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
}
