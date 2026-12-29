//! Questions the agent asks the user: from the `ask_user` tool, or an MCP server's elicitation
//! request. Both look the same to clients: an [`InputRequest`] event and an
//! [`crate::Op::ProvideInput`] answer.

use serde::{Deserialize, Serialize};

use crate::ids::{InputRequestId, ToolCallId, TurnId};

/// Who asks.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schema", schemars(extend("x-manthan-open" = true)))]
#[serde(tag = "type", rename_all = "snake_case")]
#[non_exhaustive]
pub enum InputSource {
    /// The model, through the `ask_user` tool.
    AskUser {
        /// The tool call waiting for the answer.
        call_id: ToolCallId,
    },
    /// An MCP server (`elicitation/create`).
    McpElicitation {
        /// The server's name from the MCP config.
        server: String,
    },
}

/// A question waiting for the user.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct InputRequest {
    /// Id the answer refers to.
    pub id: InputRequestId,
    /// Turn it belongs to.
    pub turn_id: TurnId,
    /// Who asks.
    pub source: InputSource,
    /// The question, as written by the model or the server.
    pub message: String,
    /// Choices to offer, if the question has fixed answers (the user may still type text
    /// unless `schema` forbids it).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<String>,
    /// JSON Schema of the answer object (MCP elicitation: a flat object of primitive
    /// properties). `None`: a free-text answer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schema: Option<serde_json::Value>,
}

/// The user's answer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum InputResponse {
    /// Answered. For a free-text question `content` is a JSON string; with a schema, an
    /// object that matches it.
    Accept {
        /// The answer.
        content: serde_json::Value,
    },
    /// Refused to answer.
    Decline,
    /// Dismissed without a choice.
    Cancel,
}
