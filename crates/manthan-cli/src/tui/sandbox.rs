//! `/sandbox`: the OS sandbox of the session as a panel: whether commands are confined, the
//! mechanism, the files they may write, the network and its proxy, hosts the proxy refused,
//! and the sandbox settings.

use manthan_sandbox::SandboxConfig;
use manthan_sandbox::auto::RunMode;
use manthan_sandbox::session::SessionSandbox;
use manthan_sandbox::status::SandboxReport;
use manthan_settings::EffectiveSandbox;

/// What the panel is built from: the `[sandbox]` config, the merged `sandbox` settings, the
/// session's sandbox when one runs, and the mechanism's status (detected off the input loop).
pub fn report(
    config: &SandboxConfig,
    settings: &EffectiveSandbox,
    session: Option<&SessionSandbox>,
    status: manthan_sandbox::SandboxStatus,
) -> SandboxReport {
    let setting_enabled = settings.enabled.as_ref().map(|s| s.value);
    let run_mode = session.map_or_else(
        || manthan_sandbox::auto::run_mode(config, setting_enabled, &status),
        |s| s.run_mode.clone(),
    );
    let confined = session.and_then(|s| s.sandbox.as_ref());
    SandboxReport {
        config: config.clone(),
        setting_enabled,
        status,
        // A session without a running sandbox reports how it would run: off, or degraded.
        run_mode: if confined.is_none() && run_mode == RunMode::Sandboxed {
            RunMode::Unconfined {
                warning: "the sandbox did not start for this session (see the warnings above)"
                    .to_owned(),
            }
        } else {
            run_mode
        },
        policy: confined.map(|c| c.policy().clone()),
        proxy: confined.and_then(|c| c.proxy_handle().cloned()),
        refused: confined.map(|c| c.refused()).unwrap_or_default(),
        auto_allow_bash: settings
            .auto_allow_bash_if_sandboxed
            .as_ref()
            .is_some_and(|s| s.value),
        allow_unsandboxed: settings
            .allow_unsandboxed_commands
            .as_ref()
            .is_none_or(|s| s.value),
        excluded: settings
            .excluded_commands
            .iter()
            .map(|s| s.value.clone())
            .collect(),
    }
}

/// The panel's lines, with how to change it at the end.
pub fn lines(report: &SandboxReport) -> Vec<String> {
    let mut out = report.lines();
    if report.run_mode != RunMode::Off {
        return out;
    }
    out.push(String::new());
    out.push(
        "Turn it on with [sandbox] enabled = true in config.toml (or sandbox.enabled in \
         settings); it applies from the next session."
            .to_owned(),
    );
    out
}

#[cfg(test)]
mod tests {
    use manthan_sandbox::SandboxStatus;
    use manthan_settings::{SettingsSource, Sourced};

    use super::*;

    #[test]
    fn a_session_without_a_sandbox_says_how_commands_run() {
        let off = SandboxConfig::default();
        let available = SandboxStatus::Available {
            mechanism: "seatbelt".into(),
        };
        let r = report(&off, &EffectiveSandbox::default(), None, available.clone());
        let text = lines(&r);
        assert!(
            text[0].contains("off ([sandbox] enabled = false"),
            "{text:?}"
        );
        assert!(text[1].contains("seatbelt is available"));
        assert!(text.last().unwrap().contains("[sandbox] enabled = true"));
        let on = SandboxConfig {
            enabled: true,
            ..SandboxConfig::default()
        };
        let r = report(
            &on,
            &EffectiveSandbox::default(),
            None,
            SandboxStatus::Unavailable { reason: "x".into() },
        );
        assert!(!lines(&r).last().unwrap().contains("Turn it on"));
        assert!(r.allow_unsandboxed, "allowed unless a setting says no");

        let on = SandboxConfig {
            enabled: true,
            ..SandboxConfig::default()
        };
        // Wanted and available, but the session has none: degraded, not "on".
        let r = report(&on, &EffectiveSandbox::default(), None, available);
        assert!(lines(&r)[0].contains("degraded"), "{:?}", lines(&r));
        let r = report(
            &on,
            &EffectiveSandbox::default(),
            None,
            SandboxStatus::Unavailable {
                reason: "no bwrap".into(),
            },
        );
        assert!(lines(&r)[0].contains("every command asks first: no bwrap"));

        let settings = EffectiveSandbox {
            enabled: Some(Sourced {
                value: false,
                source: SettingsSource::User,
            }),
            excluded_commands: vec![Sourced {
                value: "docker:*".into(),
                source: SettingsSource::Project,
            }],
            ..EffectiveSandbox::default()
        };
        let r = report(
            &on,
            &settings,
            None,
            SandboxStatus::Available {
                mechanism: "seatbelt".into(),
            },
        );
        let text = lines(&r);
        assert!(
            text[0].contains("sandbox.enabled = false in settings"),
            "{text:?}"
        );
        assert!(text.iter().any(|l| l.contains("Excluded     docker:*")));
    }
}
