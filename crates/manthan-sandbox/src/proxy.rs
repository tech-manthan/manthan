//! The local egress proxy: sandboxed commands reach the network only through it.

use async_trait::async_trait;
use serde::{Deserialize, Serialize};

use crate::{DomainAllowList, SandboxError};

/// A running proxy.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProxyHandle {
    /// `http://127.0.0.1:<port>` on a port the OS chose; set as `HTTP_PROXY` and
    /// `HTTPS_PROXY` for sandboxed commands.
    pub url: String,
    /// The loopback port, which the sandbox profile lets commands connect to.
    pub port: u16,
}

/// Starts and stops the proxy. One proxy serves a whole session; its allow-list can change
/// when settings change.
#[async_trait]
pub trait EgressProxy: Send + Sync + 'static {
    /// Starts listening (idempotent: a running proxy returns its handle).
    async fn start(&self, allow: DomainAllowList) -> Result<ProxyHandle, SandboxError>;

    /// Replaces the allow-list of the running proxy; open tunnels are not cut.
    async fn update(&self, allow: DomainAllowList) -> Result<(), SandboxError>;

    /// Hosts it refused since it started, newest last (for "the sandbox blocked ..." prompts).
    fn refused(&self) -> Vec<String>;

    /// Stops listening and closes every connection.
    async fn stop(&self);
}
