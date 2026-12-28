//! The OS sandbox for commands the agent runs, and the egress proxy.
//!
//! The policy type ([`SandboxPolicy`]) is shared and lives in `manthan-agent-protocol`; this
//! crate enforces it. Callers build a [`CommandSpec`], ask [`Sandbox::wrap`] for the confined
//! form and start that instead (the `bash` tool starts its persistent shell this way, so every
//! command in it is confined).
//!
//! Contract: `docs/specs/agent-settings.md` § Sandbox.

pub mod allowlist;
pub mod config;
pub mod proxy;
#[cfg(any(test, feature = "test-util"))]
pub mod testing;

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

/// The sandbox for this machine under `config`. Until a mechanism is built for the OS this
/// returns one whose status is `Unavailable` and whose `wrap` refuses any mode but `off`.
#[must_use]
pub fn detect(config: &SandboxConfig) -> Arc<dyn Sandbox> {
    let _ = config;
    Arc::new(Unsupported {
        reason: "no sandbox mechanism is built for this operating system yet".to_owned(),
    })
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

/// Dependencies chosen for the Linux mechanism (ADR-0025), held here until the code uses them.
#[cfg(target_os = "linux")]
mod reserved_deps {
    use landlock as _;
    use seccompiler as _;
}
