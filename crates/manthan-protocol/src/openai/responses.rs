//! `POST /v1/responses`, `GET`/`DELETE /v1/responses/{response_id}`: the OpenAI Responses
//! shape, translated to chat completions inside the server (`docs/specs/server-v1.md`
//! § Responses API). Input and output items stay JSON here; the translation checks them.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Create a response.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct CreateResponse {
    /// Model name or alias.
    pub model: String,
    /// A string, or input items (`message`, `function_call_output`, ...).
    pub input: Value,
    /// System instructions.
    #[serde(default)]
    pub instructions: Option<String>,
    /// Continue from a stored response (`resp_…`) of the same caller.
    #[serde(default)]
    pub previous_response_id: Option<String>,
    /// Keep it for `previous_response_id` and `GET` (default `true`; kept for
    /// `api.responses.store_ttl`).
    #[serde(default)]
    pub store: Option<bool>,
    /// Stream [`ResponseStreamEvent`]s.
    #[serde(default)]
    pub stream: Option<bool>,
    /// Function tools.
    #[serde(default)]
    pub tools: Option<Value>,
    /// `auto`, `none`, `required` or a function.
    #[serde(default)]
    pub tool_choice: Option<Value>,
    /// Output cap.
    #[serde(default)]
    pub max_output_tokens: Option<u32>,
    /// Sampling.
    #[serde(default)]
    pub temperature: Option<f32>,
    /// Sampling.
    #[serde(default)]
    pub top_p: Option<f32>,
    /// `text.format` for structured output.
    #[serde(default)]
    pub text: Option<Value>,
    /// Up to 16 string pairs, stored with the response.
    #[serde(default)]
    pub metadata: Option<Value>,
}

/// Token use.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ResponseUsage {
    /// Prompt.
    pub input_tokens: u64,
    /// Answer.
    pub output_tokens: u64,
    /// Sum.
    pub total_tokens: u64,
}

/// A response.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ResponseObject {
    /// `resp_…`.
    pub id: String,
    /// Always `response`.
    pub object: String,
    /// Unix seconds.
    pub created_at: i64,
    /// `completed`, `in_progress`, `incomplete` or `failed`.
    pub status: String,
    /// Public model name.
    pub model: String,
    /// Output items (`message`, `function_call`, `reasoning`).
    pub output: Vec<Value>,
    /// The request's previous response.
    #[serde(default)]
    pub previous_response_id: Option<String>,
    /// Why it is incomplete (`max_output_tokens`, ...).
    #[serde(default)]
    pub incomplete_details: Option<Value>,
    /// For `failed`: `{code, message}`.
    #[serde(default)]
    pub error: Option<Value>,
    /// Usage.
    #[serde(default)]
    pub usage: Option<ResponseUsage>,
    /// Metadata.
    #[serde(default)]
    pub metadata: Option<Value>,
}

/// A streamed event (`event: <type>`, then this JSON with `type` and `sequence_number`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ResponseStreamEvent {
    /// `response.created`, `response.output_text.delta`, `response.completed`, ...
    #[serde(rename = "type")]
    pub kind: String,
    /// From 0.
    pub sequence_number: u64,
    /// The rest of the event, as OpenAI defines it for `type`.
    #[serde(flatten)]
    #[cfg_attr(feature = "openapi", schema(value_type = Object))]
    pub data: serde_json::Map<String, Value>,
}

/// `DELETE /v1/responses/{response_id}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ResponseDeleted {
    /// The response.
    pub id: String,
    /// Always `response`.
    pub object: String,
    /// Always `true`.
    pub deleted: bool,
}
