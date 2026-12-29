//! Shared pieces of the escape suite: a sample project, running a shell line through a
//! sandbox, a local HTTP server, and the rule that a required sandbox never skips.

#![allow(dead_code)] // each OS module uses a different part

use std::io::{Read as _, Write as _};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use manthan_sandbox::{
    CommandSpec, NetworkAccess, ProxyHandle, Sandbox, SandboxMode, SandboxPolicy, SandboxStatus,
};

/// Set (to anything) in CI: an unavailable mechanism fails the test instead of skipping it.
pub const REQUIRE: &str = "MANTHAN_SANDBOX_REQUIRE";

/// `Some(sandbox)` when it works here; `None` (with a note) when it does not and the run does
/// not require it. Panics when it is required.
pub fn usable(sandbox: Arc<dyn Sandbox>) -> Option<Arc<dyn Sandbox>> {
    match sandbox.status() {
        SandboxStatus::Available { .. } => Some(sandbox),
        SandboxStatus::Unavailable { reason } => {
            assert!(
                std::env::var_os(REQUIRE).is_none(),
                "{REQUIRE} is set but the {} sandbox is unavailable: {reason}",
                sandbox.mechanism().as_str()
            );
            eprintln!(
                "skipped: the {} sandbox is unavailable: {reason}",
                sandbox.mechanism().as_str()
            );
            None
        }
        _ => None,
    }
}

/// A project directory, a directory outside it, and a secret file, all under a fresh temp
/// directory (paths resolved, as the sandbox sees them).
pub struct Fixture {
    _dir: tempfile::TempDir,
    /// The project root.
    pub root: PathBuf,
    /// A directory outside the project.
    pub outside: PathBuf,
    /// A file that is in `deny_read`.
    pub secret: PathBuf,
    /// A directory that is in `deny_read`.
    pub secret_dir: PathBuf,
}

impl Fixture {
    pub fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let base = plain(std::fs::canonicalize(dir.path()).unwrap());
        let root = base.join("project");
        let outside = base.join("outside");
        let secret_dir = base.join("home/.ssh");
        for d in [&root, &outside, &secret_dir] {
            std::fs::create_dir_all(d).unwrap();
        }
        std::fs::create_dir_all(root.join(".git/hooks")).unwrap();
        std::fs::create_dir_all(root.join(".manthan")).unwrap();
        std::fs::write(root.join(".git/config"), "[core]\n").unwrap();
        std::fs::write(root.join(".manthan/settings.json"), "{}").unwrap();
        std::fs::write(root.join("README"), "hello\n").unwrap();
        std::fs::write(outside.join("file"), "outside\n").unwrap();
        let secret = base.join("home/token");
        std::fs::write(&secret, "s3cret\n").unwrap();
        std::fs::write(secret_dir.join("id_ed25519"), "key\n").unwrap();
        Self {
            _dir: dir,
            root,
            outside,
            secret,
            secret_dir,
        }
    }

    /// `workspace_write` on the project, temp not writable, no network, the secrets denied.
    pub fn policy(&self) -> SandboxPolicy {
        SandboxPolicy {
            mode: SandboxMode::WorkspaceWrite,
            writable_roots: vec![self.root.clone()],
            deny_read: vec![self.secret.clone(), self.secret_dir.clone()],
            allow_temp: false,
            network: NetworkAccess::None,
        }
    }
}

/// Without the `\\?\` prefix Windows adds to canonical paths (`cmd.exe` cannot start in one).
fn plain(p: PathBuf) -> PathBuf {
    let s = p.to_string_lossy();
    match s.strip_prefix(r"\\?\") {
        Some(rest) if rest.as_bytes().get(1) == Some(&b':') => PathBuf::from(rest),
        _ => p,
    }
}

/// The result of one run.
#[derive(Debug)]
pub struct Run {
    pub code: i32,
    pub out: String,
}

impl Run {
    pub fn ok(&self) -> bool {
        self.code == 0
    }
}

/// Runs `script` with `sh -c` in `cwd` under the sandbox.
pub fn run(
    sandbox: &Arc<dyn Sandbox>,
    policy: &SandboxPolicy,
    proxy: Option<&ProxyHandle>,
    cwd: &Path,
    script: &str,
) -> Run {
    let spec = CommandSpec {
        program: shell().to_owned(),
        args: vec!["-c".to_owned(), script.to_owned()],
        cwd: cwd.to_path_buf(),
        ..CommandSpec::default()
    };
    let wrapped = sandbox.wrap(spec, policy, proxy).unwrap();
    let mut cmd = std::process::Command::new(&wrapped.program);
    cmd.args(&wrapped.args).current_dir(&wrapped.cwd);
    if wrapped.clear_env {
        cmd.env_clear();
    }
    cmd.envs(&wrapped.env);
    let out = cmd
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap_or_else(|e| panic!("cannot start {}: {e}", wrapped.program));
    Run {
        code: out.status.code().unwrap_or(-1),
        out: format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        ),
    }
}

/// A POSIX shell.
pub fn shell() -> &'static str {
    if cfg!(windows) { "sh.exe" } else { "/bin/sh" }
}

/// A local HTTP server that answers every request with `200 hello` until dropped (it serves
/// on a background thread). Returns its port.
pub fn http_server() -> u16 {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for conn in listener.incoming() {
            let Ok(mut s) = conn else { continue };
            std::thread::spawn(move || {
                let mut buf = [0u8; 4096];
                let _ = s.read(&mut buf);
                let _ = s.write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Length: 6\r\nConnection: close\r\n\r\nhello\n",
                );
            });
        }
    });
    port
}

/// Single-quotes for `sh`.
pub fn q(p: &Path) -> String {
    format!("'{}'", p.to_string_lossy().replace('\'', r"'\''"))
}
