//! Hook matchers: which calls of an event a group of hooks runs for.
//!
//! Absent, `""` and `*` select everything. Anything else is a regular expression anchored at
//! both ends (`edit|write`, `mcp__tracker__.*`). For files written for other coding agents, a
//! plain word with a leading capital (`Bash`, `WebFetch`) matches case-insensitively, and
//! also the snake_case spelling of Manthan's tool names (`WebFetch` matches `web_fetch`), as
//! permission rules do.

use regex::Regex;

/// A compiled matcher.
#[derive(Debug, Clone)]
pub struct Matcher {
    pattern: Option<String>,
    regex: Option<Regex>,
}

impl PartialEq for Matcher {
    fn eq(&self, other: &Self) -> bool {
        self.pattern == other.pattern
    }
}

impl Matcher {
    /// Compiles `pattern`. `Err` says why it is not a valid regular expression.
    pub fn new(pattern: Option<&str>) -> Result<Self, String> {
        let pattern = pattern
            .map(str::trim)
            .filter(|p| !p.is_empty() && *p != "*");
        let Some(pattern) = pattern else {
            return Ok(Self {
                pattern: None,
                regex: None,
            });
        };
        let source = translate(pattern);
        let regex = Regex::new(&format!("^(?:{source})$"))
            .map_err(|e| format!("matcher {pattern:?} is not a valid regular expression: {e}"))?;
        Ok(Self {
            pattern: Some(pattern.to_owned()),
            regex: Some(regex),
        })
    }

    /// The pattern as written (`None`: matches everything).
    #[must_use]
    pub fn pattern(&self) -> Option<&str> {
        self.pattern.as_deref()
    }

    /// Whether the hooks run for an event whose match key is `key`. Events without a key
    /// (`UserPromptSubmit`, `Stop`, ...) run every group, whatever its matcher says.
    #[must_use]
    pub fn matches(&self, key: Option<&str>) -> bool {
        match (&self.regex, key) {
            (None, _) | (_, None) => true,
            (Some(regex), Some(key)) => regex.is_match(key),
        }
    }
}

/// Rewrites capitalised plain words of a top-level alternation into case-insensitive groups
/// that also accept the snake_case form. Patterns with other regex syntax at the top level
/// are used as written.
fn translate(pattern: &str) -> String {
    let parts: Vec<&str> = pattern.split('|').collect();
    let plain = |p: &str| !p.is_empty() && p.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    if !parts.iter().all(|p| plain(p) || has_regex_syntax(p)) {
        return pattern.to_owned();
    }
    parts
        .iter()
        .map(|part| {
            if plain(part) && part.starts_with(|c: char| c.is_ascii_uppercase()) {
                let snake = snake_case(part);
                if snake == part.to_ascii_lowercase() {
                    format!("(?i:{part})")
                } else {
                    format!("(?i:{part}|{snake})")
                }
            } else {
                (*part).to_owned()
            }
        })
        .collect::<Vec<_>>()
        .join("|")
}

fn has_regex_syntax(part: &str) -> bool {
    part.chars().any(|c| ".*+?()[]{}^$\\".contains(c))
}

/// `WebFetch` → `web_fetch`, `MultiEdit` → `multi_edit`.
fn snake_case(word: &str) -> String {
    let mut out = String::with_capacity(word.len() + 4);
    for (i, c) in word.chars().enumerate() {
        if c.is_ascii_uppercase() {
            if i > 0 {
                out.push('_');
            }
            out.push(c.to_ascii_lowercase());
        } else {
            out.push(c);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m(p: &str) -> Matcher {
        Matcher::new(Some(p)).unwrap()
    }

    #[test]
    fn empty_and_star_match_everything() {
        for p in [None, Some(""), Some("*"), Some("  ")] {
            let matcher = Matcher::new(p).unwrap();
            assert!(matcher.matches(Some("bash")));
            assert!(matcher.matches(None));
            assert_eq!(matcher.pattern(), None);
        }
    }

    #[test]
    fn regex_is_anchored() {
        assert!(m("edit|write").matches(Some("edit")));
        assert!(m("edit|write").matches(Some("write")));
        assert!(!m("edit|write").matches(Some("edits")));
        assert!(!m("edit").matches(Some("multi_edit")));
        assert!(m("mcp__tracker__.*").matches(Some("mcp__tracker__create_issue")));
        assert!(!m("mcp__tracker__.*").matches(Some("mcp__other__x")));
        assert!(!m("mcp__tracker__.*").matches(Some("MCP__TRACKER__X")));
    }

    #[test]
    fn capitalised_words_match_manthan_names() {
        assert!(m("Bash").matches(Some("bash")));
        assert!(m("Edit|Write").matches(Some("write")));
        assert!(m("WebFetch").matches(Some("web_fetch")));
        assert!(m("WebFetch").matches(Some("webfetch")));
        assert!(!m("Bash").matches(Some("bash2")));
        // Lower-case words stay case-sensitive.
        assert!(!m("bash").matches(Some("BASH")));
        // Mixed with regex syntax: the plain capitalised word still works.
        assert!(m("Bash|mcp__x__.*").matches(Some("bash")));
        assert!(m("Bash|mcp__x__.*").matches(Some("mcp__x__y")));
    }

    #[test]
    fn events_without_a_key_always_match() {
        assert!(m("Bash").matches(None));
    }

    #[test]
    fn invalid_regex_is_an_error() {
        let err = Matcher::new(Some("(unclosed")).unwrap_err();
        assert!(err.contains("not a valid regular expression"), "{err}");
    }
}
