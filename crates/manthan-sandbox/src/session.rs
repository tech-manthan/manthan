//! What the agent core calls when a session starts and when a command was blocked: one place
//! that turns the config, the merged settings and the OS into the sandbox the session's
//! commands run in, and the question to ask before running a blocked command outside it.

use std::sync::Arc;

use crate::auto::{RunMode, run_mode};
use crate::policy::{PolicyInputs, build_policy};
use crate::proxy::{HttpEgressProxy, ProxyOptions};
use crate::{CommandSandbox, EgressProxy, NetworkAccess, Sandbox, SandboxConfig, SandboxError};

/// The session's sandbox settings, merged from every settings layer.
#[derive(Debug, Clone, Default)]
pub struct SessionSettings {
    /// `sandbox.enabled` (`None`: not set; the config decides).
    pub enabled: Option<bool>,
    /// `sandbox.allowUnsandboxedCommands` (default `true`).
    pub allow_unsandboxed_commands: Option<bool>,
    /// `sandbox.network.deniedDomains`.
    pub denied_domains: Vec<String>,
}

/// The sandbox of a session.
#[derive(Clone)]
pub struct SessionSandbox {
    /// How commands run.
    pub run_mode: RunMode,
    /// What `ToolContext::sandbox` gets: `Some` exactly when `run_mode` is `Sandboxed`.
    pub sandbox: Option<Arc<CommandSandbox>>,
    /// The egress proxy, when one runs; stop it when the session ends.
    pub proxy: Option<Arc<dyn EgressProxy>>,
}

impl std::fmt::Debug for SessionSandbox {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SessionSandbox")
            .field("run_mode", &self.run_mode)
            .field("sandbox", &self.sandbox)
            .finish_non_exhaustive()
    }
}

impl SessionSandbox {
    /// Detects the sandbox, builds the policy from `inputs` and starts the egress proxy when
    /// the policy allows some host. Errors only when the proxy cannot start.
    pub async fn prepare(
        config: &SandboxConfig,
        settings: &SessionSettings,
        inputs: &PolicyInputs,
    ) -> Result<Self, SandboxError> {
        let sandbox = crate::detect(config);
        Self::prepare_with(config, settings, inputs, sandbox).await
    }

    /// [`Self::prepare`] with a given sandbox (tests, or a sandbox detected earlier).
    pub async fn prepare_with(
        config: &SandboxConfig,
        settings: &SessionSettings,
        inputs: &PolicyInputs,
        sandbox: Arc<dyn Sandbox>,
    ) -> Result<Self, SandboxError> {
        let run_mode = run_mode(config, settings.enabled, &sandbox.status());
        if run_mode != RunMode::Sandboxed {
            return Ok(Self {
                run_mode,
                sandbox: None,
                proxy: None,
            });
        }
        let mut policy = build_policy(inputs);
        let proxy: Option<Arc<dyn EgressProxy>> = match &policy.network {
            NetworkAccess::Proxy { .. } if config.egress_proxy => {
                Some(Arc::new(HttpEgressProxy::new(ProxyOptions {
                    max_body_bytes: config.proxy_max_body_bytes,
                    unix_socket_dir: inputs.manthan_home.as_ref().map(|h| h.join("run")),
                    ..ProxyOptions::default()
                })))
            }
            NetworkAccess::Proxy { .. } => {
                // The proxy is switched off: no network rather than an unfiltered one.
                policy.network = NetworkAccess::None;
                None
            }
            _ => None,
        };
        let command_sandbox =
            CommandSandbox::start(sandbox, policy, proxy.clone(), &settings.denied_domains).await?;
        Ok(Self {
            run_mode,
            sandbox: Some(Arc::new(command_sandbox)),
            proxy,
        })
    }

    /// Stops the proxy.
    pub async fn stop(&self) {
        if let Some(p) = &self.proxy {
            p.stop().await;
        }
    }
}

/// Whether, after the sandbox blocked a command, the agent may ask to run it outside.
#[must_use]
pub fn may_offer_unsandboxed(settings: &SessionSettings) -> bool {
    settings.allow_unsandboxed_commands.unwrap_or(true)
}

/// The approval question for running `command` outside the sandbox after it was blocked
/// (`what` is the text of the marker, from [`crate::blocked::find`]).
#[must_use]
pub fn unsandboxed_question(command: &str, what: &str) -> String {
    format!(
        "The sandbox blocked this command ({what}). Run it outside the sandbox, without its \
         limits on files and network?\n  {command}"
    )
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::SandboxMode;
    use crate::testing::RecordingSandbox;

    fn inputs(domains: &[&str]) -> PolicyInputs {
        PolicyInputs {
            project_root: PathBuf::from("/work/app"),
            read_only: false,
            writable_roots: Vec::new(),
            allowed_domains: domains.iter().map(|d| (*d).to_owned()).collect(),
            user_home: None,
            manthan_home: None,
        }
    }

    fn on() -> SandboxConfig {
        SandboxConfig {
            enabled: true,
            ..SandboxConfig::default()
        }
    }

    #[tokio::test]
    async fn off_and_unavailable_give_no_sandbox() {
        let sb: Arc<dyn Sandbox> = Arc::new(RecordingSandbox::default());
        let s = SessionSandbox::prepare_with(
            &SandboxConfig::default(),
            &SessionSettings::default(),
            &inputs(&[]),
            Arc::clone(&sb),
        )
        .await
        .unwrap();
        assert_eq!(s.run_mode, RunMode::Off);
        assert!(s.sandbox.is_none());
        let off = SessionSettings {
            enabled: Some(false),
            ..SessionSettings::default()
        };
        let s = SessionSandbox::prepare_with(&on(), &off, &inputs(&[]), sb)
            .await
            .unwrap();
        assert_eq!(s.run_mode, RunMode::Off);
        let gone: Arc<dyn Sandbox> = Arc::new(RecordingSandbox::unavailable_because("no bwrap"));
        let s =
            SessionSandbox::prepare_with(&on(), &SessionSettings::default(), &inputs(&[]), gone)
                .await
                .unwrap();
        assert!(matches!(s.run_mode, RunMode::AskFirst { .. }));
        assert!(s.sandbox.is_none());
    }

    #[tokio::test]
    async fn allowed_hosts_start_the_proxy() {
        let sb: Arc<dyn Sandbox> = Arc::new(RecordingSandbox::default());
        let s = SessionSandbox::prepare_with(
            &on(),
            &SessionSettings::default(),
            &inputs(&["crates.io"]),
            Arc::clone(&sb),
        )
        .await
        .unwrap();
        let cs = s.sandbox.clone().unwrap();
        assert_eq!(cs.policy().mode, SandboxMode::WorkspaceWrite);
        assert_eq!(cs.policy().writable_roots[0], PathBuf::from("/work/app"));
        assert!(cs.proxy_handle().unwrap().port > 0);
        s.stop().await;
        // With the proxy switched off there is no network at all.
        let no_proxy = SandboxConfig {
            egress_proxy: false,
            ..on()
        };
        let s = SessionSandbox::prepare_with(
            &no_proxy,
            &SessionSettings::default(),
            &inputs(&["crates.io"]),
            sb,
        )
        .await
        .unwrap();
        let cs = s.sandbox.unwrap();
        assert_eq!(cs.policy().network, NetworkAccess::None);
        assert!(cs.proxy_handle().is_none());
    }

    #[test]
    fn the_question_and_the_switch() {
        assert!(may_offer_unsandboxed(&SessionSettings::default()));
        assert!(!may_offer_unsandboxed(&SessionSettings {
            allow_unsandboxed_commands: Some(false),
            ..SessionSettings::default()
        }));
        let q = unsandboxed_question("npm publish", "network: refused registry.npmjs.org");
        assert!(q.contains("outside the sandbox") && q.ends_with("npm publish"));
    }
}
