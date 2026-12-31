//! Key-value config lines: `key = value`, `#` comments.

mod parser;

/// One parsed line.
#[derive(Debug, PartialEq, Eq)]
pub struct Entry {
    pub key: String,
    pub value: String,
}

/// Parses one line; `None` for blank lines and comments.
pub fn parse_line(line: &str) -> Option<Entry> {
    let line = line.trim();
    if line.is_empty() || line.starts_with('#') {
        return None;
    }
    let (key, value) = line.split_once('=')?;
    Some(Entry {
        key: key.trim().to_owned(),
        value: unquote(value.trim()).to_owned(),
    })
}

/// Strips one pair of double quotes.
pub fn unquote(text: &str) -> &str {
    text.strip_prefix('"')
        .and_then(|t| t.strip_suffix('"'))
        .unwrap_or(text)
}

/// Parses a whole file.
pub fn parse_all(text: &str) -> Vec<Entry> {
    text.lines().filter_map(parse_line).collect()
}

/// The value of `key`, last one wins.
pub fn lookup<'a>(entries: &'a [Entry], key: &str) -> Option<&'a str> {
    entries.iter().rev().find(|e| e.key == key).map(|e| e.value.as_str())
}
