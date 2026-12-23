//! The real listener (`manthan_gateway::server`) over TCP and a Unix socket (GAP-04, R4-5).

#[cfg(unix)]
use std::os::unix::fs::PermissionsExt as _;
use std::sync::Arc;
use std::time::Duration;

use manthan_backends::testing::{MockBackend, StaticModelManager};
use manthan_backends::{Backend, MockBehaviour};
use manthan_db::{ModelSettings, ModelSource, NewModel, UsageStatus};
use manthan_gateway::server::{Listener, ServeOptions, serve};
use manthan_gateway::testing::{MODEL, TestApp};
use manthan_gateway::{AppState, router};
use manthan_protocol::manthan::admin::{BackendKind, LoadMode};
use manthan_protocol::time::Clock as _;
use manthan_router::{MemoryRateLimitStore, QueueRouter, Router as _, RouterDeps};
use serde_json::json;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpStream;
use tokio::time::{Instant, sleep, timeout};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::common::*;

fn options() -> ServeOptions {
    ServeOptions {
        header_read_timeout: Duration::from_secs(10),
        max_connections: 64,
        http2: true,
        http2_max_concurrent_streams: 32,
        grace: Duration::from_secs(1),
    }
}

/// A server on a free loopback port. Cancel the token to stop it.
struct Running {
    addr: std::net::SocketAddr,
    stop: CancellationToken,
    done: tokio::task::JoinHandle<()>,
}

impl Running {
    async fn start(state: AppState, options: ServeOptions) -> Self {
        let listener = Listener::bind(&manthan_config::BindAddr::Tcp(
            "127.0.0.1:0".parse().unwrap(),
        ))
        .await
        .unwrap();
        let addr = listener.local_addr().unwrap();
        let stop = CancellationToken::new();
        let done = tokio::spawn(serve(listener, router(state), options, stop.clone()));
        Self { addr, stop, done }
    }

    async fn stop(self) {
        self.stop.cancel();
        timeout(Duration::from_secs(10), self.done)
            .await
            .expect("the server stops")
            .unwrap();
    }
}

/// Reads until EOF or error; `true` if the peer closed within `within`.
async fn closed_within(stream: &mut TcpStream, within: Duration) -> bool {
    let mut buf = [0_u8; 1024];
    timeout(within, async {
        loop {
            match stream.read(&mut buf).await {
                Ok(0) | Err(_) => return,
                Ok(_) => {}
            }
        }
    })
    .await
    .is_ok()
}

async fn raw_get(stream: &mut TcpStream, path: &str, bearer: Option<&str>) -> String {
    let auth = bearer.map_or(String::new(), |b| format!("authorization: Bearer {b}\r\n"));
    let head = format!("GET {path} HTTP/1.1\r\nhost: {HOST}\r\n{auth}connection: close\r\n\r\n");
    stream.write_all(head.as_bytes()).await.unwrap();
    let mut out = Vec::new();
    timeout(Duration::from_secs(5), stream.read_to_end(&mut out))
        .await
        .unwrap()
        .unwrap();
    String::from_utf8_lossy(&out).into_owned()
}

fn chat_head(body: &str, bearer: &str) -> String {
    format!(
        "POST /v1/chat/completions HTTP/1.1\r\nhost: {HOST}\r\nauthorization: Bearer {bearer}\r\n\
         content-type: application/json\r\ncontent-length: {}\r\n\r\n{body}",
        body.len()
    )
}

/// T-DOS-04: one header byte per 300 ms → closed once `server.header_read_timeout` passes.
#[tokio::test]
async fn slow_header_client_closed_after_header_timeout() {
    let app = app();
    let server = Running::start(
        app.state.clone(),
        ServeOptions {
            header_read_timeout: Duration::from_secs(1),
            ..options()
        },
    )
    .await;
    let mut stream = TcpStream::connect(server.addr).await.unwrap();
    let started = Instant::now();
    let head = format!(
        "GET /healthz HTTP/1.1\r\nhost: {HOST}\r\nx-pad: {}\r\n\r\n",
        "a".repeat(64)
    );
    let mut closed = false;
    for byte in head.bytes() {
        if stream.write_all(&[byte]).await.is_err() {
            closed = true;
            break;
        }
        let mut buf = [0_u8; 256];
        match timeout(Duration::from_millis(300), stream.read(&mut buf)).await {
            Ok(Ok(0) | Err(_)) => {
                closed = true;
                break;
            }
            Ok(Ok(_)) => panic!("the slow request was answered"),
            Err(_) => {}
        }
    }
    let took = started.elapsed();
    assert!(closed, "still open after {took:?}");
    assert!(took < Duration::from_secs(3), "closed only after {took:?}");

    // A normal client is not affected.
    let mut ok = TcpStream::connect(server.addr).await.unwrap();
    assert!(
        raw_get(&mut ok, "/healthz", None)
            .await
            .starts_with("HTTP/1.1 200")
    );
    server.stop().await;
}

/// T-DOS-04: connections over `server.max_connections` are closed at accept.
#[tokio::test]
async fn connections_over_max_are_refused() {
    let app = app();
    let server = Running::start(
        app.state.clone(),
        ServeOptions {
            max_connections: 2,
            ..options()
        },
    )
    .await;
    let mut held = Vec::new();
    for _ in 0..2 {
        held.push(TcpStream::connect(server.addr).await.unwrap());
    }
    sleep(Duration::from_millis(100)).await;
    let mut third = TcpStream::connect(server.addr).await.unwrap();
    assert!(
        closed_within(&mut third, Duration::from_secs(2)).await,
        "the third connection was kept"
    );
    // A freed slot can be used again.
    drop(held.pop());
    sleep(Duration::from_millis(200)).await;
    let mut again = TcpStream::connect(server.addr).await.unwrap();
    assert!(
        raw_get(&mut again, "/healthz", None)
            .await
            .starts_with("HTTP/1.1 200")
    );
    drop(held);
    server.stop().await;
}

/// T-LOCAL-03: the socket is 0600 in a 0700 directory; requests arrive as `Peer::Unix`; a
/// directory that others can enter is refused.
#[cfg(unix)]
#[tokio::test]
async fn unix_socket_created_owner_only() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("run/manthan.sock");
    let listener = Listener::bind(&manthan_config::BindAddr::Unix(path.clone()))
        .await
        .unwrap();
    let mode = |p: &std::path::Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&path), 0o600);
    assert_eq!(mode(path.parent().unwrap()), 0o700);

    let app = app();
    let stop = CancellationToken::new();
    let done = tokio::spawn(serve(
        listener,
        router(app.state.clone()),
        options(),
        stop.clone(),
    ));
    let mut stream = tokio::net::UnixStream::connect(&path).await.unwrap();
    let head = format!("GET /healthz HTTP/1.1\r\nhost: {HOST}\r\nconnection: close\r\n\r\n");
    stream.write_all(head.as_bytes()).await.unwrap();
    let mut out = String::new();
    stream.read_to_string(&mut out).await.unwrap();
    assert!(out.starts_with("HTTP/1.1 200"), "{out}");
    stop.cancel();
    done.await.unwrap();
    assert!(!path.exists(), "the socket is removed at shutdown");

    let open = tmp.path().join("open");
    std::fs::create_dir(&open).unwrap();
    std::fs::set_permissions(&open, std::fs::Permissions::from_mode(0o755)).unwrap();
    let refused = Listener::bind(&manthan_config::BindAddr::Unix(open.join("s.sock"))).await;
    assert!(refused.is_err());
}

/// Windows has no Unix-socket listener: binding one fails instead of serving TCP.
#[cfg(not(unix))]
#[tokio::test]
async fn unix_socket_is_refused_without_unix_sockets() {
    let tmp = tempfile::tempdir().unwrap();
    let bind = manthan_config::BindAddr::Unix(tmp.path().join("m.sock"));
    let error = Listener::bind(&bind).await.unwrap_err();
    assert_eq!(error.kind(), std::io::ErrorKind::Unsupported);
}

/// T-DOS-04: a client that stops reading is dropped after `limits.stream_write_stall_timeout`;
/// the backend request is cancelled and usage is `cancelled`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stalled_sse_reader_aborted_after_write_stall_timeout() {
    let mut app = app();
    app.flags
        .set("limits.stream_write_stall_timeout", json!("1s"));
    let behaviour = MockBehaviour {
        tokens: (0..1000)
            .map(|i| format!("{i:08} {}", "x".repeat(16_000)))
            .collect(),
        ..MockBehaviour::default()
    };
    let spy = Spy::new(behaviour);
    with_spy(&mut app, &spy);
    let server = Running::start(app.state.clone(), options()).await;
    let mut stream = TcpStream::connect(server.addr).await.unwrap();
    let body = chat_body(json!({"stream": true, "max_tokens": 1000})).to_string();
    stream
        .write_all(chat_head(&body, KEY).as_bytes())
        .await
        .unwrap();
    let mut first = [0_u8; 12];
    stream.read_exact(&mut first).await.unwrap();
    if !first.starts_with(b"HTTP/1.1 200") {
        let mut rest = vec![0_u8; 2048];
        let n = stream.read(&mut rest).await.unwrap_or(0);
        panic!(
            "{}{}",
            String::from_utf8_lossy(&first),
            String::from_utf8_lossy(&rest[..n])
        );
    }
    // Stop reading. The socket buffers fill, then writes stall.
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let events = app.usage.events();
        if let Some(event) = events.first() {
            assert_eq!(event.status, UsageStatus::Cancelled);
            assert!(event.completion_tokens < 1000, "{event:?}");
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the stalled stream was never aborted"
        );
        sleep(Duration::from_millis(100)).await;
    }
    drop(stream);
    server.stop().await;
}

/// The test model with one slot, registered in the database the router reads.
async fn one_slot_router(app: &mut TestApp, behaviour: MockBehaviour) -> Arc<QueueRouter> {
    let now = app.clock.now();
    app.state
        .repos
        .models
        .create(NewModel {
            id: Uuid::now_v7(),
            name: MODEL.to_owned(),
            display_name: MODEL.to_owned(),
            source: ModelSource::Admin,
            backend: BackendKind::Mock,
            capabilities: vec!["chat".to_owned(), "completions".to_owned()],
            path: None,
            sha256: None,
            mmproj_path: None,
            mmproj_sha256: None,
            url: None,
            settings: ModelSettings::default(),
            ctx_size: 8192,
            max_context: 4096,
            max_output_tokens: 1024,
            load_mode: LoadMode::OnDemand,
            idle_unload_ms: 600_000,
            memory_estimate_mb: 1,
            allowed_plans: vec!["*".to_owned()],
            enabled: true,
            owned_by: "manthan".to_owned(),
            created_at: now,
        })
        .await
        .unwrap();
    let backend = Arc::new(MockBackend::with(
        MODEL,
        MockBehaviour {
            slots: 1,
            ..behaviour
        },
    ));
    let models = Arc::new(StaticModelManager::new([backend as Arc<dyn Backend>]));
    let deps = RouterDeps {
        models: app.state.repos.models.clone(),
        usage: app.state.repos.usage.clone(),
        flags: app.flags.clone(),
        manager: models.clone(),
        store: Arc::new(MemoryRateLimitStore::new(app.clock.clone())),
        clock: app.clock.clone(),
    };
    let router = Arc::new(QueueRouter::start(deps).await.unwrap());
    app.state.models = models;
    app.state.router = router.clone();
    router
}

/// streaming.md § Client disconnect: a queued client that leaves frees its ticket within 1 s,
/// streaming or not, without waiting for a keep-alive write.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn queued_client_disconnect_frees_ticket_within_1s() {
    let mut app = app();
    let slow = MockBehaviour {
        latency: Duration::from_millis(200),
        tokens: (0..200).map(|i| format!("t{i} ")).collect(),
        ..MockBehaviour::default()
    };
    let router = one_slot_router(&mut app, slow).await;
    let server = Running::start(app.state.clone(), options()).await;

    // The member holds the only slot.
    let mut running = TcpStream::connect(server.addr).await.unwrap();
    let body = chat_body(json!({"stream": true})).to_string();
    running
        .write_all(chat_head(&body, MEMBER).as_bytes())
        .await
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while router.queue_stats(MODEL).active == 0 {
        assert!(Instant::now() < deadline, "the first request never ran");
        sleep(Duration::from_millis(20)).await;
    }

    for stream in [true, false] {
        let mut queued = TcpStream::connect(server.addr).await.unwrap();
        let body = chat_body(json!({"stream": stream})).to_string();
        queued
            .write_all(chat_head(&body, KEY).as_bytes())
            .await
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while router.queue_stats(MODEL).queued == 0 {
            assert!(
                Instant::now() < deadline,
                "the second request was never queued"
            );
            sleep(Duration::from_millis(20)).await;
        }
        drop(queued);
        let left = Instant::now();
        while router.queue_stats(MODEL).queued > 0 {
            assert!(
                left.elapsed() < Duration::from_secs(1),
                "stream={stream}: the ticket outlived its client by over 1 s"
            );
            sleep(Duration::from_millis(10)).await;
        }
    }
    drop(running);
    server.stop().await;
}

/// Graceful shutdown: new requests are refused, the listener closes, `serve` returns.
#[tokio::test]
async fn shutdown_stops_accepting_and_returns() {
    let app = app();
    let server = Running::start(app.state.clone(), options()).await;
    let addr = server.addr;
    let mut idle = TcpStream::connect(addr).await.unwrap();
    sleep(Duration::from_millis(50)).await;
    server.stop().await;
    assert!(closed_within(&mut idle, Duration::from_secs(2)).await);
    assert!(TcpStream::connect(addr).await.is_err());
}

/// Bearer routes work through the listener.
#[tokio::test]
async fn listener_serves_bearer_routes() {
    let app = app();
    let server = Running::start(app.state.clone(), options()).await;
    let mut stream = TcpStream::connect(server.addr).await.unwrap();
    let out = raw_get(&mut stream, "/v1/models", Some(KEY)).await;
    assert!(out.starts_with("HTTP/1.1 200"), "{out}");
    server.stop().await;
}
