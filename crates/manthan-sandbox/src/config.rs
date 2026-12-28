//! `[sandbox]` in `~/.manthan/config.toml`: the machine-level switch and mechanism choice.
//! What a command may touch comes from the `"sandbox"` section of the settings files.

use serde::{Deserialize, Serialize};

/// `[sandbox]`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SandboxConfig {
    /// Use the OS sandbox at all. Off by default until the escape suite passes on every OS;
    /// settings files cannot turn it on while this is `false`.
    pub enabled: bool,
    /// Linux only: which mechanism.
    pub linux_mechanism: LinuxMechanism,
    /// When the sandbox is enabled but not available: `true` refuses sandboxed runs (and auto
    /// mode), `false` runs commands unconfined after the normal approval, with a warning.
    pub fail_closed: bool,
    /// Start the egress proxy for policies that allow some hosts.
    pub egress_proxy: bool,
    /// Largest request or response the proxy relays for a plain-HTTP request, in bytes
    /// (`CONNECT` tunnels are not limited).
    pub proxy_max_body_bytes: u64,
}

impl Default for SandboxConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            linux_mechanism: LinuxMechanism::Auto,
            fail_closed: true,
            egress_proxy: true,
            proxy_max_body_bytes: 64 * 1024 * 1024,
        }
    }
}

/// The Linux mechanism.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LinuxMechanism {
    /// `bwrap` when on `PATH` and usable, else Landlock + seccomp.
    #[default]
    Auto,
    /// Only `bwrap`.
    Bubblewrap,
    /// Only Landlock + seccomp.
    Landlock,
}
