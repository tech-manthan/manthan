use std::net::SocketAddr;

use pretty_assertions::assert_eq;
use tokio::sync::oneshot;

use super::*;

struct Server {
    address: SocketAddr,
    stop: oneshot::Sender<()>,
    task: tokio::task::JoinHandle<()>,
}

async fn start(token: Option<&str>) -> Server {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let metrics = Arc::new(Metrics::new([]));
    metrics.set_models(["tiny"]);
    metrics
        .model("tiny")
        .set_state(manthan_protocol::manthan::admin::ModelState::Ready);
    let token = token.map(|t| Secret::new(t.to_owned()));
    let (stop, stopped) = oneshot::channel();
    let task = tokio::spawn(serve_metrics(listener, metrics, token, async {
        let _ = stopped.await;
    }));
    Server {
        address,
        stop,
        task,
    }
}

impl Server {
    /// Sends the bytes; returns the status and the whole answer.
    async fn send(&self, request: &str) -> (u16, String) {
        let mut stream = TcpStream::connect(self.address).await.unwrap();
        stream.write_all(request.as_bytes()).await.unwrap();
        let mut answer = String::new();
        stream.read_to_string(&mut answer).await.unwrap();
        let status = answer.split(' ').nth(1).map_or(0, |s| s.parse().unwrap());
        (status, answer)
    }

    async fn get(&self, headers: &str) -> (u16, String) {
        let host = self.address;
        self.send(&format!(
            "GET /metrics HTTP/1.1\r\nHost: {host}\r\n{headers}\r\n"
        ))
        .await
    }
}

/// T-EXPO-01: with a token set, the metrics listener refuses a missing or wrong one.
#[tokio::test]
async fn metrics_listener_requires_token_when_set() {
    let server = start(Some("SENTINEL-metrics-token")).await;
    for (headers, status, code) in [
        ("", 401, "missing_credentials"),
        (
            "Authorization: Basic SENTINEL-metrics-token\r\n",
            401,
            "missing_credentials",
        ),
        ("Authorization: Bearer\r\n", 401, "missing_credentials"),
        (
            "Authorization: Bearer wrong\r\n",
            401,
            "invalid_access_token",
        ),
        (
            "Authorization: Bearer SENTINEL-metrics-toke\r\n",
            401,
            "invalid_access_token",
        ),
        (
            "Authorization: Bearer SENTINEL-metrics-tokenx\r\n",
            401,
            "invalid_access_token",
        ),
    ] {
        let (got, answer) = server.get(headers).await;
        assert_eq!(got, status, "{headers}");
        assert!(answer.contains(&format!("\"code\":\"{code}\"")), "{answer}");
        assert!(
            !answer.contains("manthan_") && !answer.contains("SENTINEL"),
            "{answer}"
        );
    }
    // Nothing else is told apart without the token.
    assert_eq!(server.send("GET /other HTTP/1.1\r\n\r\n").await.0, 401);
    for scheme in ["Bearer", "bearer"] {
        let (status, answer) = server
            .get(&format!(
                "authorization: {scheme} SENTINEL-metrics-token\r\n"
            ))
            .await;
        assert_eq!(status, 200);
        assert!(
            answer.contains("content-type: text/plain; version=0.0.4\r\n"),
            "{answer}"
        );
        assert!(
            answer.contains("manthan_backend_up{model=\"tiny\"} 1"),
            "{answer}"
        );
    }
}

#[tokio::test]
async fn without_a_token_only_local_hosts_may_read() {
    let server = start(None).await;
    assert_eq!(server.get("").await.0, 200);
    for (host, status) in [
        ("localhost:9464", 200),
        ("[::1]:9464", 200),
        ("127.0.0.1", 200),
        ("evil.example:9464", 421),
        ("localhost.evil.example", 421),
        ("", 421),
    ] {
        let request = format!("GET /metrics HTTP/1.1\r\nHost: {host}\r\n\r\n");
        assert_eq!(server.send(&request).await.0, status, "{host}");
    }
}

#[tokio::test]
async fn other_requests_are_refused_and_shutdown_ends_the_listener() {
    let server = start(None).await;
    let ask = |line: &str| format!("{line} HTTP/1.1\r\nHost: localhost\r\n\r\n");
    assert_eq!(server.send(&ask("GET /")).await.0, 404);
    assert_eq!(server.send(&ask("GET /metricsx")).await.0, 404);
    assert_eq!(server.send(&ask("GET /metrics?a=b")).await.0, 200);
    assert_eq!(server.send(&ask("POST /metrics")).await.0, 405);
    // An endless head is cut off. The reset may arrive before the write is done.
    let mut stream = TcpStream::connect(server.address).await.unwrap();
    let _ = stream.write_all(&vec![b'x'; 4 * MAX_HEAD]).await;
    let mut answer = Vec::new();
    let _ = stream.read_to_end(&mut answer).await;
    assert_eq!(answer, b"");

    server.stop.send(()).unwrap();
    server.task.await.unwrap();
    assert!(TcpStream::connect(server.address).await.is_err());
}

#[test]
fn an_empty_token_never_matches() {
    let token = Secret::new(String::new());
    assert!(check_metrics_token(&token, Some("Bearer ")).is_err());
    assert!(check_metrics_token(&token, None).is_err());
}
