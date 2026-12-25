//! Anthropic-compatible wire types: `POST /v1/messages` (`docs/specs/server-v1.md`
//! § Messages API). Shapes follow the Anthropic Messages API; content blocks stay JSON here and
//! are checked when they are translated to chat completions.

pub mod messages;

pub use messages::*;
