//! The app-server: the agent over JSON-RPC 2.0.
//!
//! [`jsonrpc`] has the envelope, [`methods`] every method with its params and result, and
//! [`transport`] the framing (one JSON message per line on stdio and sockets, one per text
//! frame on WebSocket). The server loop that binds these to an `Agent` is built against this
//! contract.
//!
//! Contract: `docs/specs/app-server.md`.

pub mod jsonrpc;
pub mod methods;
#[cfg(any(test, feature = "test-util"))]
pub mod testing;
pub mod transport;

/// The protocol version this crate speaks. Additive changes raise the minor number; a client
/// and server with the same major number work together.
pub const PROTOCOL_VERSION: &str = "1.0";

pub use jsonrpc::{ErrorCode, ErrorObject, Message, RequestId};
pub use transport::{Connection, TransportError};

/// Dependencies the server loop, WebSocket listener and schema export will use (ADR-0022),
/// held until then.
mod reserved_deps {
    use axum as _;
    use futures as _;
    use manthan_agent_core as _;
    use schemars as _;
    use tracing as _;
}
