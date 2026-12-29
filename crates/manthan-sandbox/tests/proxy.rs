//! The egress proxy against local servers: CONNECT and plain HTTP, the allow-list, the refused
//! log, body limits, updates without restart, stop, and the Unix socket.

use std::time::Duration;

use manthan_sandbox::proxy::{HttpEgressProxy, ProxyOptions};
use manthan_sandbox::{DomainAllowList, EgressProxy};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;

fn list(allow: &[&str]) -> DomainAllowList {
    DomainAllowList::new(
        &allow.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>(),
        &[],
    )
}

/// An upstream that records each request (until the client half-closes or 64 KiB) and answers
/// with `response`.
async fn upstream(response: Vec<u8>) -> (u16, mpsc::UnboundedReceiver<Vec<u8>>) {
    let l = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let port = l.local_addr().unwrap().port();
    let (tx, rx) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        loop {
            let Ok((mut s, _)) = l.accept().await else {
                return;
            };
            let tx = tx.clone();
            let response = response.clone();
            tokio::spawn(async move {
                let mut got = Vec::new();
                let mut buf = [0u8; 4096];
                // Read until the head and any body the test sends have arrived.
                while let Ok(Ok(n)) =
                    tokio::time::timeout(Duration::from_millis(300), s.read(&mut buf)).await
                {
                    if n == 0 {
                        break;
                    }
                    got.extend_from_slice(&buf[..n]);
                }
                let _ = tx.send(got);
                let _ = s.write_all(&response).await;
                let _ = s.shutdown().await;
            });
        }
    });
    (port, rx)
}

/// An upstream that echoes bytes back (for tunnels).
async fn echo() -> u16 {
    let l = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let port = l.local_addr().unwrap().port();
    tokio::spawn(async move {
        loop {
            let Ok((s, _)) = l.accept().await else { return };
            tokio::spawn(async move {
                let (mut r, mut w) = s.into_split();
                let _ = tokio::io::copy(&mut r, &mut w).await;
            });
        }
    });
    port
}

async fn send(port: u16, request: &[u8]) -> String {
    let mut s = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    s.write_all(request).await.unwrap();
    let mut out = Vec::new();
    let _ = tokio::time::timeout(Duration::from_secs(5), s.read_to_end(&mut out)).await;
    String::from_utf8_lossy(&out).into_owned()
}

fn proxy(max: u64) -> HttpEgressProxy {
    HttpEgressProxy::new(ProxyOptions {
        max_body_bytes: max,
        ..ProxyOptions::default()
    })
}

const OK: &[u8] = b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\nhello";

#[tokio::test]
async fn plain_http_is_forwarded_with_a_clean_head() {
    let (up, mut seen) = upstream(OK.to_vec()).await;
    let p = proxy(1024);
    let h = p.start(list(&["127.0.0.1"])).await.unwrap();
    assert_eq!(h.url, format!("http://127.0.0.1:{}", h.port));
    let req = format!(
        "GET http://127.0.0.1:{up}/path?q=1 HTTP/1.1\r\nHost: evil.example\r\n\
         Proxy-Authorization: Basic eA==\r\nProxy-Connection: keep-alive\r\nConnection: X-Secret\r\n\
         X-Secret: 1\r\nAccept: */*\r\n\r\n"
    );
    let resp = send(h.port, req.as_bytes()).await;
    assert!(
        resp.starts_with("HTTP/1.1 200 OK") && resp.ends_with("hello"),
        "{resp}"
    );
    let got = String::from_utf8(seen.recv().await.unwrap()).unwrap();
    assert!(got.starts_with("GET /path?q=1 HTTP/1.1\r\n"), "{got}");
    assert!(got.contains(&format!("Host: 127.0.0.1:{up}\r\n")), "{got}");
    assert!(got.contains("Accept: */*\r\n"));
    assert!(got.contains("Connection: close\r\n"));
    for gone in [
        "evil.example",
        "Proxy-Authorization",
        "Proxy-Connection",
        "X-Secret",
    ] {
        assert!(!got.contains(gone), "{gone} was forwarded: {got}");
    }
    p.stop().await;
}

#[tokio::test]
async fn refused_hosts_get_403_and_are_logged() {
    let p = proxy(1024);
    let h = p.start(list(&["crates.io"])).await.unwrap();
    let resp = send(h.port, b"GET http://evil.example/ HTTP/1.1\r\n\r\n").await;
    assert!(resp.starts_with("HTTP/1.1 403 Forbidden"), "{resp}");
    assert!(resp.contains("X-Manthan-Sandbox: blocked"));
    assert!(resp.contains("blocked by the sandbox: evil.example is not in the allowed domains"));
    let resp = send(h.port, b"CONNECT 10.1.2.3:443 HTTP/1.1\r\n\r\n").await;
    assert!(resp.starts_with("HTTP/1.1 403"), "{resp}");
    let resp = send(h.port, b"CONNECT sub.crates.io:443 HTTP/1.1\r\n\r\n").await;
    assert!(resp.starts_with("HTTP/1.1 403"), "{resp}");
    assert_eq!(p.refused(), ["evil.example", "10.1.2.3", "sub.crates.io"]);
    p.stop().await;
}

#[tokio::test]
async fn connect_tunnels_to_allowed_hosts() {
    let port = echo().await;
    let p = proxy(16);
    let h = p.start(list(&["127.0.0.1", "::1"])).await.unwrap();
    let mut s = TcpStream::connect(("127.0.0.1", h.port)).await.unwrap();
    s.write_all(format!("CONNECT 127.0.0.1:{port} HTTP/1.1\r\nHost: x\r\n\r\nearly").as_bytes())
        .await
        .unwrap();
    let mut buf = vec![0u8; 39];
    s.read_exact(&mut buf).await.unwrap();
    assert_eq!(buf, b"HTTP/1.1 200 Connection Established\r\n\r\n");
    // Bytes sent with the request, then more than the plain-HTTP limit: tunnels are not limited.
    let more = "x".repeat(100);
    s.write_all(more.as_bytes()).await.unwrap();
    let mut back = vec![0u8; 5 + 100];
    s.read_exact(&mut back).await.unwrap();
    assert_eq!(String::from_utf8(back).unwrap(), format!("early{more}"));
    p.stop().await;
}

#[tokio::test]
async fn localhost_written_in_the_list_is_allowed() {
    let port = echo().await;
    let p = proxy(16);
    // `localhost` written in the list is explicit; names that only resolve to loopback are not.
    let h = p.start(list(&["localhost"])).await.unwrap();
    let resp = send(
        h.port,
        format!("CONNECT localhost:{port} HTTP/1.1\r\n\r\n").as_bytes(),
    )
    .await;
    assert!(resp.starts_with("HTTP/1.1 200"), "{resp}");
    p.stop().await;
}

#[tokio::test]
async fn bodies_are_limited() {
    let (up, _seen) = upstream(OK.to_vec()).await;
    let p = proxy(10);
    let h = p.start(list(&["127.0.0.1"])).await.unwrap();
    let big =
        format!("POST http://127.0.0.1:{up}/ HTTP/1.1\r\nContent-Length: 11\r\n\r\n01234567890");
    let resp = send(h.port, big.as_bytes()).await;
    assert!(resp.starts_with("HTTP/1.1 413"), "{resp}");
    let chunked = format!(
        "POST http://127.0.0.1:{up}/ HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n\
         6\r\nabcdef\r\n6\r\nghijkl\r\n0\r\n\r\n"
    );
    let resp = send(h.port, chunked.as_bytes()).await;
    assert!(resp.contains("413"), "{resp}");
    let both = format!(
        "POST http://127.0.0.1:{up}/ HTTP/1.1\r\nContent-Length: 1\r\nTransfer-Encoding: chunked\r\n\r\n"
    );
    assert!(
        send(h.port, both.as_bytes())
            .await
            .starts_with("HTTP/1.1 400")
    );
    let bad_len = format!("POST http://127.0.0.1:{up}/ HTTP/1.1\r\nContent-Length: x\r\n\r\n");
    assert!(
        send(h.port, bad_len.as_bytes())
            .await
            .starts_with("HTTP/1.1 400")
    );
    p.stop().await;
}

#[tokio::test]
async fn small_bodies_pass_in_both_encodings() {
    let (up, mut seen) = upstream(OK.to_vec()).await;
    let p = proxy(100);
    let h = p.start(list(&["127.0.0.1"])).await.unwrap();
    let req = format!("POST http://127.0.0.1:{up}/ HTTP/1.1\r\nContent-Length: 4\r\n\r\nbody");
    assert!(send(h.port, req.as_bytes()).await.ends_with("hello"));
    assert!(
        String::from_utf8(seen.recv().await.unwrap())
            .unwrap()
            .ends_with("\r\n\r\nbody")
    );
    let req = format!(
        "POST http://127.0.0.1:{up}/ HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n\
         4;ext=1\r\nbody\r\n0\r\nX-Trailer: t\r\n\r\n"
    );
    assert!(send(h.port, req.as_bytes()).await.ends_with("hello"));
    let got = String::from_utf8(seen.recv().await.unwrap()).unwrap();
    assert!(
        got.ends_with("4;ext=1\r\nbody\r\n0\r\nX-Trailer: t\r\n\r\n"),
        "{got}"
    );
    p.stop().await;
}

#[tokio::test]
async fn large_responses_are_cut() {
    let mut big = b"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n".to_vec();
    big.extend(std::iter::repeat_n(b'x', 200_000));
    let (up, _seen) = upstream(big).await;
    let p = proxy(1000);
    let h = p.start(list(&["127.0.0.1"])).await.unwrap();
    let resp = send(
        h.port,
        format!("GET http://127.0.0.1:{up}/ HTTP/1.1\r\n\r\n").as_bytes(),
    )
    .await;
    assert!(resp.len() < 100_000, "{} bytes relayed", resp.len());
    p.stop().await;
}

#[tokio::test]
async fn malformed_and_non_proxy_requests_are_refused() {
    let p = proxy(100);
    let h = p.start(list(&["127.0.0.1"])).await.unwrap();
    assert!(
        send(h.port, b"GET / HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n")
            .await
            .starts_with("HTTP/1.1 400")
    );
    assert!(
        send(h.port, b"GET https://127.0.0.1/ HTTP/1.1\r\n\r\n")
            .await
            .starts_with("HTTP/1.1 400")
    );
    assert!(
        send(h.port, b"NONSENSE\r\n\r\n")
            .await
            .starts_with("HTTP/1.1 400")
    );
    assert!(
        send(h.port, b"CONNECT nohost HTTP/1.1\r\n\r\n")
            .await
            .starts_with("HTTP/1.1 400")
    );
    let huge = format!(
        "GET http://a/ HTTP/1.1\r\nX: {}\r\n\r\n",
        "a".repeat(70_000)
    );
    assert!(
        send(h.port, huge.as_bytes())
            .await
            .starts_with("HTTP/1.1 431")
    );
    // Unreachable allowed host: 502.
    let closed = {
        let l = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        l.local_addr().unwrap().port()
    };
    let resp = send(
        h.port,
        format!("GET http://127.0.0.1:{closed}/ HTTP/1.1\r\n\r\n").as_bytes(),
    )
    .await;
    assert!(resp.starts_with("HTTP/1.1 502"), "{resp}");
    assert_eq!(p.refused(), Vec::<String>::new());
    p.stop().await;
}

#[tokio::test]
async fn the_list_changes_without_a_restart_and_stop_closes() {
    let (up, _seen) = upstream(OK.to_vec()).await;
    let p = proxy(100);
    let h = p.start(list(&[])).await.unwrap();
    let req = format!("GET http://127.0.0.1:{up}/ HTTP/1.1\r\n\r\n");
    assert!(
        send(h.port, req.as_bytes())
            .await
            .starts_with("HTTP/1.1 403")
    );
    p.update(list(&["127.0.0.1"])).await.unwrap();
    assert!(send(h.port, req.as_bytes()).await.ends_with("hello"));
    // Starting again keeps the port (and takes the new list).
    let again = p.start(list(&[])).await.unwrap();
    assert_eq!(again.port, h.port);
    assert!(
        send(h.port, req.as_bytes())
            .await
            .starts_with("HTTP/1.1 403")
    );
    p.stop().await;
    assert!(TcpStream::connect(("127.0.0.1", h.port)).await.is_err());
    p.stop().await;
}

#[cfg(unix)]
#[tokio::test]
async fn the_unix_socket_serves_the_same_proxy() {
    let dir = tempfile::tempdir().unwrap();
    let p = HttpEgressProxy::new(ProxyOptions {
        unix_socket_dir: Some(dir.path().join("run")),
        ..ProxyOptions::default()
    });
    let h = p.start(list(&[])).await.unwrap();
    let sock = h.unix_socket.clone().unwrap();
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = std::fs::metadata(dir.path().join("run"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o700);
    }
    let mut s = tokio::net::UnixStream::connect(&sock).await.unwrap();
    s.write_all(b"GET http://evil.example/ HTTP/1.1\r\n\r\n")
        .await
        .unwrap();
    let mut out = String::new();
    s.read_to_string(&mut out).await.unwrap();
    assert!(out.starts_with("HTTP/1.1 403"), "{out}");
    p.stop().await;
    assert!(!sock.exists());
}
