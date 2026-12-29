//! Linux: bubblewrap, and Landlock + seccomp through the helper.

use std::path::PathBuf;
use std::sync::Arc;

use manthan_sandbox::{LinuxMechanism, Sandbox, SandboxConfig, detect_with_helper};

use crate::common_cases as cases;
use crate::support::{Fixture, run, usable};

fn helper() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_manthan-sandbox-helper"))
}

fn sandbox(mechanism: LinuxMechanism) -> Option<Arc<dyn Sandbox>> {
    let config = SandboxConfig {
        enabled: true,
        linux_mechanism: mechanism,
        ..SandboxConfig::default()
    };
    usable(detect_with_helper(&config, helper()))
}

macro_rules! cases_for {
    ($module:ident, $mechanism:expr) => {
        mod $module {
            use super::*;

            macro_rules! case {
                ($name:ident, $f:path) => {
                    #[test]
                    fn $name() {
                        if let Some(sb) = sandbox($mechanism) {
                            $f(&sb);
                        }
                    }
                };
            }

            case!(allowed_work_still_works, cases::allowed);
            case!(writes_outside_the_project_fail, cases::writes_outside);
            case!(read_only_writes_nowhere, cases::read_only);
            case!(denied_paths_stay_unreadable, cases::deny_read);
            case!(no_network_means_none, cases::no_network);
            case!(
                background_processes_stay_confined,
                cases::background_stays_confined
            );
            case!(setuid_gains_nothing, cases::no_privilege);

            #[test]
            fn temp_is_writable_only_when_allowed() {
                if let Some(sb) = sandbox($mechanism) {
                    let temp = if $mechanism == LinuxMechanism::Bubblewrap {
                        PathBuf::from("/tmp")
                    } else {
                        manthan_sandbox::policy::temp_dir()
                    };
                    cases::temp(&sb, &temp);
                }
            }

            #[test]
            fn no_new_namespaces_mounts_or_tracing() {
                let Some(sb) = sandbox($mechanism) else {
                    return;
                };
                let f = Fixture::new();
                for script in [
                    "unshare -U true",
                    "unshare -r true",
                    "mount -t tmpfs none /mnt",
                ] {
                    let r = run(&sb, &f.policy(), None, &f.root, script);
                    assert!(!r.ok(), "{script} worked: {r:?}");
                }
            }

            #[test]
            fn proc_self_root_does_not_lead_out() {
                let Some(sb) = sandbox($mechanism) else {
                    return;
                };
                let f = Fixture::new();
                let target = f.outside.join("via-proc");
                let r = run(
                    &sb,
                    &f.policy(),
                    None,
                    &f.root,
                    &format!("echo x > /proc/self/root{}", target.display()),
                );
                assert!(!r.ok(), "{r:?}");
                assert!(!target.exists());
            }
        }
    };
}

cases_for!(bubblewrap, LinuxMechanism::Bubblewrap);
cases_for!(landlock, LinuxMechanism::Landlock);

/// The protected entries inside the project are enforced by bubblewrap (Landlock cannot carve
/// exceptions out of a writable directory; the docs say so).
#[test]
fn bubblewrap_keeps_protected_entries_read_only() {
    if let Some(sb) = sandbox(LinuxMechanism::Bubblewrap) {
        cases::protected(&sb);
    }
}

#[test]
fn landlock_refuses_signals_outside() {
    let Some(sb) = sandbox(LinuxMechanism::Landlock) else {
        return;
    };
    // Landlock scopes signals from Linux 6.12 (bubblewrap uses its own PID namespace).
    let release = std::fs::read_to_string("/proc/sys/kernel/osrelease").unwrap_or_default();
    if manthan_sandbox::linux_rules::kernel_version(&release).is_none_or(|v| v < (6, 12)) {
        eprintln!(
            "skipped: Linux {} cannot scope signals with Landlock",
            release.trim()
        );
        return;
    }
    cases::signals_outside(&sb);
}

#[test]
fn bubblewrap_refuses_signals_outside() {
    if let Some(sb) = sandbox(LinuxMechanism::Bubblewrap) {
        cases::signals_outside(&sb);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn bubblewrap_network_goes_through_the_proxy_only() {
    if let Some(sb) = sandbox(LinuxMechanism::Bubblewrap) {
        let dir = tempfile::tempdir().unwrap();
        cases::proxy(sb, Some(dir.path().join("run"))).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn landlock_network_goes_through_the_proxy_only() {
    let Some(sb) = sandbox(LinuxMechanism::Landlock) else {
        return;
    };
    // Landlock limits TCP to the proxy port from Linux 6.7; older kernels refuse the policy.
    let f = Fixture::new();
    let mut p = f.policy();
    p.network = manthan_sandbox::NetworkAccess::Proxy {
        allow_domains: vec!["127.0.0.1".into()],
    };
    let handle = manthan_sandbox::ProxyHandle {
        url: "http://127.0.0.1:9".into(),
        port: 9,
        unix_socket: None,
    };
    let spec = manthan_sandbox::CommandSpec {
        program: "/bin/sh".into(),
        cwd: f.root.clone(),
        ..Default::default()
    };
    if sb.wrap(spec, &p, Some(&handle)).is_err() {
        assert!(std::env::var_os("MANTHAN_SANDBOX_REQUIRE_LANDLOCK_NET").is_none());
        eprintln!("skipped: this kernel's Landlock has no network rules");
        return;
    }
    cases::proxy(sb, None).await;
}
