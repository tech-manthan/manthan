//! End to end: the `manthan` binary runs `exec` against a local mock OpenAI-compatible server
//! in a temporary home and project, with the real tools, permission engine and stores.

#![allow(clippy::too_many_lines)]

mod support;

use std::path::Path;
use std::process::Output;

use manthan_agent_protocol::{ApprovalDecision, Event, EventEnvelope, ItemKind, TurnStatus};
use serde_json::{Value, json};
use support::{MockServer, Reply, TempDir, local_config, sse_text, sse_tool_call};

async fn manthan(home: &Path, cwd: &Path, args: &[&str]) -> Output {
    tokio::process::Command::new(env!("CARGO_BIN_EXE_manthan"))
        .args(args)
        .current_dir(cwd)
        .env_clear()
        .envs(support::system_env())
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("HOME", home)
        .env("MANTHAN_CLI_HOME", home.join(".manthan"))
        .env("NO_COLOR", "1")
        .output()
        .await
        .unwrap()
}

fn setup(server: &MockServer) -> (TempDir, TempDir) {
    let home = TempDir::new("exec-home");
    let repo = TempDir::new("exec-repo");
    std::fs::create_dir_all(home.0.join(".manthan")).unwrap();
    std::fs::write(
        home.0.join(".manthan/config.toml"),
        local_config(&server.url()),
    )
    .unwrap();
    std::fs::create_dir_all(repo.0.join(".git")).unwrap();
    std::fs::write(repo.0.join("notes.txt"), "the answer is 42\n").unwrap();
    (home, repo)
}

fn envelopes(stdout: &[u8]) -> Vec<EventEnvelope> {
    String::from_utf8_lossy(stdout)
        .lines()
        .map(|l| serde_json::from_str(l).unwrap_or_else(|e| panic!("{e}: {l}")))
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stream_json_runs_a_tool_and_answers() {
    let server = MockServer::start(vec![
        Reply::sse(sse_tool_call(
            "call_1",
            "read",
            &json!({"path": "notes.txt"}),
        )),
        Reply::sse(sse_text("The notes say the answer is 42.")),
    ])
    .await;
    let (home, repo) = setup(&server);
    let out = manthan(
        &home.0,
        &repo.0,
        &["exec", "What do the notes say?", "--output", "stream-json"],
    )
    .await;
    assert!(
        out.status.success(),
        "status {:?}\nstderr: {}",
        out.status,
        String::from_utf8_lossy(&out.stderr)
    );
    let events = envelopes(&out.stdout);

    // One envelope per line, seq from 0 without gaps, thread_started first, one
    // turn_completed last.
    for (i, e) in events.iter().enumerate() {
        assert_eq!(e.seq, i as u64, "{e:?}");
    }
    assert!(matches!(events[0].event, Event::ThreadStarted { .. }));
    let Event::TurnCompleted { status, .. } = &events.last().unwrap().event else {
        panic!("last event: {:?}", events.last())
    };
    assert_eq!(*status, TurnStatus::Completed);
    let completed: Vec<_> = events
        .iter()
        .filter_map(|e| match &e.event {
            Event::ItemCompleted { item } => Some(item.kind.clone()),
            _ => None,
        })
        .collect();
    assert!(
        completed
            .iter()
            .any(|k| matches!(k, ItemKind::ToolCall(c) if c.tool == "read"))
    );
    assert!(completed.iter().any(
        |k| matches!(k, ItemKind::ToolResult(r) if r.output.content.contains("the answer is 42"))
    ));
    assert!(completed.iter().any(
        |k| matches!(k, ItemKind::AssistantText { text } if text == "The notes say the answer is 42.")
    ));
    assert!(
        events
            .iter()
            .any(|e| matches!(e.event, Event::TokenUsage { .. }))
    );
    assert!(
        events
            .iter()
            .any(|e| matches!(e.event, Event::ItemDelta { .. }))
    );

    // The model saw the file in its second call.
    let requests = server.requests();
    assert_eq!(requests.len(), 2, "{:?}", server.paths());
    assert!(requests.iter().all(|r| r.path == "/v1/chat/completions"));
    assert!(requests[1].body.to_string().contains("the answer is 42"));

    // The session is on disk and listed.
    let list = manthan(&home.0, &repo.0, &["sessions", "list"]).await;
    let text = String::from_utf8_lossy(&list.stdout);
    let Event::ThreadStarted { thread } = &events[0].event else {
        unreachable!()
    };
    assert!(
        text.contains(&thread.id.to_string()),
        "{text} {}",
        String::from_utf8_lossy(&list.stderr)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn json_output_and_asks_become_denials() {
    let server = MockServer::start(vec![
        Reply::sse(sse_tool_call(
            "call_1",
            "bash",
            &json!({"command": "rm notes.txt"}),
        )),
        Reply::sse(sse_text("I could not delete it.")),
    ])
    .await;
    let (home, repo) = setup(&server);
    let out = manthan(
        &home.0,
        &repo.0,
        &["exec", "Delete the notes", "-o", "json"],
    )
    .await;
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    // The command needed approval; exec cannot ask, so it was denied with a note.
    assert!(repo.0.join("notes.txt").exists());
    let value: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(value["status"], "completed");
    assert_eq!(value["result"], "I could not delete it.");
    let items: Vec<manthan_agent_protocol::Item> =
        serde_json::from_value(value["items"].clone()).unwrap();
    let denied = items.iter().find_map(|i| match &i.kind {
        ItemKind::ApprovalDecision(o) => Some(o.decision.clone()),
        _ => None,
    });
    let Some(ApprovalDecision::Deny { note: Some(note) }) = denied else {
        panic!("{items:#?}")
    };
    assert!(note.contains("manthan exec cannot ask"), "{note}");
    assert!(
        server.requests()[1]
            .body
            .to_string()
            .contains("manthan exec cannot ask")
    );
}

#[cfg_attr(
    windows,
    ignore = "runs a real command through the bash tool, which needs a POSIX shell (tools.shell) that the Windows runner does not configure"
)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn allow_flag_lets_exec_run_a_command() {
    let server = MockServer::start(vec![
        Reply::sse(sse_tool_call(
            "call_1",
            "bash",
            &json!({"command": "rm notes.txt"}),
        )),
        Reply::sse(sse_text("Deleted.")),
    ])
    .await;
    let (home, repo) = setup(&server);
    let out = manthan(
        &home.0,
        &repo.0,
        &["exec", "Delete the notes", "--allow", "Bash(rm notes.txt)"],
    )
    .await;
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(!repo.0.join("notes.txt").exists());
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "Deleted.");
    assert!(String::from_utf8_lossy(&out.stderr).contains("> bash $ rm notes.txt"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn no_model_is_a_config_error() {
    let home = TempDir::new("exec-nomodel");
    let repo = TempDir::new("exec-nomodel-repo");
    let out = manthan(&home.0, &repo.0, &["exec", "hi"]).await;
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("no model selected"));
}

/// Ctrl-C while the model has not answered yet: the turn is interrupted at once (not after
/// the provider's timeout), `--output json` still prints one valid object, exit code 130.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ctrl_c_interrupts_a_hanging_request() {
    // A server that accepts connections and never answers.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let (accepted_tx, accepted) = tokio::sync::oneshot::channel::<()>();
    let hold = tokio::spawn(async move {
        let mut accepted_tx = Some(accepted_tx);
        let mut open = Vec::new();
        while let Ok((socket, _)) = listener.accept().await {
            open.push(socket);
            if let Some(tx) = accepted_tx.take() {
                let _ = tx.send(());
            }
        }
    });
    let home = TempDir::new("exec-sigint-home");
    let repo = TempDir::new("exec-sigint-repo");
    std::fs::create_dir_all(home.0.join(".manthan")).unwrap();
    std::fs::write(home.0.join(".manthan/config.toml"), local_config(&url)).unwrap();
    std::fs::create_dir_all(repo.0.join(".git")).unwrap();
    let child = tokio::process::Command::new(env!("CARGO_BIN_EXE_manthan"))
        .args(["exec", "--output", "json", "say hi"])
        .current_dir(&repo.0)
        .env_clear()
        .envs(support::system_env())
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("HOME", &home.0)
        .env("MANTHAN_CLI_HOME", home.0.join(".manthan"))
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let pid = child.id().unwrap().to_string();
    // The request is in flight (so the turn, and the Ctrl-C handler, are running).
    tokio::time::timeout(std::time::Duration::from_secs(30), accepted)
        .await
        .expect("exec never called the model")
        .unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    let sent = std::process::Command::new("kill")
        .args(["-INT", &pid])
        .status()
        .unwrap();
    assert!(sent.success());
    let out = tokio::time::timeout(std::time::Duration::from_secs(5), child.wait_with_output())
        .await
        .expect("exec did not stop within 5 s of Ctrl-C")
        .unwrap();
    hold.abort();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(130), "{stderr}");
    let value: Value = serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(&out.stdout)));
    assert_eq!(value["status"], "interrupted", "{value}");
}

/// A config that names the provider twice (`model = "manthan/nope"` on provider `manthan`,
/// as an older `manthan login --model manthan/nope` wrote it) asks the server for `nope`, and
/// the unknown model is reported once, with the provider and the models the server offers.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unknown_model_is_reported_once_with_the_models_on_offer() {
    let models = json!({
        "object": "list",
        "data": [{"id": "tiny", "object": "model", "created": 0, "owned_by": "manthan"}]
    });
    let server = MockServer::start(vec![
        Reply::json(200, &models),
        Reply::json(200, &models),
        Reply::json(200, &models),
    ])
    .await;
    let home = TempDir::new("exec-unknown-model");
    let repo = TempDir::new("exec-unknown-model-repo");
    std::fs::create_dir_all(home.0.join(".manthan")).unwrap();
    std::fs::write(
        home.0.join(".manthan/config.toml"),
        format!(
            r#"model = {{ provider = "manthan", model = "manthan/nope" }}

[providers.manthan]
kind = "manthan-server"
base_url = "{}/v1"
api_key_env = "MANTHAN_TEST_KEY"
max_retries = 0

[store]
sync_transcripts = false
"#,
            server.url()
        ),
    )
    .unwrap();
    std::fs::create_dir_all(repo.0.join(".git")).unwrap();
    let out = tokio::process::Command::new(env!("CARGO_BIN_EXE_manthan"))
        .args(["exec", "hi"])
        .current_dir(&repo.0)
        .env_clear()
        .envs(support::system_env())
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("HOME", &home.0)
        .env("MANTHAN_CLI_HOME", home.0.join(".manthan"))
        .env("MANTHAN_TEST_KEY", "k")
        .env("NO_COLOR", "1")
        .output()
        .await
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{stderr}");
    assert_eq!(stderr.matches("unknown model").count(), 1, "{stderr}");
    assert!(
        stderr.contains(r#"unknown model "nope" on provider "manthan"; it offers: tiny"#),
        "{stderr}"
    );
    assert!(
        server.paths().iter().all(|p| p == "/v1/models"),
        "{:?}",
        server.paths()
    );
}

#[tokio::test]
async fn the_hidden_sandbox_helper_is_handled_before_the_cli() {
    let home = TempDir::new("sandbox-helper");
    // Malformed: the helper's own error and exit code, not clap's usage text.
    let out = manthan(&home.0, &home.0, &["sandbox-exec", "--mode"]).await;
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(125), "{stderr}");
    assert!(stderr.starts_with("manthan sandbox-exec:"), "{stderr}");
    // It is not listed among the commands.
    let out = manthan(&home.0, &home.0, &["--help"]).await;
    assert!(!String::from_utf8_lossy(&out.stdout).contains("sandbox-exec"));
}
