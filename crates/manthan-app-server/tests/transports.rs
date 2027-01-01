//! The transports end to end: line framing with bad input, the loopback WebSocket listener
//! with its bearer token, the owner-only unix socket and the owner-only Windows named pipe.

mod support;

use std::time::Duration;

use manthan_app_server::Connection as _;
use manthan_app_server::jsonrpc::{ErrorCode, Message, RequestId};
use manthan_app_server::listen::{self, Listen, ListenError, ListenOptions};
use manthan_app_server::methods::names;
use manthan_app_server::transport::{LineConnection, MAX_MESSAGE_BYTES};
use serde_json::{Value, json};
use support::{Harness, Options};
use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader};
use tokio_util::sync::CancellationToken;

fn init() -> Value {
    json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
        "client_info": {"name": "t", "version": "0"}, "protocol_version": "1.0"}})
}

async fn read_json<R: tokio::io::AsyncBufRead + Unpin>(reader: &mut R) -> Option<Value> {
    let mut line = String::new();
    let n = tokio::time::timeout(Duration::from_secs(10), reader.read_line(&mut line))
        .await
        .expect("timed out")
        .expect("read");
    (n > 0).then(|| serde_json::from_str(&line).expect("a JSON line"))
}

#[tokio::test]
async fn line_framing_answers_bad_input_and_closes_on_huge_lines() {
    let h = Harness::new(Options::default());
    let (client, server_side) = tokio::io::duplex(1 << 16);
    let (sr, sw) = tokio::io::split(server_side);
    let server = h.server.clone();
    let task = tokio::spawn(async move {
        server.serve_connection(LineConnection::new(sr, sw)).await;
    });
    let (cr, mut cw) = tokio::io::split(client);
    let mut cr = BufReader::new(cr);

    cw.write_all(b"{not json}\n\n   \n").await.unwrap();
    let e = read_json(&mut cr).await.unwrap();
    assert_eq!(e["id"], Value::Null);
    assert_eq!(e["error"]["code"], ErrorCode::ParseError.code());

    cw.write_all(b"{\"jsonrpc\": \"2.0\", \"id\": 5, \"foo\": 1}\n[1, 2]\n{\"jsonrpc\": \"1.0\", \"id\": \"x\", \"method\": \"a\"}\n")
        .await
        .unwrap();
    let e = read_json(&mut cr).await.unwrap();
    assert_eq!(e["id"], 5);
    assert_eq!(e["error"]["code"], ErrorCode::InvalidRequest.code());
    let e = read_json(&mut cr).await.unwrap();
    assert_eq!(e["id"], Value::Null);
    let e = read_json(&mut cr).await.unwrap();
    assert_eq!(e["id"], "x");

    // Still open.
    cw.write_all(format!("{}\n", init()).as_bytes())
        .await
        .unwrap();
    let ok = read_json(&mut cr).await.unwrap();
    assert_eq!(ok["result"]["protocol_version"], "1.0");

    let writer = tokio::spawn(async move {
        let huge = vec![b' '; MAX_MESSAGE_BYTES + 10];
        let _ = cw.write_all(&huge).await;
        let _ = cw.write_all(b"\n").await;
        cw
    });
    let e = read_json(&mut cr).await.unwrap();
    assert_eq!(e["error"]["code"], ErrorCode::ParseError.code());
    assert!(
        e["error"]["message"]
            .as_str()
            .unwrap()
            .contains("longer than")
    );
    assert_eq!(read_json(&mut cr).await, None);
    tokio::time::timeout(Duration::from_secs(10), task)
        .await
        .unwrap()
        .unwrap();
    drop(writer);
}

async fn start(
    h: &Harness,
    listen: Listen,
    token_path: std::path::PathBuf,
) -> (
    String,
    CancellationToken,
    tokio::task::JoinHandle<Result<(), ListenError>>,
) {
    let stop = CancellationToken::new();
    let options = ListenOptions {
        token_path,
        stop: stop.clone(),
    };
    let (tx, rx) = tokio::sync::oneshot::channel();
    let server = h.server.clone();
    let task = tokio::spawn(async move {
        listen::serve(server, &listen, &options, move |line| {
            let _ = tx.send(line);
        })
        .await
    });
    let line = tokio::time::timeout(Duration::from_secs(10), rx)
        .await
        .expect("listening line")
        .expect("listener started");
    let address: Value = serde_json::from_str(&line).unwrap();
    (
        address["listening"].as_str().unwrap().to_owned(),
        stop,
        task,
    )
}

#[tokio::test]
async fn websocket_needs_the_token_and_speaks_text_frames() {
    use futures::{SinkExt as _, StreamExt as _};
    use tokio_tungstenite::tungstenite::client::IntoClientRequest as _;
    use tokio_tungstenite::tungstenite::{Error as WsError, Message as WsMessage};

    let h = Harness::new(Options::default());
    let token_path = h.cwd().join("home").join("run").join("app-server.token");
    let (url, stop, task) =
        start(&h, "ws://127.0.0.1:0".parse().unwrap(), token_path.clone()).await;
    assert!(url.starts_with("ws://127.0.0.1:"), "{url}");
    assert!(!url.ends_with(":0"));
    let token = std::fs::read_to_string(&token_path).unwrap();
    assert_eq!(token.len(), 64);
    #[cfg(unix)]
    assert!(manthan_os::fs::is_private(&token_path).unwrap());

    // No token, a wrong token: refused before the upgrade.
    for header in [None, Some("Bearer wrong".to_owned())] {
        let mut request = url.as_str().into_client_request().unwrap();
        if let Some(h) = header {
            request
                .headers_mut()
                .insert("authorization", h.parse().unwrap());
        }
        match tokio_tungstenite::connect_async(request).await {
            Err(WsError::Http(response)) => assert_eq!(response.status(), 401),
            other => panic!("expected 401, got {other:?}"),
        }
    }

    let mut request = url.as_str().into_client_request().unwrap();
    request
        .headers_mut()
        .insert("authorization", format!("Bearer {token}").parse().unwrap());
    let (mut ws, _) = tokio_tungstenite::connect_async(request).await.unwrap();
    ws.send(WsMessage::text(init().to_string())).await.unwrap();
    let Some(Ok(WsMessage::Text(answer))) = ws.next().await else {
        panic!()
    };
    let answer: Message = serde_json::from_str(&answer).unwrap();
    assert!(matches!(
        answer,
        Message::Response {
            id: RequestId::Number(1),
            ..
        }
    ));
    ws.send(WsMessage::text("not json")).await.unwrap();
    let Some(Ok(WsMessage::Text(e))) = ws.next().await else {
        panic!()
    };
    assert!(e.contains("-32700"));
    // A binary frame ends the connection.
    ws.send(WsMessage::binary(vec![1, 2, 3])).await.unwrap();
    let end = tokio::time::timeout(Duration::from_secs(10), ws.next())
        .await
        .unwrap();
    assert!(
        matches!(end, None | Some(Ok(WsMessage::Close(_)) | Err(_))),
        "{end:?}"
    );

    stop.cancel();
    tokio::time::timeout(Duration::from_secs(10), task)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert!(!token_path.exists(), "the token is removed on exit");
}

#[cfg(unix)]
#[tokio::test]
async fn unix_socket_is_owner_only() {
    use std::os::unix::fs::PermissionsExt as _;

    let h = Harness::new(Options::default());
    let dir = h.cwd().join("sockets");
    let path = dir.join("app.sock");
    let (address, stop, task) =
        start(&h, Listen::Unix(path.clone()), h.cwd().join("unused.token")).await;
    assert_eq!(address, format!("unix:{}", path.display()));
    let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600);
    assert!(manthan_os::fs::is_private(&dir).unwrap());

    // Two clients at once.
    let mut clients = Vec::new();
    for _ in 0..2 {
        let stream = tokio::net::UnixStream::connect(&path).await.unwrap();
        let (r, w) = stream.into_split();
        let mut conn = LineConnection::new(r, w);
        conn.send(&serde_json::from_value(init()).unwrap())
            .await
            .unwrap();
        let answer = tokio::time::timeout(Duration::from_secs(10), conn.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(matches!(answer, Message::Response { .. }), "{answer:?}");
        conn.send(&Message::notification(names::INITIALIZED, json!({})))
            .await
            .unwrap();
        clients.push(conn);
    }

    // A second server on the same path is refused.
    let again = listen::serve(
        h.server.clone(),
        &Listen::Unix(path.clone()),
        &ListenOptions {
            token_path: h.cwd().join("unused.token"),
            stop: CancellationToken::new(),
        },
        |_| {},
    )
    .await;
    assert!(matches!(again, Err(ListenError::InUse(_))), "{again:?}");

    stop.cancel();
    tokio::time::timeout(Duration::from_secs(10), task)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert!(!path.exists());
    drop(clients);

    // A directory others can open is refused; a stale socket file is replaced.
    let shared = h.cwd().join("shared");
    std::fs::create_dir(&shared).unwrap();
    std::fs::set_permissions(&shared, std::fs::Permissions::from_mode(0o755)).unwrap();
    let refused = listen::serve(
        h.server.clone(),
        &Listen::Unix(shared.join("x.sock")),
        &ListenOptions {
            token_path: h.cwd().join("unused.token"),
            stop: CancellationToken::new(),
        },
        |_| {},
    )
    .await;
    assert!(
        matches!(refused, Err(ListenError::SharedDirectory(_))),
        "{refused:?}"
    );

    let stale = dir.join("stale.sock");
    drop(std::os::unix::net::UnixListener::bind(&stale).unwrap());
    assert!(stale.exists());
    let (_, stop, task) = start(&h, Listen::Unix(stale.clone()), h.cwd().join("t")).await;
    assert!(tokio::net::UnixStream::connect(&stale).await.is_ok());
    stop.cancel();
    task.await.unwrap().unwrap();
}

#[cfg(not(windows))]
#[tokio::test]
async fn named_pipes_are_refused_off_windows() {
    let h = Harness::new(Options::default());
    let result = listen::serve(
        h.server.clone(),
        &Listen::Pipe("manthan-test".into()),
        &ListenOptions {
            token_path: h.cwd().join("t"),
            stop: CancellationToken::new(),
        },
        |_| {},
    )
    .await;
    let Err(ListenError::Unsupported(message)) = result else {
        panic!("{result:?}");
    };
    assert!(
        message.starts_with("pipe:manthan-test: named pipes are Windows only"),
        "{message}"
    );
}

#[cfg(windows)]
#[tokio::test]
async fn named_pipe_is_owner_only() {
    use tokio::net::windows::named_pipe::ClientOptions;

    async fn open(path: &str) -> tokio::net::windows::named_pipe::NamedPipeClient {
        // ERROR_PIPE_BUSY: every instance is taken for a moment; the server makes another.
        for _ in 0..100 {
            match ClientOptions::new().open(path) {
                Ok(client) => return client,
                Err(e) if e.raw_os_error() == Some(231) => {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
                Err(e) => panic!("{path}: {e}"),
            }
        }
        panic!("{path}: still busy");
    }

    let h = Harness::new(Options::default());
    let name = format!("manthan-app-server-test-{}", std::process::id());
    let path = manthan_os::pipe::pipe_path(&name);
    let (address, stop, task) =
        start(&h, Listen::Pipe(name.clone()), h.cwd().join("unused.token")).await;
    assert_eq!(address, format!("pipe:{name}"));

    // Two clients at once, each with a JSON-RPC round trip.
    let mut clients = Vec::new();
    for _ in 0..2 {
        let client = open(&path).await;
        let sids = manthan_os::pipe::granted_sids(&client).unwrap();
        assert_eq!(sids, [manthan_os::pipe::current_user_sid().unwrap()]);
        let (r, w) = tokio::io::split(client);
        let mut conn = LineConnection::new(r, w);
        conn.send(&serde_json::from_value(init()).unwrap())
            .await
            .unwrap();
        let answer = tokio::time::timeout(Duration::from_secs(10), conn.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(matches!(answer, Message::Response { .. }), "{answer:?}");
        conn.send(&Message::notification(names::INITIALIZED, json!({})))
            .await
            .unwrap();
        clients.push(conn);
    }

    // A second server on the same name is refused.
    let again = listen::serve(
        h.server.clone(),
        &Listen::Pipe(name.clone()),
        &ListenOptions {
            token_path: h.cwd().join("unused.token"),
            stop: CancellationToken::new(),
        },
        |_| {},
    )
    .await;
    assert!(matches!(again, Err(ListenError::PipeInUse(_))), "{again:?}");

    stop.cancel();
    tokio::time::timeout(Duration::from_secs(10), task)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    drop(clients);
}
