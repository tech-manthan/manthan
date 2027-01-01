//! Listeners: where `manthan app-server --listen <...>` takes connections from.
//!
//! - `stdio`: the parent process, one connection on standard input and output.
//! - `ws://127.0.0.1:<port>` (or `[::1]`, `localhost`; port `0` lets the OS pick): loopback
//!   WebSocket clients that send `Authorization: Bearer <token>`. The token is new at every
//!   start and is written to a private file (`<home>/run/app-server.token`, mode 0600).
//! - `unix:<path>`: a unix socket, mode 0600, in a directory only the user can open.
//! - `pipe:<name>`: on Windows, the named pipe `\\.\pipe\<name>`, whose DACL grants the
//!   current user alone, for local clients only; refused elsewhere.
//!
//! Every listener but stdio prints `{"listening": "<address>"}` once it accepts connections.

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::str::FromStr;

use async_trait::async_trait;
use axum::extract::State;
use axum::extract::ws::{Message as WsMessage, WebSocket, WebSocketUpgrade};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use futures::{SinkExt as _, StreamExt as _};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::jsonrpc::Message;
use crate::server::AppServer;
use crate::transport::{
    Connection, LineConnection, MAX_MESSAGE_BYTES, TransportError, parse_message,
};

/// Where to listen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Listen {
    /// Standard input and output.
    Stdio,
    /// A loopback WebSocket address.
    WebSocket(SocketAddr),
    /// A unix socket path.
    Unix(PathBuf),
    /// A Windows named pipe name (`\\.\pipe\<name>`).
    Pipe(String),
}

/// Why a listener could not start.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ListenError {
    /// The `--listen` value is not one of the forms.
    #[error("--listen {0}: use stdio, ws://127.0.0.1:<port>, unix:<path> or pipe:<name>")]
    BadAddress(String),
    /// A WebSocket address that is not loopback.
    #[error(
        "--listen {0}: the WebSocket listener binds to loopback only (127.0.0.1, [::1] or localhost)"
    )]
    NotLoopback(String),
    /// The socket's directory can be opened by other users.
    #[error("{0}: the socket's directory must be private to you (chmod 700)")]
    SharedDirectory(PathBuf),
    /// Another server answers on the socket path.
    #[error("{0}: another app-server is listening there")]
    InUse(PathBuf),
    /// Another process already has a pipe with this name.
    #[error("pipe:{0}: another process already has a pipe with this name")]
    PipeInUse(String),
    /// Not available on this OS (yet).
    #[error("{0}")]
    Unsupported(String),
    /// I/O.
    #[error("{context}: {source}")]
    Io {
        /// What was being done.
        context: String,
        /// The error.
        source: std::io::Error,
    },
}

fn io(context: impl Into<String>) -> impl FnOnce(std::io::Error) -> ListenError {
    let context = context.into();
    move |source| ListenError::Io { context, source }
}

impl FromStr for Listen {
    type Err = ListenError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        if text == "stdio" {
            return Ok(Self::Stdio);
        }
        if let Some(rest) = text.strip_prefix("ws://") {
            let rest = rest.strip_suffix('/').unwrap_or(rest);
            let (host, port) = rest
                .rsplit_once(':')
                .ok_or_else(|| ListenError::BadAddress(text.to_owned()))?;
            let port: u16 = port
                .parse()
                .map_err(|_| ListenError::BadAddress(text.to_owned()))?;
            let host = host.trim_start_matches('[').trim_end_matches(']');
            let ip: IpAddr = if host == "localhost" {
                IpAddr::V4(Ipv4Addr::LOCALHOST)
            } else {
                host.parse()
                    .map_err(|_| ListenError::BadAddress(text.to_owned()))?
            };
            if !ip.is_loopback() {
                return Err(ListenError::NotLoopback(text.to_owned()));
            }
            return Ok(Self::WebSocket(SocketAddr::new(ip, port)));
        }
        if let Some(path) = text.strip_prefix("unix:") {
            if path.is_empty() {
                return Err(ListenError::BadAddress(text.to_owned()));
            }
            return Ok(Self::Unix(PathBuf::from(path)));
        }
        if let Some(name) = text.strip_prefix("pipe:") {
            if !manthan_os::pipe::valid_pipe_name(name) {
                return Err(ListenError::BadAddress(text.to_owned()));
            }
            return Ok(Self::Pipe(name.to_owned()));
        }
        Err(ListenError::BadAddress(text.to_owned()))
    }
}

/// What the listeners need besides the server.
#[derive(Debug, Clone)]
pub struct ListenOptions {
    /// Where the WebSocket token is written (`<home>/run/app-server.token`).
    pub token_path: PathBuf,
    /// Cancelled to stop accepting and close every connection (Ctrl-C, SIGTERM).
    pub stop: CancellationToken,
}

/// Serves `listen` until stdio ends, or `options.stop` is cancelled for the other listeners.
/// `ready` gets the `{"listening": ...}` line once connections are accepted (not for stdio).
pub async fn serve(
    server: AppServer,
    listen: &Listen,
    options: &ListenOptions,
    ready: impl FnOnce(String) + Send,
) -> Result<(), ListenError> {
    match listen {
        Listen::Stdio => {
            tokio::select! {
                () = server.serve_connection(LineConnection::stdio()) => {}
                () = options.stop.cancelled() => server.close_all().await,
            }
            Ok(())
        }
        Listen::WebSocket(addr) => serve_websocket(server, *addr, options, ready).await,
        Listen::Unix(path) => serve_unix(server, path, options, ready).await,
        Listen::Pipe(name) => serve_pipe(server, name, options, ready).await,
    }
}

fn listening_line(address: &str) -> String {
    serde_json::json!({ "listening": address }).to_string()
}

/// A fresh bearer token: 32 random bytes as hex.
#[must_use]
pub fn new_token() -> String {
    use rand::Rng as _;
    let mut bytes = [0u8; 32];
    rand::rng().fill_bytes(&mut bytes);
    bytes.iter().fold(String::with_capacity(64), |mut out, b| {
        use std::fmt::Write as _;
        let _ = write!(out, "{b:02x}");
        out
    })
}

/// Writes `token` to `path` as a new private file (replacing an old one), in a private
/// directory.
pub fn write_token(path: &Path, token: &str) -> Result<(), ListenError> {
    if let Some(dir) = path.parent() {
        manthan_os::fs::create_private_dir_all(dir).map_err(io(dir.display().to_string()))?;
    }
    match std::fs::remove_file(path) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(io(path.display().to_string())(e)),
    }
    manthan_os::fs::write_new_private(path, token.as_bytes())
        .map_err(io(path.display().to_string()))
}

/// Whether the `Authorization` header carries `token`, compared in constant time.
#[must_use]
pub fn authorized(headers: &HeaderMap, token: &str) -> bool {
    use subtle::ConstantTimeEq as _;
    let Some(given) = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
    else {
        return false;
    };
    given.len() == token.len() && bool::from(given.as_bytes().ct_eq(token.as_bytes()))
}

#[derive(Clone)]
struct WsState {
    server: AppServer,
    token: std::sync::Arc<String>,
    stop: CancellationToken,
}

async fn upgrade(
    State(state): State<WsState>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Response {
    if !authorized(&headers, &state.token) {
        return (StatusCode::UNAUTHORIZED, "missing or wrong bearer token\n").into_response();
    }
    ws.max_message_size(MAX_MESSAGE_BYTES)
        .max_frame_size(MAX_MESSAGE_BYTES)
        .on_upgrade(move |socket| async move {
            tokio::select! {
                () = state.server.serve_connection(WsConnection::new(socket)) => {}
                () = state.stop.cancelled() => {}
            }
        })
        .into_response()
}

async fn serve_websocket(
    server: AppServer,
    addr: SocketAddr,
    options: &ListenOptions,
    ready: impl FnOnce(String) + Send,
) -> Result<(), ListenError> {
    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .map_err(io(format!("binding {addr}")))?;
    let local = listener
        .local_addr()
        .map_err(io("reading the bound address"))?;
    let token = new_token();
    write_token(&options.token_path, &token)?;
    let state = WsState {
        server: server.clone(),
        token: std::sync::Arc::new(token),
        stop: options.stop.clone(),
    };
    let app = axum::Router::new()
        .route("/", axum::routing::get(upgrade))
        .with_state(state);
    ready(listening_line(&format!("ws://{local}")));
    let stop = options.stop.clone();
    let result = axum::serve(listener, app)
        .with_graceful_shutdown(async move { stop.cancelled().await })
        .await
        .map_err(io("serving WebSocket connections"));
    server.close_all().await;
    let _ = std::fs::remove_file(&options.token_path);
    result
}

#[cfg(unix)]
async fn serve_unix(
    server: AppServer,
    path: &Path,
    options: &ListenOptions,
    ready: impl FnOnce(String) + Send,
) -> Result<(), ListenError> {
    let path = std::path::absolute(path).map_err(io(path.display().to_string()))?;
    prepare_socket_path(&path).await?;
    let listener =
        tokio::net::UnixListener::bind(&path).map_err(io(format!("binding {}", path.display())))?;
    manthan_os::fs::restrict_file(&path).map_err(io(path.display().to_string()))?;
    ready(listening_line(&format!("unix:{}", path.display())));
    let mut connections = tokio::task::JoinSet::new();
    let result = loop {
        tokio::select! {
            () = options.stop.cancelled() => break Ok(()),
            accepted = listener.accept() => match accepted {
                Ok((stream, _)) => {
                    let server = server.clone();
                    let (read, write) = stream.into_split();
                    connections.spawn(async move {
                        server.serve_connection(LineConnection::new(read, write)).await;
                    });
                }
                Err(e) => break Err(io("accepting a connection")(e)),
            },
            Some(_) = connections.join_next(), if !connections.is_empty() => {}
        }
    };
    connections.abort_all();
    server.close_all().await;
    let _ = std::fs::remove_file(&path);
    result
}

/// Makes sure the socket can be created at `path`: its directory exists and is private, and
/// nothing listens there (a socket left by a crash is removed).
#[cfg(unix)]
async fn prepare_socket_path(path: &Path) -> Result<(), ListenError> {
    let dir = path
        .parent()
        .ok_or_else(|| ListenError::BadAddress(format!("unix:{}", path.display())))?;
    if dir.exists() {
        let private = manthan_os::fs::is_private(dir).map_err(io(dir.display().to_string()))?;
        if !private {
            return Err(ListenError::SharedDirectory(dir.to_path_buf()));
        }
    } else {
        manthan_os::fs::create_private_dir_all(dir).map_err(io(dir.display().to_string()))?;
    }
    if path.exists() {
        if tokio::net::UnixStream::connect(path).await.is_ok() {
            return Err(ListenError::InUse(path.to_path_buf()));
        }
        std::fs::remove_file(path).map_err(io(path.display().to_string()))?;
    }
    Ok(())
}

#[cfg(not(unix))]
#[allow(clippy::unused_async)] // same signature as the Unix version, which awaits
async fn serve_unix(
    _server: AppServer,
    path: &Path,
    _options: &ListenOptions,
    _ready: impl FnOnce(String) + Send,
) -> Result<(), ListenError> {
    Err(ListenError::Unsupported(format!(
        "unix:{}: unix sockets are not available here; use pipe:<name> or stdio",
        path.display()
    )))
}

/// Serves the named pipe `\\.\pipe\<name>`: one instance waits for the next client while the
/// connected ones are served, each as a line connection like the unix socket.
#[cfg(windows)]
async fn serve_pipe(
    server: AppServer,
    name: &str,
    options: &ListenOptions,
    ready: impl FnOnce(String) + Send,
) -> Result<(), ListenError> {
    let path = manthan_os::pipe::pipe_path(name);
    let mut waiting = manthan_os::pipe::create_private_pipe(&path, true).map_err(|e| {
        if e.kind() == std::io::ErrorKind::PermissionDenied {
            ListenError::PipeInUse(name.to_owned())
        } else {
            io(format!("creating {path}"))(e)
        }
    })?;
    ready(listening_line(&format!("pipe:{name}")));
    let mut connections = tokio::task::JoinSet::new();
    let result = loop {
        tokio::select! {
            () = options.stop.cancelled() => break Ok(()),
            connected = waiting.connect() => {
                if let Err(e) = connected {
                    break Err(io("accepting a connection")(e));
                }
                // The next instance exists before this one is handed over, so a client never
                // finds the name missing.
                let next = match manthan_os::pipe::create_private_pipe(&path, false) {
                    Ok(next) => next,
                    Err(e) => break Err(io(format!("creating {path}"))(e)),
                };
                let stream = std::mem::replace(&mut waiting, next);
                let server = server.clone();
                let (read, write) = tokio::io::split(stream);
                connections.spawn(async move {
                    server.serve_connection(LineConnection::new(read, write)).await;
                });
            }
            Some(_) = connections.join_next(), if !connections.is_empty() => {}
        }
    };
    connections.abort_all();
    server.close_all().await;
    result
}

#[cfg(not(windows))]
#[allow(clippy::unused_async)] // same signature as the Windows version, which awaits
async fn serve_pipe(
    _server: AppServer,
    name: &str,
    _options: &ListenOptions,
    _ready: impl FnOnce(String) + Send,
) -> Result<(), ListenError> {
    Err(ListenError::Unsupported(format!(
        "pipe:{name}: named pipes are Windows only; use unix:<path>, ws://127.0.0.1:<port> or \
         stdio"
    )))
}

/// A WebSocket connection: one JSON-RPC message per text frame. A reader task hands frames
/// over, so `recv` is cancel-safe. A binary frame ends the connection.
pub struct WsConnection {
    incoming: mpsc::Receiver<Result<Message, TransportError>>,
    sink: futures::stream::SplitSink<WebSocket, WsMessage>,
    reader: tokio::task::JoinHandle<()>,
}

impl WsConnection {
    /// Wraps an upgraded socket.
    #[must_use]
    pub fn new(socket: WebSocket) -> Self {
        let (sink, mut stream) = socket.split();
        let (tx, incoming) = mpsc::channel(64);
        let reader = tokio::spawn(async move {
            while let Some(frame) = stream.next().await {
                let (item, end) = match frame {
                    Ok(WsMessage::Text(text)) => {
                        let parsed = parse_message(text.as_bytes());
                        let end = parsed.as_ref().is_err_and(|e| !e.recoverable());
                        (parsed, end)
                    }
                    Ok(WsMessage::Binary(_)) => (
                        Err(TransportError::Unsupported(
                            "binary frames are not part of the protocol".to_owned(),
                        )),
                        true,
                    ),
                    Ok(WsMessage::Close(_)) => break,
                    Ok(WsMessage::Ping(_) | WsMessage::Pong(_)) => continue,
                    Err(e) => (Err(TransportError::Io(std::io::Error::other(e))), true),
                };
                if tx.send(item).await.is_err() || end {
                    break;
                }
            }
        });
        Self {
            incoming,
            sink,
            reader,
        }
    }
}

impl Drop for WsConnection {
    fn drop(&mut self) {
        self.reader.abort();
    }
}

#[async_trait]
impl Connection for WsConnection {
    async fn recv(&mut self) -> Result<Message, TransportError> {
        self.incoming
            .recv()
            .await
            .unwrap_or(Err(TransportError::Closed))
    }

    async fn send(&mut self, message: &Message) -> Result<(), TransportError> {
        let text =
            serde_json::to_string(message).map_err(|e| TransportError::Parse(e.to_string()))?;
        self.sink
            .send(WsMessage::Text(text.into()))
            .await
            .map_err(|e| TransportError::Io(std::io::Error::other(e)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_listen_addresses() {
        assert_eq!("stdio".parse::<Listen>().unwrap(), Listen::Stdio);
        assert_eq!(
            "ws://127.0.0.1:0".parse::<Listen>().unwrap(),
            Listen::WebSocket("127.0.0.1:0".parse().unwrap())
        );
        assert_eq!(
            "ws://localhost:4000/".parse::<Listen>().unwrap(),
            Listen::WebSocket("127.0.0.1:4000".parse().unwrap())
        );
        assert_eq!(
            "ws://[::1]:9".parse::<Listen>().unwrap(),
            Listen::WebSocket("[::1]:9".parse().unwrap())
        );
        assert_eq!(
            "unix:/run/x.sock".parse::<Listen>().unwrap(),
            Listen::Unix("/run/x.sock".into())
        );
        assert_eq!(
            "pipe:manthan-1".parse::<Listen>().unwrap(),
            Listen::Pipe("manthan-1".into())
        );
        for bad in [
            "",
            "tcp://x",
            "ws://127.0.0.1",
            "ws://127.0.0.1:x",
            "unix:",
            "pipe:",
            "pipe:a/b",
            r"pipe:a\b",
            "pipe:a b",
            "pipe:..\\x",
        ] {
            assert!(
                matches!(bad.parse::<Listen>(), Err(ListenError::BadAddress(_))),
                "{bad}"
            );
        }
        for remote in ["ws://0.0.0.0:0", "ws://192.168.1.2:80", "ws://[::]:1"] {
            assert!(
                matches!(remote.parse::<Listen>(), Err(ListenError::NotLoopback(_))),
                "{remote}"
            );
        }
    }

    #[test]
    fn tokens_are_random_hex_and_checked_exactly() {
        let a = new_token();
        assert_eq!(a.len(), 64);
        assert!(a.chars().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(a, new_token());
        let mut headers = HeaderMap::new();
        assert!(!authorized(&headers, &a));
        headers.insert(
            header::AUTHORIZATION,
            format!("Bearer {a}").parse().unwrap(),
        );
        assert!(authorized(&headers, &a));
        headers.insert(
            header::AUTHORIZATION,
            format!("Bearer {a}x").parse().unwrap(),
        );
        assert!(!authorized(&headers, &a));
        headers.insert(header::AUTHORIZATION, format!("Basic {a}").parse().unwrap());
        assert!(!authorized(&headers, &a));
        headers.insert(header::AUTHORIZATION, "Bearer ".parse().unwrap());
        assert!(!authorized(&headers, &a));
    }

    #[cfg(unix)]
    #[test]
    fn the_token_file_is_private_and_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("run").join("app-server.token");
        write_token(&path, "one").unwrap();
        write_token(&path, "two").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "two");
        assert!(manthan_os::fs::is_private(&path).unwrap());
        assert!(manthan_os::fs::is_private(path.parent().unwrap()).unwrap());
    }
}
