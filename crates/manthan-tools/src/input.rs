//! Input parsing and JSON Schemas for the built-in tools.

use schemars::JsonSchema;
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::ToolError;

/// Parses a tool input, turning serde's message into one the model can act on.
pub fn parse<T: DeserializeOwned>(tool: &str, input: &Value) -> Result<T, ToolError> {
    serde_json::from_value(input.clone())
        .map_err(|e| ToolError::InvalidInput(format!("{tool}: {e}")))
}

/// The JSON Schema of `T`, simplified for small models and strict providers: no `$schema`,
/// `title`, top-level description, `format` or `default: null`, and optional fields typed
/// `"string"` rather than `["string", "null"]` (they are simply not `required`), nested types
/// inlined (no `$ref`), and unit enums as `{"type": "string", "enum": [...]}`.
pub fn schema<T: JsonSchema>() -> Value {
    let generator = schemars::generate::SchemaSettings::draft2020_12()
        .with(|s| s.inline_subschemas = true)
        .into_generator();
    let mut value = serde_json::to_value(generator.into_root_schema_for::<T>()).unwrap_or_default();
    if let Some(obj) = value.as_object_mut() {
        obj.remove("$schema");
        obj.remove("title");
        obj.remove("description");
    }
    simplify(&mut value);
    value
}

fn simplify(value: &mut Value) {
    match value {
        Value::Object(obj) => {
            obj.remove("format");
            if obj.get("default") == Some(&Value::Null) {
                obj.remove("default");
            }
            if let Some(Value::Array(types)) = obj.get("type") {
                let non_null: Vec<Value> = types
                    .iter()
                    .filter(|t| t.as_str() != Some("null"))
                    .cloned()
                    .collect();
                if non_null.len() == 1 {
                    obj.insert("type".to_owned(), non_null[0].clone());
                }
            }
            // `oneOf` of documented string constants: a plain enum.
            if let Some(Value::Array(variants)) = obj.get("oneOf") {
                let consts: Option<Vec<Value>> =
                    variants.iter().map(|v| v.get("const").cloned()).collect();
                if let Some(consts) = consts.filter(|c| c.iter().all(Value::is_string)) {
                    obj.remove("oneOf");
                    obj.insert("type".to_owned(), Value::from("string"));
                    obj.insert("enum".to_owned(), Value::Array(consts));
                }
            }
            for v in obj.values_mut() {
                simplify(v);
            }
        }
        Value::Array(items) => items.iter_mut().for_each(simplify),
        _ => {}
    }
}
