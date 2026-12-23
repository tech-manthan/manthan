//! Name rules for repos, files, revisions and Ollama names (api.md § Model catalog, T-CAT-02).
//! Every name is checked before it reaches a URL or a path, so nothing can leave `models_dir`.

/// One segment: starts with a letter or digit, then letters, digits, `.`, `_`, `-`; no `..`.
fn segment(text: &str, max: usize) -> bool {
    !text.is_empty()
        && text.len() <= max
        && text.starts_with(|c: char| c.is_ascii_alphanumeric())
        && !text.contains("..")
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

/// `owner/name`.
pub fn valid_repo(repo: &str) -> bool {
    repo.split_once('/')
        .is_some_and(|(owner, name)| segment(owner, 96) && segment(name, 96))
}

/// A relative `.gguf` path of at most 4 segments.
pub fn valid_file(path: &str) -> bool {
    let parts: Vec<&str> = path.split('/').collect();
    parts.len() <= 4
        && parts.iter().all(|p| segment(p, 160))
        && path.to_ascii_lowercase().ends_with(".gguf")
}

/// A branch or tag (`main`, `v1.0`, `refs/pr/1` style), or a 40-hex commit.
pub fn valid_revision(rev: &str) -> bool {
    !rev.is_empty()
        && rev.len() <= 128
        && rev.starts_with(|c: char| c.is_ascii_alphanumeric())
        && !rev.contains("..")
        && !rev.contains("//")
        && !rev.ends_with('/')
        && rev
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-/".contains(&b))
}

/// A full commit sha.
pub fn is_commit(rev: &str) -> bool {
    rev.len() == 40 && rev.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Lowercase SHA-256 hex.
pub fn is_sha256(text: &str) -> bool {
    text.len() == 64
        && text
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// One Ollama name segment (namespace, model or tag).
pub fn valid_ollama_segment(text: &str) -> bool {
    segment(text, 128)
}

/// The model-name rule of `POST /admin/models`, plus the reserved names.
pub fn valid_model_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name.starts_with(|c: char| c.is_ascii_lowercase() || c.is_ascii_digit())
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"-_.".contains(&b))
        && !manthan_config::RESERVED_MODEL_NAMES.contains(&name)
}

/// Where a Hugging Face file lands, relative to `models_dir`.
pub fn hf_target(repo: &str, file: &str) -> String {
    format!("hf/{repo}/{file}")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Threat: T-CAT-02.
    #[test]
    fn names_that_could_escape_are_refused() {
        for bad in [
            "", "a", "/a", "a/", "../a", "a/..", "a/../b", "a/b/c", "a/.b", "%2e%2e/x", "a\0/b",
            "a/b\\c", "a /b", "a/b?x", "-a/b",
        ] {
            assert!(!valid_repo(bad), "{bad:?}");
        }
        assert!(valid_repo("ggml-org/Qwen3-0.6B-GGUF"));
        for bad in [
            "x.bin",
            "../x.gguf",
            "a/../../x.gguf",
            "/etc/x.gguf",
            "a//x.gguf",
            "%2e%2e/x.gguf",
            "a\\x.gguf",
            "x\0.gguf",
            ".x.gguf",
            "a/b/c/d/e.gguf",
        ] {
            assert!(!valid_file(bad), "{bad:?}");
        }
        assert!(valid_file("Q4/model-Q4_K_M-00001-of-00002.gguf"));
        for bad in ["", "..", "a/../b", "/main", "main/", "a//b", "a b", "a?b"] {
            assert!(!valid_revision(bad), "{bad:?}");
        }
        assert!(valid_revision("main") && valid_revision("refs/pr/1"));
        assert!(!valid_model_name("catalog") && !valid_model_name("ollama"));
        assert!(valid_model_name("qwen3-0.6b"));
        assert!(!valid_ollama_segment("..") && !valid_ollama_segment("a/b"));
    }
}
