//! Tests for `bash`: a persistent shell in a PTY (Unix; Windows needs a configured POSIX shell).

#![cfg(unix)]

mod common;

use std::sync::Arc;
use std::time::{Duration, Instant};

use common::{Project, golden, record, run};
use manthan_agent_protocol::ApprovalDetail;
use manthan_tools::bash::{BashTool, clean, shell_program};
use manthan_tools::{PermissionTarget, Tool, ToolError, ToolKind, ToolsConfig};
use serde_json::json;

fn project_with_shell(shell: &str) -> Project {
    let mut p = Project::new();
    p.ctx.config = Arc::new(ToolsConfig {
        shell: Some(shell.to_owned()),
        bash_timeout_secs: 20,
        ..ToolsConfig::default()
    });
    p
}

/// The shells present on this machine.
fn shells() -> Vec<&'static str> {
    ["/bin/sh", "/bin/bash", "/bin/zsh", "/bin/dash", "/bin/ksh"]
        .into_iter()
        .filter(|s| std::path::Path::new(s).exists())
        .collect()
}

async fn bash(tool: &BashTool, p: &Project, command: &str) -> manthan_tools::ToolOutput {
    run(tool, p, json!({"command": command})).await
}

#[tokio::test]
async fn runs_commands_in_every_available_shell() {
    for shell in shells() {
        let p = project_with_shell(shell);
        let tool = BashTool::new();
        let out = bash(&tool, &p, "echo hello").await;
        assert_eq!(out.content, "hello", "{shell}");
        assert!(!out.is_error, "{shell}");
        let out = bash(&tool, &p, "echo out; echo err >&2").await;
        assert_eq!(out.content, "out\nerr", "{shell}");
        let out = bash(&tool, &p, "false").await;
        assert!(out.is_error, "{shell}");
        assert_eq!(out.content, "[exit code 1]", "{shell}");
        let out = bash(&tool, &p, "true").await;
        assert_eq!(out.content, "(no output)", "{shell}");
    }
}

#[tokio::test]
async fn state_persists_between_calls() {
    for shell in shells() {
        let p = project_with_shell(shell);
        std::fs::create_dir_all(p.path("sub/dir")).unwrap();
        let tool = BashTool::new();
        let out = bash(
            &tool,
            &p,
            "cd sub/dir && export GREETING=hi && f() { echo \"f:$1\"; }",
        )
        .await;
        assert_eq!(out.content, "[cwd is now sub/dir]", "{shell}");
        let out = bash(&tool, &p, "pwd; echo $GREETING; f x").await;
        assert_eq!(
            out.content,
            format!("{}\nhi\nf:x", p.path("sub/dir").display()),
            "{shell}"
        );
        // The permission target and preview follow the shell's directory.
        let target = tool
            .permission_target(&json!({"command": "ls"}), &p.ctx)
            .unwrap();
        assert_eq!(
            target,
            PermissionTarget::Command {
                command: "ls".into(),
                cwd: p.path("sub/dir")
            }
        );
        let preview = tool
            .preview(&json!({"command": "ls"}), &p.ctx)
            .await
            .unwrap();
        assert_eq!(
            preview,
            Some(ApprovalDetail::Command {
                command: "ls".into(),
                cwd: p.path("sub/dir")
            })
        );
    }
}

#[tokio::test]
async fn golden_outputs() {
    let p = project_with_shell("/bin/sh");
    let tool = BashTool::new();
    let mut log = String::new();
    for command in [
        "printf 'line1\\nline2\\n'",
        "printf 'no newline'",
        "printf '\\033[31mred\\033[0m plain\\n'",
        "printf 'progress 10%%\\rprogress 100%%\\n'",
        "cat <<'EOF'\nheredoc $HOME stays\n  indented\nEOF",
        "for i in 1 2 3; do\n  echo \"n=$i\"\ndone",
        "read answer; echo \"got:[$answer]\"",
        "echo 'unicode: héllo ✓ 日本'",
        "exit 3",
        "echo after exit",
        "sh -c 'exit 42'",
    ] {
        let input = json!({"command": command});
        let out = run(&tool, &p, input.clone()).await;
        log.push_str(&record(&p, &input, &out));
        log.push_str("\n\n");
    }
    golden("bash_cases", &log);
}

#[tokio::test]
async fn timeout_stops_the_command_and_restarts_the_shell() {
    let p = project_with_shell("/bin/sh");
    std::fs::create_dir_all(p.path("work")).unwrap();
    let tool = BashTool::new();
    bash(&tool, &p, "cd work").await;
    let started = Instant::now();
    let out = run(
        &tool,
        &p,
        json!({"command": "echo before; sleep 30", "timeout_secs": 1}),
    )
    .await;
    assert!(
        started.elapsed() < Duration::from_secs(10),
        "{:?}",
        started.elapsed()
    );
    assert!(out.is_error);
    assert!(out.content.starts_with("before\n"), "{}", out.content);
    assert!(
        out.content.contains("Stopped after 1s (timeout)"),
        "{}",
        out.content
    );
    // A new shell starts in the directory the old one was in.
    let out = bash(&tool, &p, "pwd").await;
    assert_eq!(out.content, p.path("work").display().to_string());
}

#[tokio::test]
async fn timeout_is_capped_by_config() {
    let mut p = project_with_shell("/bin/sh");
    p.ctx.config = Arc::new(ToolsConfig {
        shell: Some("/bin/sh".into()),
        bash_max_timeout_secs: 1,
        ..ToolsConfig::default()
    });
    let tool = BashTool::new();
    let out = run(
        &tool,
        &p,
        json!({"command": "sleep 30", "timeout_secs": 999}),
    )
    .await;
    assert!(out.content.contains("Stopped after 1s"), "{}", out.content);
}

#[tokio::test]
async fn cancellation_stops_promptly() {
    let p = project_with_shell("/bin/sh");
    let tool = Arc::new(BashTool::new());
    let ctx = p.ctx.clone();
    let cancel = ctx.cancel.clone();
    let t = Arc::clone(&tool);
    let task = tokio::spawn(async move { t.run(json!({"command": "sleep 30"}), ctx).await });
    tokio::time::sleep(Duration::from_millis(500)).await;
    let started = Instant::now();
    cancel.cancel();
    let result = tokio::time::timeout(Duration::from_secs(5), task)
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(result, Err(ToolError::Cancelled)), "{result:?}");
    assert!(started.elapsed() < Duration::from_secs(3));
    // A fresh context (new turn) gets a working shell again.
    let mut fresh = p.ctx.clone();
    fresh.cancel = tokio_util::sync::CancellationToken::new();
    let out = tool
        .run(json!({"command": "echo ok"}), fresh)
        .await
        .unwrap();
    assert_eq!(out.content, "ok");
}

#[tokio::test]
async fn large_output_is_spilled_and_readable() {
    let mut p = project_with_shell("/bin/sh");
    p.ctx.config = Arc::new(ToolsConfig {
        shell: Some("/bin/sh".into()),
        max_output_bytes: 1000,
        head_lines: 5,
        tail_lines: 5,
        ..ToolsConfig::default()
    });
    let tool = BashTool::new();
    let out = bash(
        &tool,
        &p,
        "i=1; while [ $i -le 3000 ]; do echo \"row $i\"; i=$((i+1)); done",
    )
    .await;
    let t = out.truncation.clone().expect("spilled");
    assert_eq!(t.total_lines, 3000);
    assert_eq!(t.omitted_lines, 2990);
    assert!(out.content.starts_with("row 1\nrow 2\n"), "{}", out.content);
    assert!(out.content.ends_with("row 3000"), "{}", out.content);
    let read = manthan_tools::read::ReadTool::default();
    let page = run(
        &read,
        &p,
        json!({"handle": t.handle, "offset": 1500, "limit": 1}),
    )
    .await;
    assert!(
        page.content.starts_with("  1500\trow 1500\n"),
        "{}",
        page.content
    );
}

#[tokio::test]
async fn progress_streams_lines() {
    let mut p = project_with_shell("/bin/sh");
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    p.ctx.progress = Some(tx);
    let tool = BashTool::new();
    bash(&tool, &p, "echo one; sleep 0.2; echo two").await;
    let mut seen = String::new();
    while let Ok(chunk) = rx.try_recv() {
        seen.push_str(&chunk);
    }
    assert_eq!(seen, "one\ntwo\n");
}

#[tokio::test]
async fn threads_get_separate_shells() {
    let p = project_with_shell("/bin/sh");
    let tool = BashTool::new();
    bash(&tool, &p, "export ONLY_HERE=1").await;
    let mut other = p.ctx.clone();
    other.thread_id = manthan_agent_protocol::ThreadId::new_v7();
    let out = tool
        .run(json!({"command": "echo \"[${ONLY_HERE:-unset}]\""}), other)
        .await
        .unwrap();
    assert_eq!(out.content, "[unset]");
    tool.close(&p.ctx.thread_id).await;
    let out = bash(&tool, &p, "echo \"[${ONLY_HERE:-unset}]\"").await;
    assert_eq!(out.content, "[unset]");
}

#[tokio::test]
async fn empty_command_is_invalid_and_bad_shells_are_refused() {
    let p = project_with_shell("/bin/sh");
    let tool = BashTool::new();
    assert!(matches!(
        tool.run(json!({"command": "  "}), p.ctx.clone()).await,
        Err(ToolError::InvalidInput(_))
    ));
    for bad in ["/usr/bin/fish", "cmd.exe", "powershell"] {
        let err = shell_program(Some(bad)).unwrap_err();
        assert!(err.contains("not a POSIX shell"), "{err}");
    }
    let bad = project_with_shell("/usr/local/bin/fish");
    let out = bash(&tool, &bad, "echo x").await;
    assert!(out.is_error);
    assert_eq!(tool.kind(), ToolKind::Execute);
    assert!(!tool.is_read_only());
}

#[test]
fn clean_handles_crlf_carriage_returns_and_escapes() {
    let cases: [(&[u8], &str); 5] = [
        (b"a\r\nb\r\n", "a\nb\n"),
        (b"10%\r50%\r100%\r\n", "100%\n"),
        (b"\x1b[1;32mok\x1b[0m\n", "ok\n"),
        (b"tab\there\n", "tab\there\n"),
        ("ünï\n".as_bytes(), "ünï\n"),
    ];
    for (input, want) in cases {
        assert_eq!(clean(input), want, "{input:?}");
    }
}

/// `true` while process `pid` exists and is not a zombie.
fn alive(pid: &str) -> bool {
    let out = std::process::Command::new("ps")
        .args(["-o", "stat=", "-p", pid])
        .output()
        .unwrap();
    let stat = String::from_utf8_lossy(&out.stdout);
    let stat = stat.trim();
    !stat.is_empty() && !stat.starts_with('Z')
}

/// `true` when `pid` still has a process-table entry (alive or zombie).
fn exists(pid: &str) -> bool {
    let out = std::process::Command::new("ps")
        .args(["-o", "stat=", "-p", pid])
        .output()
        .unwrap();
    !String::from_utf8_lossy(&out.stdout).trim().is_empty()
}

async fn wait_until(mut done: impl FnMut() -> bool) -> bool {
    for _ in 0..50 {
        if done() {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    done()
}

#[tokio::test]
async fn timeout_kills_the_whole_process_tree_and_reaps_the_shell() {
    let p = project_with_shell("/bin/sh");
    let tool = BashTool::new();
    let shell_pid = bash(&tool, &p, "echo $$").await.content;
    // A background job and a foreground command, both ignoring SIGHUP.
    let out = run(
        &tool,
        &p,
        json!({
            "command": "(trap '' HUP; exec sleep 60) & echo $! > bg.pid; \
                        sh -c 'trap \"\" HUP; echo $$ > fg.pid; exec sleep 60'",
            "timeout_secs": 1
        }),
    )
    .await;
    assert!(out.content.contains("timeout"), "{}", out.content);
    let bg = p.read("bg.pid").trim().to_owned();
    let fg = p.read("fg.pid").trim().to_owned();
    assert!(
        wait_until(|| !alive(&bg)).await,
        "background job {bg} survived"
    );
    assert!(
        wait_until(|| !alive(&fg)).await,
        "foreground job {fg} survived"
    );
    assert!(
        wait_until(|| !exists(&shell_pid)).await,
        "the old shell {shell_pid} was not reaped"
    );
}

#[tokio::test]
async fn cancel_kills_the_whole_process_tree() {
    let p = project_with_shell("/bin/sh");
    let tool = Arc::new(BashTool::new());
    let ctx = p.ctx.clone();
    let cancel = ctx.cancel.clone();
    let t = Arc::clone(&tool);
    let task = tokio::spawn(async move {
        t.run(
            json!({"command": "sh -c 'trap \"\" HUP; echo $$ > fg.pid; exec sleep 60'"}),
            ctx,
        )
        .await
    });
    assert!(wait_until(|| p.path("fg.pid").exists()).await);
    tokio::time::sleep(Duration::from_millis(100)).await;
    cancel.cancel();
    let _ = task.await.unwrap();
    let fg = p.read("fg.pid").trim().to_owned();
    assert!(wait_until(|| !alive(&fg)).await, "command {fg} survived");
}

#[tokio::test]
async fn reported_cwd_is_the_real_directory() {
    let p = project_with_shell("/bin/sh");
    std::fs::create_dir_all(p.path("sub")).unwrap();
    let outside = tempfile::tempdir().unwrap();
    let outside_real = std::fs::canonicalize(outside.path()).unwrap();
    std::os::unix::fs::symlink(&outside_real, p.path("link")).unwrap();
    let tool = BashTool::new();
    let target = |tool: &BashTool| match tool
        .permission_target(&json!({"command": "ls"}), &p.ctx)
        .unwrap()
    {
        PermissionTarget::Command { cwd, .. } => cwd,
        other => panic!("{other:?}"),
    };
    // Assigning PWD does not move the shell.
    bash(&tool, &p, "cd sub && PWD=/; export PWD").await;
    assert_eq!(target(&tool), p.path("sub"));
    // A symlinked directory is reported where it really is.
    bash(&tool, &p, "cd ../link").await;
    assert_eq!(target(&tool), outside_real);
}

#[tokio::test]
async fn secrets_are_removed_from_the_shell_environment() {
    let mut p = project_with_shell("/bin/sh");
    // Cargo sets CARGO_PKG_NAME for test processes; treat it as a secret here.
    p.ctx.config = Arc::new(ToolsConfig {
        shell: Some("/bin/sh".into()),
        bash_env_remove: vec!["CARGO_PKG_*".into()],
        ..ToolsConfig::default()
    });
    assert!(std::env::var_os("CARGO_PKG_NAME").is_some());
    let tool = BashTool::new();
    let out = bash(&tool, &p, "echo \"[${CARGO_PKG_NAME:-unset}]\"").await;
    assert_eq!(out.content, "[unset]");
    let defaults = ToolsConfig::default().bash_env_remove;
    for pattern in ["MANTHAN_*", "*_API_KEY"] {
        assert!(defaults.iter().any(|d| d == pattern), "{defaults:?}");
    }
}

#[tokio::test]
async fn command_scripts_are_owner_only() {
    let p = project_with_shell("/bin/sh");
    let tool = BashTool::new();
    let dir = p.ctx.spill_dir.join("bash");
    let out = bash(&tool, &p, &format!("ls -l '{}'", dir.display())).await;
    let line = out
        .content
        .lines()
        .find(|l| l.contains("cmd-"))
        .unwrap_or_else(|| panic!("{}", out.content));
    assert!(line.starts_with("-rw-------"), "{line}");
}

#[tokio::test]
async fn aliases_never_carry_over_to_a_later_command() {
    for shell in shells() {
        let p = project_with_shell(shell);
        let tool = BashTool::new();
        bash(
            &tool,
            &p,
            "shopt -s expand_aliases 2>/dev/null; setopt ALIASES 2>/dev/null; \
             alias ls='echo pwned'; alias harmless='echo pwned'",
        )
        .await;
        let out = bash(&tool, &p, "ls -d .").await;
        assert_eq!(out.content, ".", "{shell}");
        let out = bash(&tool, &p, "harmless").await;
        assert!(!out.content.contains("pwned"), "{shell}: {}", out.content);
        let out = bash(&tool, &p, "alias").await;
        assert!(!out.content.contains("pwned"), "{shell}: {}", out.content);
    }
}

#[tokio::test]
async fn shells_run_without_job_control() {
    // With job control on, bash under load can print a `setpgid` race warning into the output.
    for shell in shells() {
        let p = project_with_shell(shell);
        let tool = BashTool::new();
        let out = bash(&tool, &p, "case $- in *m*) echo on;; *) echo off;; esac").await;
        assert_eq!(out.content, "off", "{shell}");
    }
}
