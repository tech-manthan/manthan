//! The sandbox contract as other crates see it.

use manthan_sandbox::testing::{FakeProxy, RecordingSandbox};
use manthan_sandbox::{
    CommandSpec, DomainAllowList, EgressProxy, NetworkAccess, Sandbox, SandboxConfig, SandboxMode,
    SandboxPolicy, SandboxStatus, detect,
};

fn command() -> CommandSpec {
    CommandSpec {
        program: "sh".to_owned(),
        args: vec!["-c".to_owned(), "true".to_owned()],
        cwd: std::env::temp_dir(),
        ..CommandSpec::default()
    }
}

#[test]
fn config_is_off_by_default_and_rejects_unknown_keys() {
    let c = SandboxConfig::default();
    assert!(!c.enabled);
    assert!(c.fail_closed);
    assert!(serde_json::from_str::<SandboxConfig>(r#"{"enabld": true}"#).is_err());
}

#[test]
fn off_passes_through_and_other_modes_need_a_mechanism() {
    let sandbox = detect(&SandboxConfig::default());
    let off = SandboxPolicy::default();
    assert_eq!(sandbox.wrap(command(), &off, None).unwrap(), command());
    if let SandboxStatus::Unavailable { .. } = sandbox.status() {
        let write = SandboxPolicy {
            mode: SandboxMode::WorkspaceWrite,
            ..SandboxPolicy::default()
        };
        assert!(sandbox.wrap(command(), &write, None).is_err());
    }
}

#[test]
fn recording_sandbox_keeps_each_policy() {
    let sandbox = RecordingSandbox::default();
    let policy = SandboxPolicy {
        mode: SandboxMode::ReadOnly,
        network: NetworkAccess::Proxy {
            allow_domains: vec!["crates.io".to_owned()],
        },
        ..SandboxPolicy::default()
    };
    sandbox.wrap(command(), &policy, None).unwrap();
    assert_eq!(sandbox.calls()[0].1, policy);
}

#[tokio::test]
async fn fake_proxy_follows_its_allow_list() {
    let proxy = FakeProxy::default();
    assert!(!proxy.request("crates.io"));
    proxy
        .start(DomainAllowList::new(&["crates.io".to_owned()], &[]))
        .await
        .unwrap();
    assert!(proxy.request("crates.io"));
    assert!(!proxy.request("example.org"));
    assert_eq!(proxy.refused(), ["crates.io", "example.org"]);
}
