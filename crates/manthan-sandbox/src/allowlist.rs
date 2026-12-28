//! Host patterns the egress proxy lets through.

use serde::{Deserialize, Serialize};

/// A list of allowed and denied host patterns. `example.org` matches that host only;
/// `*.example.org` matches its subdomains, not `example.org` itself. Matching ignores case and
/// a trailing dot. A denied pattern beats an allowed one. IP literals match only when written
/// exactly.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DomainAllowList {
    allow: Vec<String>,
    deny: Vec<String>,
}

impl DomainAllowList {
    /// From allowed and denied patterns.
    #[must_use]
    pub fn new(allow: &[String], deny: &[String]) -> Self {
        Self {
            allow: allow.iter().map(|p| normalise(p)).collect(),
            deny: deny.iter().map(|p| normalise(p)).collect(),
        }
    }

    /// Whether `host` (no port) may be reached.
    #[must_use]
    pub fn allows(&self, host: &str) -> bool {
        let host = normalise(host);
        if host.is_empty() {
            return false;
        }
        !self.deny.iter().any(|p| matches(p, &host)) && self.allow.iter().any(|p| matches(p, &host))
    }

    /// `true` when nothing is allowed.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.allow.is_empty()
    }
}

fn normalise(s: &str) -> String {
    s.trim().trim_end_matches('.').to_ascii_lowercase()
}

fn matches(pattern: &str, host: &str) -> bool {
    match pattern.strip_prefix("*.") {
        Some(base) => host.len() > base.len() + 1 && host.ends_with(&format!(".{base}")),
        None => pattern == host,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(allow: &[&str], deny: &[&str]) -> DomainAllowList {
        let own = |v: &[&str]| v.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        DomainAllowList::new(&own(allow), &own(deny))
    }

    #[test]
    fn exact_and_wildcard_patterns() {
        let l = list(&["crates.io", "*.github.com"], &[]);
        assert!(l.allows("crates.io"));
        assert!(l.allows("CRATES.IO."));
        assert!(!l.allows("static.crates.io"));
        assert!(l.allows("api.github.com"));
        assert!(!l.allows("github.com"));
        assert!(!l.allows("evilgithub.com"));
        assert!(!l.allows("github.com.evil.org"));
        assert!(!l.allows(""));
    }

    #[test]
    fn deny_beats_allow() {
        let l = list(&["*.example.org"], &["secret.example.org"]);
        assert!(l.allows("docs.example.org"));
        assert!(!l.allows("secret.example.org"));
        assert!(list(&[], &[]).is_empty());
    }
}
