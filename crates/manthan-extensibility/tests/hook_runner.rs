//! The hook runner with real command hooks and HTTP hooks against a local fake server.

#![cfg(unix)]
#![allow(
    clippy::too_many_lines,
    clippy::assert_is_empty,
    clippy::needless_pass_by_value,
    clippy::map_unwrap_or
)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use manthan_agent_protocol::{HookEventName, HookRunStatus, PermissionMode};
use manthan_extensibility::HooksConfig;
use manthan_extensibility::hooks::{
    CommandWrapper, HookCommand, HookEnvironment, HookEventData, HookInput, HookPermission,
    HookPolicy, HookRunner, HookSet, PluginHooks, SettingsHookRunner, Skipped,
};
use manthan_settings::{HooksSettings, Layers, SettingsFile, SettingsSource};
use pretty_assertions::assert_eq;
use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

fn config() -> HooksConfig {
    HooksConfig {
        enabled: true,
        ..HooksConfig::default()
    }
}

fn policy() -> HookPolicy {
    HookPolicy {
        trusted: true,
        managed_only: false,
        http: true,
    }
}

fn layers(files: &[(SettingsSource, serde_json::Value)]) -> Layers {
    let mut layers = Layers::new();
    for (source, value) in files {
        let file: SettingsFile = serde_json::from_value(value.clone()).unwrap();
        layers.push(*source, file);
    }
    layers
}

fn runner_in(dir: &Path, hooks: serde_json::Value) -> SettingsHookRunner {
    let set = HookSet::build(
        &layers(&[(SettingsSource::User, json!({"hooks": hooks}))]).merge(),
        &[],
        policy(),
    );
    SettingsHookRunner::new(set, config(), env(dir))
}

fn env(dir: &Path) -> HookEnvironment {
    HookEnvironment {
        project_dir: dir.to_path_buf(),
        env: BTreeMap::from([("FROM_SETTINGS".to_owned(), "yes".to_owned())]),
        env_remove: vec!["MANTHAN_TEST_SECRET_KEY".to_owned()],
    }
}

fn input(dir: &Path, event: HookEventData) -> HookInput {
    HookInput {
        session_id: "thr_1".to_owned(),
        transcript_path: dir.join("t.jsonl"),
        cwd: dir.to_path_buf(),
        permission_mode: PermissionMode::Default,
        event,
    }
}

fn pre_tool(tool: &str) -> HookEventData {
    HookEventData::PreToolUse {
        tool_name: tool.to_owned(),
        tool_input: json!({"command": "npm test"}),
        tool_use_id: "call_1".to_owned(),
    }
}

fn prompt(text: &str) -> HookEventData {
    HookEventData::UserPromptSubmit {
        prompt: text.to_owned(),
    }
}

fn cmd(command: &str) -> serde_json::Value {
    json!({"type": "command", "command": command})
}

#[tokio::test]
async fn command_hook_gets_the_payload_and_environment() {
    let dir = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(dir.path()).unwrap();
    let runner = runner_in(
        &root,
        json!({"UserPromptSubmit": [{"hooks": [cmd(
            "cat > payload.json; echo \"dir=$MANTHAN_PROJECT_DIR settings=$FROM_SETTINGS secret=${MANTHAN_TEST_SECRET_KEY:-none} cwd=$(pwd)\""
        )]}]}),
    );
    assert!(runner.wants(HookEventName::UserPromptSubmit));
    assert!(!runner.wants(HookEventName::Stop));
    let out = runner.run(input(&root, prompt("hello"))).await;
    assert_eq!(out.runs.len(), 1);
    assert_eq!(
        out.runs[0].status,
        HookRunStatus::Succeeded,
        "{:?}",
        out.runs[0]
    );
    let want = format!("dir={0} settings=yes secret=none cwd={0}", root.display());
    assert_eq!(out.additional_context, vec![want]);
    let payload: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(root.join("payload.json")).unwrap()).unwrap();
    assert_eq!(payload["hook_event_name"], "UserPromptSubmit");
    assert_eq!(payload["prompt"], "hello");
    assert_eq!(payload["session_id"], "thr_1");
}

#[tokio::test]
async fn exit_codes_json_answers_and_matchers() {
    let dir = tempfile::tempdir().unwrap();
    let runner = runner_in(
        dir.path(),
        json!({"PreToolUse": [
            {"matcher": "Bash", "hooks": [cmd("echo 'no npm here' >&2; exit 2")]},
            {"matcher": "edit|write", "hooks": [cmd(
                r#"echo '{"hookSpecificOutput":{"hookEventName":"PreToolUse","permissionDecision":"ask","permissionDecisionReason":"look first","updatedInput":{"path":"b"}}}'"#
            )]},
            {"matcher": "mcp__x__.*", "hooks": [cmd("exit 1")]}
        ]}),
    );
    let bash = runner.run(input(dir.path(), pre_tool("bash"))).await;
    assert_eq!(bash.runs.len(), 1);
    assert_eq!(bash.blocked.as_deref(), Some("no npm here"));
    assert_eq!(
        bash.permission,
        Some((HookPermission::Deny, Some("no npm here".into())))
    );

    let edit = runner.run(input(dir.path(), pre_tool("edit"))).await;
    assert_eq!(edit.blocked, None);
    assert_eq!(
        edit.permission,
        Some((HookPermission::Ask, Some("look first".into())))
    );
    assert_eq!(edit.updated_input, Some(json!({"path": "b"})));

    let mcp = runner
        .run(input(dir.path(), pre_tool("mcp__x__list")))
        .await;
    assert_eq!(mcp.runs[0].status, HookRunStatus::Failed);
    assert_eq!(mcp.blocked, None);
    assert_eq!(mcp.permission, None);

    let none = runner.run(input(dir.path(), pre_tool("read"))).await;
    assert!(none.runs.is_empty());
}

#[tokio::test]
async fn hooks_run_in_parallel_and_combine_in_config_order() {
    let dir = tempfile::tempdir().unwrap();
    let runner = runner_in(
        dir.path(),
        json!({"UserPromptSubmit": [{"hooks": [
            cmd("sleep 1; echo first"),
            cmd("sleep 1; echo second"),
            cmd("sleep 1; echo third")
        ]}]}),
    );
    let started = Instant::now();
    let out = runner.run(input(dir.path(), prompt("x"))).await;
    let took = started.elapsed();
    assert!(took < Duration::from_millis(2500), "took {took:?}");
    assert_eq!(out.additional_context, vec!["first", "second", "third"]);
}

fn alive(pid: &str) -> bool {
    std::process::Command::new("ps")
        .args(["-o", "stat=", "-p", pid])
        .output()
        .map(|o| {
            let stat = String::from_utf8_lossy(&o.stdout).trim().to_owned();
            // A zombie (`Z`) is dead, waiting to be reaped.
            !stat.is_empty() && !stat.starts_with('Z')
        })
        .unwrap_or(false)
}

#[tokio::test]
async fn timeout_kills_the_whole_process_tree() {
    let dir = tempfile::tempdir().unwrap();
    let runner = runner_in(
        dir.path(),
        json!({"Stop": [{"hooks": [{"type": "command", "timeout": 1,
            "command": "sleep 60 & echo $! > child.pid; sleep 60"}]}]}),
    );
    let started = Instant::now();
    let out = runner
        .run(input(
            dir.path(),
            HookEventData::Stop {
                stop_hook_active: false,
            },
        ))
        .await;
    assert!(started.elapsed() < Duration::from_secs(5));
    assert_eq!(out.runs[0].status, HookRunStatus::TimedOut);
    assert_eq!(out.blocked, None);
    let pid = std::fs::read_to_string(dir.path().join("child.pid")).unwrap();
    let pid = pid.trim();
    let deadline = Instant::now() + Duration::from_secs(3);
    while alive(pid) && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(!alive(pid), "the background child {pid} survived");
}

#[tokio::test]
async fn a_background_child_holding_stdout_does_not_hang_the_hook() {
    let dir = tempfile::tempdir().unwrap();
    let runner = runner_in(
        dir.path(),
        json!({"UserPromptSubmit": [{"hooks": [cmd("echo ready; sleep 30 &")]}]}),
    );
    let started = Instant::now();
    let out = runner.run(input(dir.path(), prompt("x"))).await;
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "{:?}",
        started.elapsed()
    );
    assert_eq!(out.runs[0].status, HookRunStatus::Succeeded);
    assert_eq!(out.additional_context, vec!["ready"]);
}

#[tokio::test]
async fn output_is_capped_and_a_hook_that_ignores_stdin_still_works() {
    let dir = tempfile::tempdir().unwrap();
    let set = HookSet::build(
        &layers(&[(
            SettingsSource::User,
            json!({"hooks": {"UserPromptSubmit": [{"hooks": [cmd("head -c 100000 /dev/zero | tr '\\0' 'a'")]}]}}),
        )])
        .merge(),
        &[],
        policy(),
    );
    let runner = SettingsHookRunner::new(
        set,
        HooksConfig {
            enabled: true,
            max_output_bytes: 1000,
            ..HooksConfig::default()
        },
        env(dir.path()),
    );
    let big = "p".repeat(1_000_000);
    let out = runner.run(input(dir.path(), prompt(&big))).await;
    assert_eq!(out.runs[0].status, HookRunStatus::Succeeded);
    assert_eq!(out.additional_context[0].len(), 1000);
}

#[tokio::test]
async fn trust_policy_and_switches_skip_hooks() {
    let files = layers(&[
        (
            SettingsSource::Managed,
            json!({"hooks": {"Stop": [{"hooks": [cmd("echo managed")]}]}}),
        ),
        (
            SettingsSource::Project,
            json!({"hooks": {"Stop": [{"hooks": [cmd("echo project")]}]}}),
        ),
        (
            SettingsSource::User,
            json!({"hooks": {"Stop": [
                {"hooks": [{"type": "http", "url": "https://hooks.example.org/x"}]},
                {"matcher": "(bad", "hooks": [cmd("echo bad")]}
            ]}}),
        ),
    ])
    .merge();
    let untrusted = HookSet::build(
        &files,
        &[],
        HookPolicy {
            trusted: false,
            managed_only: false,
            http: false,
        },
    );
    let skipped: Vec<Option<Skipped>> = untrusted
        .hooks()
        .iter()
        .map(|h| h.skipped.clone())
        .collect();
    assert_eq!(skipped[0], None);
    assert_eq!(skipped[1], Some(Skipped::NotTrusted));
    assert_eq!(skipped[2], Some(Skipped::HttpOff));
    assert!(matches!(skipped[3], Some(Skipped::BadMatcher { .. })));
    assert_eq!(
        untrusted.hooks()[1].origin.label(),
        ".manthan/settings.json"
    );
    let managed = HookSet::build(
        &files,
        &[],
        HookPolicy {
            trusted: true,
            managed_only: true,
            http: true,
        },
    );
    assert_eq!(managed.hooks()[1].skipped, Some(Skipped::ManagedOnly));
    let dir = tempfile::tempdir().unwrap();
    let runner = SettingsHookRunner::new(untrusted, config(), env(dir.path()));
    let out = runner
        .run(input(
            dir.path(),
            HookEventData::Stop {
                stop_hook_active: false,
            },
        ))
        .await;
    assert_eq!(out.runs.len(), 1);
    assert_eq!(out.runs[0].name, "echo managed");

    // The switch off: nothing runs and nothing is wanted.
    let off = SettingsHookRunner::new(
        HookSet::build(&files, &[], policy()),
        HooksConfig::default(),
        env(dir.path()),
    );
    assert!(!off.wants(HookEventName::Stop));
    assert!(
        off.run(input(
            dir.path(),
            HookEventData::Stop {
                stop_hook_active: false
            }
        ))
        .await
        .runs
        .is_empty()
    );

    // disableAllHooks from the user layer turns plugin hooks off too.
    let disabled = layers(&[(SettingsSource::User, json!({"disableAllHooks": true}))]).merge();
    let plugin = PluginHooks {
        id: "kit@acme".into(),
        root: PathBuf::from("/p"),
        hooks: serde_json::from_value(json!({"Stop": [{"hooks": [cmd("echo plugin")]}]})).unwrap(),
    };
    assert!(HookSet::build(&disabled, &[plugin], policy()).is_empty());
}

#[tokio::test]
async fn plugin_hooks_get_their_root() {
    let dir = tempfile::tempdir().unwrap();
    let plugin_root = dir.path().join("plugin");
    std::fs::create_dir_all(plugin_root.join("scripts")).unwrap();
    std::fs::write(
        plugin_root.join("scripts/hi.sh"),
        "echo \"from $MANTHAN_PLUGIN_ROOT\"\n",
    )
    .unwrap();
    let hooks: HooksSettings =
        serde_json::from_value(json!({"SessionStart": [{"matcher": "startup", "hooks": [
            cmd("sh ${MANTHAN_PLUGIN_ROOT}/scripts/hi.sh")
        ]}]}))
        .unwrap();
    let set = HookSet::build(
        &Layers::new().merge(),
        &[PluginHooks {
            id: "kit@acme".into(),
            root: plugin_root.clone(),
            hooks,
        }],
        policy(),
    );
    assert_eq!(set.hooks()[0].origin.label(), "plugin kit@acme");
    let runner = SettingsHookRunner::new(set, config(), env(dir.path()));
    let out = runner
        .run(input(
            dir.path(),
            HookEventData::SessionStart {
                source: "startup".into(),
            },
        ))
        .await;
    assert_eq!(
        out.additional_context,
        vec![format!("from {}", plugin_root.display())]
    );
    let resume = runner
        .run(input(
            dir.path(),
            HookEventData::SessionStart {
                source: "resume".into(),
            },
        ))
        .await;
    assert!(resume.runs.is_empty());
}

struct Marking(bool);

impl CommandWrapper for Marking {
    fn wrap(&self, mut command: HookCommand) -> Result<HookCommand, String> {
        if !self.0 {
            return Err("writes outside the project".to_owned());
        }
        command
            .env
            .insert("WRAPPED".to_owned(), "by the sandbox".to_owned());
        Ok(command)
    }
}

#[tokio::test]
async fn commands_start_through_the_wrapper() {
    let dir = tempfile::tempdir().unwrap();
    let hooks = json!({"UserPromptSubmit": [{"hooks": [cmd("echo \"$WRAPPED\"")]}]});
    let runner = runner_in(dir.path(), hooks.clone()).with_wrapper(Arc::new(Marking(true)));
    let out = runner.run(input(dir.path(), prompt("x"))).await;
    assert_eq!(out.additional_context, vec!["by the sandbox"]);
    let refused = runner_in(dir.path(), hooks).with_wrapper(Arc::new(Marking(false)));
    let out = refused.run(input(dir.path(), prompt("x"))).await;
    assert_eq!(out.runs[0].status, HookRunStatus::Failed);
    assert!(
        out.runs[0].text.contains("sandbox refused"),
        "{}",
        out.runs[0].text
    );
}

/// One HTTP exchange the fake server saw.
#[derive(Debug, Clone, Default)]
struct Seen {
    head: String,
    body: String,
}

/// A local HTTP server answering every request with `status` and `body`.
async fn fake_server(
    status: u16,
    body: &'static str,
    delay: Duration,
) -> (String, Arc<Mutex<Vec<Seen>>>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = Arc::clone(&seen);
    tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = listener.accept().await else {
                return;
            };
            let log = Arc::clone(&log);
            tokio::spawn(async move {
                let mut buf = Vec::new();
                let mut chunk = [0_u8; 4096];
                let (head, mut rest) = loop {
                    let n = sock.read(&mut chunk).await.unwrap_or(0);
                    if n == 0 {
                        return;
                    }
                    buf.extend_from_slice(&chunk[..n]);
                    if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        break (
                            String::from_utf8_lossy(&buf[..i]).into_owned(),
                            buf[i + 4..].to_vec(),
                        );
                    }
                };
                let len = head
                    .lines()
                    .find_map(|l| {
                        l.to_ascii_lowercase()
                            .strip_prefix("content-length:")
                            .map(|v| v.trim().parse::<usize>().unwrap_or(0))
                    })
                    .unwrap_or(0);
                while rest.len() < len {
                    let n = sock.read(&mut chunk).await.unwrap_or(0);
                    if n == 0 {
                        break;
                    }
                    rest.extend_from_slice(&chunk[..n]);
                }
                log.lock().unwrap().push(Seen {
                    head,
                    body: String::from_utf8_lossy(&rest).into_owned(),
                });
                tokio::time::sleep(delay).await;
                let reply = format!(
                    "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = sock.write_all(reply.as_bytes()).await;
            });
        }
    });
    (format!("http://{addr}/hook"), seen)
}

fn http_runner(dir: &Path, url: &str, extra: serde_json::Value) -> SettingsHookRunner {
    let mut handler = json!({"type": "http", "url": url, "headers": {"X-Path": "${PATH}"}});
    if let (Some(h), Some(e)) = (handler.as_object_mut(), extra.as_object()) {
        h.extend(e.clone());
    }
    runner_in(dir, json!({"PreToolUse": [{"hooks": [handler]}]}))
}

#[tokio::test]
async fn http_hooks_post_the_payload_and_read_the_answer() {
    let dir = tempfile::tempdir().unwrap();
    let (url, seen) = fake_server(
        200,
        r#"{"hookSpecificOutput":{"hookEventName":"PreToolUse","permissionDecision":"deny","permissionDecisionReason":"policy says no"}}"#,
        Duration::ZERO,
    )
    .await;
    let out = http_runner(dir.path(), &url, json!({}))
        .run(input(dir.path(), pre_tool("bash")))
        .await;
    assert_eq!(out.runs[0].status, HookRunStatus::Blocked);
    assert_eq!(
        out.permission,
        Some((HookPermission::Deny, Some("policy says no".into())))
    );
    let seen = seen.lock().unwrap().clone();
    assert_eq!(seen.len(), 1);
    assert!(seen[0].head.starts_with("POST /hook"), "{}", seen[0].head);
    let path = std::env::var("PATH").unwrap();
    assert!(
        seen[0]
            .head
            .to_ascii_lowercase()
            .contains(&format!("x-path: {}", path.to_ascii_lowercase()))
    );
    let body: serde_json::Value = serde_json::from_str(&seen[0].body).unwrap();
    assert_eq!(body["tool_name"], "bash");
}

#[tokio::test]
async fn http_failures_never_block() {
    let dir = tempfile::tempdir().unwrap();
    // A 500 with a blocking body: a failure, not a block.
    let (url, _) = fake_server(500, r#"{"decision":"block"}"#, Duration::ZERO).await;
    let out = http_runner(dir.path(), &url, json!({}))
        .run(input(dir.path(), pre_tool("bash")))
        .await;
    assert_eq!(out.runs[0].status, HookRunStatus::Failed);
    assert!(out.runs[0].text.contains("500"), "{}", out.runs[0].text);
    assert_eq!(out.blocked, None);
    // A redirect is not followed.
    let (url, _) = fake_server(302, "", Duration::ZERO).await;
    let out = http_runner(dir.path(), &url, json!({}))
        .run(input(dir.path(), pre_tool("bash")))
        .await;
    assert_eq!(out.runs[0].status, HookRunStatus::Failed);
    // Too slow.
    let (url, _) = fake_server(200, "{}", Duration::from_secs(5)).await;
    let out = http_runner(dir.path(), &url, json!({"timeout": 1}))
        .run(input(dir.path(), pre_tool("bash")))
        .await;
    assert_eq!(out.runs[0].status, HookRunStatus::TimedOut);
    // Refused addresses and schemes.
    for bad in [
        "http://hooks.example.org/x",
        "https://10.1.2.3/x",
        "https://169.254.169.254/x",
    ] {
        let out = http_runner(dir.path(), bad, json!({}))
            .run(input(dir.path(), pre_tool("bash")))
            .await;
        assert_eq!(out.runs[0].status, HookRunStatus::Failed, "{bad}");
    }
    // A header naming an unset variable.
    let (url, seen) = fake_server(200, "{}", Duration::ZERO).await;
    let runner = runner_in(
        dir.path(),
        json!({"PreToolUse": [{"hooks": [{"type": "http", "url": url, "headers": {"Authorization": "Bearer ${MANTHAN_NOT_SET_ANYWHERE_9}"}}]}]}),
    );
    let out = runner.run(input(dir.path(), pre_tool("bash"))).await;
    assert_eq!(out.runs[0].status, HookRunStatus::Failed);
    assert!(out.runs[0].text.contains("MANTHAN_NOT_SET_ANYWHERE_9"));
    assert!(seen.lock().unwrap().is_empty());
}

#[tokio::test]
async fn http_answers_over_the_cap_fail() {
    let dir = tempfile::tempdir().unwrap();
    let (url, _) = fake_server(
        200,
        "{\"systemMessage\": \"0123456789012345678901234567890123456789\"}",
        Duration::ZERO,
    )
    .await;
    let set = HookSet::build(
        &layers(&[(
            SettingsSource::User,
            json!({"hooks": {"Stop": [{"hooks": [{"type": "http", "url": url}]}]}}),
        )])
        .merge(),
        &[],
        policy(),
    );
    let runner = SettingsHookRunner::new(
        set,
        HooksConfig {
            enabled: true,
            max_output_bytes: 10,
            ..HooksConfig::default()
        },
        env(dir.path()),
    );
    let out = runner
        .run(input(
            dir.path(),
            HookEventData::Stop {
                stop_hook_active: false,
            },
        ))
        .await;
    assert_eq!(out.runs[0].status, HookRunStatus::Failed);
    assert!(
        out.runs[0].text.contains("longer than"),
        "{}",
        out.runs[0].text
    );
}
