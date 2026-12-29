//! Provider-neutral chat request and stream event types.

use manthan_agent_protocol::{ToolCallId, ToolSpec, Usage};
use serde::{Deserialize, Serialize};

/// One chat call. The agent core builds it with a stable prefix (system, tools, memory first)
/// so prompt caches hit.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChatRequest {
    /// Model id as the provider names it.
    pub model: String,
    /// System prompt blocks, in order (system prompt, then memory files).
    pub system: Vec<String>,
    /// Conversation.
    pub messages: Vec<Message>,
    /// Tools the model may call.
    pub tools: Vec<ToolSpec>,
    /// Tool choice.
    pub tool_choice: ToolChoice,
    /// Output cap (`None`: the provider's or model's default).
    pub max_output_tokens: Option<u64>,
    /// Sampling temperature (`None`: provider default).
    pub temperature: Option<f32>,
    /// Reasoning effort for models that support it.
    pub reasoning: Option<ReasoningEffort>,
    /// Where the stable prefix ends, for providers with explicit cache breakpoints.
    pub cache_points: Vec<CachePoint>,
}

/// A cache breakpoint position (Anthropic allows up to four).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum CachePoint {
    /// After the tool definitions.
    Tools,
    /// After the last system block.
    System,
    /// After message `index` (0-based).
    Message {
        /// Message index.
        index: usize,
    },
}

/// Tool choice.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ToolChoice {
    /// The model decides.
    #[default]
    Auto,
    /// No tool calls.
    None,
    /// At least one tool call.
    Required,
}

/// Reasoning effort.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReasoningEffort {
    /// Little.
    Low,
    /// Some.
    Medium,
    /// Much.
    High,
}

/// Message role (system text goes in [`ChatRequest::system`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    /// User (also carries tool results).
    User,
    /// Assistant (text, reasoning, tool calls).
    Assistant,
}

/// A message.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Message {
    /// Role.
    pub role: Role,
    /// Content blocks in order.
    pub content: Vec<ContentBlock>,
}

/// A content block. OpenAI-format adapters map `tool_result` blocks to `tool` messages.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
#[non_exhaustive]
pub enum ContentBlock {
    /// Text.
    Text {
        /// The text.
        text: String,
    },
    /// Earlier reasoning, sent back where the provider requires it.
    Reasoning {
        /// Text.
        text: String,
        /// Provider signature, unchanged.
        signature: Option<String>,
    },
    /// A tool call the assistant made.
    ToolUse {
        /// Call id.
        id: ToolCallId,
        /// Tool name.
        name: String,
        /// Input object.
        input: serde_json::Value,
    },
    /// An image (user messages only). The agent core sends it only to a model with the
    /// `vision` capability; for others it sends a text description instead.
    Image {
        /// `image/png`, `image/jpeg`, `image/gif` or `image/webp`.
        media_type: String,
        /// Standard base64 with padding.
        data: String,
    },
    /// The result of a tool call.
    ToolResult {
        /// Call id.
        id: ToolCallId,
        /// Result text.
        content: String,
        /// The tool failed.
        is_error: bool,
    },
}

/// Normalised stream events. Tool calls stream as `ToolCallStart`, `ToolCallDelta`*,
/// `ToolCallEnd`, keyed by `index` (position in the response).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
#[non_exhaustive]
pub enum ProviderEvent {
    /// Assistant text.
    TextDelta {
        /// Appended text.
        text: String,
    },
    /// Reasoning text.
    ReasoningDelta {
        /// Appended text.
        text: String,
    },
    /// The reasoning block's signature (Anthropic), once complete.
    ReasoningSignature {
        /// Signature.
        signature: String,
    },
    /// A tool call starts.
    ToolCallStart {
        /// Position in the response.
        index: u32,
        /// Call id (made up by the adapter if the model sent none).
        id: ToolCallId,
        /// Tool name.
        name: String,
    },
    /// More of a tool call's JSON input.
    ToolCallDelta {
        /// Position in the response.
        index: u32,
        /// Appended JSON text.
        json: String,
    },
    /// A tool call's input is complete.
    ToolCallEnd {
        /// Position in the response.
        index: u32,
    },
    /// Usage, when the provider reports it (may come more than once; last wins).
    Usage {
        /// Usage.
        usage: Usage,
    },
    /// The response ended.
    Stop {
        /// Why.
        reason: StopReason,
    },
}

/// Why a response ended, normalised.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum StopReason {
    /// The model finished its answer.
    EndTurn,
    /// The model wants tool results.
    ToolUse,
    /// Hit `max_output_tokens`.
    MaxTokens,
    /// Hit a stop sequence.
    StopSequence,
    /// The provider filtered the output.
    ContentFilter,
    /// Anything else, as the provider named it.
    Other {
        /// Provider's reason.
        reason: String,
    },
}
