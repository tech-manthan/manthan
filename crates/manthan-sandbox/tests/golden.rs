//! Golden files of what the sandbox generates for each sample policy: the Seatbelt profile and
//! the bubblewrap command line. Run with `MANTHAN_UPDATE_GOLDEN=1` to rewrite them after an
//! intended change, then review the diff.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

#[cfg(unix)]
use manthan_sandbox::CommandSpec;
#[cfg(unix)]
use manthan_sandbox::bwrap::{self, BwrapNetwork, BwrapPlan};
use manthan_sandbox::seatbelt::{self, Network, ProfileInput};
use manthan_sandbox::{NetworkAccess, SandboxMode, SandboxPolicy};

const FIXTURES: &str =
    include_str!("../../manthan-agent-protocol/tests/fixtures/sandbox-policies.json");
const ROOT: &str = "/work/app";
const PORT: u16 = 3128;

fn policies() -> Vec<SandboxPolicy> {
    let mut list: Vec<SandboxPolicy> = serde_json::from_str(FIXTURES).unwrap();
    // The project root comes first among the writable roots.
    for p in &mut list {
        if p.mode == SandboxMode::WorkspaceWrite {
            p.writable_roots.insert(0, PathBuf::from(ROOT));
        }
    }
    list
}

fn name(i: usize, p: &SandboxPolicy) -> String {
    let mode = match p.mode {
        SandboxMode::Off => "off",
        SandboxMode::ReadOnly => "read_only",
        SandboxMode::WorkspaceWrite => "workspace_write",
    };
    let net = match &p.network {
        NetworkAccess::None => "none",
        NetworkAccess::Proxy { .. } => "proxy",
        NetworkAccess::Full => "full",
        _ => "other",
    };
    format!("{i}-{mode}-{net}")
}

fn check(file: &str, actual: &str) {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/golden")
        .join(file);
    if std::env::var_os("MANTHAN_UPDATE_GOLDEN").is_some() {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, actual).unwrap();
        return;
    }
    let expected = std::fs::read_to_string(&path).unwrap_or_else(|_| {
        panic!(
            "{} is missing; run with MANTHAN_UPDATE_GOLDEN=1",
            path.display()
        )
    });
    pretty_assertions::assert_eq!(expected, actual, "{file} differs");
}

#[test]
fn seatbelt_profiles() {
    for (i, p) in policies().iter().enumerate() {
        if p.mode == SandboxMode::Off {
            continue;
        }
        let input = ProfileInput {
            writable: if p.mode == SandboxMode::WorkspaceWrite {
                p.writable_roots.clone()
            } else {
                Vec::new()
            },
            deny_read: p.deny_read.clone(),
            temp: p
                .allow_temp
                .then(|| PathBuf::from("/private/tmp/manthan-temp")),
            network: match &p.network {
                NetworkAccess::Proxy { .. } => Network::Proxy(PORT),
                NetworkAccess::Full => Network::Full,
                _ => Network::None,
            },
        };
        let profile = seatbelt::profile(&input);
        let mut text = profile.text.clone();
        text.push_str("\n;; parameters (-D)\n");
        for (k, v) in &profile.params {
            let _ = writeln!(text, ";; {k}={v}");
        }
        check(&format!("seatbelt-{}.sb", name(i, p)), &text);
    }
}

#[test]
#[cfg(unix)] // the expected arguments hold Unix paths
fn bubblewrap_arguments() {
    for (i, p) in policies().iter().enumerate() {
        if p.mode == SandboxMode::Off {
            continue;
        }
        let writable = if p.mode == SandboxMode::WorkspaceWrite {
            p.writable_roots.clone()
        } else {
            Vec::new()
        };
        let plan = BwrapPlan {
            bwrap: PathBuf::from("/usr/bin/bwrap"),
            helper: PathBuf::from("/usr/local/bin/manthan"),
            protected: if writable.is_empty() {
                Vec::new()
            } else {
                vec![PathBuf::from(ROOT).join(".git/hooks")]
            },
            sealed: Vec::new(),
            writable,
            deny_read: p.deny_read.iter().map(|d| (d.clone(), true)).collect(),
            private_tmp: p.allow_temp,
            network: match &p.network {
                NetworkAccess::Proxy { .. } => BwrapNetwork::Proxy {
                    port: PORT,
                    socket: PathBuf::from("/run/user/1000/manthan/proxy-3128.sock"),
                },
                NetworkAccess::Full => BwrapNetwork::Full,
                _ => BwrapNetwork::None,
            },
        };
        let command = CommandSpec {
            program: "/bin/bash".to_owned(),
            args: vec!["--noprofile".to_owned(), "--norc".to_owned()],
            cwd: PathBuf::from(ROOT),
            ..CommandSpec::default()
        };
        let mut text = bwrap::arguments(&plan, p, &command).join("\n");
        text.push('\n');
        check(&format!("bwrap-{}.txt", name(i, p)), &text);
    }
}
