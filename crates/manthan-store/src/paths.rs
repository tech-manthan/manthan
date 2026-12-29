//! The `~/.manthan` layout. Every path the agent stores data under comes from here.

use std::ffi::OsString;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use manthan_agent_protocol::ThreadId;
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

use crate::StoreError;

/// Environment variable that moves the home directory (default `~/.manthan`).
pub const HOME_ENV: &str = "MANTHAN_CLI_HOME";

/// The agent's home directory (`~/.manthan`, or `MANTHAN_CLI_HOME`). Created owner-only
/// through `manthan-os`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManthanHome {
    root: PathBuf,
}

impl ManthanHome {
    /// A home at `root`.
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    /// The home from the environment: `MANTHAN_CLI_HOME` when set and not empty, else
    /// `.manthan` in the user's home directory (`HOME`, or `USERPROFILE` on Windows). `None`
    /// when neither is known.
    pub fn from_env() -> Option<Self> {
        let user_home = std::env::var_os("HOME")
            .filter(|h| !h.is_empty())
            .or_else(|| std::env::var_os("USERPROFILE"));
        Self::resolve(std::env::var_os(HOME_ENV), user_home)
    }

    /// [`ManthanHome::from_env`] with the two values passed in.
    pub fn resolve(cli_home: Option<OsString>, user_home: Option<OsString>) -> Option<Self> {
        if let Some(dir) = cli_home.filter(|d| !d.is_empty()) {
            return Some(Self::new(dir));
        }
        user_home
            .filter(|h| !h.is_empty())
            .map(|h| Self::new(PathBuf::from(h).join(".manthan")))
    }

    /// Creates the root directory (and missing parents) owner-only; an existing root is
    /// tightened to owner-only if it is not.
    pub fn ensure(&self) -> Result<(), StoreError> {
        let io = |source| StoreError::Io {
            path: self.root.clone(),
            source,
        };
        manthan_os::fs::create_private_dir_all(&self.root).map_err(io)?;
        if !manthan_os::fs::is_private(&self.root).map_err(io)? {
            manthan_os::fs::restrict_dir(&self.root).map_err(io)?;
        }
        Ok(())
    }

    /// Creates `dir` (and missing parents) owner-only, like the root; for directories the
    /// agent keeps under the home (checkpoints, auto memory).
    pub fn ensure_private_dir(&self, dir: &Path) -> Result<(), StoreError> {
        self.ensure()?;
        manthan_os::fs::create_private_dir_all(dir).map_err(|source| StoreError::Io {
            path: dir.to_owned(),
            source,
        })
    }

    /// The root directory.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// `config.toml`: providers, model, tool limits, context thresholds.
    pub fn config_file(&self) -> PathBuf {
        self.root.join("config.toml")
    }

    /// User-level `settings.json` (permission rules).
    pub fn settings_file(&self) -> PathBuf {
        self.root.join("settings.json")
    }

    /// User memory `AGENTS.md`.
    pub fn user_memory_file(&self) -> PathBuf {
        self.root.join("AGENTS.md")
    }

    /// `credentials.json`: device-login tokens per server (owner-only, never logged).
    pub fn credentials_file(&self) -> PathBuf {
        self.root.join("credentials.json")
    }

    /// The session database (`sessions.db`, SQLite with FTS5).
    pub fn database_file(&self) -> PathBuf {
        self.root.join("sessions.db")
    }

    /// `projects/`, holding one directory per project.
    pub fn projects_dir(&self) -> PathBuf {
        self.root.join("projects")
    }

    /// Per-project directory `projects/<key>/`.
    pub fn project_dir(&self, project: &ProjectKey) -> PathBuf {
        self.projects_dir().join(&project.0)
    }

    /// JSONL transcripts of a project: `projects/<key>/sessions/`.
    pub fn sessions_dir(&self, project: &ProjectKey) -> PathBuf {
        self.project_dir(project).join("sessions")
    }

    /// The transcript of one session: `projects/<key>/sessions/<thread-id>.jsonl`.
    pub fn transcript_file(&self, project: &ProjectKey, thread: ThreadId) -> PathBuf {
        self.sessions_dir(project).join(format!("{thread}.jsonl"))
    }

    /// Spilled tool outputs of a project: `projects/<key>/outputs/`.
    pub fn outputs_dir(&self, project: &ProjectKey) -> PathBuf {
        self.project_dir(project).join("outputs")
    }

    /// The shadow git repository of a project's checkpoints: `projects/<key>/checkpoints/`
    /// (a bare repository; the project's own `.git` is never touched).
    pub fn checkpoints_dir(&self, project: &ProjectKey) -> PathBuf {
        self.project_dir(project).join("checkpoints")
    }

    /// The auto-memory directory of a project: `projects/<key>/memory/`, one fact per file
    /// plus the `MEMORY.md` index.
    pub fn auto_memory_dir(&self, project: &ProjectKey) -> PathBuf {
        self.project_dir(project).join("memory")
    }
}

/// Directory name of a project under `projects/`: a readable slug of the root's last path
/// component plus a hash of the absolute root, e.g. `manthan-apps-3f2a9c1e`. Computed by this crate
/// (`ProjectKey::for_root`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ProjectKey(pub String);

/// Longest slug part of a key, in characters.
const SLUG_MAX: usize = 40;

impl ProjectKey {
    /// The key of the project rooted at `root`: slug of the last component, `-`, and the first
    /// 8 hex characters of SHA-256 of the absolute root. The root is resolved (symlinks
    /// followed) when it exists, so `/tmp/x` and `/private/tmp/x` get one key on macOS;
    /// otherwise it is made absolute against the current directory without touching the disk.
    pub fn for_root(root: &Path) -> Self {
        let absolute = std::fs::canonicalize(root)
            .or_else(|_| std::path::absolute(root))
            .unwrap_or_else(|_| root.to_owned());
        Self::for_absolute(&absolute)
    }

    /// The key of an already absolute, resolved root (no file system access).
    pub fn for_absolute(root: &Path) -> Self {
        let hash = Sha256::digest(root.as_os_str().as_encoded_bytes());
        let hex = hash[..4].iter().fold(String::new(), |mut hex, b| {
            let _ = write!(hex, "{b:02x}");
            hex
        });
        let name = root
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        Self(format!("{}-{hex}", slug(&name)))
    }
}

/// Lowercase ASCII letters, digits, `.`, `_` and `-`; runs of anything else become one `-`.
fn slug(name: &str) -> String {
    let mut out = String::new();
    for c in name.chars() {
        if c.is_ascii_alphanumeric() || c == '_' || c == '.' {
            out.push(c.to_ascii_lowercase());
        } else if !out.ends_with('-') {
            out.push('-');
        }
    }
    let trimmed: String = out
        .trim_matches(|c| c == '-' || c == '.')
        .chars()
        .take(SLUG_MAX)
        .collect();
    if trimmed.is_empty() {
        "root".to_owned()
    } else {
        trimmed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slugs() {
        for (name, want) in [
            ("manthan-apps", "manthan-apps"),
            ("My Project", "my-project"),
            ("..", "root"),
            ("", "root"),
            ("a//b  c", "a-b-c"),
            ("über_x.rs", "ber_x.rs"),
            ("---", "root"),
        ] {
            assert_eq!(slug(name), want, "{name:?}");
        }
        assert_eq!(slug(&"x".repeat(100)).len(), SLUG_MAX);
    }

    #[test]
    fn key_is_slug_plus_eight_hex_of_the_absolute_root() {
        let key = ProjectKey::for_absolute(Path::new("/work/manthan-apps"));
        let (name, hex) = key.0.rsplit_once('-').unwrap();
        assert_eq!(name, "manthan-apps");
        assert_eq!(hex.len(), 8);
        assert!(hex.chars().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(
            key,
            ProjectKey::for_absolute(Path::new("/other/manthan-apps"))
        );
        assert_eq!(
            key,
            ProjectKey::for_absolute(Path::new("/work/manthan-apps"))
        );
    }

    #[test]
    fn key_resolves_symlinks_and_relative_roots() {
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().join("proj");
        std::fs::create_dir(&real).unwrap();
        let canonical = std::fs::canonicalize(&real).unwrap();
        assert_eq!(
            ProjectKey::for_root(&real),
            ProjectKey::for_absolute(&canonical)
        );
        #[cfg(unix)]
        {
            let link = dir.path().join("link");
            std::os::unix::fs::symlink(&real, &link).unwrap();
            assert_eq!(ProjectKey::for_root(&link), ProjectKey::for_root(&real));
        }
        let missing = ProjectKey::for_root(Path::new("does-not-exist-here"));
        assert!(missing.0.starts_with("does-not-exist-here-"));
    }

    #[test]
    fn home_from_env_values() {
        let cases: [(Option<&str>, Option<&str>, Option<&str>); 5] = [
            (Some("/x/home"), Some("/u"), Some("/x/home")),
            (Some(""), Some("/u"), Some("/u/.manthan")),
            (None, Some("/u"), Some("/u/.manthan")),
            (None, Some(""), None),
            (None, None, None),
        ];
        for (cli, user, want) in cases {
            let got = ManthanHome::resolve(cli.map(OsString::from), user.map(OsString::from));
            assert_eq!(got, want.map(ManthanHome::new), "{cli:?} {user:?}");
        }
    }

    #[test]
    fn layout() {
        let home = ManthanHome::new("/h");
        let key = ProjectKey("p-0011aabb".into());
        let id = ThreadId::new_v7();
        assert_eq!(
            home.transcript_file(&key, id),
            PathBuf::from(format!("/h/projects/p-0011aabb/sessions/{id}.jsonl"))
        );
        assert_eq!(home.database_file(), PathBuf::from("/h/sessions.db"));
        assert_eq!(
            home.outputs_dir(&key),
            PathBuf::from("/h/projects/p-0011aabb/outputs")
        );
        assert_eq!(
            home.checkpoints_dir(&key),
            PathBuf::from("/h/projects/p-0011aabb/checkpoints")
        );
        assert_eq!(
            home.auto_memory_dir(&key),
            PathBuf::from("/h/projects/p-0011aabb/memory")
        );
    }

    #[test]
    fn ensure_creates_an_owner_only_root() {
        let dir = tempfile::tempdir().unwrap();
        let home = ManthanHome::new(dir.path().join("a").join(".manthan"));
        home.ensure().unwrap();
        assert!(manthan_os::fs::is_private(home.root()).unwrap());
        home.ensure().unwrap();
    }
}
