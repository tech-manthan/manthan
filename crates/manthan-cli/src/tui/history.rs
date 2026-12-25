//! Input history kept across sessions: one JSON string per line in the project's folder under
//! the Manthan home, capped, owner-only, and never holding a line that looks like a secret.

use std::path::{Path, PathBuf};

use manthan_store::{ManthanHome, ProjectKey};

/// The history file of the project at `root`.
pub fn path(home: &ManthanHome, root: &Path) -> PathBuf {
    home.project_dir(&ProjectKey::for_root(root))
        .join("input-history.jsonl")
}

/// The saved entries, oldest first (a missing or unreadable file is empty; bad lines are
/// skipped).
pub fn load(path: &Path, cap: usize) -> Vec<String> {
    let Ok(text) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    let mut entries: Vec<String> = text
        .lines()
        .filter_map(|l| serde_json::from_str::<String>(l).ok())
        .filter(|e| !looks_secret(e))
        .collect();
    let extra = entries.len().saturating_sub(cap);
    entries.drain(..extra);
    entries
}

/// Writes the last `cap` of `entries` (secret-looking ones left out) atomically.
pub fn save(path: &Path, entries: &[String], cap: usize) -> Result<(), crate::CliError> {
    let kept: Vec<&String> = entries.iter().filter(|e| !looks_secret(e)).collect();
    let skip = kept.len().saturating_sub(cap);
    let mut text = String::new();
    for e in &kept[skip..] {
        text.push_str(&serde_json::to_string(e).unwrap_or_default());
        text.push('\n');
    }
    crate::files::write_atomic(path, text.as_bytes())
}

/// Markers of keys and tokens: known prefixes and `name=value` forms.
const MARKERS: &[&str] = &[
    "mk_live_",
    "sk-",
    "sk_live_",
    "ghp_",
    "gho_",
    "ghs_",
    "github_pat_",
    "glpat-",
    "xoxb-",
    "xoxp-",
    "-----begin",
    "bearer ",
    "authorization:",
];

/// Words that, followed by `=` or `:`, introduce a secret value.
const NAMES: &[&str] = &[
    "api_key",
    "apikey",
    "api-key",
    "token",
    "secret",
    "password",
    "passwd",
    "private_key",
];

/// Whether `needle` occurs in `text` at the start of a word.
fn at_word_start(text: &str, needle: &str) -> bool {
    text.match_indices(needle).any(|(at, _)| {
        text[..at]
            .chars()
            .next_back()
            .is_none_or(|c| !c.is_alphanumeric())
    })
}

/// Whether `line` looks like it holds a key, token or password (then it is not saved).
pub fn looks_secret(line: &str) -> bool {
    let lower = line.to_lowercase();
    if MARKERS.iter().any(|m| at_word_start(&lower, m)) || at_word_start(line, "AKIA") {
        return true;
    }
    for name in NAMES {
        let mut rest = lower.as_str();
        while let Some(at) = rest.find(name) {
            let after = rest[at + name.len()..].trim_start();
            if after.starts_with('=') || after.starts_with(':') {
                return true;
            }
            rest = &rest[at + name.len()..];
        }
    }
    // A long run of letters and digits mixed, as random keys are.
    line.split(|c: char| c.is_whitespace() || c == '"' || c == '\'')
        .any(|word| {
            word.len() >= 32
                && word
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || "_-+/=".contains(c))
                && word.chars().any(|c| c.is_ascii_digit())
                && word.chars().any(|c| c.is_ascii_alphabetic())
                && !word.contains("//")
                && word.matches('/').count() < 2
        })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::assert_is_empty)]

    use super::*;

    #[test]
    fn secrets_are_recognised() {
        for line in [
            "use mk_live_abcd1234 for the server",
            "export OPENAI_API_KEY=sk-proj-xyz",
            "curl -H 'Authorization: Bearer abc'",
            "set token = 123",
            "password: hunter2",
            "the key is Zm9vYmFyYmF6cXV4MTIzNDU2Nzg5MGFiY2RlZg",
        ] {
            assert!(looks_secret(line), "{line}");
        }
        for line in [
            "fix the tokenizer test",
            "add a task-list and a risk-score",
            "Nakia wrote this",
            "explain how passwords are hashed in src/auth",
            "/model manthan/some-model",
            "@crates/manthan-cli/src/tui/app.rs what does this do",
        ] {
            assert!(!looks_secret(line), "{line}");
        }
    }

    #[test]
    fn history_round_trips_capped_and_without_secrets() {
        let dir = std::env::temp_dir().join(format!(
            "manthan-cli-history-{}-{}",
            std::process::id(),
            crate::files::now_ms()
        ));
        let file = dir.join("h.jsonl");
        let entries: Vec<String> = vec![
            "one".into(),
            "two\nlines".into(),
            "token=abc".into(),
            "three".into(),
        ];
        save(&file, &entries, 2).unwrap();
        assert_eq!(load(&file, 10), ["two\nlines", "three"]);
        save(&file, &entries, 10).unwrap();
        assert_eq!(load(&file, 2), ["two\nlines", "three"]);
        assert!(!std::fs::read_to_string(&file).unwrap().contains("token"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(&file).unwrap().permissions().mode();
            assert_eq!(mode & 0o077, 0);
        }
        assert!(load(&dir.join("missing"), 5).is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }
}
