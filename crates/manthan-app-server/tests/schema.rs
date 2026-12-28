//! The published schema: the committed files are what the generator writes now, the schema
//! stays compatible with every released one, and every protocol fixture validates against it.

use std::path::{Path, PathBuf};

use manthan_app_server::codegen::{self, Model, RELEASED_DIR};
use manthan_app_server::schema::{SCHEMA_PATH, document};
use serde_json::{Map, Value, json};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

#[test]
fn committed_schema_and_types_are_current() {
    let files = codegen::files().unwrap();
    let stale = codegen::stale(&root(), &files);
    assert!(
        stale.is_empty(),
        "stale generated files {stale:?}: run `just app-server-schema` and commit the result"
    );
    assert_eq!(files.len(), 4);
}

#[test]
fn the_schema_stays_compatible_with_every_released_one() {
    let current = Model::from_schema(&document()).unwrap();
    let dir = root().join(RELEASED_DIR);
    let mut checked = 0;
    for entry in std::fs::read_dir(&dir).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        let released: Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        let old = Model::from_schema(&released).unwrap();
        let changes = codegen::breaking_changes(&old, &current);
        assert!(
            changes.is_empty(),
            "{} -> current: {changes:#?}",
            path.display()
        );
        checked += 1;
    }
    assert!(checked >= 1, "no released schema in {}", dir.display());
}

#[test]
fn every_method_names_known_types_and_ids_have_patterns() {
    let doc = document();
    let defs = doc["$defs"].as_object().unwrap();
    for m in doc["x-manthan-methods"].as_array().unwrap() {
        for key in ["params", "result"] {
            if let Some(name) = m[key].as_str() {
                assert!(defs.contains_key(name), "{m}");
            }
        }
    }
    for (name, prefix) in [
        ("ThreadId", "thr"),
        ("TurnId", "turn"),
        ("ItemId", "item"),
        ("ApprovalId", "apr"),
        ("InputRequestId", "inp"),
    ] {
        assert_eq!(
            defs[name]["pattern"],
            format!("^{prefix}_[0-9a-hjkmnp-tv-z]{{26}}$")
        );
    }
    assert_eq!(defs["Event"]["x-manthan-open"], true);
    assert_eq!(
        doc["x-manthan-protocol-version"],
        manthan_app_server::PROTOCOL_VERSION
    );
    assert_eq!(doc["x-manthan-error-codes"]["request_cancelled"], -32800);
    let committed: Value =
        serde_json::from_str(&std::fs::read_to_string(root().join(SCHEMA_PATH)).unwrap()).unwrap();
    assert_eq!(committed, doc);
}

/// A small validator for the JSON Schema subset the generator accepts.
struct Validator<'a> {
    defs: &'a Map<String, Value>,
}

impl Validator<'_> {
    fn check(&self, value: &Value, schema: &Value, path: &str) -> Result<(), String> {
        let Some(s) = schema.as_object() else {
            return Ok(()); // `true`
        };
        if let Some(r) = s.get("$ref").and_then(Value::as_str) {
            let name = r.trim_start_matches("#/$defs/");
            let target = self.defs.get(name).ok_or(format!("{path}: unknown {r}"))?;
            self.check(value, target, path)?;
        }
        if let Some(c) = s.get("const") {
            if value != c {
                return Err(format!("{path}: {value} is not {c}"));
            }
        }
        if let Some(list) = s.get("enum").and_then(Value::as_array) {
            if !list.contains(value) {
                return Err(format!("{path}: {value} not in {list:?}"));
            }
        }
        if let Some(t) = s.get("type") {
            let types: Vec<&str> = match t {
                Value::String(t) => vec![t.as_str()],
                Value::Array(l) => l.iter().filter_map(Value::as_str).collect(),
                _ => vec![],
            };
            if !types.iter().any(|t| type_matches(value, t)) {
                return Err(format!("{path}: {value} is not {types:?}"));
            }
        }
        if let (Some(p), Some(text)) = (s.get("pattern").and_then(Value::as_str), value.as_str()) {
            let prefix = p.trim_start_matches('^').split("_[").next().unwrap_or("");
            let rest = text
                .strip_prefix(&format!("{prefix}_"))
                .ok_or(format!("{path}: {text} lacks {prefix}_"))?;
            if rest.len() != 26 {
                return Err(format!("{path}: {text} is not a public id"));
            }
        }
        if let Some(obj) = value.as_object() {
            if let Some(props) = s.get("properties").and_then(Value::as_object) {
                for (k, sub) in props {
                    if let Some(v) = obj.get(k) {
                        self.check(v, sub, &format!("{path}.{k}"))?;
                    }
                }
            }
            for r in s
                .get("required")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                let r = r.as_str().unwrap_or_default();
                if !obj.contains_key(r) {
                    return Err(format!("{path}: missing {r}"));
                }
            }
        }
        if let (Some(items), Some(list)) = (s.get("items"), value.as_array()) {
            for (i, v) in list.iter().enumerate() {
                self.check(v, items, &format!("{path}[{i}]"))?;
            }
        }
        if let Some(alts) = s.get("oneOf").and_then(Value::as_array) {
            let ok = alts
                .iter()
                .filter(|a| self.check(value, a, path).is_ok())
                .count();
            if ok != 1 {
                return Err(format!("{path}: {value} matches {ok} of oneOf"));
            }
        }
        if let Some(alts) = s.get("anyOf").and_then(Value::as_array) {
            if !alts.iter().any(|a| self.check(value, a, path).is_ok()) {
                return Err(format!("{path}: {value} matches nothing in anyOf"));
            }
        }
        Ok(())
    }
}

fn type_matches(value: &Value, t: &str) -> bool {
    match t {
        "string" => value.is_string(),
        "integer" => value.is_i64() || value.is_u64(),
        "number" => value.is_number(),
        "boolean" => value.is_boolean(),
        "object" => value.is_object(),
        "array" => value.is_array(),
        "null" => value.is_null(),
        _ => false,
    }
}

fn fixtures() -> Vec<(String, &'static str, Value)> {
    let dir = root().join("crates/manthan-agent-protocol/tests/fixtures");
    let read = |name: &str| std::fs::read_to_string(dir.join(name)).unwrap();
    let mut out = Vec::new();
    for (file, ty) in [
        ("approval-decisions.json", "ApprovalDecision"),
        ("ops.json", "Op"),
        ("sandbox-policies.json", "SandboxPolicy"),
        ("targets.json", "PermissionTarget"),
        ("user-content.json", "UserContent"),
    ] {
        let list: Vec<Value> = serde_json::from_str(&read(file)).unwrap();
        for (i, v) in list.into_iter().enumerate() {
            out.push((format!("{file}[{i}]"), ty, v));
        }
    }
    out.push((
        "thread.json".into(),
        "Thread",
        serde_json::from_str(&read("thread.json")).unwrap(),
    ));
    out.push((
        "turn.json".into(),
        "Turn",
        serde_json::from_str(&read("turn.json")).unwrap(),
    ));
    for (i, line) in read("events.jsonl")
        .lines()
        .enumerate()
        .filter(|(_, l)| !l.trim().is_empty())
    {
        out.push((
            format!("events.jsonl:{}", i + 1),
            "EventEnvelope",
            serde_json::from_str(line).unwrap(),
        ));
    }
    out
}

#[test]
fn every_protocol_fixture_validates_against_the_schema() {
    let doc = document();
    let validator = Validator {
        defs: doc["$defs"].as_object().unwrap(),
    };
    let all = fixtures();
    assert!(all.len() > 40, "{} fixtures", all.len());
    for (name, ty, value) in &all {
        let schema = json!({"$ref": format!("#/$defs/{ty}")});
        validator
            .check(value, &schema, name)
            .unwrap_or_else(|e| panic!("{e}"));
    }
}

#[test]
fn the_validator_rejects_what_the_types_reject() {
    let doc = document();
    let validator = Validator {
        defs: doc["$defs"].as_object().unwrap(),
    };
    for (ty, bad) in [
        ("Op", json!({"type": "fly"})),
        ("Op", json!({"type": "set_mode", "mode": "yolo"})),
        ("Thread", json!({"id": "thr_x"})),
        ("ApprovalDecision", json!({"type": "allow_session"})),
        (
            "EventEnvelope",
            json!({"thread_id": "usr_01kd7jw400e008000000000001", "seq": 0, "at": 0, "event": {"type": "warning", "message": "x"}}),
        ),
    ] {
        let schema = json!({"$ref": format!("#/$defs/{ty}")});
        assert!(validator.check(&bad, &schema, ty).is_err(), "{ty}: {bad}");
    }
}
