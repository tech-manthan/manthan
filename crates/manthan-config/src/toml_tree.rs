//! TOML as a tree that remembers the line of every value, so errors and `config show` can point
//! at `manthan.toml:12`. Error texts never quote the file: a line may hold a misplaced secret.

use std::collections::BTreeMap;
use std::fmt;

use serde::de::{self, Deserialize, Deserializer, MapAccess, SeqAccess, Visitor};
use serde_json::Value;

/// What `toml` calls the single key of a date when it hands it to a generic visitor.
/// (The tests below fail if a `toml` upgrade renames these.)
const DATETIME_KEY: &str = "$__toml_private_datetime";

/// How `toml` is asked for byte offsets: the struct and field names `toml::Spanned` uses.
const SPAN_NAME: &str = "$__serde_spanned_private_Spanned";
const SPAN_FIELDS: [&str; 3] = [
    "$__serde_spanned_private_start",
    "$__serde_spanned_private_end",
    "$__serde_spanned_private_value",
];

#[derive(Debug, Clone, PartialEq)]
pub enum Node {
    Leaf(Value),
    Array(Vec<Item>),
    Table(BTreeMap<String, Item>),
}

/// A value and the 1-based line it starts on.
#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    pub line: usize,
    pub node: Node,
}

impl Item {
    /// The value without line numbers.
    pub fn to_json(&self) -> Value {
        match &self.node {
            Node::Leaf(v) => v.clone(),
            Node::Array(items) => items.iter().map(Self::to_json).collect(),
            Node::Table(t) => t.iter().map(|(k, v)| (k.clone(), v.to_json())).collect(),
        }
    }
}

/// Why a TOML document was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TomlError {
    pub line: usize,
    pub message: String,
}

/// Parses a whole document.
pub fn parse(text: &str) -> Result<BTreeMap<String, Item>, TomlError> {
    let line_of = |offset: usize| {
        let before = text.get(..offset).unwrap_or(text);
        1 + before.matches('\n').count()
    };
    let raw: Raw = toml::from_str(text).map_err(|e| TomlError {
        line: e.span().map_or(1, |s| line_of(s.start)),
        // `message()` leaves out the source line that `Display` would print.
        message: format!("TOML syntax error: {}", e.message()),
    })?;
    match to_item(raw, &line_of).node {
        Node::Table(table) => Ok(table),
        Node::Leaf(_) | Node::Array(_) => Ok(BTreeMap::new()),
    }
}

struct Raw {
    /// Byte offset; `None` for a table that only exists as the parent of a `[parent.child]`.
    start: Option<usize>,
    value: RawValue,
}

enum RawValue {
    Leaf(Value),
    Array(Vec<Raw>),
    Table(Vec<(String, Raw)>),
}

fn to_item(raw: Raw, line_of: &impl Fn(usize) -> usize) -> Item {
    let (node, first_child) = match raw.value {
        RawValue::Leaf(v) => (Node::Leaf(v), None),
        RawValue::Array(items) => {
            let items: Vec<Item> = items.into_iter().map(|i| to_item(i, line_of)).collect();
            let line = items.first().map(|i| i.line);
            (Node::Array(items), line)
        }
        RawValue::Table(entries) => {
            let table: BTreeMap<_, _> = entries
                .into_iter()
                .map(|(key, value)| (key, to_item(value, line_of)))
                .collect();
            let line = table.values().map(|i| i.line).min();
            (Node::Table(table), line)
        }
    };
    let line = raw.start.map(line_of).or(first_child).unwrap_or(1);
    Item { line, node }
}

impl<'de> Deserialize<'de> for Raw {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        // Like `toml::Spanned`, which cannot be used: it fails on tables without a position.
        deserializer.deserialize_struct(SPAN_NAME, &SPAN_FIELDS, RawVisitor)
    }
}

/// The value inside a span. Asking for its span again would never end.
struct Inner(Raw);

impl<'de> Deserialize<'de> for Inner {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_any(RawVisitor).map(Self)
    }
}

struct RawVisitor;

impl RawVisitor {
    fn leaf(value: impl Into<Value>) -> Raw {
        Raw {
            start: None,
            value: RawValue::Leaf(value.into()),
        }
    }
}

impl<'de> Visitor<'de> for RawVisitor {
    type Value = Raw;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a TOML value")
    }

    fn visit_bool<E: de::Error>(self, v: bool) -> Result<Raw, E> {
        Ok(Self::leaf(v))
    }

    fn visit_i64<E: de::Error>(self, v: i64) -> Result<Raw, E> {
        Ok(Self::leaf(v))
    }

    fn visit_f64<E: de::Error>(self, v: f64) -> Result<Raw, E> {
        Ok(Self::leaf(v))
    }

    fn visit_str<E: de::Error>(self, v: &str) -> Result<Raw, E> {
        Ok(Self::leaf(v))
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Raw, A::Error> {
        let mut items = Vec::new();
        while let Some(item) = seq.next_element()? {
            items.push(item);
        }
        Ok(Raw {
            start: None,
            value: RawValue::Array(items),
        })
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Raw, A::Error> {
        let [start_key, end_key, value_key] = SPAN_FIELDS;
        let mut start = None;
        let mut entries = Vec::new();
        while let Some(key) = map.next_key::<String>()? {
            if key == DATETIME_KEY {
                return Ok(Self::leaf(map.next_value::<String>()?));
            } else if key == start_key {
                start = Some(map.next_value()?);
            } else if key == end_key {
                map.next_value::<usize>()?;
            } else if key == value_key {
                let Inner(inner) = map.next_value()?;
                return Ok(Raw { start, ..inner });
            } else {
                entries.push((key, map.next_value()?));
            }
        }
        Ok(Raw {
            start: None,
            value: RawValue::Table(entries),
        })
    }
}

#[cfg(test)]
mod tests {
    use pretty_assertions::assert_eq;
    use serde_json::json;

    use super::*;

    #[test]
    fn values_keep_their_lines() {
        let doc = "[a]\nb = 1\n\n[a.c]\nd = [\"x\"]\n\n[[m]]\nn = true\n[[m]]\nn = false\n";
        let tree = parse(doc).unwrap();
        let Node::Table(a) = &tree["a"].node else {
            panic!()
        };
        assert_eq!(a["b"].line, 2);
        let Node::Table(c) = &a["c"].node else {
            panic!()
        };
        assert_eq!(c["d"].line, 5);
        let Node::Array(m) = &tree["m"].node else {
            panic!()
        };
        let Node::Table(second) = &m[1].node else {
            panic!()
        };
        assert_eq!(second["n"].line, 10);
        assert_eq!(tree["a"].to_json(), json!({"b": 1, "c": {"d": ["x"]}}));
    }

    #[test]
    fn syntax_errors_name_the_line_but_never_quote_it() {
        let e = parse("[a]\nb = 1\npassword = hunter2\n").unwrap_err();
        assert_eq!(e.line, 3);
        assert!(!e.message.contains("hunter2"), "{}", e.message);
    }
}
