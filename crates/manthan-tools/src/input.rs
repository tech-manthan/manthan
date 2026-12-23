//! Input parsing and JSON Schemas for the built-in tools.

use schemars::JsonSchema;
use serde::de::DeserializeOwned;

use crate::ToolError;

/// Parses a tool input, turning serde's message into one the model can act on.
pub fn parse<T: DeserializeOwned>(tool: &str, input: &serde_json::Value) -> Result<T, ToolError> {
    serde_json::from_value(input.clone())
        .map_err(|e| ToolError::InvalidInput(format!("{tool}: {e}")))
}

/// The JSON Schema of `T` as a plain object schema (no `$schema` or `title` keys).
pub fn schema<T: JsonSchema>() -> serde_json::Value {
    let mut value = serde_json::to_value(schemars::schema_for!(T)).unwrap_or_default();
    if let Some(obj) = value.as_object_mut() {
        obj.remove("$schema");
        obj.remove("title");
    }
    value
}
