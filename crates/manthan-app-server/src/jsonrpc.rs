//! JSON-RPC 2.0 messages.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// A request id: a number or a string, echoed in the response.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(untagged)]
pub enum RequestId {
    /// Number.
    Number(i64),
    /// String.
    Text(String),
}

/// One message on the wire. `jsonrpc` is always `"2.0"`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Message {
    /// A call that wants an answer.
    Request {
        /// `"2.0"`.
        jsonrpc: Version,
        /// Id.
        id: RequestId,
        /// Method, e.g. `thread/start`.
        method: String,
        /// Params object.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        params: Option<Value>,
    },
    /// A successful answer.
    Response {
        /// `"2.0"`.
        jsonrpc: Version,
        /// The request's id.
        id: RequestId,
        /// Result.
        result: Value,
    },
    /// A failed answer.
    Error {
        /// `"2.0"`.
        jsonrpc: Version,
        /// The request's id (`null` when it could not be read).
        id: Option<RequestId>,
        /// The error.
        error: ErrorObject,
    },
    /// A message without an answer.
    Notification {
        /// `"2.0"`.
        jsonrpc: Version,
        /// Method, e.g. `thread/event`.
        method: String,
        /// Params object.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        params: Option<Value>,
    },
}

impl Message {
    /// A request.
    #[must_use]
    pub fn request(id: RequestId, method: &str, params: Value) -> Self {
        Self::Request {
            jsonrpc: Version,
            id,
            method: method.to_owned(),
            params: Some(params),
        }
    }

    /// A notification.
    #[must_use]
    pub fn notification(method: &str, params: Value) -> Self {
        Self::Notification {
            jsonrpc: Version,
            method: method.to_owned(),
            params: Some(params),
        }
    }

    /// A success response.
    #[must_use]
    pub fn response(id: RequestId, result: Value) -> Self {
        Self::Response {
            jsonrpc: Version,
            id,
            result,
        }
    }

    /// An error response.
    #[must_use]
    pub fn error(id: Option<RequestId>, error: ErrorObject) -> Self {
        Self::Error {
            jsonrpc: Version,
            id,
            error,
        }
    }
}

/// The `"2.0"` marker; anything else fails to parse.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Version;

impl Serialize for Version {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str("2.0")
    }
}

impl<'de> Deserialize<'de> for Version {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let v = String::deserialize(d)?;
        if v == "2.0" {
            Ok(Self)
        } else {
            Err(serde::de::Error::custom("jsonrpc must be \"2.0\""))
        }
    }
}

/// An error object.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ErrorObject {
    /// Code ([`ErrorCode`]).
    pub code: i64,
    /// Message for people.
    pub message: String,
    /// Details: `{"agent_code": "<AgentErrorCode>"}` for agent errors, other fields per code.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
}

/// The error codes: JSON-RPC's own, then the app-server's in the server range.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ErrorCode {
    /// The message is not JSON.
    ParseError,
    /// Not a valid request.
    InvalidRequest,
    /// No such method.
    MethodNotFound,
    /// Params do not match the method.
    InvalidParams,
    /// A bug.
    InternalError,
    /// A request other than `initialize` came first.
    NotInitialized,
    /// The client's major protocol version is not this server's.
    UnsupportedVersion,
    /// No such thread (or not open on this connection).
    ThreadNotFound,
    /// The operation needs no turn running (`rewind`, `thread/fork` of a running thread).
    TurnInProgress,
    /// The agent refused or failed; `data.agent_code` says why.
    AgentError,
    /// The server is shutting down, or the client fell too far behind.
    ShuttingDown,
    /// The client cancelled the request with `$/cancelRequest`.
    RequestCancelled,
}

impl ErrorCode {
    /// The number on the wire.
    #[must_use]
    pub const fn code(self) -> i64 {
        match self {
            Self::ParseError => -32700,
            Self::InvalidRequest => -32600,
            Self::MethodNotFound => -32601,
            Self::InvalidParams => -32602,
            Self::InternalError => -32603,
            Self::NotInitialized => -32001,
            Self::UnsupportedVersion => -32002,
            Self::ThreadNotFound => -32003,
            Self::TurnInProgress => -32004,
            Self::AgentError => -32005,
            Self::ShuttingDown => -32006,
            Self::RequestCancelled => -32800,
        }
    }

    /// An error object with this code.
    #[must_use]
    pub fn with(self, message: impl Into<String>) -> ErrorObject {
        ErrorObject {
            code: self.code(),
            message: message.into(),
            data: None,
        }
    }
}
