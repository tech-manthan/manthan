//! Key-value config lines: `key = value`, `#` comments.

mod parser;

pub use parser::{parse_all, parse_line, unquote};

/// One parsed line.
#[derive(Debug, PartialEq, Eq)]
pub struct Entry {
    pub key: String,
    pub value: String,
}

/// The value of `key`, last one wins.
pub fn lookup<'a>(entries: &'a [Entry], key: &str) -> Option<&'a str> {
    entries.iter().rev().find(|e| e.key == key).map(|e| e.value.as_str())
}
