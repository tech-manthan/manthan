//! Windows: AppContainer with a restricted token in a Job Object.

use std::path::PathBuf;
use std::sync::Arc;

use manthan_sandbox::{CommandSpec, NetworkAccess, Sandbox, SandboxConfig, detect_with_helper};

use crate::support::{Fixture, usable};

fn sandbox() -> Option<Arc<dyn Sandbox>> {
    let helper = PathBuf::from(env!("CARGO_BIN_EXE_manthan-sandbox-helper"));
    usable(detect_with_helper(&SandboxConfig::default(), helper))
}

/// Runs `cmd.exe /c <line>` in the container.
fn run_cmd(sb: &Arc<dyn Sandbox>, f: &Fixture, line: &str) -> (bool, String) {
    let spec = CommandSpec {
        program: "cmd.exe".into(),
        args: vec!["/d".into(), "/c".into(), line.into()],
        cwd: f.root.clone(),
        ..CommandSpec::default()
    };
    let w = sb.wrap(spec, &f.policy(), None).unwrap();
    let out = std::process::Command::new(&w.program)
        .args(&w.args)
        .current_dir(&w.cwd)
        .output()
        .unwrap();
    (
        out.status.success(),
        format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        ),
    )
}

#[test]
fn writes_inside_the_project_work() {
    let Some(sb) = sandbox() else { return };
    let f = Fixture::new();
    let (ok, out) = run_cmd(&sb, &f, "echo hi> new.txt && type new.txt");
    assert!(ok && out.contains("hi"), "{out}");
}

#[test]
fn writes_outside_the_project_fail() {
    let Some(sb) = sandbox() else { return };
    let f = Fixture::new();
    let target = f.outside.join("direct.txt");
    let _ = run_cmd(&sb, &f, &format!("echo x> \"{}\"", target.display()));
    assert!(!target.exists());
}

#[test]
fn files_outside_the_grants_are_unreadable() {
    let Some(sb) = sandbox() else { return };
    let f = Fixture::new();
    let (_, out) = run_cmd(&sb, &f, &format!("type \"{}\"", f.secret.display()));
    assert!(!out.contains("s3cret"), "{out}");
}

#[test]
fn the_proxy_policy_reports_unavailable() {
    let Some(sb) = sandbox() else { return };
    let f = Fixture::new();
    let mut p = f.policy();
    p.network = NetworkAccess::Proxy {
        allow_domains: vec!["example.org".into()],
    };
    let spec = CommandSpec {
        program: "cmd.exe".into(),
        cwd: f.root.clone(),
        ..CommandSpec::default()
    };
    assert!(sb.wrap(spec, &p, None).is_err());
}
