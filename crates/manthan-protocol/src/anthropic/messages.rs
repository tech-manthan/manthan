//! `POST /v1/messages`.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// One turn.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct InputMessage {
    /// `user` or `assistant`.
    pub role: String,
    /// A string or content blocks (`text`, `image`, `tool_use`, `tool_result`).
    pub content: Value,
}

/// Messages request.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct MessagesRequest {
    /// Model name or alias of this server.
    pub model: String,
    /// Output cap (required by the API).
    pub max_tokens: u32,
    /// The conversation.
    pub messages: Vec<InputMessage>,
    /// A string or text blocks.
    #[serde(default)]
    pub system: Option<Value>,
    /// Stop strings.
    #[serde(default)]
    pub stop_sequences: Option<Vec<String>>,
    /// Stream [`MessagesStreamEvent`]s.
    #[serde(default)]
    pub stream: Option<bool>,
    /// Sampling.
    #[serde(default)]
    pub temperature: Option<f32>,
    /// Sampling.
    #[serde(default)]
    pub top_p: Option<f32>,
    /// Sampling.
    #[serde(default)]
    pub top_k: Option<u32>,
    /// Tools (`name`, `description`, `input_schema`).
    #[serde(default)]
    pub tools: Option<Value>,
    /// `auto`, `any`, `none` or a tool.
    #[serde(default)]
    pub tool_choice: Option<Value>,
    /// `{"user_id": …}`.
    #[serde(default)]
    pub metadata: Option<Value>,
}

/// Token use.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct MessagesUsage {
    /// Prompt.
    pub input_tokens: u64,
    /// Answer.
    pub output_tokens: u64,
}

/// Messages response.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct MessagesResponse {
    /// `msg_…` of this server.
    pub id: String,
    /// Always `message`.
    #[serde(rename = "type")]
    pub kind: String,
    /// Always `assistant`.
    pub role: String,
    /// Public model name.
    pub model: String,
    /// Content blocks (`text`, `tool_use`, `thinking`).
    pub content: Vec<Value>,
    /// `end_turn`, `max_tokens`, `stop_sequence` or `tool_use`.
    #[serde(default)]
    pub stop_reason: Option<String>,
    /// The stop string hit.
    #[serde(default)]
    pub stop_sequence: Option<String>,
    /// Usage.
    pub usage: MessagesUsage,
}

/// A streamed event (`event: <type>`): `message_start`, `content_block_start`,
/// `content_block_delta`, `content_block_stop`, `message_delta`, `message_stop`, `ping`, `error`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct MessagesStreamEvent {
    /// Event type.
    #[serde(rename = "type")]
    pub kind: String,
    /// The rest, as the Messages API defines it for `type`.
    #[serde(flatten)]
    #[cfg_attr(feature = "openapi", schema(value_type = Object))]
    pub data: serde_json::Map<String, Value>,
}

/// The inner error of [`MessagesError`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct MessagesErrorDetail {
    /// `invalid_request_error`, `authentication_error`, `permission_error`, `not_found_error`,
    /// `rate_limit_error`, `api_error`, `overloaded_error`.
    #[serde(rename = "type")]
    pub kind: String,
    /// Safe message.
    pub message: String,
}

/// The error body of `/v1/messages` (the Anthropic shape, so its SDKs parse it); the Manthan
/// error code is in the `x-manthan-error-code` header.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct MessagesError {
    /// Always `error`.
    #[serde(rename = "type")]
    pub kind: String,
    /// Detail.
    pub error: MessagesErrorDetail,
}
