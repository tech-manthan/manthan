//! The hidden `manthan sandbox-exec` helper: the `manthan` binary run again, which confines
//! itself and then runs the command.
//!
//! Linux (Landlock mode): applies a Landlock ruleset and a seccomp filter to itself, then
//! `exec`s the command, so the command keeps the helper's process id. Inside bubblewrap
//! (seccomp mode): applies the seccomp filter, and when the policy uses the proxy also bridges
//! the loopback port to the proxy's Unix socket while the command runs. Windows: starts the
//! command in an AppContainer with a restricted token inside a Job Object.
//!
//! The helper is started only by [`crate::Sandbox::wrap`]; its arguments are an internal format
//! ([`HelperArgs`]) and may change between versions.

use std::path::PathBuf;

use crate::SandboxPolicy;

/// The subcommand name.
pub const SUBCOMMAND: &str = "sandbox-exec";

/// Exit code when the helper cannot set the sandbox up (the command did not run).
pub const SETUP_FAILED: i32 = 125;

/// What the helper applies.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HelperMode {
    /// Landlock and seccomp (Linux without bubblewrap).
    Landlock,
    /// Seccomp only, and the proxy bridge when asked (inside bubblewrap).
    Seccomp,
    /// AppContainer, restricted token and Job Object (Windows).
    AppContainer,
}

impl HelperMode {
    fn as_str(self) -> &'static str {
        match self {
            Self::Landlock => "landlock",
            Self::Seccomp => "seccomp",
            Self::AppContainer => "app-container",
        }
    }

    fn parse(s: &str) -> Option<Self> {
        match s {
            "landlock" => Some(Self::Landlock),
            "seccomp" => Some(Self::Seccomp),
            "app-container" => Some(Self::AppContainer),
            _ => None,
        }
    }
}

/// The helper's arguments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HelperArgs {
    /// Mechanism.
    pub mode: HelperMode,
    /// The policy.
    pub policy: SandboxPolicy,
    /// The egress proxy's port, when the policy uses it.
    pub proxy_port: Option<u16>,
    /// The proxy's Unix socket to bridge the port to (inside bubblewrap).
    pub bridge_socket: Option<PathBuf>,
    /// Program to run.
    pub program: String,
    /// Its arguments.
    pub args: Vec<String>,
}

impl HelperArgs {
    /// The arguments after the binary: `sandbox-exec --mode … --policy <json> … -- program args…`.
    #[must_use]
    pub fn to_args(&self) -> Vec<String> {
        let mut a = vec![
            SUBCOMMAND.to_owned(),
            "--mode".to_owned(),
            self.mode.as_str().to_owned(),
            "--policy".to_owned(),
            serde_json::to_string(&self.policy).unwrap_or_else(|_| "{}".to_owned()),
        ];
        if let Some(p) = self.proxy_port {
            a.extend(["--proxy-port".to_owned(), p.to_string()]);
        }
        if let Some(s) = &self.bridge_socket {
            a.extend([
                "--bridge-socket".to_owned(),
                s.to_string_lossy().into_owned(),
            ]);
        }
        a.push("--".to_owned());
        a.push(self.program.clone());
        a.extend(self.args.iter().cloned());
        a
    }

    /// Parses the arguments after the binary (starting with `sandbox-exec`).
    pub fn parse(args: &[String]) -> Result<Self, String> {
        let mut it = args.iter();
        if it.next().map(String::as_str) != Some(SUBCOMMAND) {
            return Err(format!("expected `{SUBCOMMAND}`"));
        }
        let mut mode = None;
        let mut policy = None;
        let mut proxy_port = None;
        let mut bridge_socket = None;
        loop {
            let Some(flag) = it.next() else {
                return Err("missing `--` and the command".to_owned());
            };
            if flag == "--" {
                break;
            }
            let value = it
                .next()
                .ok_or_else(|| format!("{flag} needs a value"))?;
            match flag.as_str() {
                "--mode" => {
                    mode = Some(
                        HelperMode::parse(value).ok_or_else(|| format!("unknown mode {value}"))?,
                    );
                }
                "--policy" => {
                    policy = Some(
                        serde_json::from_str::<SandboxPolicy>(value)
                            .map_err(|e| format!("invalid policy: {e}"))?,
                    );
                }
                "--proxy-port" => {
                    proxy_port = Some(
                        value
                            .parse::<u16>()
                            .map_err(|_| format!("invalid port {value}"))?,
                    );
                }
                "--bridge-socket" => bridge_socket = Some(PathBuf::from(value)),
                other => return Err(format!("unknown option {other}")),
            }
        }
        let rest: Vec<String> = it.cloned().collect();
        let (program, args) = rest
            .split_first()
            .ok_or_else(|| "no command after `--`".to_owned())?;
        Ok(Self {
            mode: mode.ok_or("missing --mode")?,
            policy: policy.ok_or("missing --policy")?,
            proxy_port,
            bridge_socket,
            program: program.clone(),
            args: args.to_vec(),
        })
    }
}

/// Runs the helper with `args` (everything after the binary name) and returns the exit code.
/// On success in Landlock mode it does not return: the command replaces the process.
#[must_use]
pub fn main(args: &[String]) -> i32 {
    let parsed = match HelperArgs::parse(args) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("manthan {SUBCOMMAND}: {e}");
            return SETUP_FAILED;
        }
    };
    match run(&parsed) {
        Ok(code) => code,
        Err(e) => {
            eprintln!("manthan {SUBCOMMAND}: cannot set up the sandbox: {e}");
            SETUP_FAILED
        }
    }
}

#[cfg(target_os = "linux")]
fn run(args: &HelperArgs) -> Result<i32, String> {
    crate::linux::run_helper(args)
}

#[cfg(windows)]
fn run(args: &HelperArgs) -> Result<i32, String> {
    crate::windows::run_helper(args)
}

#[cfg(not(any(target_os = "linux", windows)))]
fn run(args: &HelperArgs) -> Result<i32, String> {
    Err(format!(
        "the {} helper is not used on this operating system",
        args.mode.as_str()
    ))
}

/// The process exit code for a finished child (`128 + signal` when killed by one).
#[must_use]
pub fn exit_code(status: std::process::ExitStatus) -> i32 {
    if let Some(code) = status.code() {
        return code;
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt as _;
        if let Some(sig) = status.signal() {
            return 128 + sig;
        }
    }
    1
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{NetworkAccess, SandboxMode};

    fn sample() -> HelperArgs {
        HelperArgs {
            mode: HelperMode::Landlock,
            policy: SandboxPolicy {
                mode: SandboxMode::WorkspaceWrite,
                writable_roots: vec![PathBuf::from("/w")],
                network: NetworkAccess::Proxy {
                    allow_domains: vec!["crates.io".into()],
                },
                ..SandboxPolicy::default()
            },
            proxy_port: Some(4000),
            bridge_socket: Some(PathBuf::from("/run/p.sock")),
            program: "sh".into(),
            args: vec!["-c".into(), "echo --mode x".into()],
        }
    }

    #[test]
    fn round_trip() {
        let a = sample();
        assert_eq!(HelperArgs::parse(&a.to_args()).unwrap(), a);
        let mut b = sample();
        b.mode = HelperMode::AppContainer;
        b.proxy_port = None;
        b.bridge_socket = None;
        b.args.clear();
        assert_eq!(HelperArgs::parse(&b.to_args()).unwrap(), b);
    }

    #[test]
    fn bad_arguments_are_errors() {
        let own = |v: &[&str]| v.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        assert!(HelperArgs::parse(&own(&["other"])).is_err());
        assert!(HelperArgs::parse(&own(&["sandbox-exec", "--mode"])).is_err());
        assert!(HelperArgs::parse(&own(&["sandbox-exec", "--mode", "x", "--", "sh"])).is_err());
        assert!(HelperArgs::parse(&own(&["sandbox-exec", "--policy", "{", "--", "sh"])).is_err());
        assert!(HelperArgs::parse(&own(&["sandbox-exec", "--mode", "seccomp", "--"])).is_err());
        assert!(
            HelperArgs::parse(&own(&["sandbox-exec", "--mode", "seccomp", "--", "sh"])).is_err(),
            "policy missing"
        );
        assert!(HelperArgs::parse(&own(&["sandbox-exec", "--bogus", "1", "--", "sh"])).is_err());
        assert!(
            HelperArgs::parse(&own(&["sandbox-exec", "--proxy-port", "99999", "--", "sh"]))
                .is_err()
        );
        assert_eq!(main(&own(&["sandbox-exec"])), SETUP_FAILED);
    }
}
