//! Files that look like secrets, which recursive searches (`grep`, `glob`) skip unless
//! `tools.search_skip_sensitive` is off. The permission engine checks only the search root,
//! so without this a search of the project would return the contents of `.env` or a key.
//!
//! Keep in step with the built-in sensitive-path denies of `manthan-permissions`
//! (`builtin_sensitive_rules()`): the file-name patterns that apply anywhere, plus the
//! credential directories and files under a home directory, matched at any depth here.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

/// File and directory names skipped at any depth (globs on the name).
pub const NAMES: &[&str] = &[
    ".env*",
    "*.pem",
    "*.key",
    "*.p12",
    "*.pfx",
    "id_rsa*",
    "id_dsa*",
    "id_ecdsa*",
    "id_ed25519*",
    ".netrc",
    ".git-credentials",
    ".pgpass",
    ".npmrc",
    ".pypirc",
    ".ssh",
    ".gnupg",
    ".password-store",
    ".vault-token",
];

/// Path endings skipped at any depth (`/`-separated, compared component by component).
pub const PATHS: &[&str] = &[
    "Library/Keychains",
    ".aws/credentials",
    ".aws/config",
    ".azure",
    ".config/gcloud",
    ".kube/config",
    ".docker/config.json",
    ".cargo/credentials",
    ".cargo/credentials.toml",
    ".config/gh/hosts.yml",
    ".config/hub",
    ".terraform.d/credentials.tfrc.json",
    ".local/share/keyrings",
    ".manthan/credentials.json",
    "AppData/Roaming/Microsoft/Credentials",
    "AppData/Local/Microsoft/Credentials",
    "AppData/Roaming/Microsoft/Protect",
];

/// Decides which walked entries are skipped, and counts them.
#[derive(Clone)]
pub struct Filter {
    names: Arc<globset::GlobSet>,
    skipped: Arc<AtomicUsize>,
}

impl Filter {
    /// The built-in filter.
    pub fn new() -> Self {
        let mut set = globset::GlobSetBuilder::new();
        for pattern in NAMES {
            if let Ok(glob) = globset::Glob::new(pattern) {
                set.add(glob);
            }
        }
        Self {
            names: Arc::new(set.build().unwrap_or_else(|_| globset::GlobSet::empty())),
            skipped: Arc::default(),
        }
    }

    /// `true` when `path` is a secret to skip (counted).
    pub fn skip(&self, path: &Path) -> bool {
        let by_name = path.file_name().is_some_and(|n| self.names.is_match(n));
        let by_path = PATHS.iter().any(|end| path.ends_with(end));
        let skip = by_name || by_path;
        if skip {
            self.skipped.fetch_add(1, Ordering::Relaxed);
        }
        skip
    }

    /// Entries skipped so far.
    pub fn skipped(&self) -> usize {
        self.skipped.load(Ordering::Relaxed)
    }
}

impl Default for Filter {
    fn default() -> Self {
        Self::new()
    }
}

/// The note added to a search result when sensitive entries were skipped.
pub fn note(skipped: usize) -> String {
    format!(
        "[{skipped} sensitive file{} or director{} skipped (keys, .env, credentials); read one \
         by its path if you need it.]",
        if skipped == 1 { "" } else { "s" },
        if skipped == 1 { "y" } else { "ies" },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_names_and_path_endings() {
        let f = Filter::new();
        for secret in [
            "/p/.env",
            "/p/a/.env.local",
            "/p/server.pem",
            "/p/tls/server.key",
            "/p/certs/client.p12",
            "/p/certs/client.pfx",
            "/home/u/.vault-token",
            "/p/keys/id_ed25519",
            "/h/.ssh",
            "/h/Library/Keychains",
            "/h/.aws/credentials",
            "/h/.manthan/credentials.json",
        ] {
            assert!(f.skip(Path::new(secret)), "{secret}");
        }
        for fine in [
            "/p/src/env.rs",
            "/p/pem.rs",
            "/p/credentials.rs",
            "/p/Library/x",
        ] {
            assert!(!f.skip(Path::new(fine)), "{fine}");
        }
        assert_eq!(f.skipped(), 12);
    }
}
