//! The protocol's JSON Schema, built from the Rust types with `schemars`.
//!
//! One document (`sdk/agent/schema/app-server.v1.json`): `$defs` with every type a method
//! carries, `x-manthan-methods` (the method table: name, direction, kind, params and result
//! type), `x-manthan-error-codes` (name → code) and `x-manthan-protocol-version`. Enums that
//! may grow carry `"x-manthan-open": true`: clients must accept values they do not know.

use schemars::generate::SchemaSettings;
use schemars::{JsonSchema, SchemaGenerator};
use serde_json::{Map, Value, json};

use crate::jsonrpc::ErrorCode;
use crate::methods::{
    Ack, ApprovalRequestParams, ApprovalRequestResult, CancelParams, InitializeParams,
    InitializeResult, InputRequestParams, InputRequestResult, METHODS, ThreadForkParams,
    ThreadIdParams, ThreadListParams, ThreadListResult, ThreadOpParams, ThreadOpened,
    ThreadReadResult, ThreadResumeParams, ThreadStartParams, TurnInputParams,
};
use crate::{PROTOCOL_VERSION, RequestId};

/// Where the schema is published, relative to the repository root.
pub const SCHEMA_PATH: &str = "sdk/agent/schema/app-server.v1.json";

/// Every error code with its wire name.
pub const ERROR_CODES: &[(&str, ErrorCode)] = &[
    ("parse_error", ErrorCode::ParseError),
    ("invalid_request", ErrorCode::InvalidRequest),
    ("method_not_found", ErrorCode::MethodNotFound),
    ("invalid_params", ErrorCode::InvalidParams),
    ("internal_error", ErrorCode::InternalError),
    ("not_initialized", ErrorCode::NotInitialized),
    ("unsupported_version", ErrorCode::UnsupportedVersion),
    ("thread_not_found", ErrorCode::ThreadNotFound),
    ("turn_in_progress", ErrorCode::TurnInProgress),
    ("agent_error", ErrorCode::AgentError),
    ("shutting_down", ErrorCode::ShuttingDown),
    ("request_cancelled", ErrorCode::RequestCancelled),
];

fn add<T: JsonSchema>(generator: &mut SchemaGenerator) {
    let _ = generator.subschema_for::<T>();
}

/// The schema document.
#[must_use]
pub fn document() -> Value {
    let settings = SchemaSettings::draft2020_12().with(|s| {
        s.meta_schema = None;
    });
    let mut generator = SchemaGenerator::new(settings);
    add::<InitializeParams>(&mut generator);
    add::<InitializeResult>(&mut generator);
    add::<ThreadStartParams>(&mut generator);
    add::<ThreadResumeParams>(&mut generator);
    add::<ThreadForkParams>(&mut generator);
    add::<ThreadOpened>(&mut generator);
    add::<ThreadListParams>(&mut generator);
    add::<ThreadListResult>(&mut generator);
    add::<ThreadIdParams>(&mut generator);
    add::<ThreadReadResult>(&mut generator);
    add::<TurnInputParams>(&mut generator);
    add::<ThreadOpParams>(&mut generator);
    add::<CancelParams>(&mut generator);
    add::<RequestId>(&mut generator);
    add::<manthan_agent_protocol::EventEnvelope>(&mut generator);
    add::<ApprovalRequestParams>(&mut generator);
    add::<ApprovalRequestResult>(&mut generator);
    add::<InputRequestParams>(&mut generator);
    add::<InputRequestResult>(&mut generator);
    add::<Ack>(&mut generator);
    let defs: Map<String, Value> = generator
        .take_definitions(true)
        .into_iter()
        .collect::<std::collections::BTreeMap<_, _>>()
        .into_iter()
        .collect();
    let methods: Vec<Value> = METHODS
        .iter()
        .map(|m| serde_json::to_value(m).unwrap_or(Value::Null))
        .collect();
    let codes: Map<String, Value> = ERROR_CODES
        .iter()
        .map(|(name, code)| ((*name).to_owned(), json!(code.code())))
        .collect();
    json!({
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "title": "Manthan app-server protocol",
        "description": "JSON-RPC 2.0 methods and payloads of `manthan app-server` (docs/specs/app-server.md). Generated from the Rust types; do not edit.",
        "x-manthan-protocol-version": PROTOCOL_VERSION,
        "x-manthan-methods": methods,
        "x-manthan-error-codes": codes,
        "$defs": defs,
    })
}

/// The document as committed: pretty JSON with a final newline.
#[must_use]
pub fn document_text() -> String {
    let mut text = serde_json::to_string_pretty(&document()).unwrap_or_default();
    text.push('\n');
    text
}
