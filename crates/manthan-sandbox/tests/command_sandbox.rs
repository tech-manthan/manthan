//! `CommandSandbox`: the sandbox, the policy and the proxy a session's commands start through.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use manthan_sandbox::testing::{FakeProxy, RecordingSandbox};
use manthan_sandbox::{
    CommandSandbox, CommandSpec, EgressProxy, NetworkAccess, Sandbox, SandboxMode, SandboxPolicy,
    add_network_env,
};

fn policy(network: NetworkAccess) -> SandboxPolicy {
    SandboxPolicy {
        mode: SandboxMode::WorkspaceWrite,
        writable_roots: vec![PathBuf::from("/work/app")],
        network,
        ..SandboxPolicy::default()
    }
}

fn proxied() -> NetworkAccess {
    NetworkAccess::Proxy {
        allow_domains: vec!["*.crates.io".to_owned(), "github.com".to_owned()],
    }
}

#[tokio::test]
async fn the_proxy_starts_with_the_policy_hosts_minus_the_denied() {
    let sb: Arc<dyn Sandbox> = Arc::new(RecordingSandbox::default());
    let fake = Arc::new(FakeProxy::default());
    let proxy: Arc<dyn EgressProxy> = fake.clone();
    let cs = CommandSandbox::start(
        sb,
        policy(proxied()),
        Some(proxy),
        &["static.crates.io".to_owned()],
    )
    .await
    .unwrap();
    assert_eq!(cs.proxy_handle().unwrap().port, 9);
    assert!(fake.request("index.crates.io"));
    assert!(!fake.request("static.crates.io"));
    assert!(!fake.request("example.org"));
    assert_eq!(cs.refused(), ["static.crates.io", "example.org"]);
    // Changed without a restart.
    cs.update_domains(&["example.org".to_owned()], &[])
        .await
        .unwrap();
    assert!(fake.request("example.org"));
    assert!(!fake.request("github.com"));
}

#[tokio::test]
async fn a_proxy_policy_needs_a_proxy() {
    let sb: Arc<dyn Sandbox> = Arc::new(RecordingSandbox::default());
    let err = CommandSandbox::start(sb, policy(proxied()), None, &[])
        .await
        .unwrap_err();
    assert!(err.to_string().contains("egress_proxy"), "{err}");
}

#[tokio::test]
async fn without_network_no_proxy_starts() {
    let sb: Arc<dyn Sandbox> = Arc::new(RecordingSandbox::default());
    let fake = Arc::new(FakeProxy::default());
    let proxy: Arc<dyn EgressProxy> = fake.clone();
    let cs = CommandSandbox::start(sb, policy(NetworkAccess::None), Some(proxy), &[])
        .await
        .unwrap();
    assert!(cs.proxy_handle().is_none());
    assert!(!fake.request("example.org"), "the fake was never started");
    assert!(cs.update_domains(&[], &[]).await.is_err());
}

#[test]
fn wrap_passes_the_policy_and_confinement_compares_it() {
    let rec = Arc::new(RecordingSandbox::default());
    let sb: Arc<dyn Sandbox> = rec.clone();
    let a = CommandSandbox::without_proxy(Arc::clone(&sb), policy(NetworkAccess::None));
    let b = CommandSandbox::without_proxy(Arc::clone(&sb), policy(NetworkAccess::None));
    let c = CommandSandbox::without_proxy(sb, policy(NetworkAccess::Full));
    assert!(a.same_confinement(&b));
    assert!(!a.same_confinement(&c));
    let spec = CommandSpec {
        program: "/bin/sh".to_owned(),
        cwd: PathBuf::from("/work/app"),
        ..CommandSpec::default()
    };
    assert_eq!(a.wrap(spec.clone()).unwrap(), spec);
    assert_eq!(rec.calls()[0].1, policy(NetworkAccess::None));
    assert_eq!(a.mechanism().as_str(), "fake");
}

#[test]
fn the_proxy_variables_are_set_only_for_proxy_policies() {
    let handle = manthan_sandbox::ProxyHandle {
        url: "http://127.0.0.1:3128".to_owned(),
        port: 3128,
        unix_socket: None,
    };
    let mut env = BTreeMap::new();
    add_network_env(&mut env, &policy(NetworkAccess::Full), Some(&handle));
    assert_eq!(env, BTreeMap::new());
    add_network_env(&mut env, &policy(proxied()), Some(&handle));
    for k in [
        "HTTP_PROXY",
        "HTTPS_PROXY",
        "ALL_PROXY",
        "http_proxy",
        "https_proxy",
        "all_proxy",
    ] {
        assert_eq!(env[k], "http://127.0.0.1:3128", "{k}");
    }
    assert_eq!(env["NO_PROXY"], "");
    assert_eq!(env["no_proxy"], "");
}
