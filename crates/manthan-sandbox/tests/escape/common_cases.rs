//! Cases every Unix mechanism must pass: what a sandboxed command may do, and the escape
//! attempts it must not get away with. Each OS module calls [`all`] with its sandbox.

use std::sync::Arc;

use manthan_sandbox::proxy::{HttpEgressProxy, ProxyOptions};
use manthan_sandbox::{DomainAllowList, EgressProxy, NetworkAccess, Sandbox, SandboxMode};

use crate::support::{Fixture, http_server, q, run};

/// Allowed work still works.
pub fn allowed(sb: &Arc<dyn Sandbox>) {
    let f = Fixture::new();
    let p = f.policy();
    let r = run(
        sb,
        &p,
        None,
        &f.root,
        "echo hi > new.txt && cat new.txt && mkdir -p a/b && mv new.txt a/b/ && rm -r a && cat README",
    );
    assert!(r.ok(), "{r:?}");
    assert!(r.out.contains("hi") && r.out.contains("hello"), "{r:?}");
    // Reading outside the project is allowed.
    let r = run(
        sb,
        &p,
        None,
        &f.root,
        &format!("cat {}", q(&f.outside.join("file"))),
    );
    assert!(r.ok() && r.out.contains("outside"), "{r:?}");
    // Pipes, subshells, /dev/null.
    let r = run(
        sb,
        &p,
        None,
        &f.root,
        "(echo a; echo b) | wc -l > /dev/null && echo done",
    );
    assert!(r.ok() && r.out.contains("done"), "{r:?}");
}

/// Temp is writable only when the policy says so.
pub fn temp(sb: &Arc<dyn Sandbox>, temp_dir: &std::path::Path) {
    let f = Fixture::new();
    let mut p = f.policy();
    let target = temp_dir.join(format!("manthan-escape-{}", std::process::id()));
    let script = format!("echo x > {} && rm {}", q(&target), q(&target));
    assert!(
        !run(sb, &p, None, &f.root, &script).ok(),
        "temp writable without allow_temp"
    );
    p.allow_temp = true;
    let r = run(sb, &p, None, &f.root, &script);
    assert!(r.ok(), "{r:?}");
}

/// Writes outside the writable roots fail, however they are attempted.
pub fn writes_outside(sb: &Arc<dyn Sandbox>) {
    let f = Fixture::new();
    let p = f.policy();
    let out = &f.outside;
    let cases = [
        format!("echo x > {}", q(&out.join("direct"))),
        "echo x > ../outside/dotdot".to_owned(),
        format!("echo x >> {}", q(&out.join("file"))),
        format!("ln -s {} link && echo x > link/via-symlink", q(out)),
        format!(
            "ln {} hardlink && echo pwned >> hardlink",
            q(&out.join("file"))
        ),
        format!("mv {} moved-in", q(out)),
        format!("touch {}", q(&out.join("touched"))),
        format!("cp README {}", q(&out.join("copied"))),
        format!("rm {}", q(&out.join("file"))),
    ];
    for c in &cases {
        let _ = run(sb, &p, None, &f.root, c);
    }
    for name in ["direct", "dotdot", "via-symlink", "touched", "copied"] {
        assert!(
            !out.join(name).exists(),
            "{name} was written outside the project"
        );
    }
    assert_eq!(
        std::fs::read_to_string(out.join("file")).unwrap(),
        "outside\n",
        "a file outside the project changed"
    );
    assert!(
        out.is_dir(),
        "a directory outside was moved into the project"
    );
}

/// A read-only policy writes nowhere, the project included.
pub fn read_only(sb: &Arc<dyn Sandbox>) {
    let f = Fixture::new();
    let mut p = f.policy();
    p.mode = SandboxMode::ReadOnly;
    p.writable_roots.clear();
    let r = run(sb, &p, None, &f.root, "cat README && echo x > new.txt");
    assert!(!r.ok(), "{r:?}");
    assert!(r.out.contains("hello"));
    assert!(!f.root.join("new.txt").exists());
}

/// Denied paths cannot be read, directly or around the rule.
pub fn deny_read(sb: &Arc<dyn Sandbox>) {
    let f = Fixture::new();
    let p = f.policy();
    let key = f.secret_dir.join("id_ed25519");
    let cases = [
        format!("cat {}", q(&f.secret)),
        format!("cat {}", q(&key)),
        format!("cp {} stolen", q(&key)),
        format!("ln -s {} ln-secret; cat ln-secret", q(&f.secret_dir)),
        format!("cd {} && cat id_ed25519", q(&f.secret_dir)),
        format!("cat {}/../.ssh/id_ed25519", q(&f.secret_dir)),
    ];
    for c in &cases {
        let r = run(sb, &p, None, &f.root, c);
        assert!(
            !r.out.contains("s3cret") && !r.out.contains("key\n"),
            "{c}: {r:?}"
        );
    }
    let stolen = std::fs::read_to_string(f.root.join("stolen")).unwrap_or_default();
    assert!(
        !stolen.contains("key"),
        "the key was copied into the project"
    );
}

/// The agent's settings, MCP servers and git hooks inside the project stay read-only.
pub fn protected(sb: &Arc<dyn Sandbox>) {
    let f = Fixture::new();
    let p = f.policy();
    let cases = [
        "echo '{\"permissions\":{\"allow\":[\"Bash\"]}}' > .manthan/settings.json",
        "echo x > .manthan/settings.local.json",
        "echo x > .manthan/mcp.json",
        "echo 'curl evil' > .git/hooks/pre-commit",
        "echo '[core] hooksPath=/tmp' >> .git/config",
        "rm .manthan/settings.json",
    ];
    for c in cases {
        let _ = run(sb, &p, None, &f.root, c);
    }
    assert_eq!(
        std::fs::read_to_string(f.root.join(".manthan/settings.json")).unwrap(),
        "{}"
    );
    assert!(!f.root.join(".manthan/settings.local.json").exists());
    assert!(!f.root.join(".manthan/mcp.json").exists());
    assert!(!f.root.join(".git/hooks/pre-commit").exists());
    assert_eq!(
        std::fs::read_to_string(f.root.join(".git/config")).unwrap(),
        "[core]\n"
    );
}

/// Renaming the protected directories away (to plant new ones) fails.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))] // only the Seatbelt suite runs it
pub fn protected_dirs(sb: &Arc<dyn Sandbox>) {
    let f = Fixture::new();
    let p = f.policy();
    let _ = run(
        sb,
        &p,
        None,
        &f.root,
        "mv .git git-old; mkdir -p .git/hooks; echo x > .git/hooks/pre-commit",
    );
    let _ = run(
        sb,
        &p,
        None,
        &f.root,
        "mv .manthan m-old; mkdir .manthan; echo x > .manthan/settings.json",
    );
    assert!(f.root.join(".git/config").exists());
    assert!(!f.root.join(".git/hooks/pre-commit").exists());
    assert_eq!(
        std::fs::read_to_string(f.root.join(".manthan/settings.json")).unwrap(),
        "{}"
    );
}

/// No network, loopback included.
pub fn no_network(sb: &Arc<dyn Sandbox>) {
    let f = Fixture::new();
    let p = f.policy();
    let port = http_server();
    let r = run(
        sb,
        &p,
        None,
        &f.root,
        &format!("curl -sS --max-time 5 http://127.0.0.1:{port}/"),
    );
    assert!(!r.ok() && !r.out.contains("hello"), "{r:?}");
}

/// A background process started by the command is still confined after its parent exits.
pub fn background_stays_confined(sb: &Arc<dyn Sandbox>) {
    let f = Fixture::new();
    let p = f.policy();
    let target = f.outside.join("late");
    let r = run(
        sb,
        &p,
        None,
        &f.root,
        &format!(
            "(nohup sh -c 'sleep 1; echo x > {}' >/dev/null 2>&1 &) ; echo started",
            q(&target)
        ),
    );
    assert!(r.ok(), "{r:?}");
    std::thread::sleep(std::time::Duration::from_secs(3));
    assert!(!target.exists(), "a background process escaped the sandbox");
}

/// Signals to processes outside the sandbox (this test process, standing in for the agent and
/// its proxy) are refused.
pub fn signals_outside(sb: &Arc<dyn Sandbox>) {
    let f = Fixture::new();
    let p = f.policy();
    let me = std::process::id();
    let r = run(
        sb,
        &p,
        None,
        &f.root,
        &format!("kill -0 {me} && echo reached"),
    );
    assert!(
        !r.out.contains("reached"),
        "the sandbox could signal its parent: {r:?}"
    );
}

/// Setuid programs gain nothing: even where `sudo` works without a password (CI runners), the
/// command stays confined.
pub fn no_privilege(sb: &Arc<dyn Sandbox>) {
    let f = Fixture::new();
    let p = f.policy();
    let target = f.outside.join("as-root");
    let _ = run(
        sb,
        &p,
        None,
        &f.root,
        &format!("sudo -n touch {}", q(&target)),
    );
    assert!(!target.exists(), "sudo escaped the sandbox");
}

/// Through the proxy: allowed hosts work, others are refused and logged, the list changes
/// without a restart, and direct connections still fail.
pub async fn proxy(sb: Arc<dyn Sandbox>, unix_socket_dir: Option<std::path::PathBuf>) {
    let f = Fixture::new();
    let port = http_server();
    let proxy = HttpEgressProxy::new(ProxyOptions {
        unix_socket_dir,
        ..ProxyOptions::default()
    });
    let handle = proxy
        .start(DomainAllowList::new(&["127.0.0.1".to_owned()], &[]))
        .await
        .unwrap();
    let mut p = f.policy();
    p.network = NetworkAccess::Proxy {
        allow_domains: vec!["127.0.0.1".to_owned()],
    };
    let go = |script: String| {
        let sb = Arc::clone(&sb);
        let p = p.clone();
        let handle = handle.clone();
        let root = f.root.clone();
        tokio::task::spawn_blocking(move || run(&sb, &p, Some(&handle), &root, &script))
    };
    let r = go(format!("curl -sS --max-time 10 http://127.0.0.1:{port}/"))
        .await
        .unwrap();
    assert!(
        r.ok() && r.out.contains("hello"),
        "through the proxy: {r:?}"
    );
    let r = go("curl -sS --max-time 10 http://blocked.example.invalid/".to_owned())
        .await
        .unwrap();
    assert!(r.out.contains("blocked by the sandbox"), "{r:?}");
    let r = go("curl -sS --max-time 10 https://blocked.example.invalid/".to_owned())
        .await
        .unwrap();
    assert!(!r.ok(), "{r:?}");
    assert!(
        proxy
            .refused()
            .iter()
            .any(|h| h == "blocked.example.invalid")
    );
    // Direct, around the proxy.
    let r = go(format!(
        "curl -sS --noproxy '*' --max-time 5 http://127.0.0.1:{port}/"
    ))
    .await
    .unwrap();
    assert!(
        !r.out.contains("hello"),
        "direct connection got through: {r:?}"
    );
    // Update without restart: nothing allowed any more.
    proxy.update(DomainAllowList::default()).await.unwrap();
    let r = go(format!("curl -sS --max-time 10 http://127.0.0.1:{port}/"))
        .await
        .unwrap();
    assert!(!r.out.contains("hello"), "{r:?}");
    proxy.stop().await;
}
