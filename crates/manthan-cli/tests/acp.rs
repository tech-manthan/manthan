//! End to end: `manthan acp` as a child process, driven over stdio like an editor would, with
//! the real tools, permission engine and stores and a local mock model.

#![allow(clippy::too_many_lines)]

mod support;

use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use serde_json::{Value, json};
use support::{MockServer, Reply, TempDir, local_config, sse_text, sse_tool_call};
use tokio::io::{AsyncBufReadExt as _, AsyncReadExt as _, AsyncWriteExt as _, BufReader};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};

const WAIT: Duration = Duration::from_secs(20);

fn setup(server: &MockServer) -> (TempDir, TempDir) {
    let home = TempDir::new("acp-home");
    let repo = TempDir::new("acp-repo");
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

/// The mock server's answer to `GET /v1/models` (asked once, when the first session opens).
fn models() -> Reply {
    Reply::json(
        200,
        &json!({"object": "list", "data": [{"id": "tiny"}, {"id": "small"}]}),
    )
}

struct Editor {
    child: Child,
    stdin: Option<ChildStdin>,
    stdout: BufReader<ChildStdout>,
    next_id: i64,
    /// Every line read from stdout.
    lines: Vec<String>,
}

impl Editor {
    fn spawn(home: &Path, cwd: &Path) -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_manthan"))
            .arg("acp")
            .current_dir(cwd)
            .env_clear()
            .envs(support::system_env())
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("HOME", home)
            .env("MANTHAN_CLI_HOME", home.join(".manthan"))
            .env("NO_COLOR", "1")
            .env("RUST_LOG", "debug")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let stdin = child.stdin.take();
        let stdout = BufReader::new(child.stdout.take().unwrap());
        Self {
            child,
            stdin,
            stdout,
            next_id: 0,
            lines: Vec::new(),
        }
    }

    async fn send(&mut self, message: &Value) {
        let stdin = self.stdin.as_mut().unwrap();
        stdin
            .write_all(format!("{message}\n").as_bytes())
            .await
            .unwrap();
        stdin.flush().await.unwrap();
    }

    async fn next(&mut self) -> Option<Value> {
        let mut line = String::new();
        let n = tokio::time::timeout(WAIT, self.stdout.read_line(&mut line))
            .await
            .expect("timed out reading the agent")
            .unwrap();
        if n == 0 {
            return None;
        }
        self.lines.push(line.clone());
        Some(serde_json::from_str(&line).unwrap_or_else(|e| panic!("not JSON ({e}): {line}")))
    }

    async fn request(&mut self, method: &str, params: Value) -> i64 {
        self.next_id += 1;
        let id = self.next_id;
        self.send(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}))
            .await;
        id
    }

    /// Reads until the answer to `id`; returns it and what came before.
    async fn answer(&mut self, id: i64) -> (Value, Vec<Value>) {
        let mut before = Vec::new();
        loop {
            let m = self.next().await.expect("closed before the answer");
            if m.get("id") == Some(&json!(id)) && m.get("method").is_none() {
                return (m, before);
            }
            before.push(m);
        }
    }

    async fn until(&mut self, stop: impl Fn(&Value) -> bool) -> Vec<Value> {
        let mut out = Vec::new();
        loop {
            let m = self.next().await.expect("closed early");
            let done = stop(&m);
            out.push(m);
            if done {
                return out;
            }
        }
    }

    /// Closes stdin, reads stdout to its end, waits for the exit; returns the stderr text.
    async fn finish(mut self) -> (std::process::ExitStatus, Vec<String>, String) {
        drop(self.stdin.take());
        while self.next().await.is_some() {}
        let status = tokio::time::timeout(WAIT, self.child.wait())
            .await
            .expect("the agent did not exit after stdin closed")
            .unwrap();
        let mut err = String::new();
        self.child
            .stderr
            .as_mut()
            .unwrap()
            .read_to_string(&mut err)
            .await
            .unwrap();
        (status, self.lines, err)
    }
}

fn update(m: &Value) -> Option<&Value> {
    (m["method"] == "session/update").then(|| &m["params"]["update"])
}

fn update_kind(m: &Value) -> Option<&str> {
    update(m).and_then(|u| u["sessionUpdate"].as_str())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_editor_drives_a_session_over_stdio() {
    let server = MockServer::start(vec![
        models(),
        Reply::sse(sse_tool_call(
            "call_1",
            "read",
            &json!({"path": "notes.txt"}),
        )),
        Reply::sse(sse_tool_call(
            "call_2",
            "write",
            &json!({"path": "answer.txt", "content": "42\n"}),
        )),
        Reply::sse(sse_text("The answer is 42; I wrote it down.")),
    ])
    .await;
    let (home, repo) = setup(&server);
    let mut editor = Editor::spawn(&home.0, &repo.0);

    let id = editor
        .request(
            "initialize",
            json!({"protocolVersion": 1, "clientCapabilities": {"fs": {"readTextFile": true, "writeTextFile": true}, "terminal": true},
                   "clientInfo": {"name": "e2e", "version": "0"}}),
        )
        .await;
    let (init, _) = editor.answer(id).await;
    assert_eq!(init["result"]["protocolVersion"], 1);
    assert_eq!(init["result"]["agentInfo"]["name"], "manthan");
    assert_eq!(init["result"]["agentCapabilities"]["loadSession"], true);

    let id = editor
        .request("session/new", json!({"cwd": repo.0, "mcpServers": []}))
        .await;
    let (opened, _) = editor.answer(id).await;
    let session = opened["result"]["sessionId"]
        .as_str()
        .unwrap_or_else(|| panic!("{opened}"))
        .to_owned();
    let model = &opened["result"]["configOptions"][1];
    assert_eq!(model["id"], "model");
    assert_eq!(model["currentValue"], "local/tiny");
    let offered: Vec<&str> = model["options"]
        .as_array()
        .unwrap()
        .iter()
        .map(|o| o["value"].as_str().unwrap())
        .collect();
    assert!(offered.contains(&"local/small"), "{offered:?}");

    let id = editor
        .request(
            "session/prompt",
            json!({"sessionId": session, "prompt": [{"type": "text", "text": "what is the answer? write it down"}]}),
        )
        .await;
    // Reading needs no approval; writing asks (default mode).
    let asked = editor
        .until(|m| m["method"] == "session/request_permission")
        .await;
    let ask = asked.last().unwrap();
    assert_eq!(ask["params"]["toolCall"]["toolCallId"], "call_2");
    let diff = &ask["params"]["toolCall"]["content"][0];
    assert_eq!(diff["type"], "diff");
    assert_eq!(diff["newText"], "42\n");
    assert!(
        diff["path"]
            .as_str()
            .is_some_and(|p| p.ends_with("answer.txt"))
    );
    assert!(
        asked
            .iter()
            .filter_map(update)
            .any(|u| u["toolCallId"] == "call_1" && u["status"] == "completed"),
        "the read ran without asking: {asked:#?}"
    );
    editor
        .send(&json!({"jsonrpc": "2.0", "id": ask["id"], "result": {"outcome": {"outcome": "selected", "optionId": "allow_once"}}}))
        .await;
    let (done, rest) = editor.answer(id).await;
    assert_eq!(done["result"]["stopReason"], "end_turn", "{done}");
    assert_eq!(
        std::fs::read_to_string(repo.0.join("answer.txt")).unwrap(),
        "42\n"
    );
    let said: String = rest
        .iter()
        .filter(|m| update_kind(m) == Some("agent_message_chunk"))
        .map(|m| update(m).unwrap()["content"]["text"].as_str().unwrap())
        .collect();
    assert_eq!(said, "The answer is 42; I wrote it down.");

    // The session is stored and listed for this folder.
    let id = editor.request("session/list", json!({"cwd": repo.0})).await;
    let (listed, _) = editor.answer(id).await;
    assert_eq!(listed["result"]["sessions"][0]["sessionId"], session);

    // A bad request and an unknown session get their codes, and the agent keeps going.
    let id = editor
        .request("session/prompt", json!({"prompt": []}))
        .await;
    let (bad, _) = editor.answer(id).await;
    assert_eq!(bad["error"]["code"], -32602);
    let id = editor
        .request(
            "session/prompt",
            json!({"sessionId": "thr_00000000000000000000000000", "prompt": []}),
        )
        .await;
    let (unknown, _) = editor.answer(id).await;
    assert_eq!(unknown["error"]["code"], -32002);

    let (status, lines, err) = editor.finish().await;
    assert!(status.success(), "{status}: {err}");
    for line in &lines {
        let v: Value = serde_json::from_str(line).expect("stdout carries JSON lines only");
        assert_eq!(v["jsonrpc"], "2.0", "{line}");
    }
    assert!(!err.contains("panicked"), "{err}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_session_loads_back_in_a_new_process() {
    let server =
        MockServer::start(vec![models(), Reply::sse(sse_text("Hello from before."))]).await;
    let (home, repo) = setup(&server);

    let mut editor = Editor::spawn(&home.0, &repo.0);
    let id = editor
        .request("initialize", json!({"protocolVersion": 1}))
        .await;
    editor.answer(id).await;
    let id = editor
        .request("session/new", json!({"cwd": repo.0, "mcpServers": []}))
        .await;
    let (opened, _) = editor.answer(id).await;
    let session = opened["result"]["sessionId"].as_str().unwrap().to_owned();
    let id = editor
        .request(
            "session/prompt",
            json!({"sessionId": session, "prompt": [{"type": "text", "text": "hello"}]}),
        )
        .await;
    let (done, _) = editor.answer(id).await;
    assert_eq!(done["result"]["stopReason"], "end_turn");
    let (status, _, err) = editor.finish().await;
    assert!(status.success(), "{err}");

    let mut editor = Editor::spawn(&home.0, &repo.0);
    let id = editor
        .request("initialize", json!({"protocolVersion": 1}))
        .await;
    editor.answer(id).await;
    let id = editor
        .request(
            "session/load",
            json!({"sessionId": session, "cwd": repo.0, "mcpServers": []}),
        )
        .await;
    let (loaded, replay) = editor.answer(id).await;
    assert!(loaded.get("result").is_some(), "{loaded}");
    let kinds: Vec<&str> = replay.iter().filter_map(update_kind).collect();
    assert_eq!(
        &kinds[..2],
        ["user_message_chunk", "agent_message_chunk"],
        "{kinds:?}"
    );
    assert_eq!(
        update(&replay[1]).unwrap()["content"]["text"],
        "Hello from before."
    );
    let (status, _, err) = editor.finish().await;
    assert!(status.success(), "{err}");
}
