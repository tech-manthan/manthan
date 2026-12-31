//! Repair of run-on tool-call arguments.
//!
//! Small models sometimes close a string argument with the wrong quote (`”`) or with an
//! escaped one, so the arguments that follow end up inside that string:
//! `{"path": "src\", \"output_mode\": \"count\""}`. The tool then fails ("src", ... does not
//! exist) and the model, seeing its own call in the history, tends to repeat it. Splitting such
//! a string back into its arguments, before the call is recorded, ends that loop.
//!
//! A string is split only when the part after the stray quote is `, "<name>": ...` with names
//! the tool declares and the call does not already have, and that part parses as JSON; or when
//! the quote is a curly one and nothing but a comma follows it. Anything else is left as the
//! model wrote it.

use serde_json::{Map, Value};

/// Quote characters a model may close a string with.
const QUOTES: [char; 3] = ['"', '\u{201d}', '\u{201c}'];

/// The property names of a tool's input schema.
pub(crate) fn params(schema: &Value) -> Vec<String> {
    schema
        .get("properties")
        .and_then(Value::as_object)
        .map(|p| p.keys().cloned().collect())
        .unwrap_or_default()
}

/// Splits run-on string arguments of `input` back into separate arguments. Returns whether
/// anything changed.
pub(crate) fn repair(input: &mut Value, params: &[String]) -> bool {
    let Some(object) = input.as_object_mut() else {
        return false;
    };
    let mut changed = false;
    let keys: Vec<String> = object.keys().cloned().collect();
    for key in keys {
        let Some(Value::String(text)) = object.get(&key) else {
            continue;
        };
        let Some((head, extra)) = split(text, params, object) else {
            continue;
        };
        object.insert(key, Value::String(head));
        object.extend(extra);
        changed = true;
    }
    changed
}

/// The string before the stray quote and the arguments after it, if `text` is a run-on.
fn split(
    text: &str,
    params: &[String],
    present: &Map<String, Value>,
) -> Option<(String, Map<String, Value>)> {
    let at = text.find(QUOTES)?;
    let head = &text[..at];
    let quote = text[at..].chars().next()?;
    let rest = text[at + quote.len_utf8()..].trim_start();
    let rest = rest.strip_prefix(',')?.trim_start();
    if rest.is_empty() {
        // Only a curly quote, which never closes a JSON string; `x", ` can be real text.
        return (quote != '"').then(|| (head.to_owned(), Map::new()));
    }
    let extra = parse_tail(rest)?;
    let known = extra
        .keys()
        .all(|k| params.iter().any(|p| p == k) && !present.contains_key(k));
    (known && !extra.is_empty()).then(|| (head.to_owned(), extra))
}

/// `"<name>": <value>, ...` as an object; a missing closing quote at the end is allowed.
fn parse_tail(rest: &str) -> Option<Map<String, Value>> {
    if !rest.starts_with('"') {
        return None;
    }
    let try_parse = |body: &str| match serde_json::from_str::<Value>(&format!("{{{body}}}")) {
        Ok(Value::Object(map)) => Some(map),
        _ => None,
    };
    try_parse(rest).or_else(|| try_parse(&format!("{rest}\"")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn grep_params() -> Vec<String> {
        params(&json!({"type": "object", "properties": {
            "pattern": {}, "path": {}, "case_insensitive": {}, "output_mode": {}, "glob": {}
        }}))
    }

    #[test]
    fn a_curly_quote_and_a_trailing_comma_are_dropped() {
        let mut input = json!({"pattern": "TODO", "path": "src\u{201d}, "});
        assert!(repair(&mut input, &grep_params()));
        assert_eq!(input, json!({"pattern": "TODO", "path": "src"}));
    }

    #[test]
    fn arguments_inside_a_string_are_taken_out() {
        let mut input = json!({
            "pattern": "TODO",
            "path": "src\", \"case_insensitive\": true, \"output_mode\": \"count\""
        });
        assert!(repair(&mut input, &grep_params()));
        assert_eq!(
            input,
            json!({"pattern": "TODO", "path": "src", "case_insensitive": true, "output_mode": "count"})
        );
        // A closing quote the model left out.
        let mut input = json!({"pattern": "TODO", "path": "src\", \"glob\": \"**/*.rs"});
        assert!(repair(&mut input, &grep_params()));
        assert_eq!(
            input,
            json!({"pattern": "TODO", "path": "src", "glob": "**/*.rs"})
        );
    }

    #[test]
    fn ordinary_strings_are_left_alone() {
        let edit = params(&json!({"properties": {"path": {}, "old_string": {}, "new_string": {}}}));
        for input in [
            json!({"path": "a.py", "new_string": "print(\"a\", \"b\")"}),
            // An unknown name after the quote.
            json!({"path": "a.json", "new_string": "x\", \"other\": 1"}),
            // A name the call already has.
            json!({"path": "a.py", "new_string": "x\", \"path\": \"b.py\""}),
            // Not JSON after the comma.
            json!({"path": "a.py", "new_string": "x\", \"old_string\": oops"}),
            json!({"path": "plain", "new_string": "no quotes at all"}),
            // A straight quote and a comma at the end can be real text.
            json!({"path": "a.py", "new_string": "say\", "}),
        ] {
            let mut repaired = input.clone();
            assert!(!repair(&mut repaired, &edit), "{input}");
            assert_eq!(repaired, input);
        }
        assert!(!repair(&mut json!("not an object"), &edit));
    }
}
