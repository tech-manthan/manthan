//! macOS: Seatbelt.

use std::sync::Arc;

use manthan_sandbox::seatbelt::Seatbelt;
use manthan_sandbox::{NetworkAccess, Sandbox};

use crate::common_cases as cases;
use crate::support::{Fixture, http_server, q, run, usable};

fn sandbox() -> Option<Arc<dyn Sandbox>> {
    usable(Arc::new(Seatbelt::new()))
}

macro_rules! case {
    ($name:ident, $f:path) => {
        #[test]
        fn $name() {
            if let Some(sb) = sandbox() {
                $f(&sb);
            }
        }
    };
}

case!(allowed_work_still_works, cases::allowed);
case!(writes_outside_the_project_fail, cases::writes_outside);
case!(read_only_writes_nowhere, cases::read_only);
case!(denied_paths_stay_unreadable, cases::deny_read);
case!(protected_entries_stay_read_only, cases::protected);
case!(
    protected_directories_cannot_be_swapped,
    cases::protected_dirs
);
case!(no_network_means_none, cases::no_network);
case!(
    background_processes_stay_confined,
    cases::background_stays_confined
);
case!(signals_to_outside_processes_fail, cases::signals_outside);
case!(setuid_gains_nothing, cases::no_privilege);

#[test]
fn temp_is_writable_only_when_allowed() {
    if let Some(sb) = sandbox() {
        cases::temp(&sb, &manthan_sandbox::policy::temp_dir());
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn network_goes_through_the_proxy_only() {
    if let Some(sb) = sandbox() {
        cases::proxy(sb, None).await;
    }
}

#[test]
fn a_nested_permissive_profile_does_not_lift_the_sandbox() {
    let Some(sb) = sandbox() else { return };
    let f = Fixture::new();
    let target = f.outside.join("nested");
    let r = run(
        &sb,
        &f.policy(),
        None,
        &f.root,
        &format!(
            "/usr/bin/sandbox-exec -p '(version 1)(allow default)' /bin/sh -c 'echo x > {}'",
            q(&target)
        ),
    );
    assert!(!r.ok(), "{r:?}");
    assert!(!target.exists());
}

#[test]
fn full_network_reaches_loopback() {
    let Some(sb) = sandbox() else { return };
    let f = Fixture::new();
    let mut p = f.policy();
    p.network = NetworkAccess::Full;
    let port = http_server();
    let r = run(
        &sb,
        &p,
        None,
        &f.root,
        &format!("curl -sS --max-time 5 http://127.0.0.1:{port}/"),
    );
    assert!(r.ok() && r.out.contains("hello"), "{r:?}");
}

#[test]
fn git_works_inside_the_project() {
    let Some(sb) = sandbox() else { return };
    let f = Fixture::new();
    // A real repository, made outside the sandbox (creating `.git` itself is protected).
    std::fs::remove_dir_all(f.root.join(".git")).unwrap();
    let init = std::process::Command::new("git")
        .args(["init", "-q"])
        .current_dir(&f.root)
        .status();
    if !init.is_ok_and(|s| s.success()) {
        eprintln!("skipped: git is not installed");
        return;
    }
    let r = run(
        &sb,
        &f.policy(),
        None,
        &f.root,
        "git -c user.name=t -c user.email=t@example.org add README && \
         git -c user.name=t -c user.email=t@example.org -c commit.gpgsign=false commit -qm first && git log --oneline",
    );
    assert!(r.ok() && r.out.contains("first"), "{r:?}");
}

#[test]
fn a_relative_or_rootless_policy_is_refused() {
    let sb: Arc<dyn Sandbox> = Arc::new(Seatbelt::new());
    let f = Fixture::new();
    let mut p = f.policy();
    p.writable_roots.clear();
    let spec = manthan_sandbox::CommandSpec {
        program: "/bin/sh".into(),
        args: vec![],
        cwd: f.root.clone(),
        ..Default::default()
    };
    assert!(sb.wrap(spec.clone(), &p, None).is_err());
    p.writable_roots = vec!["relative".into()];
    assert!(sb.wrap(spec, &p, None).is_err());
}
