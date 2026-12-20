//! The separate listener for `GET /metrics` (`telemetry.metrics.bind`, T-EXPO-01).
//!
//! Deliberately tiny: one request per connection, no body, no routing. The public API has its own
//! server in `manthan-gateway`.

use std::hint::black_box;
use std::io;
use std::net::IpAddr;
use std::sync::Arc;
use std::time::Duration;

use manthan_config::Secret;
use manthan_protocol::error::ErrorCode;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Semaphore;
use tokio::time::{sleep, timeout};

use crate::{METRICS_CONTENT_TYPE, Metrics};

const MAX_HEAD: usize = 8 * 1024;
const MAX_CONNECTIONS: usize = 16;
const TIMEOUT: Duration = Duration::from_secs(10);

/// Serves `GET /metrics` until `shutdown` completes. With a `token`, requests need
/// `Authorization: Bearer <token>`.
///
/// Bind only what the config allows: it refuses a non-loopback address without a token. Start this
/// only when the flag `ops.metrics.enabled` is on.
pub async fn serve_metrics(
    listener: TcpListener,
    metrics: Arc<Metrics>,
    token: Option<Secret<String>>,
    shutdown: impl Future<Output = ()>,
) {
    let token = token.map(Arc::new);
    let slots = Arc::new(Semaphore::new(MAX_CONNECTIONS));
    tokio::pin!(shutdown);
    loop {
        let accepted = tokio::select! {
            () = &mut shutdown => return,
            accepted = accept(&listener, &slots) => accepted,
        };
        let (stream, slot) = match accepted {
            Ok(accepted) => accepted,
            Err(error) => {
                tracing::warn!(%error, "metrics listener cannot accept");
                // Usually out of file descriptors; do not spin.
                sleep(Duration::from_millis(100)).await;
                continue;
            }
        };
        let (metrics, token) = (metrics.clone(), token.clone());
        tokio::spawn(async move {
            // A scraper that leaves or stalls is its own problem.
            let _ = timeout(TIMEOUT, answer(stream, &metrics, token.as_deref())).await;
            drop(slot);
        });
    }
}

async fn accept(
    listener: &TcpListener,
    slots: &Arc<Semaphore>,
) -> io::Result<(TcpStream, tokio::sync::OwnedSemaphorePermit)> {
    let slot = slots
        .clone()
        .acquire_owned()
        .await
        .map_err(io::Error::other)?;
    Ok((listener.accept().await?.0, slot))
}

async fn answer(
    mut stream: TcpStream,
    metrics: &Metrics,
    token: Option<&Secret<String>>,
) -> io::Result<()> {
    let mut head = Vec::new();
    while !head.windows(4).any(|w| w == b"\r\n\r\n") {
        if head.len() > MAX_HEAD || stream.read_buf(&mut head).await? == 0 {
            return Ok(());
        }
    }
    let (status, content_type, body) = match check(&head, token) {
        Ok(()) => (200, METRICS_CONTENT_TYPE, metrics.render()),
        Err((code, message)) => {
            let body = serde_json::to_string(&code.body(message, None))?;
            (code.status(), "application/json", body)
        }
    };
    let reply = format!(
        "HTTP/1.1 {status} \r\ncontent-type: {content_type}\r\ncontent-length: {}\r\n\
         cache-control: no-store\r\nconnection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(reply.as_bytes()).await?;
    stream.shutdown().await
}

fn check(head: &[u8], token: Option<&Secret<String>>) -> Result<(), (ErrorCode, &'static str)> {
    let head = String::from_utf8_lossy(head);
    let mut lines = head.split("\r\n");
    let mut request = lines.next().unwrap_or_default().split(' ');
    let (method, target) = (request.next(), request.next().unwrap_or_default());
    let header = |name: &str| {
        lines.clone().find_map(|line| {
            let (key, value) = line.split_once(':')?;
            key.eq_ignore_ascii_case(name).then(|| value.trim())
        })
    };
    if let Some(token) = token {
        check_metrics_token(token, header("authorization"))
            .map_err(|code| (code, "The metrics listener needs a valid bearer token."))?;
    } else if !header("host").is_some_and(is_local_name) {
        // A web page that rebinds its own name to this address (T-NET-04).
        return Err((ErrorCode::MisdirectedRequest, "Unknown host."));
    }
    if target.split('?').next() != Some("/metrics") {
        return Err((ErrorCode::NotFound, "Only /metrics is served here."));
    }
    if method != Some("GET") {
        return Err((ErrorCode::MethodNotAllowed, "Use GET."));
    }
    Ok(())
}

/// Checks an `Authorization` header against `telemetry.metrics.token`: no header or another scheme
/// is `missing_credentials`, a wrong token `invalid_access_token` (GAP-24).
fn check_metrics_token(
    token: &Secret<String>,
    authorization: Option<&str>,
) -> Result<(), ErrorCode> {
    let given = authorization
        .and_then(|value| value.split_once(' '))
        .filter(|(scheme, _)| scheme.eq_ignore_ascii_case("bearer"))
        .map(|(_, given)| given.trim())
        .ok_or(ErrorCode::MissingCredentials)?;
    if same(token.expose().as_bytes(), given.as_bytes()) {
        Ok(())
    } else {
        Err(ErrorCode::InvalidAccessToken)
    }
}

/// Compares in a time that depends only on the lengths. `manthan_auth::ct_eq` is above this crate.
fn same(a: &[u8], b: &[u8]) -> bool {
    let differences = a
        .iter()
        .zip(b)
        .fold(0, |acc, (x, y)| black_box(acc | (x ^ y)));
    !a.is_empty() && a.len() == b.len() && black_box(differences) == 0
}

/// `localhost` or an IP address, with or without a port. Names can be rebound, addresses cannot.
fn is_local_name(host: &str) -> bool {
    let name = match host.rsplit_once(':') {
        Some((name, port)) if port.bytes().all(|b| b.is_ascii_digit()) => name,
        _ => host,
    };
    let name = name.trim_start_matches('[').trim_end_matches(']');
    name.eq_ignore_ascii_case("localhost") || name.parse::<IpAddr>().is_ok()
}

#[cfg(test)]
#[path = "tests/metrics_listener.rs"]
mod tests;
