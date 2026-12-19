//! Hard ceilings enforced **while parsing** request bodies (red-team finding R1-1, T-DOS-01).
//!
//! A JSON body can need far more memory once parsed than it has bytes (`0,` becomes a 32-byte
//! value). The body-size flag alone therefore does not bound memory. These constants do; the
//! `limits.*` flags can only be stricter, and are checked after parsing.

/// `messages` entries per chat request (upper bound of the flag `limits.max_messages`).
pub const MAX_MESSAGES: usize = 10_000;
/// Content parts in one message.
pub const MAX_CONTENT_PARTS: usize = 256;
/// `tools` entries, and `tool_calls` entries in one message (upper bound of `limits.max_tools`).
pub const MAX_TOOLS: usize = 1000;
/// Unknown top-level fields kept in `extra`.
pub const MAX_EXTRA_FIELDS: usize = 64;
/// JSON values in **all** free-form parts of one request together (`extra` values, tool
/// `parameters`, `json_schema.schema`).
pub const MAX_FREE_FORM_VALUES: usize = 32_768;
/// Entries of `input` / `prompt` arrays.
pub const MAX_INPUTS: usize = 2048;
/// Token ids in one request, over all batches.
pub const MAX_TOKEN_IDS: usize = 1 << 20;
/// `stop` entries accepted by the parser (`validate()` then enforces OpenAI's 4).
pub const MAX_STOP: usize = 16;
/// `logit_bias` entries.
pub const MAX_LOGIT_BIAS: usize = 1024;
