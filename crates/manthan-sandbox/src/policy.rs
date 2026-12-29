//! Building a [`SandboxPolicy`] from what the session knows (project root, mode, settings), and
//! the paths every mechanism treats specially.
//!
//! Conventions every mechanism follows (`docs/specs/agent-settings.md` § Sandbox):
//! - the project root is the **first** writable root; [`build_policy`] puts it there. A policy in
//!   `workspace_write` with no writable root is refused by `wrap`.
//! - inside each writable root the [`PROTECTED`] entries stay read-only, so a sandboxed command
//!   cannot change the agent's own settings, MCP servers or git hooks behind the user's back.
//! - `deny_read` holds absolute paths; [`sensitive_paths`] gives the built-in list.

use std::path::{Component, Path, PathBuf};

use crate::{NetworkAccess, SandboxMode, SandboxPolicy};

/// Entries inside every writable root that stay read-only, relative to the root. A trailing `/`
/// marks a directory (protected with everything below it); `*` matches any characters within
/// one file name.
pub const PROTECTED: &[&str] = &[
    ".manthan/settings*.json",
    ".manthan/mcp*.json",
    ".git/hooks/",
    ".git/config",
];

/// Names that stay read-only as a whole (so they cannot be renamed away and replaced): the
/// directories that hold the [`PROTECTED`] entries.
pub const PROTECTED_DIRS: &[&str] = &[".manthan", ".git"];

/// Credential files and directories under the user's home that a sandboxed command may not
/// read. Kept in step with the sensitive-path list of the tools and the permission engine.
pub const HOME_SECRETS: &[&str] = &[
    ".ssh",
    ".gnupg",
    ".aws",
    ".azure",
    ".config/gcloud",
    ".kube",
    ".docker/config.json",
    ".netrc",
    ".git-credentials",
    ".pgpass",
    ".npmrc",
    ".pypirc",
    ".password-store",
    ".vault-token",
    ".cargo/credentials",
    ".cargo/credentials.toml",
    ".config/gh/hosts.yml",
    ".config/hub",
    ".terraform.d/credentials.tfrc.json",
    ".local/share/keyrings",
    "Library/Keychains",
    "AppData/Roaming/Microsoft/Credentials",
    "AppData/Local/Microsoft/Credentials",
    "AppData/Roaming/Microsoft/Protect",
];

/// Files in the Manthan home a sandboxed command may not read.
pub const MANTHAN_SECRETS: &[&str] = &[
    "credentials.json",
    "sessions.db",
    "sessions.db-wal",
    "sessions.db-shm",
];

/// What [`build_policy`] needs.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PolicyInputs {
    /// The project root (absolute).
    pub project_root: PathBuf,
    /// Plan mode: nothing in the project is writable.
    pub read_only: bool,
    /// Extra writable directories (`permissions.additionalDirectories`, `sandbox.writableRoots`),
    /// absolute or starting with `~/`; relative entries are resolved against the project root.
    pub writable_roots: Vec<PathBuf>,
    /// The merged `sandbox.network.allowedDomains`; empty means no network.
    pub allowed_domains: Vec<String>,
    /// The user's home directory, for `~/` and the built-in secret list.
    pub user_home: Option<PathBuf>,
    /// The Manthan home (`~/.manthan`).
    pub manthan_home: Option<PathBuf>,
}

/// The policy for commands of a session: `workspace_write` (or `read_only` in plan mode) with
/// the project root first among the writable roots, temp writable, network through the proxy
/// when some host is allowed (else none), and [`sensitive_paths`] unreadable.
#[must_use]
pub fn build_policy(inputs: &PolicyInputs) -> SandboxPolicy {
    let root = lexical_clean(&inputs.project_root);
    let mut writable_roots = Vec::new();
    if !inputs.read_only {
        writable_roots.push(root.clone());
        for extra in &inputs.writable_roots {
            let path = resolve(extra, &root, inputs.user_home.as_deref());
            if !writable_roots.contains(&path) {
                writable_roots.push(path);
            }
        }
    }
    let mut domains: Vec<String> = Vec::new();
    for d in &inputs.allowed_domains {
        let d = d.trim();
        if !d.is_empty() && !domains.iter().any(|x| x.eq_ignore_ascii_case(d)) {
            domains.push(d.to_owned());
        }
    }
    SandboxPolicy {
        mode: if inputs.read_only {
            SandboxMode::ReadOnly
        } else {
            SandboxMode::WorkspaceWrite
        },
        writable_roots,
        deny_read: sensitive_paths(
            inputs.user_home.as_deref(),
            inputs.manthan_home.as_deref(),
            Some(&root),
        ),
        allow_temp: true,
        network: if domains.is_empty() {
            NetworkAccess::None
        } else {
            NetworkAccess::Proxy {
                allow_domains: domains,
            }
        },
    }
}

/// The built-in unreadable paths: [`HOME_SECRETS`] under `user_home`, [`MANTHAN_SECRETS`] under
/// `manthan_home`, and the `.env` files at the top of the project (those that exist now).
#[must_use]
pub fn sensitive_paths(
    user_home: Option<&Path>,
    manthan_home: Option<&Path>,
    project_root: Option<&Path>,
) -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Some(home) = user_home {
        out.extend(HOME_SECRETS.iter().map(|p| home.join(p)));
    }
    if let Some(home) = manthan_home {
        out.extend(MANTHAN_SECRETS.iter().map(|p| home.join(p)));
    }
    if let Some(root) = project_root
        && let Ok(entries) = std::fs::read_dir(root)
    {
        let mut env_files: Vec<PathBuf> = entries
            .filter_map(Result::ok)
            .filter(|e| e.file_name().to_string_lossy().starts_with(".env"))
            .map(|e| e.path())
            .collect();
        env_files.sort();
        out.extend(env_files);
    }
    out
}

/// `path` made absolute: `~/x` under `home`, relative paths under `base`, `.`/`..` removed.
#[must_use]
pub fn resolve(path: &Path, base: &Path, home: Option<&Path>) -> PathBuf {
    let text = path.to_string_lossy();
    let joined = match (text.strip_prefix("~/"), home) {
        (Some(rest), Some(home)) => home.join(rest),
        _ if text == "~" && home.is_some() => home.map(Path::to_path_buf).unwrap_or_default(),
        _ if path.is_absolute() => path.to_path_buf(),
        _ => base.join(path),
    };
    lexical_clean(&joined)
}

/// Removes `.` and resolves `..` without touching the file system.
#[must_use]
pub fn lexical_clean(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in path.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    out.push(c);
                }
            }
            other => out.push(other),
        }
    }
    out
}

/// The real location of `path`: symlinks resolved for the part that exists, the rest appended.
/// Seatbelt and Landlock see real paths, so policies are resolved before they are applied.
#[must_use]
pub fn real_path(path: &Path) -> PathBuf {
    let path = lexical_clean(path);
    if let Ok(p) = std::fs::canonicalize(&path) {
        return p;
    }
    let mut rest = Vec::new();
    let mut cur = path.as_path();
    while let Some(parent) = cur.parent() {
        if let Some(name) = cur.file_name() {
            rest.push(name.to_owned());
        }
        if let Ok(base) = std::fs::canonicalize(parent) {
            let mut out = base;
            for name in rest.iter().rev() {
                out.push(name);
            }
            return out;
        }
        cur = parent;
    }
    path
}

/// The per-user temporary directory, resolved (`$TMPDIR` on macOS).
#[must_use]
pub fn temp_dir() -> PathBuf {
    real_path(&std::env::temp_dir())
}

/// Whether `path` is `root` or below it (component-wise, no file-system access).
#[must_use]
pub fn is_within(path: &Path, root: &Path) -> bool {
    lexical_clean(path).starts_with(lexical_clean(root))
}

/// The policy's writable directories as the mechanisms apply them: none in `off` or
/// `read_only`, else every writable root (resolved).
#[must_use]
pub fn effective_writable(policy: &SandboxPolicy) -> Vec<PathBuf> {
    match policy.mode {
        SandboxMode::WorkspaceWrite => {
            let mut out: Vec<PathBuf> = Vec::new();
            for r in &policy.writable_roots {
                let r = real_path(r);
                if !out.contains(&r) {
                    out.push(r);
                }
            }
            out
        }
        SandboxMode::Off | SandboxMode::ReadOnly => Vec::new(),
    }
}

/// Checks what every mechanism needs: absolute paths, and a writable root in `workspace_write`.
pub fn validate(policy: &SandboxPolicy) -> Result<(), crate::SandboxError> {
    for p in policy.writable_roots.iter().chain(&policy.deny_read) {
        if !p.is_absolute() {
            return Err(crate::SandboxError::Policy(format!(
                "{} is not an absolute path",
                p.display()
            )));
        }
    }
    if policy.mode == SandboxMode::WorkspaceWrite && policy.writable_roots.is_empty() {
        return Err(crate::SandboxError::Policy(
            "workspace_write needs at least one writable root (the project root first)".to_owned(),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    fn inputs(root: &Path) -> PolicyInputs {
        PolicyInputs {
            project_root: root.to_path_buf(),
            user_home: Some(PathBuf::from("/home/dev")),
            manthan_home: Some(PathBuf::from("/home/dev/.manthan")),
            ..PolicyInputs::default()
        }
    }

    #[test]
    #[cfg(unix)] // Unix absolute paths
    fn default_policy_writes_the_project_and_has_no_network() {
        let p = build_policy(&inputs(Path::new("/work/app")));
        assert_eq!(p.mode, SandboxMode::WorkspaceWrite);
        assert_eq!(p.writable_roots, vec![PathBuf::from("/work/app")]);
        assert!(p.allow_temp);
        assert_eq!(p.network, NetworkAccess::None);
        assert!(p.deny_read.contains(&PathBuf::from("/home/dev/.ssh")));
        assert!(
            p.deny_read
                .contains(&PathBuf::from("/home/dev/.manthan/credentials.json"))
        );
        assert!(
            p.deny_read
                .contains(&PathBuf::from("/home/dev/.manthan/sessions.db"))
        );
        validate(&p).unwrap();
    }

    #[test]
    #[cfg(unix)] // Unix absolute paths
    fn plan_mode_is_read_only_with_no_roots() {
        let mut i = inputs(Path::new("/work/app"));
        i.read_only = true;
        i.writable_roots = vec![PathBuf::from("/x")];
        let p = build_policy(&i);
        assert_eq!(p.mode, SandboxMode::ReadOnly);
        assert_eq!(p.writable_roots, Vec::<PathBuf>::new());
        validate(&p).unwrap();
    }

    #[test]
    fn extra_roots_are_resolved_and_deduplicated() {
        let mut i = inputs(Path::new("/work/app"));
        i.writable_roots = vec![
            PathBuf::from("~/.cache/pip"),
            PathBuf::from("../shared"),
            PathBuf::from("/work/app"),
            PathBuf::from("/opt/./x/../y"),
        ];
        let p = build_policy(&i);
        assert_eq!(
            p.writable_roots,
            vec![
                PathBuf::from("/work/app"),
                PathBuf::from("/home/dev/.cache/pip"),
                PathBuf::from("/work/shared"),
                PathBuf::from("/opt/y"),
            ]
        );
    }

    #[test]
    fn domains_make_a_proxy_policy() {
        let mut i = inputs(Path::new("/work/app"));
        i.allowed_domains = vec![
            "crates.io".into(),
            " ".into(),
            "CRATES.io".into(),
            "*.crates.io".into(),
        ];
        let p = build_policy(&i);
        assert_eq!(
            p.network,
            NetworkAccess::Proxy {
                allow_domains: vec!["crates.io".into(), "*.crates.io".into()]
            }
        );
    }

    #[test]
    fn env_files_at_the_project_top_are_unreadable() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(".env"), "A=1").unwrap();
        std::fs::write(dir.path().join(".env.local"), "A=1").unwrap();
        std::fs::write(dir.path().join("main.rs"), "").unwrap();
        let list = sensitive_paths(None, None, Some(dir.path()));
        assert_eq!(
            list,
            vec![dir.path().join(".env"), dir.path().join(".env.local")]
        );
    }

    #[test]
    fn validate_refuses_relative_paths_and_rootless_writes() {
        let p = SandboxPolicy {
            mode: SandboxMode::WorkspaceWrite,
            ..SandboxPolicy::default()
        };
        assert!(validate(&p).is_err());
        let p = SandboxPolicy {
            mode: SandboxMode::ReadOnly,
            deny_read: vec![PathBuf::from("rel")],
            ..SandboxPolicy::default()
        };
        assert!(validate(&p).is_err());
    }

    #[test]
    fn real_path_resolves_the_existing_part() {
        let dir = tempfile::tempdir().unwrap();
        let real = std::fs::canonicalize(dir.path()).unwrap();
        assert_eq!(real_path(&dir.path().join("a/b")), real.join("a/b"));
        assert_eq!(real_path(dir.path()), real);
    }

    #[test]
    fn within_and_clean() {
        assert!(is_within(Path::new("/a/b/../b/c"), Path::new("/a/b")));
        assert!(!is_within(Path::new("/a/bc"), Path::new("/a/b")));
        assert_eq!(
            resolve(Path::new("~"), Path::new("/w"), Some(Path::new("/h"))),
            PathBuf::from("/h")
        );
        assert_eq!(
            resolve(Path::new("~/x"), Path::new("/w"), None),
            PathBuf::from("/w/~/x")
        );
    }
}
