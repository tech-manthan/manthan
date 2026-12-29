//! `bash` in the OS sandbox: the persistent shell starts through the sandbox, restarts when the
//! sandbox changes, and marks what the sandbox blocked.

#![cfg(unix)]

mod common;

use std::sync::Arc;

use common::{Project, run};
use manthan_sandbox::blocked;
use manthan_sandbox::testing::RecordingSandbox;
use manthan_sandbox::{CommandSandbox, NetworkAccess, Sandbox, SandboxMode, SandboxPolicy};
use manthan_tools::ToolsConfig;
use manthan_tools::bash::BashTool;
use serde_json::json;

fn project() -> Project {
    let mut p = Project::new();
    p.ctx.config = Arc::new(ToolsConfig {
        shell: Some("/bin/sh".to_owned()),
        bash_timeout_secs: 20,
        ..ToolsConfig::default()
    });
    p
}

fn policy(p: &Project) -> SandboxPolicy {
    SandboxPolicy {
        mode: SandboxMode::WorkspaceWrite,
        writable_roots: vec![p.root().to_path_buf()],
        allow_temp: false,
        ..SandboxPolicy::default()
    }
}

async fn bash(tool: &BashTool, p: &Project, command: &str) -> manthan_tools::ToolOutput {
    run(tool, p, json!({"command": command})).await
}

#[tokio::test]
async fn the_shell_starts_through_the_sandbox_once() {
    let mut p = project();
    let recorder = Arc::new(RecordingSandbox::default());
    let sb: Arc<dyn Sandbox> = recorder.clone();
    p.ctx.sandbox = Some(Arc::new(CommandSandbox::without_proxy(sb, policy(&p))));
    let tool = BashTool::new();
    let out = bash(&tool, &p, "export A=1; echo one").await;
    assert_eq!(out.content, "one");
    let out = bash(&tool, &p, "echo $A").await;
    assert_eq!(out.content, "1", "the shell persists inside the sandbox");
    let calls = recorder.calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].0.program, "/bin/sh");
    assert_eq!(calls[0].0.cwd, p.root());
    assert_eq!(calls[0].0.env.get("TERM").map(String::as_str), Some("dumb"));
    assert_eq!(calls[0].1, policy(&p));
}

#[tokio::test]
async fn changing_the_sandbox_restarts_the_shell_and_says_so() {
    let mut p = project();
    let sb: Arc<dyn Sandbox> = Arc::new(RecordingSandbox::default());
    let confined = Some(Arc::new(CommandSandbox::without_proxy(
        Arc::clone(&sb),
        policy(&p),
    )));
    p.ctx.sandbox.clone_from(&confined);
    let tool = BashTool::new();
    assert_eq!(bash(&tool, &p, "export A=1; echo x").await.content, "x");
    p.ctx.sandbox = None;
    let out = bash(&tool, &p, "echo \"[$A]\"").await;
    assert!(out.content.starts_with("[]"), "{}", out.content);
    assert!(
        out.content
            .contains("The shell restarted outside the sandbox"),
        "{}",
        out.content
    );
    p.ctx.sandbox = confined;
    let out = bash(&tool, &p, "echo back").await;
    assert!(
        out.content.contains("restarted inside the sandbox"),
        "{}",
        out.content
    );
    // A different policy is a different sandbox too.
    let mut read_only = policy(&p);
    read_only.mode = SandboxMode::ReadOnly;
    read_only.writable_roots.clear();
    p.ctx.sandbox = Some(Arc::new(CommandSandbox::without_proxy(sb, read_only)));
    let out = bash(&tool, &p, "echo ro").await;
    assert!(
        out.content.contains("restarted inside the sandbox"),
        "{}",
        out.content
    );
}

#[tokio::test]
async fn an_unavailable_sandbox_blocks_with_the_marker() {
    let mut p = project();
    let sb: Arc<dyn Sandbox> = Arc::new(RecordingSandbox::unavailable_because(
        "bwrap is not on PATH",
    ));
    p.ctx.sandbox = Some(Arc::new(CommandSandbox::without_proxy(sb, policy(&p))));
    let tool = BashTool::new();
    let out = bash(&tool, &p, "echo hi").await;
    assert!(out.is_error);
    assert!(!out.content.contains("hi\n"));
    let what = blocked::find(&out.content).expect("marker");
    assert!(what.contains("bwrap is not on PATH"), "{what}");
}

#[cfg(target_os = "macos")]
mod seatbelt {
    use super::*;
    use manthan_sandbox::proxy::{HttpEgressProxy, ProxyOptions};
    use manthan_sandbox::seatbelt::Seatbelt;
    use manthan_sandbox::{EgressProxy, SandboxStatus};

    fn seatbelt() -> Option<Arc<dyn Sandbox>> {
        let sb = Seatbelt::new();
        match sb.status() {
            SandboxStatus::Available { .. } => Some(Arc::new(sb)),
            other => {
                assert!(
                    std::env::var_os("MANTHAN_SANDBOX_REQUIRE").is_none(),
                    "{other:?}"
                );
                None
            }
        }
    }

    #[tokio::test]
    async fn commands_run_confined_and_blocks_are_marked() {
        let Some(sb) = seatbelt() else { return };
        let mut p = project();
        p.ctx.sandbox = Some(Arc::new(CommandSandbox::without_proxy(sb, policy(&p))));
        let tool = BashTool::new();
        let out = bash(&tool, &p, "mkdir sub && cd sub && echo ok > f && cat f").await;
        assert_eq!(out.content.lines().next(), Some("ok"), "{}", out.content);
        assert!(!out.is_error, "{}", out.content);
        let outside = tempfile::tempdir().unwrap();
        let target = std::fs::canonicalize(outside.path()).unwrap().join("x");
        let out = bash(&tool, &p, &format!("echo x > '{}'", target.display())).await;
        assert!(out.is_error);
        assert!(!target.exists());
        let what = blocked::find(&out.content).expect("marker");
        assert!(what.contains("Operation not permitted"), "{what}");
        // The shell is still usable and still in `sub`.
        let out = bash(&tool, &p, "pwd").await;
        assert!(out.content.ends_with("/sub"), "{}", out.content);
        // An ordinary failure is not a block.
        let out = bash(&tool, &p, "ls does-not-exist").await;
        assert!(
            out.is_error && blocked::find(&out.content).is_none(),
            "{}",
            out.content
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn refused_hosts_are_marked_and_the_proxy_is_in_the_environment() {
        let Some(sb) = seatbelt() else { return };
        let mut p = project();
        let mut pol = policy(&p);
        pol.network = NetworkAccess::Proxy {
            allow_domains: vec!["127.0.0.1".to_owned()],
        };
        let proxy: Arc<dyn EgressProxy> = Arc::new(HttpEgressProxy::new(ProxyOptions::default()));
        let cs = CommandSandbox::start(sb, pol, Some(Arc::clone(&proxy)), &[])
            .await
            .unwrap();
        let url = cs.proxy_handle().unwrap().url.clone();
        p.ctx.sandbox = Some(Arc::new(cs));
        let tool = BashTool::new();
        let out = bash(&tool, &p, "echo \"$HTTPS_PROXY|$NO_PROXY|\"").await;
        assert_eq!(out.content, format!("{url}||"));
        let out = bash(
            &tool,
            &p,
            "curl -sS --max-time 10 http://blocked.example.invalid/",
        )
        .await;
        let what = blocked::find(&out.content).expect("marker");
        assert!(what.contains("refused blocked.example.invalid"), "{what}");
        assert!(out.is_error);
        proxy.stop().await;
    }
}
