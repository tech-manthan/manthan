//! macOS: `sandbox-exec` with a Seatbelt profile generated per policy.
//!
//! The profile denies by default and then allows: starting processes, reading files (except
//! the policy's `deny_read`), writing to the writable roots and temp (except the protected
//! entries inside each root), the terminal devices, a short list of system services, and
//! network only to the egress proxy's loopback port. Every path is passed as a `-D`
//! parameter, never pasted into the profile text, so no path can change the profile. In
//! Seatbelt a matching `deny` wins over an `allow`, whatever their order.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use crate::policy::{self, PROTECTED, PROTECTED_DIRS};
use crate::{
    CommandSpec, Mechanism, NetworkAccess, ProxyHandle, Sandbox, SandboxError, SandboxMode,
    SandboxPolicy, SandboxStatus,
};

/// The `sandbox-exec` program.
pub const SANDBOX_EXEC: &str = "/usr/bin/sandbox-exec";

/// System services a sandboxed command may look up: user and group lookups, logging,
/// preferences, certificate checks. Services that start other programs (Launch Services,
/// which `open` uses) are left out, so a command cannot start something outside the sandbox.
const MACH_SERVICES: &[&str] = &[
    "com.apple.system.opendirectoryd.libinfo",
    "com.apple.system.opendirectoryd.membership",
    "com.apple.system.notification_center",
    "com.apple.system.logger",
    "com.apple.logd",
    "com.apple.diagnosticd",
    "com.apple.cfprefsd.daemon",
    "com.apple.cfprefsd.agent",
    "com.apple.trustd",
    "com.apple.trustd.agent",
    "com.apple.SecurityServer",
    "com.apple.ocspd",
    "com.apple.analyticsd",
    "com.apple.system.DirectoryService.libinfo_v1",
];

/// Extra services when the network is unrestricted: name resolution and network settings.
const MACH_SERVICES_NETWORK: &[&str] = &[
    "com.apple.dnssd.service",
    "com.apple.SystemConfiguration.configd",
    "com.apple.SystemConfiguration.DNSConfiguration",
    "com.apple.networkd",
    "com.apple.nsurlsessiond",
];

/// A generated profile and the parameters it reads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Profile {
    /// The SBPL text.
    pub text: String,
    /// `-D name=value` parameters, in order.
    pub params: Vec<(String, String)>,
}

/// Everything the profile is made from, with paths already resolved to their real locations.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ProfileInput {
    /// Writable directories (empty in `read_only`).
    pub writable: Vec<PathBuf>,
    /// Unreadable paths.
    pub deny_read: Vec<PathBuf>,
    /// The temporary directory, when writable.
    pub temp: Option<PathBuf>,
    /// Network.
    pub network: Network,
}

/// Network part of a profile.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Network {
    /// Nothing, loopback included.
    #[default]
    None,
    /// Only `localhost:<port>` (the egress proxy).
    Proxy(u16),
    /// Everything.
    Full,
}

/// SBPL string literal (only used for fixed text; paths go through parameters).
fn quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        if c == '"' || c == '\\' {
            out.push('\\');
        }
        out.push(c);
    }
    out.push('"');
    out
}

/// The profile for `input`.
#[must_use]
pub fn profile(input: &ProfileInput) -> Profile {
    let mut text = String::new();
    let mut params = Vec::new();
    text.push_str("(version 1)\n(deny default)\n\n");
    text.push_str(
        ";; Processes: run programs, fork, signal and inspect only processes in this sandbox.\n\
         (allow process-exec)\n\
         (allow process-fork)\n\
         (allow signal (target same-sandbox))\n\
         (allow process-info* (target same-sandbox))\n\
         (allow process-info-pidinfo)\n\
         (allow sysctl-read)\n\
         (allow user-preference-read)\n\
         (allow ipc-posix-sem)\n\
         (allow ipc-posix-shm)\n\
         (allow pseudo-tty)\n\n",
    );
    text.push_str(";; System services (no service that starts other programs).\n(allow mach-lookup");
    let mut services: Vec<&str> = MACH_SERVICES.to_vec();
    if input.network == Network::Full {
        services.extend_from_slice(MACH_SERVICES_NETWORK);
    }
    for s in services {
        let _ = write!(text, "\n  (global-name {})", quote(s));
    }
    text.push_str(")\n\n");

    text.push_str(
        ";; Files: read everywhere except the denied paths below.\n\
         (allow file-read*)\n\
         (allow file-ioctl (literal \"/dev/tty\") (literal \"/dev/ptmx\") (regex #\"^/dev/ttys[0-9]+$\"))\n\
         (allow file-write-data\n  (literal \"/dev/null\")\n  (literal \"/dev/zero\")\n  \
         (literal \"/dev/tty\")\n  (literal \"/dev/ptmx\")\n  (literal \"/dev/dtracehelper\")\n  \
         (regex #\"^/dev/ttys[0-9]+$\"))\n",
    );

    let mut roots: Vec<String> = Vec::new();
    for (i, w) in input.writable.iter().enumerate() {
        let name = format!("WRITABLE_ROOT_{i}");
        params.push((name.clone(), w.to_string_lossy().into_owned()));
        roots.push(name);
    }
    if let Some(t) = &input.temp {
        params.push(("TEMP_DIR".to_owned(), t.to_string_lossy().into_owned()));
    }
    if !roots.is_empty() || input.temp.is_some() {
        text.push_str("\n;; Writable: the project, the extra roots and temp.\n(allow file-write*");
        for r in &roots {
            let _ = write!(text, "\n  (subpath (param {}))", quote(r));
        }
        if input.temp.is_some() {
            text.push_str("\n  (subpath (param \"TEMP_DIR\"))");
        }
        text.push_str(")\n");
    }
    if !roots.is_empty() {
        text.push_str(
            "\n;; Read-only inside every writable root: the agent's settings, MCP servers and git hooks.\n\
             (deny file-write*",
        );
        for r in &roots {
            for dir in PROTECTED_DIRS {
                let _ = write!(
                    text,
                    "\n  (literal (string-append (param {}) {}))",
                    quote(r),
                    quote(&format!("/{dir}"))
                );
            }
            for entry in PROTECTED {
                let _ = write!(text, "\n  {}", protected_filter(r, entry));
            }
        }
        text.push_str(")\n");
    }

    if !input.deny_read.is_empty() {
        text.push_str("\n;; Unreadable: keys, credentials, the agent's own secrets.\n(deny file-read* file-write*");
        for (i, d) in input.deny_read.iter().enumerate() {
            let name = format!("DENY_READ_{i}");
            params.push((name.clone(), d.to_string_lossy().into_owned()));
            let _ = write!(text, "\n  (subpath (param {}))", quote(&name));
        }
        text.push_str(")\n");
    }

    text.push('\n');
    match input.network {
        Network::None => text.push_str(";; Network: none.\n"),
        Network::Proxy(port) => {
            let _ = write!(
                text,
                ";; Network: only the egress proxy on loopback.\n\
                 (allow network-outbound (remote ip \"localhost:{port}\"))\n"
            );
        }
        Network::Full => text.push_str(
            ";; Network: unrestricted.\n(allow network*)\n(allow system-socket)\n",
        ),
    }
    Profile { text, params }
}

/// The filter for one [`PROTECTED`] entry under the root parameter `root`.
fn protected_filter(root: &str, entry: &str) -> String {
    if let Some(dir) = entry.strip_suffix('/') {
        return format!(
            "(subpath (string-append (param {}) {}))",
            quote(root),
            quote(&format!("/{dir}"))
        );
    }
    if let Some((before, after)) = entry.split_once('*') {
        // A wildcard entry: the root as a subpath plus a regex on the tail, anchored at the end.
        // The regex holds only the fixed entry text, never a path.
        let re = format!(
            "/{}[^/]*{}$",
            regex_escape(before),
            regex_escape(after)
        );
        return format!(
            "(require-all (subpath (param {})) (regex #\"{}\"))",
            quote(root),
            re
        );
    }
    format!(
        "(literal (string-append (param {}) {}))",
        quote(root),
        quote(&format!("/{entry}"))
    )
}

/// Escapes regex metacharacters.
fn regex_escape(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        if "\\.+*?()|[]{}^$#\"".contains(c) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// The profile input for `policy`, with every path resolved.
pub fn input_for(
    policy: &SandboxPolicy,
    proxy: Option<&ProxyHandle>,
) -> Result<ProfileInput, SandboxError> {
    policy::validate(policy)?;
    let mut deny_read: Vec<PathBuf> = Vec::new();
    for d in &policy.deny_read {
        // Both the path as written and where it really is: Seatbelt checks the real path, the
        // written one covers a link that is created later.
        for p in [policy::lexical_clean(d), policy::real_path(d)] {
            if !deny_read.contains(&p) {
                deny_read.push(p);
            }
        }
    }
    let network = match &policy.network {
        NetworkAccess::Full => Network::Full,
        NetworkAccess::Proxy { .. } => match proxy {
            Some(h) => Network::Proxy(h.port),
            None => {
                return Err(SandboxError::Policy(
                    "network through the proxy needs a running egress proxy".to_owned(),
                ));
            }
        },
        _ => Network::None,
    };
    Ok(ProfileInput {
        writable: policy::effective_writable(policy),
        deny_read,
        temp: policy.allow_temp.then(policy::temp_dir),
        network,
    })
}

/// The Seatbelt sandbox.
#[derive(Debug, Default)]
pub struct Seatbelt {
    status: OnceLock<SandboxStatus>,
}

impl Seatbelt {
    /// A Seatbelt sandbox (checked on first [`Sandbox::status`]).
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }
}

/// Whether `sandbox-exec` runs here (it is missing on other systems, and refuses to start
/// inside a process that is already sandboxed).
fn probe() -> SandboxStatus {
    if !cfg!(target_os = "macos") {
        return SandboxStatus::Unavailable {
            reason: "Seatbelt exists only on macOS".to_owned(),
        };
    }
    if !Path::new(SANDBOX_EXEC).exists() {
        return SandboxStatus::Unavailable {
            reason: format!("{SANDBOX_EXEC} is missing"),
        };
    }
    match std::process::Command::new(SANDBOX_EXEC)
        .args(["-p", "(version 1)(allow default)", "/usr/bin/true"])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .output()
    {
        Ok(out) if out.status.success() => SandboxStatus::Available {
            mechanism: Mechanism::Seatbelt.as_str().to_owned(),
        },
        Ok(out) => SandboxStatus::Unavailable {
            reason: format!(
                "{SANDBOX_EXEC} does not work here (is Manthan itself running in a sandbox?): {}",
                String::from_utf8_lossy(&out.stderr).trim()
            ),
        },
        Err(e) => SandboxStatus::Unavailable {
            reason: format!("cannot run {SANDBOX_EXEC}: {e}"),
        },
    }
}

impl Sandbox for Seatbelt {
    fn mechanism(&self) -> Mechanism {
        Mechanism::Seatbelt
    }

    fn status(&self) -> SandboxStatus {
        self.status.get_or_init(probe).clone()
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
        if let SandboxStatus::Unavailable { reason } = self.status() {
            return Err(SandboxError::Unavailable(reason));
        }
        let input = input_for(policy, proxy)?;
        Ok(wrap_with(&profile(&input), command, policy, proxy))
    }
}

/// `command` under `sandbox-exec` with `profile`.
#[must_use]
pub fn wrap_with(
    profile: &Profile,
    command: CommandSpec,
    policy: &SandboxPolicy,
    proxy: Option<&ProxyHandle>,
) -> CommandSpec {
    let mut args = vec!["-p".to_owned(), profile.text.clone()];
    for (k, v) in &profile.params {
        args.push("-D".to_owned());
        args.push(format!("{k}={v}"));
    }
    args.push(command.program.clone());
    args.extend(command.args.iter().cloned());
    let mut env = command.env.clone();
    crate::add_network_env(&mut env, policy, proxy);
    CommandSpec {
        program: SANDBOX_EXEC.to_owned(),
        args,
        cwd: command.cwd,
        env,
        clear_env: command.clear_env,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quote_and_escape() {
        assert_eq!(quote(r#"a"b\c"#), r#""a\"b\\c""#);
        assert_eq!(regex_escape(".manthan/settings"), r"\.manthan/settings");
    }

    #[test]
    fn protected_filters() {
        assert_eq!(
            protected_filter("R", ".git/hooks/"),
            r#"(subpath (string-append (param "R") "/.git/hooks"))"#
        );
        assert_eq!(
            protected_filter("R", ".git/config"),
            r#"(literal (string-append (param "R") "/.git/config"))"#
        );
        assert_eq!(
            protected_filter("R", ".manthan/mcp*.json"),
            r#"(require-all (subpath (param "R")) (regex #"/\.manthan/mcp[^/]*\.json$"))"#
        );
    }

    #[test]
    fn paths_never_enter_the_profile_text() {
        let input = ProfileInput {
            writable: vec![PathBuf::from("/w/\") (allow default) (\"")],
            deny_read: vec![PathBuf::from("/secret\"x")],
            temp: Some(PathBuf::from("/t")),
            network: Network::Proxy(4242),
        };
        let p = profile(&input);
        assert!(!p.text.contains("/w/"));
        assert!(!p.text.contains("/secret"));
        assert!(p.text.contains("localhost:4242"));
        assert_eq!(p.params[0].1, "/w/\") (allow default) (\"");
    }

    #[test]
    fn proxy_policy_without_a_proxy_is_refused() {
        let policy = SandboxPolicy {
            mode: SandboxMode::ReadOnly,
            network: NetworkAccess::Proxy {
                allow_domains: vec!["crates.io".into()],
            },
            ..SandboxPolicy::default()
        };
        assert!(matches!(
            input_for(&policy, None),
            Err(SandboxError::Policy(_))
        ));
    }
}
