//! The OS sandbox for commands the agent runs, and the egress proxy.
//!
//! The policy type ([`SandboxPolicy`]) is shared and lives in `manthan-agent-protocol`; this
//! crate enforces it. Callers build a [`CommandSpec`], ask [`Sandbox::wrap`] for the confined
//! form and start that instead (the `bash` tool starts its persistent shell this way, so every
//! command in it is confined).
//!
//! Mechanisms: [`seatbelt`] (macOS), [`bwrap`] and Landlock + seccomp (Linux), AppContainer
//! (Windows); [`detect`] picks one. [`proxy::HttpEgressProxy`] is the egress proxy;
//! [`CommandSandbox`] bundles a sandbox, a policy and the proxy for one session, as the tools
//! use it. [`auto`] holds the sandbox side of auto mode, [`blocked`] the "blocked by the
//! sandbox" marker, [`status`] what `/sandbox` and `/doctor` show.
//!
//! Contract: `docs/specs/agent-settings.md` § Sandbox.

pub mod allowlist;
pub mod auto;
pub mod blocked;
pub mod bwrap;
pub mod config;
pub mod helper;
#[cfg(target_os = "linux")]
pub mod linux;
pub mod linux_rules;
pub mod policy;
pub mod proxy;
pub mod seatbelt;
pub mod session;
pub mod status;
#[cfg(any(test, feature = "test-util"))]
pub mod testing;
#[cfg(windows)]
pub mod windows;

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

pub use manthan_agent_protocol::{NetworkAccess, SandboxMode, SandboxPolicy, SandboxStatus};
use serde::{Deserialize, Serialize};

pub use allowlist::DomainAllowList;
pub use config::{LinuxMechanism, SandboxConfig};
pub use proxy::{EgressProxy, ProxyHandle};

/// A command to start: program, arguments, directory and environment.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct CommandSpec {
    /// Program (a path, or a name looked up on `PATH`).
    pub program: String,
    /// Arguments.
    pub args: Vec<String>,
    /// Working directory (absolute).
    pub cwd: PathBuf,
    /// Variables to set (on top of the inherited environment unless `clear_env`).
    pub env: BTreeMap<String, String>,
    /// Start from an empty environment.
    pub clear_env: bool,
}

/// Which mechanism confines commands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum Mechanism {
    /// macOS `sandbox-exec` with a generated profile.
    Seatbelt,
    /// Linux `bwrap`.
    Bubblewrap,
    /// Linux Landlock + seccomp through the helper.
    Landlock,
    /// Windows AppContainer + restricted token through the helper.
    AppContainer,
    /// A test double.
    Fake,
}

impl Mechanism {
    /// The name used in [`SandboxStatus::Available`].
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Seatbelt => "seatbelt",
            Self::Bubblewrap => "bubblewrap",
            Self::Landlock => "landlock",
            Self::AppContainer => "app_container",
            Self::Fake => "fake",
        }
    }
}

/// Errors of the sandbox.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum SandboxError {
    /// No mechanism works on this machine; the message says what to install or change.
    #[error("the sandbox is not available: {0}")]
    Unavailable(String),
    /// The policy cannot be expressed by this mechanism (e.g. a relative path).
    #[error("sandbox policy: {0}")]
    Policy(String),
    /// Starting the proxy or writing a profile failed.
    #[error("sandbox: {0}")]
    Io(String),
}

/// Confines commands. Cheap to call; never blocks (profiles are generated in memory).
pub trait Sandbox: Send + Sync + 'static {
    /// The mechanism.
    fn mechanism(&self) -> Mechanism;

    /// Whether it works here, checked once (the `bwrap` binary exists, Landlock is supported
    /// by the kernel, `sandbox-exec` runs).
    fn status(&self) -> SandboxStatus;

    /// The command that runs `command` under `policy`. With [`SandboxMode::Off`] it returns
    /// `command` unchanged. `proxy` is the running egress proxy when the policy uses one.
    fn wrap(
        &self,
        command: CommandSpec,
        policy: &SandboxPolicy,
        proxy: Option<&ProxyHandle>,
    ) -> Result<CommandSpec, SandboxError>;
}

/// The sandbox for this machine under `config`, running the helper (where the OS needs one)
/// from this executable. Whether the sandbox is switched on is not decided here
/// ([`auto::run_mode`]); this reports what the machine supports.
#[must_use]
pub fn detect(config: &SandboxConfig) -> Arc<dyn Sandbox> {
    match helper_path() {
        Ok(helper) => detect_with_helper(config, helper),
        Err(reason) => Arc::new(Unsupported { reason }),
    }
}

/// The `manthan` binary that runs the hidden `sandbox-exec` helper: this executable.
pub fn helper_path() -> Result<PathBuf, String> {
    std::env::current_exe().map_err(|e| format!("cannot find the manthan executable: {e}"))
}

/// [`detect`] with an explicit helper binary (tests use a small one).
#[must_use]
#[allow(clippy::needless_pass_by_value)] // the helper path is kept on Linux and Windows
pub fn detect_with_helper(config: &SandboxConfig, helper: PathBuf) -> Arc<dyn Sandbox> {
    #[cfg(target_os = "macos")]
    {
        let _ = (config, helper);
        Arc::new(seatbelt::Seatbelt::new())
    }
    #[cfg(target_os = "linux")]
    {
        let bubblewrap = || Arc::new(bwrap::Bubblewrap::new(helper.clone()));
        let landlock = || Arc::new(linux::Landlock::new(helper.clone()));
        match config.linux_mechanism {
            LinuxMechanism::Bubblewrap => bubblewrap(),
            LinuxMechanism::Landlock => landlock(),
            LinuxMechanism::Auto => {
                let b = bubblewrap();
                if matches!(b.status(), SandboxStatus::Available { .. }) {
                    b
                } else {
                    landlock()
                }
            }
        }
    }
    #[cfg(windows)]
    {
        let _ = config;
        Arc::new(windows::AppContainer::new(helper))
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
    {
        let _ = (config, helper);
        Arc::new(Unsupported {
            reason: "no sandbox mechanism exists for this operating system".to_owned(),
        })
    }
}

/// Sets the proxy variables for a command under `policy`: `HTTP_PROXY`, `HTTPS_PROXY`,
/// `ALL_PROXY` (and lower-case forms) to the proxy, and `NO_PROXY` to nothing, so that every
/// client goes through the proxy, local addresses included: direct connections are blocked by
/// the sandbox anyway, and the proxy answers a refused host with a clear "blocked by the
/// sandbox" message.
pub fn add_network_env(
    env: &mut BTreeMap<String, String>,
    policy: &SandboxPolicy,
    proxy: Option<&ProxyHandle>,
) {
    if let (NetworkAccess::Proxy { .. }, Some(h)) = (&policy.network, proxy) {
        for k in [
            "HTTP_PROXY",
            "HTTPS_PROXY",
            "ALL_PROXY",
            "http_proxy",
            "https_proxy",
            "all_proxy",
        ] {
            env.insert(k.to_owned(), h.url.clone());
        }
        for k in ["NO_PROXY", "no_proxy"] {
            env.insert(k.to_owned(), String::new());
        }
    }
}

/// A sandbox, the policy for a session's commands and the running egress proxy: what the
/// `bash` tool (and hooks and stdio MCP servers) start their processes through.
#[derive(Clone)]
pub struct CommandSandbox {
    sandbox: Arc<dyn Sandbox>,
    policy: SandboxPolicy,
    proxy: Option<Arc<dyn EgressProxy>>,
    handle: Option<ProxyHandle>,
}

impl std::fmt::Debug for CommandSandbox {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CommandSandbox")
            .field("mechanism", &self.sandbox.mechanism())
            .field("policy", &self.policy)
            .field("proxy", &self.handle)
            .finish_non_exhaustive()
    }
}

impl CommandSandbox {
    /// Bundles `sandbox` and `policy`, starting `proxy` with the policy's allowed hosts (minus
    /// `denied_domains`, `sandbox.network.deniedDomains`) when the policy routes the network
    /// through it.
    pub async fn start(
        sandbox: Arc<dyn Sandbox>,
        policy: SandboxPolicy,
        proxy: Option<Arc<dyn EgressProxy>>,
        denied_domains: &[String],
    ) -> Result<Self, SandboxError> {
        let handle = match (&policy.network, &proxy) {
            (NetworkAccess::Proxy { allow_domains }, Some(p)) => Some(
                p.start(DomainAllowList::new(allow_domains, denied_domains))
                    .await?,
            ),
            (NetworkAccess::Proxy { .. }, None) => {
                return Err(SandboxError::Policy(
                    "the policy routes the network through the egress proxy, but the proxy is \
                     off ([sandbox] egress_proxy = false)"
                        .to_owned(),
                ));
            }
            _ => None,
        };
        Ok(Self {
            sandbox,
            policy,
            proxy,
            handle,
        })
    }

    /// Without a proxy (policies with no network or full network).
    #[must_use]
    pub fn without_proxy(sandbox: Arc<dyn Sandbox>, policy: SandboxPolicy) -> Self {
        Self {
            sandbox,
            policy,
            proxy: None,
            handle: None,
        }
    }

    /// The mechanism.
    #[must_use]
    pub fn mechanism(&self) -> Mechanism {
        self.sandbox.mechanism()
    }

    /// The policy.
    #[must_use]
    pub fn policy(&self) -> &SandboxPolicy {
        &self.policy
    }

    /// The running proxy.
    #[must_use]
    pub fn proxy_handle(&self) -> Option<&ProxyHandle> {
        self.handle.as_ref()
    }

    /// The confined form of `command`.
    pub fn wrap(&self, command: CommandSpec) -> Result<CommandSpec, SandboxError> {
        self.sandbox
            .wrap(command, &self.policy, self.handle.as_ref())
    }

    /// Changes the hosts the running proxy lets through, without restarting it or the shell
    /// (when the user allows a host, or a settings file changes).
    pub async fn update_domains(
        &self,
        allow: &[String],
        deny: &[String],
    ) -> Result<(), SandboxError> {
        match &self.proxy {
            Some(p) if self.handle.is_some() => p.update(DomainAllowList::new(allow, deny)).await,
            _ => Err(SandboxError::Policy(
                "no egress proxy runs for this sandbox".to_owned(),
            )),
        }
    }

    /// Hosts the proxy refused so far.
    #[must_use]
    pub fn refused(&self) -> Vec<String> {
        self.proxy.as_ref().map(|p| p.refused()).unwrap_or_default()
    }

    /// Whether `other` confines the same way (a running shell started under one can serve the
    /// other).
    #[must_use]
    pub fn same_confinement(&self, other: &Self) -> bool {
        self.sandbox.mechanism() == other.sandbox.mechanism()
            && self.policy == other.policy
            && self.handle == other.handle
    }
}

/// A sandbox that is not available.
#[derive(Debug, Clone)]
pub struct Unsupported {
    reason: String,
}

impl Sandbox for Unsupported {
    fn mechanism(&self) -> Mechanism {
        Mechanism::Fake
    }

    fn status(&self) -> SandboxStatus {
        SandboxStatus::Unavailable {
            reason: self.reason.clone(),
        }
    }

    fn wrap(
        &self,
        command: CommandSpec,
        policy: &SandboxPolicy,
        _proxy: Option<&ProxyHandle>,
    ) -> Result<CommandSpec, SandboxError> {
        match policy.mode {
            SandboxMode::Off => Ok(command),
            _ => Err(SandboxError::Unavailable(self.reason.clone())),
        }
    }
}
