//! A small Valkey (and Redis) client: RESP2 over TCP or TLS, one pipelined connection for
//! commands and one for pub/sub, both reconnecting.
//!
//! Only what cluster mode needs: commands with bulk-string arguments (`EVAL` included), and
//! subscriptions to a few channels. Every command has a timeout; a failed connection is dropped
//! and the next command opens a new one, so an outage costs one timeout per call and recovers on
//! its own.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use bytes::{Buf as _, BytesMut};
use manthan_config::Secret;
use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _};
use tokio::net::TcpStream;
use tokio::sync::{broadcast, mpsc, oneshot};
use tokio_util::sync::CancellationToken;
use url::Url;

/// Why a command failed. Never contains the password.
#[derive(thiserror::Error, Debug, Clone, PartialEq, Eq)]
pub enum ValkeyError {
    /// The URL is not `redis://`, `rediss://`, `valkey://` or `valkeys://`, or has no host.
    #[error("cluster.valkey_url: {0}")]
    Url(&'static str),
    /// Connecting, TLS, or the connection broke.
    #[error("valkey: {0}")]
    Io(String),
    /// No answer within `cluster.valkey_timeout`.
    #[error("valkey: no answer in time")]
    Timeout,
    /// The server answered with an error (`-ERR ...`).
    #[error("valkey: {0}")]
    Server(String),
    /// An answer of an unexpected shape.
    #[error("valkey: unexpected answer")]
    Protocol,
}

/// One RESP2 reply.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Reply {
    /// `$-1` or `*-1`.
    Nil,
    /// `+OK`.
    Status(String),
    /// `:42`.
    Int(i64),
    /// `$3\r\nabc`.
    Bulk(Vec<u8>),
    /// `*2 ...`.
    Array(Vec<Reply>),
    /// `-ERR ...`: kept as a value so a script's error does not break the connection.
    Error(String),
}

impl Reply {
    /// An integer reply, or a bulk string that holds one.
    ///
    /// # Errors
    /// Another shape.
    pub fn int(&self) -> Result<i64, ValkeyError> {
        match self {
            Self::Int(n) => Ok(*n),
            Self::Bulk(b) => std::str::from_utf8(b)
                .ok()
                .and_then(|s| s.parse().ok())
                .ok_or(ValkeyError::Protocol),
            Self::Nil => Ok(0),
            Self::Error(e) => Err(ValkeyError::Server(e.clone())),
            _ => Err(ValkeyError::Protocol),
        }
    }

    /// A bulk or status reply as text; `None` for nil.
    ///
    /// # Errors
    /// Another shape or not UTF-8.
    pub fn text(&self) -> Result<Option<String>, ValkeyError> {
        match self {
            Self::Nil => Ok(None),
            Self::Status(s) => Ok(Some(s.clone())),
            Self::Bulk(b) => String::from_utf8(b.clone())
                .map(Some)
                .map_err(|_| ValkeyError::Protocol),
            Self::Int(n) => Ok(Some(n.to_string())),
            Self::Error(e) => Err(ValkeyError::Server(e.clone())),
            Self::Array(_) => Err(ValkeyError::Protocol),
        }
    }

    fn into_result(self) -> Result<Self, ValkeyError> {
        match self {
            Self::Error(e) => Err(ValkeyError::Server(e)),
            other => Ok(other),
        }
    }
}

/// Where to connect, from `cluster.valkey_url`.
#[derive(Clone)]
struct Target {
    host: String,
    port: u16,
    tls: bool,
    username: Option<String>,
    password: Option<Secret<String>>,
    db: u32,
}

impl Target {
    fn parse(url: &str) -> Result<Self, ValkeyError> {
        let url = Url::parse(url).map_err(|_| ValkeyError::Url("not a URL"))?;
        let tls = match url.scheme() {
            "redis" | "valkey" => false,
            "rediss" | "valkeys" => true,
            _ => return Err(ValkeyError::Url("unknown scheme")),
        };
        let host = url.host_str().ok_or(ValkeyError::Url("no host"))?;
        let host = host
            .trim_start_matches('[')
            .trim_end_matches(']')
            .to_owned();
        let decode = |s: &str| {
            percent_decode(s).ok_or(ValkeyError::Url("bad percent-encoding in the user info"))
        };
        let username = Some(url.username())
            .filter(|u| !u.is_empty())
            .map(decode)
            .transpose()?;
        let password = url.password().map(decode).transpose()?.map(Secret::new);
        let db = match url.path().trim_matches('/') {
            "" => 0,
            n => n
                .parse()
                .map_err(|_| ValkeyError::Url("the path must be a database number"))?,
        };
        Ok(Self {
            host,
            port: url.port().unwrap_or(6379),
            tls,
            username,
            password,
            db,
        })
    }
}

fn percent_decode(s: &str) -> Option<String> {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = std::str::from_utf8(bytes.get(i + 1..i + 3)?).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

trait Stream: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Stream for T {}

async fn open(target: &Target, timeout: Duration) -> Result<Box<dyn Stream>, ValkeyError> {
    let io = |e: std::io::Error| ValkeyError::Io(e.kind().to_string());
    let connect = TcpStream::connect((target.host.as_str(), target.port));
    let tcp = tokio::time::timeout(timeout, connect)
        .await
        .map_err(|_| ValkeyError::Timeout)?
        .map_err(io)?;
    tcp.set_nodelay(true).map_err(io)?;
    if !target.tls {
        return Ok(Box::new(tcp));
    }
    let config = <rustls::ClientConfig as rustls_platform_verifier::ConfigVerifierExt>::with_platform_verifier()
        .map_err(|e| ValkeyError::Io(format!("TLS set-up: {e}")))?;
    let name = rustls::pki_types::ServerName::try_from(target.host.clone())
        .map_err(|_| ValkeyError::Url("the host is not a valid TLS name"))?;
    let connector = tokio_rustls::TlsConnector::from(Arc::new(config));
    let tls = tokio::time::timeout(timeout, connector.connect(name, tcp))
        .await
        .map_err(|_| ValkeyError::Timeout)?
        .map_err(|e| ValkeyError::Io(format!("TLS: {e}")))?;
    Ok(Box::new(tls))
}

/// `*N\r\n$len\r\narg\r\n...`.
pub(crate) fn encode(args: &[&[u8]], out: &mut Vec<u8>) {
    out.extend_from_slice(format!("*{}\r\n", args.len()).as_bytes());
    for arg in args {
        out.extend_from_slice(format!("${}\r\n", arg.len()).as_bytes());
        out.extend_from_slice(arg);
        out.extend_from_slice(b"\r\n");
    }
}

/// Largest bulk string or array accepted from the server.
const MAX_LEN: usize = 64 * 1024 * 1024;

/// Parses one reply from the front of `buf`: `Ok(None)` if it is not complete yet.
pub(crate) fn parse(buf: &[u8]) -> Result<Option<(Reply, usize)>, ValkeyError> {
    fn line(buf: &[u8], from: usize) -> Option<(&[u8], usize)> {
        let rest = buf.get(from..)?;
        let end = rest.windows(2).position(|w| w == b"\r\n")?;
        Some((&rest[..end], from + end + 2))
    }
    fn number(bytes: &[u8]) -> Result<i64, ValkeyError> {
        std::str::from_utf8(bytes)
            .ok()
            .and_then(|s| s.parse().ok())
            .ok_or(ValkeyError::Protocol)
    }
    fn at(buf: &[u8], pos: usize) -> Result<Option<(Reply, usize)>, ValkeyError> {
        let Some(&kind) = buf.get(pos) else {
            return Ok(None);
        };
        let Some((head, next)) = line(buf, pos + 1) else {
            return Ok(None);
        };
        let text = || String::from_utf8_lossy(head).into_owned();
        Ok(Some(match kind {
            b'+' => (Reply::Status(text()), next),
            b'-' => (Reply::Error(text()), next),
            b':' => (Reply::Int(number(head)?), next),
            b'$' => {
                let len = number(head)?;
                if len < 0 {
                    return Ok(Some((Reply::Nil, next)));
                }
                let len = usize::try_from(len).map_err(|_| ValkeyError::Protocol)?;
                if len > MAX_LEN {
                    return Err(ValkeyError::Protocol);
                }
                let end = next + len;
                if buf.len() < end + 2 {
                    return Ok(None);
                }
                (Reply::Bulk(buf[next..end].to_vec()), end + 2)
            }
            b'*' => {
                let len = number(head)?;
                if len < 0 {
                    return Ok(Some((Reply::Nil, next)));
                }
                let len = usize::try_from(len).map_err(|_| ValkeyError::Protocol)?;
                if len > MAX_LEN {
                    return Err(ValkeyError::Protocol);
                }
                let mut items = Vec::with_capacity(len.min(1024));
                let mut pos = next;
                for _ in 0..len {
                    let Some((item, after)) = at(buf, pos)? else {
                        return Ok(None);
                    };
                    items.push(item);
                    pos = after;
                }
                (Reply::Array(items), pos)
            }
            _ => return Err(ValkeyError::Protocol),
        }))
    }
    at(buf, 0)
}

/// Reads one reply, buffering what follows it.
async fn read_reply(
    reader: &mut (impl AsyncRead + Unpin),
    buf: &mut BytesMut,
) -> Result<Reply, ValkeyError> {
    loop {
        if let Some((reply, used)) = parse(buf)? {
            buf.advance(used);
            return Ok(reply);
        }
        let n = reader
            .read_buf(buf)
            .await
            .map_err(|e| ValkeyError::Io(e.kind().to_string()))?;
        if n == 0 {
            return Err(ValkeyError::Io("connection closed".into()));
        }
    }
}

/// `AUTH` and `SELECT` on a new connection.
async fn handshake(stream: &mut Box<dyn Stream>, target: &Target) -> Result<(), ValkeyError> {
    let mut out = Vec::new();
    let mut expected = 0;
    if let Some(password) = &target.password {
        let password = password.expose().as_bytes();
        match &target.username {
            Some(user) => encode(&[b"AUTH", user.as_bytes(), password], &mut out),
            None => encode(&[b"AUTH", password], &mut out),
        }
        expected += 1;
    }
    if target.db != 0 {
        encode(&[b"SELECT", target.db.to_string().as_bytes()], &mut out);
        expected += 1;
    }
    encode(&[b"CLIENT", b"SETNAME", b"manthan-server"], &mut out);
    expected += 1;
    stream
        .write_all(&out)
        .await
        .map_err(|e| ValkeyError::Io(e.kind().to_string()))?;
    let mut buf = BytesMut::new();
    for _ in 0..expected {
        match read_reply(stream, &mut buf).await? {
            Reply::Error(e) if e.starts_with("WRONGPASS") || e.starts_with("NOAUTH") => {
                return Err(ValkeyError::Server("authentication failed".into()));
            }
            Reply::Error(e) => return Err(ValkeyError::Server(e)),
            _ => {}
        }
    }
    Ok(())
}

type Pending = oneshot::Sender<Result<Reply, ValkeyError>>;

/// A live command connection: requests go to its task, answers come back in order.
struct Conn {
    requests: mpsc::Sender<(Vec<u8>, Pending)>,
}

impl Conn {
    async fn start(target: &Target, timeout: Duration) -> Result<Self, ValkeyError> {
        let mut stream = open(target, timeout).await?;
        tokio::time::timeout(timeout, handshake(&mut stream, target))
            .await
            .map_err(|_| ValkeyError::Timeout)??;
        let (requests, rx) = mpsc::channel(1024);
        tokio::spawn(run_conn(stream, rx));
        Ok(Self { requests })
    }
}

/// Writes requests as they come and hands replies to the oldest waiting request.
async fn run_conn(stream: Box<dyn Stream>, mut requests: mpsc::Receiver<(Vec<u8>, Pending)>) {
    let (mut reader, mut writer) = tokio::io::split(stream);
    let mut waiting: VecDeque<Pending> = VecDeque::new();
    let mut buf = BytesMut::with_capacity(16 * 1024);
    let failure = loop {
        tokio::select! {
            request = requests.recv() => {
                let Some((bytes, pending)) = request else { break None };
                if let Err(e) = writer.write_all(&bytes).await {
                    let _ = pending.send(Err(ValkeyError::Io(e.kind().to_string())));
                    break Some(ValkeyError::Io(e.kind().to_string()));
                }
                waiting.push_back(pending);
            }
            read = reader.read_buf(&mut buf) => {
                match read {
                    Ok(0) => break Some(ValkeyError::Io("connection closed".into())),
                    Err(e) => break Some(ValkeyError::Io(e.kind().to_string())),
                    Ok(_) => {}
                }
                loop {
                    match parse(&buf) {
                        Ok(Some((reply, used))) => {
                            buf.advance(used);
                            // A request whose caller timed out is still in line; its answer
                            // goes nowhere.
                            if let Some(pending) = waiting.pop_front() {
                                let _ = pending.send(Ok(reply));
                            }
                        }
                        Ok(None) => break,
                        Err(e) => {
                            for pending in waiting.drain(..) {
                                let _ = pending.send(Err(e.clone()));
                            }
                            return;
                        }
                    }
                }
            }
        }
    };
    if let Some(error) = failure {
        for pending in waiting.drain(..) {
            let _ = pending.send(Err(error.clone()));
        }
    }
}

/// A Valkey client: commands and subscriptions. Clones share one connection.
#[derive(Clone)]
pub struct Valkey {
    inner: Arc<Inner>,
}

struct Inner {
    target: Target,
    timeout: Duration,
    prefix: String,
    conn: tokio::sync::Mutex<Option<Conn>>,
}

impl std::fmt::Debug for Valkey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Valkey")
            .field("host", &self.inner.target.host)
            .field("port", &self.inner.target.port)
            .field("tls", &self.inner.target.tls)
            .finish_non_exhaustive()
    }
}

impl Valkey {
    /// A client for `url`; connects on first use. `prefix` goes before every key and channel.
    ///
    /// # Errors
    /// A malformed URL.
    pub fn new(url: &Secret<String>, prefix: &str, timeout: Duration) -> Result<Self, ValkeyError> {
        Ok(Self {
            inner: Arc::new(Inner {
                target: Target::parse(url.expose())?,
                timeout,
                prefix: prefix.to_owned(),
                conn: tokio::sync::Mutex::new(None),
            }),
        })
    }

    /// `prefix + name`.
    #[must_use]
    pub fn key(&self, name: &str) -> String {
        format!("{}{name}", self.inner.prefix)
    }

    /// The command and subscription timeout.
    #[must_use]
    pub fn timeout(&self) -> Duration {
        self.inner.timeout
    }

    /// Runs one command. An error reply is `Err(Server)`.
    ///
    /// # Errors
    /// No connection, a timeout, or an error reply.
    pub async fn cmd(&self, args: &[&[u8]]) -> Result<Reply, ValkeyError> {
        let mut bytes = Vec::new();
        encode(args, &mut bytes);
        let timeout = self.inner.timeout;
        let answer = tokio::time::timeout(timeout, self.send(bytes)).await;
        if let Ok(result) = answer {
            result?.into_result()
        } else {
            // A server that stopped answering: start over on the next call.
            *self.inner.conn.lock().await = None;
            Err(ValkeyError::Timeout)
        }
    }

    async fn send(&self, bytes: Vec<u8>) -> Result<Reply, ValkeyError> {
        let (pending, answer) = oneshot::channel();
        {
            let mut conn = self.inner.conn.lock().await;
            let live = conn.as_ref().is_some_and(|c| !c.requests.is_closed());
            if !live {
                *conn = Some(Conn::start(&self.inner.target, self.inner.timeout).await?);
            }
            let Some(c) = conn.as_ref() else {
                return Err(ValkeyError::Io("not connected".into()));
            };
            if c.requests.send((bytes, pending)).await.is_err() {
                *conn = None;
                return Err(ValkeyError::Io("connection closed".into()));
            }
        }
        answer
            .await
            .map_err(|_| ValkeyError::Io("connection closed".into()))?
    }

    /// `PING`.
    ///
    /// # Errors
    /// As [`Self::cmd`].
    pub async fn ping(&self) -> Result<(), ValkeyError> {
        match self.cmd(&[b"PING"]).await? {
            Reply::Status(s) if s == "PONG" => Ok(()),
            _ => Err(ValkeyError::Protocol),
        }
    }

    /// `EVAL script numkeys keys... args...`.
    ///
    /// # Errors
    /// As [`Self::cmd`]; a script error is `Err(Server)`.
    pub async fn eval(
        &self,
        script: &str,
        keys: &[&str],
        args: &[&[u8]],
    ) -> Result<Reply, ValkeyError> {
        let numkeys = keys.len().to_string();
        let mut all: Vec<&[u8]> = vec![b"EVAL", script.as_bytes(), numkeys.as_bytes()];
        all.extend(keys.iter().map(|k| k.as_bytes()));
        all.extend_from_slice(args);
        self.cmd(&all).await
    }

    /// `PUBLISH prefix+channel message`; how many subscribers got it.
    ///
    /// # Errors
    /// As [`Self::cmd`].
    pub async fn publish(&self, channel: &str, message: &[u8]) -> Result<i64, ValkeyError> {
        let channel = self.key(channel);
        self.cmd(&[b"PUBLISH", channel.as_bytes(), message])
            .await?
            .int()
    }

    /// Subscribes to `prefix+channel` for each channel, on a connection of its own that reconnects
    /// with a backoff until `stop`. Messages arrive on the returned [`Subscription`].
    #[must_use]
    pub fn subscribe(&self, channels: &[&str], stop: CancellationToken) -> Subscription {
        let (messages, _) = broadcast::channel(1024);
        let (reconnected, _) = broadcast::channel(16);
        let names: HashMap<Vec<u8>, String> = channels
            .iter()
            .map(|c| (self.key(c).into_bytes(), (*c).to_owned()))
            .collect();
        let subscription = Subscription {
            messages: messages.clone(),
            reconnected: reconnected.clone(),
            connected: Arc::new(Mutex::new(false)),
        };
        let connected = subscription.connected.clone();
        let target = self.inner.target.clone();
        let timeout = self.inner.timeout;
        tokio::spawn(async move {
            let mut backoff = Duration::from_millis(100);
            let mut first = true;
            while !stop.is_cancelled() {
                let session = listen(&target, timeout, &names, &messages, &connected, || {
                    if !first {
                        let _ = reconnected.send(());
                    }
                    first = false;
                });
                let result = tokio::select! {
                    () = stop.cancelled() => break,
                    result = session => result,
                };
                set(&connected, false);
                if let Err(error) = result {
                    tracing::warn!(%error, "valkey subscription lost; reconnecting");
                }
                tokio::select! {
                    () = stop.cancelled() => break,
                    () = tokio::time::sleep(backoff) => {}
                }
                backoff = (backoff * 2).min(Duration::from_secs(5));
            }
        });
        subscription
    }
}

fn set(flag: &Mutex<bool>, value: bool) {
    *flag.lock().unwrap_or_else(PoisonError::into_inner) = value;
}

/// One subscribed connection, until it breaks.
async fn listen(
    target: &Target,
    timeout: Duration,
    names: &HashMap<Vec<u8>, String>,
    messages: &broadcast::Sender<(String, Vec<u8>)>,
    connected: &Mutex<bool>,
    on_connect: impl FnOnce(),
) -> Result<(), ValkeyError> {
    let mut stream = open(target, timeout).await?;
    tokio::time::timeout(timeout, handshake(&mut stream, target))
        .await
        .map_err(|_| ValkeyError::Timeout)??;
    let mut args: Vec<&[u8]> = vec![b"SUBSCRIBE"];
    args.extend(names.keys().map(Vec::as_slice));
    let mut out = Vec::new();
    encode(&args, &mut out);
    stream
        .write_all(&out)
        .await
        .map_err(|e| ValkeyError::Io(e.kind().to_string()))?;
    let mut buf = BytesMut::new();
    let mut confirmed = 0;
    let mut on_connect = Some(on_connect);
    loop {
        let reply = read_reply(&mut stream, &mut buf).await?;
        let Reply::Array(items) = reply else {
            continue;
        };
        match items.as_slice() {
            [Reply::Bulk(kind), Reply::Bulk(_), Reply::Int(_)] if kind == b"subscribe" => {
                confirmed += 1;
                if confirmed == names.len() {
                    set(connected, true);
                    if let Some(f) = on_connect.take() {
                        f();
                    }
                }
            }
            [
                Reply::Bulk(kind),
                Reply::Bulk(channel),
                Reply::Bulk(payload),
            ] if kind == b"message" => {
                if let Some(name) = names.get(channel) {
                    let _ = messages.send((name.clone(), payload.clone()));
                }
            }
            _ => {}
        }
    }
}

/// Messages of [`Valkey::subscribe`]: `(channel without prefix, payload)`.
#[derive(Clone)]
pub struct Subscription {
    messages: broadcast::Sender<(String, Vec<u8>)>,
    reconnected: broadcast::Sender<()>,
    connected: Arc<Mutex<bool>>,
}

impl Subscription {
    /// Every message from now on.
    #[must_use]
    pub fn messages(&self) -> broadcast::Receiver<(String, Vec<u8>)> {
        self.messages.subscribe()
    }

    /// A signal after each reconnection: messages sent meanwhile were lost.
    #[must_use]
    pub fn reconnected(&self) -> broadcast::Receiver<()> {
        self.reconnected.subscribe()
    }

    /// Subscribed right now.
    #[must_use]
    pub fn is_connected(&self) -> bool {
        *self
            .connected
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replies_parse_whole_or_wait_for_more() {
        let full = b"*3\r\n$7\r\nmessage\r\n:-5\r\n*2\r\n+OK\r\n$-1\r\n";
        let (reply, used) = parse(full).unwrap().unwrap();
        assert_eq!(used, full.len());
        assert_eq!(
            reply,
            Reply::Array(vec![
                Reply::Bulk(b"message".to_vec()),
                Reply::Int(-5),
                Reply::Array(vec![Reply::Status("OK".into()), Reply::Nil]),
            ])
        );
        for cut in 0..full.len() {
            assert_eq!(parse(&full[..cut]).unwrap(), None, "cut at {cut}");
        }
        assert_eq!(
            parse(b"-ERR wrong\r\n").unwrap().unwrap().0,
            Reply::Error("ERR wrong".into())
        );
        assert!(parse(b"?x\r\n").is_err());
        assert!(parse(b"$99999999999\r\n").is_err());
    }

    #[test]
    fn commands_are_arrays_of_bulk_strings() {
        let mut out = Vec::new();
        encode(&[b"SET", b"k", b"a b"], &mut out);
        assert_eq!(out, b"*3\r\n$3\r\nSET\r\n$1\r\nk\r\n$3\r\na b\r\n");
    }

    #[test]
    fn urls_give_host_port_tls_user_password_and_database() {
        let t = Target::parse("rediss://app:p%40ss@cache.example:6380/2").unwrap();
        assert_eq!(
            (t.host.as_str(), t.port, t.tls, t.username.as_deref(), t.db),
            ("cache.example", 6380, true, Some("app"), 2)
        );
        assert_eq!(t.password.unwrap().expose(), "p@ss");
        let t = Target::parse("redis://:secret@127.0.0.1").unwrap();
        assert_eq!((t.port, t.tls, t.username), (6379, false, None));
        assert!(Target::parse("http://x").is_err());
        assert!(Target::parse("redis://x/abc").is_err());
        let error = Valkey::new(&Secret::new("redis://:pw@h/x".into()), "m:", Duration::ZERO)
            .unwrap_err()
            .to_string();
        assert!(!error.contains("pw"), "{error}");
    }
}
