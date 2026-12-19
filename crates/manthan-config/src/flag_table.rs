//! The `[flags]` section of `manthan.toml` as dotted keys with their lines. `manthan-flags`
//! checks keys and values; it reads the file again on every change, without the rest of config.

use std::collections::BTreeMap;

use serde_json::Value;

use crate::toml_tree::{self, Item, Node, TomlError};

/// Raw content of `[flags]`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FlagTable {
    /// Dotted key → value and line.
    pub values: BTreeMap<String, (Value, usize)>,
    /// `[[flags.rules]]` in file order, with their lines.
    pub rules: Vec<(Value, usize)>,
}

/// Reads `[flags]` from the text of a `manthan.toml`; everything else in it is ignored.
///
/// # Errors
/// `(line, message)` if the text is not valid TOML or the section has the wrong shape.
pub fn parse_flag_table(text: &str) -> Result<FlagTable, (usize, String)> {
    let mut tree = toml_tree::parse(text).map_err(|TomlError { line, message }| (line, message))?;
    let mut out = FlagTable::default();
    let Some(flags) = tree.remove("flags") else {
        return Ok(out);
    };
    let Node::Table(mut entries) = flags.node else {
        return Err((flags.line, "flags must be a table".into()));
    };
    if let Some(rules) = entries.remove("rules") {
        let Node::Array(items) = &rules.node else {
            return Err((
                rules.line,
                "flags.rules must be an array: [[flags.rules]]".into(),
            ));
        };
        out.rules = items.iter().map(|i| (i.to_json(), i.line)).collect();
    }
    for (name, item) in entries {
        flatten(name, &item, &mut out.values)?;
    }
    Ok(out)
}

fn flatten(
    key: String,
    item: &Item,
    out: &mut BTreeMap<String, (Value, usize)>,
) -> Result<(), (usize, String)> {
    if let Node::Table(table) = &item.node {
        for (name, child) in table {
            flatten(format!("{key}.{name}"), child, out)?;
        }
        return Ok(());
    }
    // `[flags.models."a.b"]` and `[flags.models.a.b]` are the same flag.
    if out.contains_key(&key) {
        return Err((item.line, format!("{key} is set twice")));
    }
    out.insert(key, (item.to_json(), item.line));
    Ok(())
}

#[cfg(test)]
mod tests {
    use pretty_assertions::assert_eq;
    use serde_json::json;

    use super::*;

    #[test]
    fn keys_are_dotted_and_rules_kept_in_order() {
        let t = parse_flag_table(
            "[server]\nbind = 1\n[flags.auth.signup]\nmode = \"open\"\n\
             [flags.models.\"a.b\"]\nidle_unload = \"0s\"\n\
             [[flags.rules]]\nflag = \"x\"\n[[flags.rules]]\nflag = \"y\"\n",
        )
        .unwrap();
        assert_eq!(t.values["auth.signup.mode"], (json!("open"), 4));
        assert_eq!(t.values["models.a.b.idle_unload"], (json!("0s"), 6));
        assert_eq!(t.rules.len(), 2);
        assert_eq!(t.rules[1].0, json!({"flag": "y"}));
    }

    #[test]
    fn bad_shapes_are_rejected() {
        for (bad, line) in [
            ("flags = 1", 1),
            ("\n[flags]\nrules = 1", 3),
            ("[flags", 1),
            (
                "[flags.models.\"a.b\"]\nenabled = true\n[flags.models.a.b]\nenabled = true",
                0,
            ),
        ] {
            let e = parse_flag_table(bad).unwrap_err();
            assert!(line == 0 || e.0 == line, "{bad}: {e:?}");
        }
        assert_eq!(parse_flag_table("").unwrap(), FlagTable::default());
    }
}
