//! Compatibility between a released schema and the current one: what a client built against
//! the released one would trip over. Additions are fine (new types, optional fields, variants,
//! values, methods, error codes); removals, renames, changed types, optional fields made
//! required, new required fields and a new major version are not.

use super::{Def, Field, Model, Ty};

/// Every breaking difference from `old` to `new`, as sentences; empty when compatible.
#[must_use]
pub fn breaking_changes(old: &Model, new: &Model) -> Vec<String> {
    let mut out = Vec::new();
    let major = |v: &str| v.split('.').next().unwrap_or(v).to_owned();
    if major(&old.version) != major(&new.version) {
        out.push(format!(
            "the major version changed from {} to {}",
            old.version, new.version
        ));
    }
    for o in &old.defs {
        let Some(n) = new.get(&o.name) else {
            out.push(format!("type {} was removed or renamed", o.name));
            continue;
        };
        compare_def(&o.name, &o.def, &n.def, &mut out);
    }
    for m in &old.methods {
        match new
            .methods
            .iter()
            .find(|n| n.name == m.name && n.direction == m.direction)
        {
            None => out.push(format!("method {} ({}) was removed", m.name, m.direction)),
            Some(n) if n != m => out.push(format!("method {} changed its kind or types", m.name)),
            Some(_) => {}
        }
    }
    for (name, code) in &old.error_codes {
        match new.error_codes.iter().find(|(n, _)| n == name) {
            None => out.push(format!("error code {name} was removed")),
            Some((_, c)) if c != code => {
                out.push(format!("error code {name} changed from {code} to {c}"));
            }
            Some(_) => {}
        }
    }
    out
}

fn compare_def(name: &str, old: &Def, new: &Def, out: &mut Vec<String>) {
    match (old, new) {
        (Def::Struct { fields: o }, Def::Struct { fields: n }) => {
            compare_fields(name, o, n, out);
        }
        (Def::StringEnum { values: o, .. }, Def::StringEnum { values: n, .. }) => {
            for (v, _) in o {
                if !n.iter().any(|(w, _)| w == v) {
                    out.push(format!("{name}: value {v:?} was removed"));
                }
            }
        }
        (
            Def::Tagged {
                common: oc,
                variants: ov,
                ..
            },
            Def::Tagged {
                common: nc,
                variants: nv,
                ..
            },
        ) => {
            compare_fields(name, oc, nc, out);
            for v in ov {
                let Some(w) = nv.iter().find(|w| w.tag == v.tag) else {
                    out.push(format!("{name}: variant {:?} was removed", v.tag));
                    continue;
                };
                if v.base != w.base {
                    out.push(format!("{name}.{}: its base type changed", v.tag));
                }
                compare_fields(&format!("{name}.{}", v.tag), &v.fields, &w.fields, out);
            }
        }
        (Def::Alias { ty: o, .. }, Def::Alias { ty: n, .. }) => {
            if !same_or_wider(o, n) {
                out.push(format!("{name}: its type changed"));
            }
        }
        _ => out.push(format!("type {name} changed its shape")),
    }
}

fn compare_fields(owner: &str, old: &[Field], new: &[Field], out: &mut Vec<String>) {
    for f in old {
        let Some(g) = new.iter().find(|g| g.name == f.name) else {
            out.push(format!("{owner}.{} was removed or renamed", f.name));
            continue;
        };
        if !f.required && g.required {
            out.push(format!("{owner}.{} became required", f.name));
        }
        if !same_or_wider(&f.ty, &g.ty) {
            out.push(format!("{owner}.{} changed its type", f.name));
        }
    }
    for g in new {
        if g.required && !old.iter().any(|f| f.name == g.name) {
            out.push(format!("{owner}.{} is a new required field", g.name));
        }
    }
}

/// `new` accepts everything `old` described (a value may become nullable, nothing else).
fn same_or_wider(old: &Ty, new: &Ty) -> bool {
    match (old, new) {
        (o, Ty::Nullable(n)) if !matches!(o, Ty::Nullable(_)) => same_or_wider(o, n),
        (Ty::Nullable(o), Ty::Nullable(n)) | (Ty::Array(o), Ty::Array(n)) => same_or_wider(o, n),
        (o, n) => o == n,
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    fn model(defs: &Value, version: &str) -> Model {
        Model::from_schema(&json!({
            "x-manthan-protocol-version": version,
            "$defs": defs,
            "x-manthan-methods": [{"name": "a/b", "direction": "client_to_server", "kind": "request", "params": "S", "result": "S"}],
            "x-manthan-error-codes": {"parse_error": -32700},
        }))
        .unwrap()
    }

    fn base() -> Value {
        json!({
            "S": {"type": "object", "properties": {
                "a": {"type": "string"},
                "b": {"type": ["integer", "null"]}
            }, "required": ["a"]},
            "E": {"enum": ["x", "y"]},
            "U": {"oneOf": [
                {"type": "object", "properties": {"type": {"const": "one"}, "v": {"type": "string"}}, "required": ["type", "v"]}
            ]},
        })
    }

    #[test]
    fn additions_are_compatible() {
        let mut next = base();
        next["S"]["properties"]["c"] = json!({"type": "boolean"});
        next["E"]["enum"] = json!(["x", "y", "z"]);
        next["U"]["oneOf"]
            .as_array_mut()
            .unwrap()
            .push(json!({"type": "object", "properties": {"type": {"const": "two"}}, "required": ["type"]}));
        next["New"] = json!({"type": "string"});
        next["S"]["properties"]["a"] = json!({"type": ["string", "null"]});
        let changes = breaking_changes(&model(&base(), "1.0"), &model(&next, "1.3"));
        assert_eq!(changes, Vec::<String>::new());
    }

    #[test]
    #[allow(clippy::type_complexity)]
    fn removals_renames_and_tightening_break() {
        let old = model(&base(), "1.0");
        let cases: Vec<(Box<dyn Fn(&mut Value)>, &str)> = vec![
            (
                Box::new(|v| {
                    v.as_object_mut().unwrap().remove("E");
                }),
                "type E was removed or renamed",
            ),
            (
                Box::new(|v| {
                    v["S"]["properties"].as_object_mut().unwrap().remove("b");
                }),
                "S.b was removed or renamed",
            ),
            (
                Box::new(|v| v["S"]["required"] = json!(["a", "b"])),
                "S.b became required",
            ),
            (
                Box::new(|v| {
                    v["S"]["properties"]["n"] = json!({"type": "string"});
                    v["S"]["required"] = json!(["a", "n"]);
                }),
                "S.n is a new required field",
            ),
            (
                Box::new(|v| v["S"]["properties"]["a"] = json!({"type": "integer"})),
                "S.a changed its type",
            ),
            (
                Box::new(|v| v["E"]["enum"] = json!(["x"])),
                "E: value \"y\" was removed",
            ),
            (
                Box::new(|v| v["U"]["oneOf"][0]["properties"]["type"]["const"] = json!("uno")),
                "U: variant \"one\" was removed",
            ),
            (
                Box::new(|v| v["E"] = json!({"type": "string"})),
                "type E changed its shape",
            ),
        ];
        for (change, expected) in cases {
            let mut next = base();
            change(&mut next);
            let changes = breaking_changes(&old, &model(&next, "1.1"));
            assert!(
                changes.iter().any(|c| c == expected),
                "{expected}: {changes:?}"
            );
        }
        let changes = breaking_changes(&old, &model(&base(), "2.0"));
        assert_eq!(
            changes,
            vec!["the major version changed from 1.0 to 2.0".to_owned()]
        );
    }

    #[test]
    fn methods_and_error_codes_must_stay() {
        let old = model(&base(), "1.0");
        let mut doc = json!({
            "x-manthan-protocol-version": "1.0",
            "$defs": base(),
            "x-manthan-methods": [],
            "x-manthan-error-codes": {"parse_error": -1},
        });
        let new = Model::from_schema(&doc).unwrap();
        let changes = breaking_changes(&old, &new);
        assert!(changes.contains(&"method a/b (client_to_server) was removed".to_owned()));
        assert!(changes.contains(&"error code parse_error changed from -32700 to -1".to_owned()));
        doc["x-manthan-error-codes"] = json!({});
        let changes = breaking_changes(&old, &Model::from_schema(&doc).unwrap());
        assert!(changes.contains(&"error code parse_error was removed".to_owned()));
    }
}
