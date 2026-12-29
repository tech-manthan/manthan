//! The local egress proxy: sandboxed commands reach the network only through it.
//!
//! [`HttpEgressProxy`] listens on `127.0.0.1` on a port the OS picks (and, for bubblewrap, on a
//! Unix socket in a private directory). It handles:
//! - `CONNECT host:port` (HTTPS and any TLS): the host from the request line is checked against
//!   the [`DomainAllowList`], then bytes are relayed both ways. No TLS interception.
//! - plain HTTP with an absolute URI (`GET http://host/path`): the host comes from the URI, the
//!   `Host` header is rewritten to match, proxy headers are dropped, one request per connection,
//!   bodies limited to [`ProxyOptions::max_body_bytes`] each way.
//!
//! A host that is allowed by name but resolves only to loopback, link-local or unspecified
//! addresses is refused (so an allowed name cannot be pointed at this machine's services);
//! write the address itself (`127.0.0.1`) or `localhost` in the list to allow that. Every
//! refusal is logged ([`EgressProxy::refused`]) and answered `403` with a body saying it was
//! blocked by the sandbox.

use std::collections::VecDeque;
use std::fmt::Write as _;
use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError, RwLock};
use std::time::Duration;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream};
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;

use crate::{DomainAllowList, SandboxError};

/// A running proxy.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProxyHandle {
    /// `http://127.0.0.1:<port>` on a port the OS chose; set as `HTTP_PROXY` and
    /// `HTTPS_PROXY` for sandboxed commands.
    pub url: String,
    /// The loopback port, which the sandbox profile lets commands connect to.
    pub port: u16,
    /// A Unix socket serving the same proxy (bubblewrap binds it into the sandbox, whose
    /// network namespace cannot reach the host's loopback). `None` when there is none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unix_socket: Option<PathBuf>,
}

/// Starts and stops the proxy. One proxy serves a whole session; its allow-list can change
/// when settings change.
#[async_trait]
pub trait EgressProxy: Send + Sync + 'static {
    /// Starts listening (idempotent: a running proxy returns its handle).
    async fn start(&self, allow: DomainAllowList) -> Result<ProxyHandle, SandboxError>;

    /// Replaces the allow-list of the running proxy; open tunnels are not cut.
    async fn update(&self, allow: DomainAllowList) -> Result<(), SandboxError>;

    /// Hosts it refused since it started, newest last (for "the sandbox blocked ..." prompts).
    fn refused(&self) -> Vec<String>;

    /// Stops listening and closes every connection.
    async fn stop(&self);
}

/// Settings of [`HttpEgressProxy`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProxyOptions {
    /// Largest plain-HTTP request or response body relayed (`[sandbox] proxy_max_body_bytes`).
    pub max_body_bytes: u64,
    /// Also listen on a Unix socket in this directory (created owner-only). Unix only.
    pub unix_socket_dir: Option<PathBuf>,
    /// How long connecting to the upstream host may take.
    pub connect_timeout: Duration,
    /// How many refused hosts are kept.
    pub refused_log: usize,
}

impl Default for ProxyOptions {
    fn default() -> Self {
        Self {
            max_body_bytes: 64 * 1024 * 1024,
            unix_socket_dir: None,
            connect_timeout: Duration::from_secs(10),
            refused_log: 256,
        }
    }
}

/// Largest request head (request line and headers).
const MAX_HEAD: usize = 64 * 1024;

struct Inner {
    allow: RwLock<DomainAllowList>,
    refused: Mutex<VecDeque<String>>,
    options: ProxyOptions,
}

impl Inner {
    fn allows(&self, host: &str) -> bool {
        self.allow
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .allows(host)
    }

    fn refuse(&self, host: &str) {
        let mut log = self.refused.lock().unwrap_or_else(PoisonError::into_inner);
        log.push_back(host.to_owned());
        while log.len() > self.options.refused_log.max(1) {
            log.pop_front();
        }
    }
}

struct Running {
    handle: ProxyHandle,
    cancel: CancellationToken,
    tracker: TaskTracker,
}

/// The real proxy.
pub struct HttpEgressProxy {
    inner: Arc<Inner>,
    running: tokio::sync::Mutex<Option<Running>>,
}

impl std::fmt::Debug for HttpEgressProxy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HttpEgressProxy").finish_non_exhaustive()
    }
}

impl HttpEgressProxy {
    /// A stopped proxy.
    #[must_use]
    pub fn new(options: ProxyOptions) -> Self {
        Self {
            inner: Arc::new(Inner {
                allow: RwLock::new(DomainAllowList::default()),
                refused: Mutex::new(VecDeque::new()),
                options,
            }),
            running: tokio::sync::Mutex::new(None),
        }
    }
}

#[async_trait]
impl EgressProxy for HttpEgressProxy {
    async fn start(&self, allow: DomainAllowList) -> Result<ProxyHandle, SandboxError> {
        let mut running = self.running.lock().await;
        *self
            .inner
            .allow
            .write()
            .unwrap_or_else(PoisonError::into_inner) = allow;
        if let Some(r) = running.as_ref() {
            return Ok(r.handle.clone());
        }
        let listener = TcpListener::bind(("127.0.0.1", 0))
            .await
            .map_err(|e| SandboxError::Io(format!("cannot start the egress proxy: {e}")))?;
        let port = listener
            .local_addr()
            .map_err(|e| SandboxError::Io(format!("egress proxy address: {e}")))?
            .port();
        let cancel = CancellationToken::new();
        let tracker = TaskTracker::new();
        let unix_socket = match &self.inner.options.unix_socket_dir {
            Some(dir) => Some(
                bind_unix(dir, port, &self.inner, &cancel, &tracker)
                    .map_err(|e| SandboxError::Io(format!("egress proxy socket: {e}")))?,
            ),
            None => None,
        };
        {
            let inner = Arc::clone(&self.inner);
            let cancel = cancel.clone();
            let conns = tracker.clone();
            tracker.spawn(async move {
                loop {
                    let accepted = tokio::select! {
                        () = cancel.cancelled() => break,
                        a = listener.accept() => a,
                    };
                    let Ok((stream, _)) = accepted else { continue };
                    let inner = Arc::clone(&inner);
                    let cancel = cancel.clone();
                    conns.spawn(async move {
                        tokio::select! {
                            () = cancel.cancelled() => {}
                            () = handle(stream, &inner) => {}
                        }
                    });
                }
            });
        }
        let handle = ProxyHandle {
            url: format!("http://127.0.0.1:{port}"),
            port,
            unix_socket,
        };
        *running = Some(Running {
            handle: handle.clone(),
            cancel,
            tracker,
        });
        Ok(handle)
    }

    async fn update(&self, allow: DomainAllowList) -> Result<(), SandboxError> {
        *self
            .inner
            .allow
            .write()
            .unwrap_or_else(PoisonError::into_inner) = allow;
        Ok(())
    }

    fn refused(&self) -> Vec<String> {
        self.inner
            .refused
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .cloned()
            .collect()
    }

    async fn stop(&self) {
        let running = self.running.lock().await.take();
        if let Some(r) = running {
            r.cancel.cancel();
            r.tracker.close();
            r.tracker.wait().await;
            if let Some(sock) = &r.handle.unix_socket {
                let _ = std::fs::remove_file(sock);
            }
        }
    }
}

#[cfg(unix)]
fn bind_unix(
    dir: &Path,
    port: u16,
    inner: &Arc<Inner>,
    cancel: &CancellationToken,
    tracker: &TaskTracker,
) -> std::io::Result<PathBuf> {
    use std::os::unix::fs::{DirBuilderExt as _, PermissionsExt as _};
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)?;
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    let path = dir.join(format!("proxy-{port}.sock"));
    let _ = std::fs::remove_file(&path);
    let listener = tokio::net::UnixListener::bind(&path)?;
    let inner = Arc::clone(inner);
    let cancel = cancel.clone();
    let conns = tracker.clone();
    tracker.spawn(async move {
        loop {
            let accepted = tokio::select! {
                () = cancel.cancelled() => break,
                a = listener.accept() => a,
            };
            let Ok((stream, _)) = accepted else { continue };
            let inner = Arc::clone(&inner);
            let cancel = cancel.clone();
            conns.spawn(async move {
                tokio::select! {
                    () = cancel.cancelled() => {}
                    () = handle(stream, &inner) => {}
                }
            });
        }
    });
    Ok(path)
}

#[cfg(not(unix))]
fn bind_unix(
    _dir: &Path,
    _port: u16,
    _inner: &Arc<Inner>,
    _cancel: &CancellationToken,
    _tracker: &TaskTracker,
) -> std::io::Result<PathBuf> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "Unix sockets for the proxy exist only on Unix",
    ))
}

/// A parsed request head.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RequestHead {
    /// Method.
    pub method: String,
    /// Request target as written.
    pub target: String,
    /// `HTTP/1.1` or `HTTP/1.0`.
    pub version: String,
    /// Headers in order.
    pub headers: Vec<(String, String)>,
}

impl RequestHead {
    /// The first value of header `name` (case-insensitive).
    #[must_use]
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

/// Parses a request head (without the final empty line).
pub fn parse_head(text: &str) -> Result<RequestHead, String> {
    let mut lines = text.split("\r\n");
    let line = lines.next().unwrap_or_default();
    let mut parts = line.split(' ');
    let (Some(method), Some(target), Some(version), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err("malformed request line".to_owned());
    };
    if method.is_empty() || target.is_empty() || !version.starts_with("HTTP/1.") {
        return Err("malformed request line".to_owned());
    }
    let mut headers = Vec::new();
    for l in lines {
        if l.is_empty() {
            continue;
        }
        let (k, v) = l
            .split_once(':')
            .ok_or_else(|| "malformed header".to_owned())?;
        if k.is_empty() || k.contains([' ', '\t']) {
            return Err("malformed header".to_owned());
        }
        headers.push((k.to_owned(), v.trim().to_owned()));
    }
    Ok(RequestHead {
        method: method.to_owned(),
        target: target.to_owned(),
        version: version.to_owned(),
        headers,
    })
}

/// Splits `host:port` (IPv6 in brackets). `default_port` applies when no port is written.
pub fn split_authority(authority: &str, default_port: Option<u16>) -> Option<(String, u16)> {
    let (host, port) = if let Some(rest) = authority.strip_prefix('[') {
        let (h, after) = rest.split_once(']')?;
        let port = match after.strip_prefix(':') {
            Some(p) => p.parse().ok()?,
            None if after.is_empty() => default_port?,
            None => return None,
        };
        (h.to_owned(), port)
    } else {
        match authority.rsplit_once(':') {
            Some((h, p)) if !h.contains(':') => (h.to_owned(), p.parse().ok()?),
            Some(_) => return None,
            None => (authority.to_owned(), default_port?),
        }
    };
    if host.is_empty() || host.contains(['/', '@', ' ']) || port == 0 {
        return None;
    }
    Some((host, port))
}

/// `http://authority/path` → `(authority, path)`.
pub fn split_absolute(target: &str) -> Option<(&str, &str)> {
    let rest = target
        .get(..7)
        .filter(|s| s.eq_ignore_ascii_case("http://"))
        .map(|_| &target[7..])?;
    let end = rest.find(['/', '?']).unwrap_or(rest.len());
    let (authority, path) = rest.split_at(end);
    if authority.is_empty() || authority.contains('@') {
        return None;
    }
    Some((authority, path))
}

/// Addresses that point at this machine or its link: loopback, unspecified, link-local.
#[must_use]
pub fn is_local(ip: IpAddr) -> bool {
    let ip = match ip {
        IpAddr::V6(v6) => v6.to_ipv4_mapped().map_or(IpAddr::V6(v6), IpAddr::V4),
        v4 @ IpAddr::V4(_) => v4,
    };
    match ip {
        IpAddr::V4(v4) => v4.is_loopback() || v4.is_unspecified() || v4.is_link_local(),
        IpAddr::V6(v6) => {
            v6.is_loopback() || v6.is_unspecified() || (v6.segments()[0] & 0xffc0) == 0xfe80
        }
    }
}

fn normalise_host(host: &str) -> String {
    host.trim_end_matches('.').to_ascii_lowercase()
}

/// Why a connection is not made.
enum Refusal {
    NotAllowed,
    Local,
    Unreachable(String),
}

async fn connect(inner: &Inner, host: &str, port: u16) -> Result<TcpStream, Refusal> {
    if !inner.allows(host) {
        return Err(Refusal::NotAllowed);
    }
    let h = normalise_host(host);
    let explicit = h == "localhost" || h.parse::<IpAddr>().is_ok();
    let addrs: Vec<SocketAddr> = match tokio::time::timeout(
        inner.options.connect_timeout,
        tokio::net::lookup_host((h.as_str(), port)),
    )
    .await
    {
        Ok(Ok(a)) => a.collect(),
        Ok(Err(e)) => return Err(Refusal::Unreachable(format!("cannot resolve {h}: {e}"))),
        Err(_) => return Err(Refusal::Unreachable(format!("resolving {h} timed out"))),
    };
    let usable: Vec<SocketAddr> = addrs
        .into_iter()
        .filter(|a| explicit || !is_local(a.ip()))
        .collect();
    if usable.is_empty() {
        return Err(Refusal::Local);
    }
    let mut last = String::new();
    for addr in usable {
        match tokio::time::timeout(inner.options.connect_timeout, TcpStream::connect(addr)).await {
            Ok(Ok(s)) => return Ok(s),
            Ok(Err(e)) => last = e.to_string(),
            Err(_) => "timed out".clone_into(&mut last),
        }
    }
    Err(Refusal::Unreachable(format!(
        "cannot connect to {h}:{port}: {last}"
    )))
}

async fn respond<S: AsyncWrite + Unpin>(stream: &mut S, status: &str, body: &str) {
    let blocked = if status.starts_with("403") {
        "X-Manthan-Sandbox: blocked\r\n"
    } else {
        ""
    };
    let msg = format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/plain; charset=utf-8\r\n{blocked}\
         Connection: close\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(msg.as_bytes()).await;
    let _ = stream.shutdown().await;
}

async fn refuse<S: AsyncWrite + Unpin>(stream: &mut S, inner: &Inner, host: &str, r: Refusal) {
    match r {
        Refusal::NotAllowed => {
            inner.refuse(host);
            respond(
                stream,
                "403 Forbidden",
                &format!(
                    "blocked by the sandbox: {host} is not in the allowed domains \
                     (sandbox.network.allowedDomains)\n"
                ),
            )
            .await;
        }
        Refusal::Local => {
            inner.refuse(host);
            respond(
                stream,
                "403 Forbidden",
                &format!(
                    "blocked by the sandbox: {host} resolves only to addresses on this machine\n"
                ),
            )
            .await;
        }
        Refusal::Unreachable(why) => respond(stream, "502 Bad Gateway", &format!("{why}\n")).await,
    }
}

/// Reads up to the end of the head; returns the head text and any bytes read after it.
async fn read_head<S: AsyncRead + Unpin>(
    stream: &mut S,
) -> Result<(String, Vec<u8>), &'static str> {
    let mut buf = Vec::with_capacity(4096);
    let mut chunk = [0u8; 4096];
    loop {
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            let rest = buf.split_off(pos + 4);
            buf.truncate(pos);
            let text = String::from_utf8(buf).map_err(|_| "400 Bad Request")?;
            return Ok((text, rest));
        }
        if buf.len() > MAX_HEAD {
            return Err("431 Request Header Fields Too Large");
        }
        let n = stream.read(&mut chunk).await.map_err(|_| "")?;
        if n == 0 {
            return Err("");
        }
        buf.extend_from_slice(&chunk[..n]);
    }
}

/// Serves one client connection.
async fn handle<S: AsyncRead + AsyncWrite + Unpin>(mut client: S, inner: &Inner) {
    let (text, rest) = match read_head(&mut client).await {
        Ok(v) => v,
        Err("") => return,
        Err(status) => {
            respond(
                &mut client,
                status,
                "the egress proxy could not read the request\n",
            )
            .await;
            return;
        }
    };
    let Ok(head) = parse_head(&text) else {
        respond(&mut client, "400 Bad Request", "malformed request\n").await;
        return;
    };
    if head.method.eq_ignore_ascii_case("CONNECT") {
        tunnel(client, inner, &head, rest).await;
    } else {
        forward(client, inner, &head, rest).await;
    }
}

async fn tunnel<S: AsyncRead + AsyncWrite + Unpin>(
    mut client: S,
    inner: &Inner,
    head: &RequestHead,
    rest: Vec<u8>,
) {
    let Some((host, port)) = split_authority(&head.target, None) else {
        respond(&mut client, "400 Bad Request", "CONNECT needs host:port\n").await;
        return;
    };
    let mut upstream = match connect(inner, &host, port).await {
        Ok(s) => s,
        Err(r) => return refuse(&mut client, inner, &host, r).await,
    };
    if client
        .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
        .await
        .is_err()
    {
        return;
    }
    if !rest.is_empty() && upstream.write_all(&rest).await.is_err() {
        return;
    }
    let _ = tokio::io::copy_bidirectional(&mut client, &mut upstream).await;
}

/// Headers never forwarded (hop-by-hop and proxy credentials).
const DROPPED: &[&str] = &[
    "proxy-connection",
    "proxy-authorization",
    "proxy-authenticate",
    "connection",
    "keep-alive",
    "te",
    "trailer",
    "upgrade",
    "host",
];

#[allow(clippy::too_many_lines)] // one request from head to the last relayed byte
async fn forward<S: AsyncRead + AsyncWrite + Unpin>(
    mut client: S,
    inner: &Inner,
    head: &RequestHead,
    rest: Vec<u8>,
) {
    let Some((authority, path)) = split_absolute(&head.target) else {
        respond(
            &mut client,
            "400 Bad Request",
            "the egress proxy relays absolute http:// URLs and CONNECT only\n",
        )
        .await;
        return;
    };
    let Some((host, port)) = split_authority(authority, Some(80)) else {
        respond(&mut client, "400 Bad Request", "invalid host in the URL\n").await;
        return;
    };
    let max = inner.options.max_body_bytes;
    let chunked = head
        .header("transfer-encoding")
        .is_some_and(|v| v.to_ascii_lowercase().contains("chunked"));
    let length: Option<u64> = if let Some(v) = head.header("content-length") {
        if let Ok(n) = v.parse() {
            Some(n)
        } else {
            respond(&mut client, "400 Bad Request", "invalid Content-Length\n").await;
            return;
        }
    } else {
        None
    };
    if chunked && length.is_some() {
        respond(
            &mut client,
            "400 Bad Request",
            "both Content-Length and chunked\n",
        )
        .await;
        return;
    }
    if length.is_some_and(|n| n > max) {
        respond(
            &mut client,
            "413 Content Too Large",
            &format!("the request body is larger than the proxy's limit of {max} bytes\n"),
        )
        .await;
        return;
    }
    let mut upstream = match connect(inner, &host, port).await {
        Ok(s) => s,
        Err(r) => return refuse(&mut client, inner, &host, r).await,
    };
    let named: Vec<String> = head
        .header("connection")
        .map(|v| {
            v.split(',')
                .map(|s| s.trim().to_ascii_lowercase())
                .collect()
        })
        .unwrap_or_default();
    let path = if path.is_empty() { "/" } else { path };
    let mut out = format!(
        "{} {} {}\r\nHost: {}\r\n",
        head.method, path, head.version, authority
    );
    for (k, v) in &head.headers {
        let lk = k.to_ascii_lowercase();
        if DROPPED.contains(&lk.as_str()) || named.contains(&lk) {
            continue;
        }
        let _ = write!(out, "{k}: {v}\r\n");
    }
    if chunked {
        out.push_str("Transfer-Encoding: chunked\r\n");
    }
    out.push_str("Connection: close\r\n\r\n");
    if upstream.write_all(out.as_bytes()).await.is_err() {
        return;
    }
    let mut body_in = PrefixReader::new(rest, &mut client);
    let sent = if chunked {
        copy_chunked(&mut body_in, &mut upstream, max).await
    } else {
        copy_exact(&mut body_in, &mut upstream, length.unwrap_or(0)).await
    };
    if let Err(e) = sent {
        drop(body_in);
        respond(&mut client, "413 Content Too Large", &format!("{e}\n")).await;
        return;
    }
    drop(body_in);
    // The response, verbatim, up to the limit (head included).
    let mut buf = vec![0u8; 16 * 1024];
    let mut total: u64 = 0;
    loop {
        let n = match upstream.read(&mut buf).await {
            Ok(0) | Err(_) => break,
            Ok(n) => n,
        };
        total += n as u64;
        if total > max.saturating_add(MAX_HEAD as u64) {
            break;
        }
        if client.write_all(&buf[..n]).await.is_err() {
            break;
        }
    }
    let _ = client.shutdown().await;
}

/// Reads `prefix` first, then `inner`.
struct PrefixReader<'a, R> {
    prefix: Vec<u8>,
    pos: usize,
    inner: &'a mut R,
}

impl<'a, R: AsyncRead + Unpin> PrefixReader<'a, R> {
    fn new(prefix: Vec<u8>, inner: &'a mut R) -> Self {
        Self {
            prefix,
            pos: 0,
            inner,
        }
    }

    async fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.pos < self.prefix.len() {
            let n = buf.len().min(self.prefix.len() - self.pos);
            buf[..n].copy_from_slice(&self.prefix[self.pos..self.pos + n]);
            self.pos += n;
            return Ok(n);
        }
        self.inner.read(buf).await
    }

    async fn read_line(&mut self, max: usize) -> std::io::Result<Vec<u8>> {
        let mut line = Vec::new();
        let mut b = [0u8; 1];
        loop {
            if self.read(&mut b).await? == 0 {
                return Err(std::io::ErrorKind::UnexpectedEof.into());
            }
            line.push(b[0]);
            if line.ends_with(b"\r\n") {
                return Ok(line);
            }
            if line.len() > max {
                return Err(std::io::ErrorKind::InvalidData.into());
            }
        }
    }
}

async fn copy_exact<R: AsyncRead + Unpin, W: AsyncWrite + Unpin>(
    from: &mut PrefixReader<'_, R>,
    to: &mut W,
    mut left: u64,
) -> Result<(), String> {
    let mut buf = vec![0u8; 16 * 1024];
    while left > 0 {
        let want = usize::try_from(left.min(buf.len() as u64)).unwrap_or(buf.len());
        let n = from
            .read(&mut buf[..want])
            .await
            .map_err(|e| format!("reading the request body: {e}"))?;
        if n == 0 {
            return Err("the request body ended early".to_owned());
        }
        to.write_all(&buf[..n])
            .await
            .map_err(|e| format!("sending the request body: {e}"))?;
        left -= n as u64;
    }
    Ok(())
}

/// Relays a chunked body as is, counting its data against `max`.
async fn copy_chunked<R: AsyncRead + Unpin, W: AsyncWrite + Unpin>(
    from: &mut PrefixReader<'_, R>,
    to: &mut W,
    max: u64,
) -> Result<(), String> {
    let mut total: u64 = 0;
    loop {
        let line = from
            .read_line(1024)
            .await
            .map_err(|e| format!("reading a chunk: {e}"))?;
        let text = String::from_utf8_lossy(&line);
        let size_text = text.trim_end().split(';').next().unwrap_or_default().trim();
        let size =
            u64::from_str_radix(size_text, 16).map_err(|_| "invalid chunk size".to_owned())?;
        total = total.saturating_add(size);
        if total > max {
            return Err(format!(
                "the request body is larger than the proxy's limit of {max} bytes"
            ));
        }
        to.write_all(&line).await.map_err(|e| e.to_string())?;
        if size == 0 {
            // Trailers, then the empty line.
            loop {
                let l = from
                    .read_line(8192)
                    .await
                    .map_err(|e| format!("reading the trailers: {e}"))?;
                to.write_all(&l).await.map_err(|e| e.to_string())?;
                if l == b"\r\n" {
                    return Ok(());
                }
            }
        }
        copy_exact(from, to, size + 2).await?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn heads_parse() {
        let h = parse_head("GET http://a.org/x HTTP/1.1\r\nHost: a.org\r\nX-Y:  z ").unwrap();
        assert_eq!(h.method, "GET");
        assert_eq!(h.target, "http://a.org/x");
        assert_eq!(h.header("host"), Some("a.org"));
        assert_eq!(h.header("x-y"), Some("z"));
        assert!(parse_head("GET /x").is_err());
        assert!(parse_head("GET /x SPDY/3").is_err());
        assert!(parse_head("GET / HTTP/1.1 extra").is_err());
        assert!(parse_head("GET / HTTP/1.1\r\nbad header").is_err());
        assert!(parse_head("GET / HTTP/1.1\r\nbad name: v").is_err());
    }

    #[test]
    fn authorities_split() {
        assert_eq!(
            split_authority("a.org:443", None),
            Some(("a.org".into(), 443))
        );
        assert_eq!(
            split_authority("a.org", Some(80)),
            Some(("a.org".into(), 80))
        );
        assert_eq!(split_authority("a.org", None), None);
        assert_eq!(
            split_authority("[::1]:8080", None),
            Some(("::1".into(), 8080))
        );
        assert_eq!(split_authority("[::1]", Some(80)), Some(("::1".into(), 80)));
        assert_eq!(split_authority("[::1]x", Some(80)), None);
        assert_eq!(split_authority("::1:80", None), None);
        assert_eq!(split_authority("a.org:0", None), None);
        assert_eq!(split_authority("a.org:99999", None), None);
        assert_eq!(split_authority("u@a.org:80", None), None);
        assert_eq!(split_authority(":80", None), None);
    }

    #[test]
    fn absolute_urls_split() {
        assert_eq!(split_absolute("http://a.org/x?y"), Some(("a.org", "/x?y")));
        assert_eq!(split_absolute("HTTP://a.org"), Some(("a.org", "")));
        assert_eq!(split_absolute("http://a.org?q"), Some(("a.org", "?q")));
        assert_eq!(split_absolute("https://a.org/"), None);
        assert_eq!(split_absolute("/x"), None);
        assert_eq!(split_absolute("http://user@evil/"), None);
        assert_eq!(split_absolute("http:///x"), None);
    }

    #[test]
    fn local_addresses() {
        for a in [
            "127.0.0.1",
            "0.0.0.0",
            "169.254.169.254",
            "::1",
            "::",
            "fe80::1",
            "::ffff:127.0.0.1",
        ] {
            assert!(is_local(a.parse().unwrap()), "{a}");
        }
        for a in ["93.184.216.34", "10.0.0.1", "2606:4700::1"] {
            assert!(!is_local(a.parse().unwrap()), "{a}");
        }
    }
}
