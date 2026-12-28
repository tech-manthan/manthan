//! The OS sandbox policy: what a command the agent runs may touch (ARCHITECTURE-PLAN §11.4).
//!
//! The permission engine decides whether a call runs at all; the sandbox is a second,
//! independent layer that limits what an approved command can reach. The policy is data only:
//! `manthan-sandbox` turns it into a Seatbelt profile, Landlock and seccomp rules, or an
//! AppContainer, and the settings hierarchy produces it.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// How much of the file system a sandboxed command may change.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum SandboxMode {
    /// No OS sandbox: commands run with the user's own rights (today's behaviour).
    #[default]
    Off,
    /// Reads anywhere the policy allows, writes nowhere (temp included only when
    /// [`SandboxPolicy::allow_temp`] is set).
    ReadOnly,
    /// Writes inside the project root, [`SandboxPolicy::writable_roots`] and temp only.
    WorkspaceWrite,
}

/// Network access of a sandboxed command.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schema", schemars(extend("x-manthan-open" = true)))]
#[serde(tag = "type", rename_all = "snake_case")]
#[non_exhaustive]
pub enum NetworkAccess {
    /// No network at all (loopback included).
    #[default]
    None,
    /// Only through the local egress proxy, which lets through these hosts. `example.org`
    /// matches that host only, `*.example.org` its subdomains only.
    Proxy {
        /// Allowed host patterns.
        allow_domains: Vec<String>,
    },
    /// Unrestricted.
    Full,
}

/// What one sandboxed command may do.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SandboxPolicy {
    /// File-system mode.
    pub mode: SandboxMode,
    /// Absolute directories writable besides the project root (in `workspace_write`), e.g.
    /// `additionalDirectories`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub writable_roots: Vec<PathBuf>,
    /// Absolute paths that stay unreadable even where reads are allowed (the sensitive-path
    /// list: keys, `.env` files, the Manthan credentials).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub deny_read: Vec<PathBuf>,
    /// The per-user temporary directory is writable.
    #[serde(default)]
    pub allow_temp: bool,
    /// Network access.
    #[serde(default)]
    pub network: NetworkAccess,
}

/// What the sandbox reports about itself, for `/doctor`, `/status` and the app-server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schema", schemars(extend("x-manthan-open" = true)))]
#[serde(tag = "type", rename_all = "snake_case")]
#[non_exhaustive]
pub enum SandboxStatus {
    /// The sandbox works on this machine.
    Available {
        /// Which mechanism, e.g. `seatbelt`, `landlock`, `bubblewrap`, `app_container`.
        mechanism: String,
    },
    /// It cannot be used here; `reason` says why and what to install or change.
    Unavailable {
        /// Why.
        reason: String,
    },
}
