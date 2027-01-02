//! End to end: `manthan app-server` as a child process, driven over stdio and the WebSocket
//! listener, with the real tools, permission engine and stores and a local mock model.

#![allow(clippy::too_many_lines)]

mod support;

use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use serde_json::{Value, json};
use support::{MockServer, Reply, TempDir, local_config, sse_text, sse_tool_call};
use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};

const WAIT: Duration = Duration::from_secs(20);

fn command(home: &Path, cwd: &Path, args: &[&str]) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_manthan"));
    c.args(args)
        .current_dir(cwd)
        .env_clear()
        .envs(support::system_env())
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("HOME", home)
        .env("MANTHAN_CLI_HOME", home.join(".manthan"))
        .env("NO_COLOR", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    c
}

fn setup(server: &MockServer, extra: &str) -> (TempDir, TempDir) {
    let home = TempDir::new("app-home");
    let repo = TempDir::new("app-repo");
    std::fs::create_dir_all(home.0.join(".manthan")).unwrap();
    std::fs::write(
        home.0.join(".manthan/config.toml"),
        format!("{}\n{extra}", local_config(&server.url())),
    )
    .unwrap();
    std::fs::create_dir_all(repo.0.join(".git")).unwrap();
    std::fs::write(repo.0.join("notes.txt"), "the answer is 42\n").unwrap();
    (home, repo)
}

struct Peer {
    child: Child,
    stdin: Option<ChildStdin>,
    stdout: BufReader<ChildStdout>,
    next_id: i64,
}

impl Peer {
    fn spawn(home: &Path, cwd: &Path) -> Self {
        let mut child = command(home, cwd, &["app-server"]).spawn().unwrap();
        let stdin = child.stdin.take();
        let stdout = BufReader::new(child.stdout.take().unwrap());
        Self {
            child,
            stdin,
            stdout,
            next_id: 0,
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
            .expect("timed out reading the app-server")
            .unwrap();
        (n > 0).then(|| serde_json::from_str(&line).unwrap_or_else(|e| panic!("{e}: {line}")))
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
}

fn event_type(m: &Value) -> Option<&str> {
    (m["method"] == "thread/event")
        .then(|| m["params"]["event"]["type"].as_str())
        .flatten()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn it_is_off_until_switched_on() {
    let server = MockServer::start(vec![]).await;
    let (home, repo) = setup(&server, "");
    let out = command(&home.0, &repo.0, &["app-server"])
        .output()
        .await
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("[app_server] enabled = true"), "{err}");
    assert_eq!(out.stdout.len(), 0);

    let (home, repo) = setup(&server, "[app_server]\nenabled = true\n");
    for (listen, expected) in [
        ("ws://127.0.0.1:0", "websocket = true"),
        ("ws://192.0.2.1:9", "loopback"),
        ("tcp://x", "stdio"),
    ] {
        let out = command(&home.0, &repo.0, &["app-server", "--listen", listen])
            .output()
            .await
            .unwrap();
        assert_eq!(out.status.code(), Some(2), "{listen}");
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(err.contains(expected), "{listen}: {err}");
    }
}

#[cfg_attr(
    windows,
    ignore = "runs a real command through the bash tool, which needs a POSIX shell (tools.shell) that the Windows runner does not configure"
)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stdio_drives_a_turn_with_an_approval() {
    let server = MockServer::start(vec![
        Reply::sse(sse_tool_call(
            "call_1",
            "read",
            &json!({"path": "notes.txt"}),
        )),
        Reply::sse(sse_tool_call(
            "call_2",
            "bash",
            &json!({"command": "rm notes.txt"}),
        )),
        Reply::sse(sse_text("Done: I read the notes and removed them.")),
    ])
    .await;
    let (home, repo) = setup(&server, "[app_server]\nenabled = true\n");
    let mut peer = Peer::spawn(&home.0, &repo.0);

    let id = peer
        .request(
            "initialize",
            json!({"client_info": {"name": "e2e", "version": "0"}, "protocol_version": "1.0",
                   "capabilities": {"approvals": true}}),
        )
        .await;
    let (init, _) = peer.answer(id).await;
    assert_eq!(init["result"]["protocol_version"], "1.0");
    assert_eq!(init["result"]["server_info"]["name"], "manthan");
    assert_eq!(init["result"]["home"], json!(home.0.join(".manthan")));
    peer.send(&json!({"jsonrpc": "2.0", "method": "initialized", "params": {}}))
        .await;

    let id = peer.request("thread/start", json!({"cwd": repo.0})).await;
    let (opened, _) = peer.answer(id).await;
    let thread = opened["result"]["thread"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(opened["result"]["thread"]["model"]["model"], "tiny");
    assert_eq!(opened["result"]["thread"]["project_root"], json!(repo.0));

    let id = peer
        .request(
            "turn/start",
            json!({"thread_id": thread, "input": {"content": [{"type": "text", "text": "tidy up"}]}}),
        )
        .await;
    let (ack, _) = peer.answer(id).await;
    assert_eq!(ack["result"], json!({}));
    let asked = peer.until(|m| m["method"] == "approval/request").await;
    let request = asked.last().unwrap();
    assert_eq!(request["params"]["request"]["prompt"]["tool"], "bash");
    assert!(
        asked
            .iter()
            .any(|m| event_type(m) == Some("approval_requested"))
    );
    peer.send(&json!({"jsonrpc": "2.0", "id": request["id"], "result": {"decision": {"type": "allow_once"}}}))
        .await;
    let rest = peer
        .until(|m| event_type(m) == Some("turn_completed"))
        .await;
    assert_eq!(
        rest.last().unwrap()["params"]["event"]["status"],
        "completed"
    );
    assert!(
        !repo.0.join("notes.txt").exists(),
        "the approved command ran"
    );
    // Sequence numbers count up without gaps from thread_started.
    let seqs: Vec<u64> = asked
        .iter()
        .chain(&rest)
        .filter(|m| m["method"] == "thread/event")
        .map(|m| m["params"]["seq"].as_u64().unwrap())
        .collect();
    assert_eq!(seqs, (1..=seqs.len() as u64).collect::<Vec<_>>());

    // The thread is stored: it lists and reads back.
    let id = peer.request("thread/list", json!({})).await;
    let (listed, _) = peer.answer(id).await;
    assert_eq!(listed["result"]["threads"][0]["id"], thread);
    let id = peer
        .request("thread/read", json!({"thread_id": thread}))
        .await;
    let (read, _) = peer.answer(id).await;
    assert_eq!(read["result"]["turns"][0]["status"], "completed");

    let id = peer.request("shutdown", json!({})).await;
    let (bye, _) = peer.answer(id).await;
    assert_eq!(bye["result"], json!({}));
    let status = tokio::time::timeout(WAIT, peer.child.wait())
        .await
        .unwrap()
        .unwrap();
    assert!(status.success());
    let mut err = String::new();
    tokio::io::AsyncReadExt::read_to_string(peer.child.stderr.as_mut().unwrap(), &mut err)
        .await
        .unwrap();
    assert!(!err.contains("panicked"), "{err}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn end_of_input_closes_the_server() {
    let server = MockServer::start(vec![]).await;
    let (home, repo) = setup(&server, "[app_server]\nenabled = true\n");
    let mut peer = Peer::spawn(&home.0, &repo.0);
    peer.send(&json!({"jsonrpc": "2.0", "id": 1, "method": "thread/list"}))
        .await;
    let (e, _) = peer.answer(1).await;
    assert_eq!(e["error"]["code"], -32001, "not initialized");
    drop(peer.stdin.take());
    assert_eq!(peer.next().await, None);
    let status = tokio::time::timeout(WAIT, peer.child.wait())
        .await
        .unwrap()
        .unwrap();
    assert!(status.success());
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn websocket_prints_its_address_and_stops_on_sigterm() {
    use futures::{SinkExt as _, StreamExt as _};
    use tokio_tungstenite::tungstenite::Message as WsMessage;
    use tokio_tungstenite::tungstenite::client::IntoClientRequest as _;

    let server = MockServer::start(vec![]).await;
    let (home, repo) = setup(&server, "[app_server]\nenabled = true\nwebsocket = true\n");
    let mut child = command(
        &home.0,
        &repo.0,
        &["app-server", "--listen", "ws://127.0.0.1:0"],
    )
    .spawn()
    .unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    let mut line = String::new();
    tokio::time::timeout(WAIT, stdout.read_line(&mut line))
        .await
        .unwrap()
        .unwrap();
    let listening: Value = serde_json::from_str(&line).unwrap();
    let url = listening["listening"].as_str().unwrap().to_owned();
    let token_path = home.0.join(".manthan/run/app-server.token");
    let token = std::fs::read_to_string(&token_path).unwrap();
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = std::fs::metadata(&token_path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
    let mut request = url.as_str().into_client_request().unwrap();
    request
        .headers_mut()
        .insert("authorization", format!("Bearer {token}").parse().unwrap());
    let (mut ws, _) = tokio_tungstenite::connect_async(request).await.unwrap();
    ws.send(WsMessage::text(
        json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
            "client_info": {"name": "ws", "version": "0"}, "protocol_version": "1.0"}})
        .to_string(),
    ))
    .await
    .unwrap();
    let Some(Ok(WsMessage::Text(answer))) = ws.next().await else {
        panic!()
    };
    assert!(answer.contains("\"protocol_version\":\"1.0\""), "{answer}");

    let pid = child.id().unwrap().to_string();
    let killed = std::process::Command::new("kill")
        .args(["-TERM", &pid])
        .status()
        .unwrap();
    assert!(killed.success());
    let status = tokio::time::timeout(WAIT, child.wait())
        .await
        .unwrap()
        .unwrap();
    assert!(status.success(), "{status:?}");
    assert!(!token_path.exists());
}
