//! Linux: `bwrap` (bubblewrap) when it is on `PATH` and user namespaces work.
//!
//! The whole file system is bound read-only; writable roots are bound again writable, the
//! protected entries inside them read-only on top, and denied paths are covered (an empty
//! `tmpfs` over a directory, `/dev/null` over a file). Processes get their own PID, IPC and UTS
//! namespaces, a new session (no typing into the parent's terminal) and die with the parent.
//! The network namespace is always new: with no network nothing is reachable; with the proxy
//! the helper inside listens on the proxy's loopback port and forwards each connection over a
//! Unix socket bound into the sandbox; with full network the host's namespace is kept. The
//! helper also applies the seccomp filter before it runs the command.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use crate::helper::{HelperArgs, HelperMode};
use crate::policy::{self, PROTECTED};
use crate::{
    CommandSpec, Mechanism, NetworkAccess, ProxyHandle, Sandbox, SandboxError, SandboxMode,
    SandboxPolicy, SandboxStatus,
};

/// What the builder needs besides the policy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BwrapPlan {
    /// The `bwrap` program.
    pub bwrap: PathBuf,
    /// The `manthan` binary that runs the helper inside.
    pub helper: PathBuf,
    /// Writable directories (resolved; empty in `read_only`).
    pub writable: Vec<PathBuf>,
    /// Protected entries that exist inside the writable roots (bound read-only).
    pub protected: Vec<PathBuf>,
    /// Protected directories that do not exist yet: an empty read-only `tmpfs` takes their
    /// place, so a command cannot create them and plant files inside (bubblewrap can only make
    /// existing paths read-only). Leaves an empty directory behind on the host.
    pub sealed: Vec<PathBuf>,
    /// Denied paths that exist, each with whether it is a directory.
    pub deny_read: Vec<(PathBuf, bool)>,
    /// A private writable `/tmp`.
    pub private_tmp: bool,
    /// Network.
    pub network: BwrapNetwork,
}

/// Network part of a plan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BwrapNetwork {
    /// New, empty network namespace.
    None,
    /// New namespace, with the helper bridging `port` to the proxy's Unix socket.
    Proxy {
        /// Loopback port the commands use (the same as the proxy's on the host).
        port: u16,
        /// The proxy's Unix socket on the host.
        socket: PathBuf,
    },
    /// The host's network.
    Full,
}

fn s(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

/// The `bwrap` arguments for `plan` around `command` (program first).
#[must_use]
pub fn arguments(plan: &BwrapPlan, policy: &SandboxPolicy, command: &CommandSpec) -> Vec<String> {
    let mut a: Vec<String> = [
        "--die-with-parent",
        "--new-session",
        "--unshare-user-try",
        "--unshare-pid",
        "--unshare-ipc",
        "--unshare-uts",
        "--unshare-cgroup-try",
        "--ro-bind",
        "/",
        "/",
        "--dev",
        "/dev",
        "--proc",
        "/proc",
    ]
    .iter()
    .map(|x| (*x).to_owned())
    .collect();
    if plan.network != BwrapNetwork::Full {
        a.push("--unshare-net".to_owned());
    }
    if plan.private_tmp {
        a.extend(["--tmpfs".to_owned(), "/tmp".to_owned()]);
    }
    for w in &plan.writable {
        a.extend(["--bind".to_owned(), s(w), s(w)]);
    }
    for p in &plan.protected {
        a.extend(["--ro-bind".to_owned(), s(p), s(p)]);
    }
    for p in &plan.sealed {
        a.extend(["--tmpfs".to_owned(), s(p), "--remount-ro".to_owned(), s(p)]);
    }
    for (p, dir) in &plan.deny_read {
        if *dir {
            a.extend(["--tmpfs".to_owned(), s(p), "--remount-ro".to_owned(), s(p)]);
        } else {
            a.extend(["--ro-bind".to_owned(), "/dev/null".to_owned(), s(p)]);
        }
    }
    if let BwrapNetwork::Proxy { socket, .. } = &plan.network {
        a.extend(["--bind".to_owned(), s(socket), s(socket)]);
    }
    a.extend(["--chdir".to_owned(), s(&command.cwd)]);
    a.push("--".to_owned());
    let helper = HelperArgs {
        mode: HelperMode::Seccomp,
        policy: policy.clone(),
        proxy_port: match &plan.network {
            BwrapNetwork::Proxy { port, .. } => Some(*port),
            _ => None,
        },
        bridge_socket: match &plan.network {
            BwrapNetwork::Proxy { socket, .. } => Some(socket.clone()),
            _ => None,
        },
        program: command.program.clone(),
        args: command.args.clone(),
    };
    a.push(s(&plan.helper));
    a.extend(helper.to_args());
    a
}

/// The plan for `policy`, looking at the file system for what exists.
pub fn plan_for(
    bwrap: PathBuf,
    helper: PathBuf,
    policy: &SandboxPolicy,
    proxy: Option<&ProxyHandle>,
) -> Result<BwrapPlan, SandboxError> {
    policy::validate(policy)?;
    let writable = policy::effective_writable(policy);
    let mut protected = Vec::new();
    let mut sealed = Vec::new();
    for root in &writable {
        let (ro, missing) = protected_paths(root);
        protected.extend(ro);
        sealed.extend(missing);
    }
    let mut deny_read = Vec::new();
    for d in &policy.deny_read {
        let p = policy::real_path(d);
        if let Ok(meta) = std::fs::metadata(&p) {
            deny_read.push((p, meta.is_dir()));
        }
    }
    let network = match &policy.network {
        NetworkAccess::Full => BwrapNetwork::Full,
        NetworkAccess::Proxy { .. } => {
            let Some(h) = proxy else {
                return Err(SandboxError::Policy(
                    "network through the proxy needs a running egress proxy".to_owned(),
                ));
            };
            let Some(socket) = h.unix_socket.clone() else {
                return Err(SandboxError::Policy(
                    "bubblewrap reaches the proxy over a Unix socket, and this proxy has none"
                        .to_owned(),
                ));
            };
            BwrapNetwork::Proxy {
                port: h.port,
                socket,
            }
        }
        _ => BwrapNetwork::None,
    };
    Ok(BwrapPlan {
        bwrap,
        helper,
        writable,
        protected,
        sealed,
        deny_read,
        private_tmp: policy.allow_temp,
        network,
    })
}

/// The read-only binds and the sealed directories for one writable root.
///
/// An entry with a `*` (for example `.manthan/settings*.json`) can name files that do not exist
/// yet, and bubblewrap cannot make a missing file read-only, so the directory that holds it is
/// bound read-only as a whole. A protected directory that is missing while its parent exists is
/// sealed. A root that does not exist yields nothing.
#[must_use]
pub fn protected_paths(root: &Path) -> (Vec<PathBuf>, Vec<PathBuf>) {
    let mut ro: Vec<PathBuf> = Vec::new();
    let mut sealed: Vec<PathBuf> = Vec::new();
    if !root.is_dir() {
        return (ro, sealed);
    }
    for entry in PROTECTED {
        let trimmed = entry.trim_end_matches('/');
        let (dir, name) = trimmed.rsplit_once('/').unwrap_or(("", trimmed));
        let parent = root.join(dir);
        if name.contains('*') {
            if parent.is_dir() {
                ro.push(parent);
            } else if parent.parent().is_some_and(Path::is_dir) {
                sealed.push(parent);
            }
        } else if entry.ends_with('/') {
            let p = root.join(trimmed);
            if p.exists() {
                ro.push(p);
            } else if parent.is_dir() {
                sealed.push(p);
            }
        } else {
            ro.extend(existing_matches(root, entry));
        }
    }
    ro.sort();
    ro.dedup();
    sealed.sort();
    sealed.dedup();
    (ro, sealed)
}

/// Existing paths under `root` matching one [`PROTECTED`] entry.
pub fn existing_matches(root: &Path, entry: &str) -> Vec<PathBuf> {
    let entry = entry.trim_end_matches('/');
    let Some((dir, name)) = entry.rsplit_once('/') else {
        let p = root.join(entry);
        return if p.exists() { vec![p] } else { Vec::new() };
    };
    let base = root.join(dir);
    match name.split_once('*') {
        None => {
            let p = base.join(name);
            if p.exists() { vec![p] } else { Vec::new() }
        }
        Some((before, after)) => {
            let mut out: Vec<PathBuf> = std::fs::read_dir(&base)
                .into_iter()
                .flatten()
                .filter_map(Result::ok)
                .filter(|e| {
                    let n = e.file_name().to_string_lossy().into_owned();
                    n.len() >= before.len() + after.len()
                        && n.starts_with(before)
                        && n.ends_with(after)
                })
                .map(|e| e.path())
                .collect();
            out.sort();
            out
        }
    }
}

/// Finds `name` on `PATH`.
#[must_use]
pub fn which(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|d| d.join(name))
        .find(|p| p.is_file())
}

/// The bubblewrap sandbox.
#[derive(Debug)]
pub struct Bubblewrap {
    helper: PathBuf,
    status: OnceLock<(SandboxStatus, Option<PathBuf>)>,
}

impl Bubblewrap {
    /// Bubblewrap that runs `helper` (the `manthan` binary) inside.
    #[must_use]
    pub fn new(helper: PathBuf) -> Self {
        Self {
            helper,
            status: OnceLock::new(),
        }
    }

    fn probe(&self) -> &(SandboxStatus, Option<PathBuf>) {
        self.status.get_or_init(|| {
            if !cfg!(target_os = "linux") {
                return (
                    SandboxStatus::Unavailable {
                        reason: "bubblewrap is used only on Linux".to_owned(),
                    },
                    None,
                );
            }
            let Some(bwrap) = which("bwrap") else {
                return (
                    SandboxStatus::Unavailable {
                        reason: "bwrap is not on PATH (install the bubblewrap package)".to_owned(),
                    },
                    None,
                );
            };
            let out = std::process::Command::new(&bwrap)
                .args([
                    "--unshare-user-try",
                    "--unshare-net",
                    "--ro-bind",
                    "/",
                    "/",
                    "--dev",
                    "/dev",
                    "--",
                    "true",
                ])
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::piped())
                .output();
            match out {
                Ok(o) if o.status.success() => (
                    SandboxStatus::Available {
                        mechanism: Mechanism::Bubblewrap.as_str().to_owned(),
                    },
                    Some(bwrap),
                ),
                Ok(o) => (
                    SandboxStatus::Unavailable {
                        reason: format!(
                            "bwrap cannot create namespaces here (unprivileged user namespaces \
                             may be turned off, e.g. by AppArmor): {}",
                            String::from_utf8_lossy(&o.stderr).trim()
                        ),
                    },
                    None,
                ),
                Err(e) => (
                    SandboxStatus::Unavailable {
                        reason: format!("cannot run bwrap: {e}"),
                    },
                    None,
                ),
            }
        })
    }
}

impl Sandbox for Bubblewrap {
    fn mechanism(&self) -> Mechanism {
        Mechanism::Bubblewrap
    }

    fn status(&self) -> SandboxStatus {
        self.probe().0.clone()
    }

    fn wrap(
        &self,
        command: CommandSpec,
        policy: &SandboxPolicy,
        proxy: Option<&ProxyHandle>,
    ) -> Result<CommandSpec, SandboxError> {
        if policy.mode == SandboxMode::Off {
            return Ok(command);
        }
        let (status, bwrap) = self.probe();
        let Some(bwrap) = bwrap else {
            let SandboxStatus::Unavailable { reason } = status else {
                return Err(SandboxError::Unavailable("bwrap not found".to_owned()));
            };
            return Err(SandboxError::Unavailable(reason.clone()));
        };
        let plan = plan_for(bwrap.clone(), self.helper.clone(), policy, proxy)?;
        let args = arguments(&plan, policy, &command);
        let mut env = command.env.clone();
        crate::add_network_env(&mut env, policy, proxy);
        Ok(CommandSpec {
            program: s(&plan.bwrap),
            args,
            cwd: command.cwd,
            env,
            clear_env: command.clear_env,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn protected_paths_cover_files_that_do_not_exist_yet() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        // Nothing there: `.manthan` is sealed; no `.git`, so nothing for its entries.
        assert_eq!(
            protected_paths(root),
            (Vec::new(), vec![root.join(".manthan")])
        );
        std::fs::create_dir_all(root.join(".manthan")).unwrap();
        std::fs::create_dir_all(root.join(".git")).unwrap();
        std::fs::write(root.join(".git/config"), "").unwrap();
        // `.manthan` read-only as a whole, `.git/hooks` sealed, `.git/config` read-only.
        assert_eq!(
            protected_paths(root),
            (
                vec![root.join(".git/config"), root.join(".manthan")],
                vec![root.join(".git/hooks")]
            )
        );
        std::fs::create_dir_all(root.join(".git/hooks")).unwrap();
        assert_eq!(
            protected_paths(root).0,
            vec![
                root.join(".git/config"),
                root.join(".git/hooks"),
                root.join(".manthan")
            ]
        );
        assert_eq!(
            protected_paths(&root.join("missing")),
            (Vec::new(), Vec::new())
        );
    }

    #[test]
    fn protected_matches_only_what_exists() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join(".manthan")).unwrap();
        std::fs::create_dir_all(root.join(".git/hooks")).unwrap();
        std::fs::write(root.join(".manthan/settings.json"), "{}").unwrap();
        std::fs::write(root.join(".manthan/settings.local.json"), "{}").unwrap();
        std::fs::write(root.join(".manthan/other.json"), "{}").unwrap();
        assert_eq!(
            existing_matches(root, ".manthan/settings*.json"),
            vec![
                root.join(".manthan/settings.json"),
                root.join(".manthan/settings.local.json")
            ]
        );
        assert_eq!(
            existing_matches(root, ".manthan/mcp*.json"),
            Vec::<PathBuf>::new()
        );
        assert_eq!(
            existing_matches(root, ".git/hooks/"),
            vec![root.join(".git/hooks")]
        );
        assert_eq!(existing_matches(root, ".git/config"), Vec::<PathBuf>::new());
    }
}
