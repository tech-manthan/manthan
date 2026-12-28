//! The app-server: the agent over JSON-RPC 2.0.
//!
//! [`jsonrpc`] has the envelope, [`methods`] every method with its params and result,
//! [`transport`] the framing (one JSON message per line on stdio and sockets, one per text
//! frame on WebSocket), [`server`] the loop that binds them to an `Agent`, and [`listen`] the
//! listeners (`stdio`, `ws://`, `unix:`, `pipe:`). With the `schema` feature, [`schema`] builds
//! the JSON Schema and [`codegen`] the TypeScript, Kotlin and Python types from it.
//!
//! Contract: `docs/specs/app-server.md`.

pub mod approvals;
#[cfg(feature = "schema")]
pub mod codegen;
pub mod history;
pub mod jsonrpc;
pub mod listen;
pub mod methods;
#[cfg(feature = "schema")]
pub mod schema;
pub mod server;
#[cfg(any(test, feature = "test-util"))]
pub mod testing;
pub mod transport;

/// The protocol version this crate speaks. Additive changes raise the minor number; a client
/// and server with the same major number work together.
pub const PROTOCOL_VERSION: &str = "1.0";

pub use approvals::ClientApprovals;
pub use jsonrpc::{ErrorCode, ErrorObject, Message, RequestId};
pub use listen::{Listen, ListenError};
pub use server::{AppServer, AppServerDeps, Limits, ThreadDefaults};
pub use transport::{Connection, LineConnection, TransportError};
