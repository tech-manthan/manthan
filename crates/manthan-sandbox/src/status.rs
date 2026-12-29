//! What `/sandbox`, `/status` and `manthan doctor` show about the sandbox.

use serde::Serialize;

use crate::auto::RunMode;
use crate::{NetworkAccess, ProxyHandle, SandboxConfig, SandboxMode, SandboxPolicy, SandboxStatus};

/// Everything the `/sandbox` panel shows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SandboxReport {
    /// `[sandbox]` in `config.toml`.
    pub config: SandboxConfig,
    /// The merged `sandbox.enabled` setting (`None`: not set).
    pub setting_enabled: Option<bool>,
    /// What the mechanism reports.
    pub status: SandboxStatus,
    /// The session's run mode.
    #[serde(skip)]
    pub run_mode: RunMode,
    /// The policy commands run under (when sandboxed).
    pub policy: Option<SandboxPolicy>,
    /// The egress proxy, when running.
    pub proxy: Option<ProxyHandle>,
    /// Hosts the proxy refused, newest last.
    pub refused: Vec<String>,
    /// `sandbox.autoAllowBashIfSandboxed`.
    pub auto_allow_bash: bool,
    /// `sandbox.allowUnsandboxedCommands` (default true).
    pub allow_unsandboxed: bool,
    /// `sandbox.excludedCommands`.
    pub excluded: Vec<String>,
}

/// One `doctor` line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DoctorLine {
    /// Passed.
    pub ok: bool,
    /// What was found.
    pub detail: String,
    /// What to do, when it failed.
    pub fix: Option<String>,
}

fn mechanism_text(status: &SandboxStatus) -> String {
    match status {
        SandboxStatus::Available { mechanism } => format!("{mechanism} is available"),
        SandboxStatus::Unavailable { reason } => format!("not available: {reason}"),
        _ => "unknown".to_owned(),
    }
}

/// The `sandbox` line of `/doctor`: off is fine; on and available is fine; on and unavailable
/// fails with what to change.
#[must_use]
pub fn doctor_line(config: &SandboxConfig, status: &SandboxStatus) -> DoctorLine {
    match (config.enabled, status) {
        (false, _) => DoctorLine {
            ok: true,
            detail: format!(
                "off ([sandbox] enabled = false); {}",
                mechanism_text(status)
            ),
            fix: None,
        },
        (true, SandboxStatus::Available { mechanism }) => DoctorLine {
            ok: true,
            detail: format!("on ({mechanism})"),
            fix: None,
        },
        (true, SandboxStatus::Unavailable { reason }) => DoctorLine {
            ok: false,
            detail: format!("on but not available: {reason}"),
            fix: Some(if config.fail_closed {
                "commands ask before running unconfined; fix the cause above or set \
                 [sandbox] enabled = false"
                    .to_owned()
            } else {
                "commands run unconfined; fix the cause above".to_owned()
            }),
        },
        (true, _) => DoctorLine {
            ok: false,
            detail: "unknown state".to_owned(),
            fix: None,
        },
    }
}

fn yes(b: bool) -> &'static str {
    if b { "yes" } else { "no" }
}

impl SandboxReport {
    /// The panel's text lines.
    #[must_use]
    pub fn lines(&self) -> Vec<String> {
        let mut out = Vec::new();
        let state = match &self.run_mode {
            RunMode::Sandboxed => "on: commands run in the sandbox".to_owned(),
            RunMode::Off if !self.config.enabled => {
                "off ([sandbox] enabled = false in config.toml)".to_owned()
            }
            RunMode::Off => "off (sandbox.enabled = false in settings)".to_owned(),
            RunMode::Unconfined { warning } => format!("degraded: {warning}"),
            RunMode::AskFirst { reason } => {
                format!("unavailable, every command asks first: {reason}")
            }
        };
        out.push(format!("Sandbox      {state}"));
        out.push(format!("Mechanism    {}", mechanism_text(&self.status)));
        if let Some(p) = &self.policy {
            let mode = match p.mode {
                SandboxMode::Off => "off",
                SandboxMode::ReadOnly => "read-only",
                SandboxMode::WorkspaceWrite => "workspace write",
            };
            out.push(format!(
                "Files        {mode}{}",
                if p.allow_temp { ", temp writable" } else { "" }
            ));
            for r in &p.writable_roots {
                out.push(format!("  writable   {}", r.display()));
            }
            out.push(format!(
                "  unreadable {} paths (keys, credentials, .env)",
                p.deny_read.len()
            ));
            let net = match &p.network {
                NetworkAccess::None => "none".to_owned(),
                NetworkAccess::Full => "unrestricted".to_owned(),
                NetworkAccess::Proxy { allow_domains } => {
                    format!("through the proxy to {}", allow_domains.join(", "))
                }
                _ => "unknown".to_owned(),
            };
            out.push(format!("Network      {net}"));
        }
        if let Some(h) = &self.proxy {
            out.push(format!("Proxy        {}", h.url));
        }
        if !self.refused.is_empty() {
            let shown: Vec<&str> = self
                .refused
                .iter()
                .rev()
                .take(10)
                .map(String::as_str)
                .collect();
            out.push(format!("Refused      {}", shown.join(", ")));
        }
        out.push(format!(
            "Settings     auto-allow bash: {}; may ask to run outside: {}; fail closed: {}",
            yes(self.auto_allow_bash),
            yes(self.allow_unsandboxed),
            yes(self.config.fail_closed)
        ));
        if !self.excluded.is_empty() {
            out.push(format!("Excluded     {}", self.excluded.join(", ")));
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn report() -> SandboxReport {
        SandboxReport {
            config: SandboxConfig {
                enabled: true,
                ..SandboxConfig::default()
            },
            setting_enabled: None,
            status: SandboxStatus::Available {
                mechanism: "seatbelt".into(),
            },
            run_mode: RunMode::Sandboxed,
            policy: Some(SandboxPolicy {
                mode: SandboxMode::WorkspaceWrite,
                writable_roots: vec![PathBuf::from("/w/app")],
                deny_read: vec![PathBuf::from("/h/.ssh")],
                allow_temp: true,
                network: NetworkAccess::Proxy {
                    allow_domains: vec!["crates.io".into()],
                },
            }),
            proxy: Some(ProxyHandle {
                url: "http://127.0.0.1:5000".into(),
                port: 5000,
                unix_socket: None,
            }),
            refused: vec!["a.org".into(), "b.org".into()],
            auto_allow_bash: true,
            allow_unsandboxed: true,
            excluded: vec!["docker:*".into()],
        }
    }

    #[test]
    fn panel_text() {
        assert_eq!(
            report().lines(),
            vec![
                "Sandbox      on: commands run in the sandbox",
                "Mechanism    seatbelt is available",
                "Files        workspace write, temp writable",
                "  writable   /w/app",
                "  unreadable 1 paths (keys, credentials, .env)",
                "Network      through the proxy to crates.io",
                "Proxy        http://127.0.0.1:5000",
                "Refused      b.org, a.org",
                "Settings     auto-allow bash: yes; may ask to run outside: yes; fail closed: yes",
                "Excluded     docker:*",
            ]
        );
        let mut off = report();
        off.config.enabled = false;
        off.run_mode = RunMode::Off;
        off.policy = None;
        off.proxy = None;
        off.refused.clear();
        off.excluded.clear();
        assert_eq!(
            off.lines()[0],
            "Sandbox      off ([sandbox] enabled = false in config.toml)"
        );
        assert_eq!(off.lines().len(), 3);
    }

    #[test]
    fn doctor_lines() {
        let avail = SandboxStatus::Available {
            mechanism: "landlock".into(),
        };
        let unavail = SandboxStatus::Unavailable {
            reason: "bwrap is not on PATH".into(),
        };
        let off = SandboxConfig::default();
        let on = SandboxConfig {
            enabled: true,
            ..SandboxConfig::default()
        };
        assert_eq!(
            doctor_line(&off, &avail).detail,
            "off ([sandbox] enabled = false); landlock is available"
        );
        assert!(doctor_line(&off, &unavail).ok);
        assert_eq!(doctor_line(&on, &avail).detail, "on (landlock)");
        let bad = doctor_line(&on, &unavail);
        assert!(!bad.ok);
        assert!(bad.detail.contains("bwrap is not on PATH"));
        assert!(bad.fix.unwrap().contains("ask"));
    }
}
