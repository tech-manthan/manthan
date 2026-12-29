//! Parsing.

use crate::Entry;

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
