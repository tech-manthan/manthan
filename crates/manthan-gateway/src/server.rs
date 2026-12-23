//! The main listener: TCP or (on Unix) a Unix socket, header and connection limits, HTTP/1 and h2c, the
//! [`Peer`] extension, and graceful shutdown (config.md § `[server]`, GAP-04, R4-5).

use std::io;
#[cfg(unix)]
use std::os::unix::fs::{FileTypeExt as _, PermissionsExt as _};
#[cfg(unix)]
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use hyper::body::Incoming;
use hyper_util::rt::{TokioExecutor, TokioIo, TokioTimer};
use hyper_util::server::conn::auto;
use hyper_util::service::TowerToHyperService;
use manthan_config::{BindAddr, ServerConfig};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpListener;
#[cfg(unix)]
use tokio::net::UnixListener;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;
use tower::ServiceExt as _;

use crate::client_ip::Peer;

/// Time the connections get after the streams' own `server.shutdown_grace` before they are cut.
const CLOSE_MARGIN: Duration = Duration::from_secs(2);

/// A bound main listener.
#[derive(Debug)]
pub enum Listener {
    /// `server.bind` is a socket address.
    Tcp(TcpListener),
    /// `server.bind = "unix:<path>"`; the path is removed when the listener is dropped.
    #[cfg(unix)]
    Unix(UnixListener, UnixPath),
}

/// The socket file of a Unix listener; removed on drop.
#[cfg(unix)]
#[derive(Debug)]
pub struct UnixPath(PathBuf);

#[cfg(unix)]
impl Drop for UnixPath {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

impl Listener {
    /// Binds `server.bind`. A Unix socket is created mode 0600 in a directory that only the owner
    /// can enter (created 0700 when missing; refused when others can enter it).
    ///
    /// # Errors
    /// The address is in use, or the socket directory is missing permissions or too open. On
    /// Windows a Unix socket is refused (config validation refuses it first).
    pub async fn bind(addr: &BindAddr) -> io::Result<Self> {
        match addr {
            BindAddr::Tcp(addr) => Ok(Self::Tcp(TcpListener::bind(addr).await?)),
            #[cfg(unix)]
            BindAddr::Unix(path) => bind_unix(path),
            #[cfg(not(unix))]
            BindAddr::Unix(_) => Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "server.bind = \"unix:<path>\" needs Unix sockets, which this OS does not offer",
            )),
        }
    }

    /// The bound TCP address, if this is TCP.
    #[must_use]
    pub fn local_addr(&self) -> Option<std::net::SocketAddr> {
        match self {
            Self::Tcp(l) => l.local_addr().ok(),
            #[cfg(unix)]
            Self::Unix(..) => None,
        }
    }
}

#[cfg(unix)]
fn bind_unix(path: &Path) -> io::Result<Listener> {
    let dir = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    if !dir.exists() {
        manthan_os::fs::create_private_dir_all(dir)?;
    }
    let mode = std::fs::metadata(dir)?.permissions().mode();
    if mode & 0o077 != 0 {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!(
                "the socket directory {} must be accessible only by its owner (mode {:o}); \
                 run `chmod 700` on it",
                dir.display(),
                mode & 0o777
            ),
        ));
    }
    // A socket left by a killed server; never remove anything else.
    if let Ok(meta) = std::fs::symlink_metadata(path) {
        if meta.file_type().is_socket() {
            std::fs::remove_file(path)?;
        } else {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                format!("{} exists and is not a socket", path.display()),
            ));
        }
    }
    let listener = UnixListener::bind(path)?;
    let guard = UnixPath(path.to_path_buf());
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    Ok(Listener::Unix(listener, guard))
}

/// Listener settings from `[server]`.
#[derive(Debug, Clone)]
pub struct ServeOptions {
    /// `server.header_read_timeout`: also the time a new connection has to start its first
    /// request (covers the HTTP/2 preface).
    pub header_read_timeout: Duration,
    /// `server.max_connections`; more are closed at accept.
    pub max_connections: usize,
    /// `server.http2`.
    pub http2: bool,
    /// `server.http2_max_concurrent_streams`.
    pub http2_max_concurrent_streams: u32,
    /// `server.shutdown_grace`.
    pub grace: Duration,
}

impl ServeOptions {
    /// The options of a configuration.
    #[must_use]
    pub fn from_config(server: &ServerConfig) -> Self {
        Self {
            header_read_timeout: server.header_read_timeout,
            max_connections: usize::try_from(server.max_connections).unwrap_or(usize::MAX),
            http2: server.http2,
            http2_max_concurrent_streams: server.http2_max_concurrent_streams,
            grace: server.shutdown_grace,
        }
    }

    fn builder(&self) -> auto::Builder<TokioExecutor> {
        let mut builder = auto::Builder::new(TokioExecutor::new());
        builder
            .http1()
            .timer(TokioTimer::new())
            .header_read_timeout(self.header_read_timeout)
            .max_buf_size(64 * 1024);
        builder
            .http2()
            .timer(TokioTimer::new())
            .max_concurrent_streams(self.http2_max_concurrent_streams)
            .keep_alive_interval(Some(Duration::from_secs(20)))
            .max_header_list_size(64 * 1024);
        if self.http2 {
            builder
        } else {
            builder.http1_only()
        }
    }
}

/// Serves `app` until `shutdown` is cancelled, then stops accepting, asks every connection to
/// close after its current requests, and returns when all are gone or `grace` (plus a small
/// margin) has passed. Streams end themselves within `grace` (they watch `AppState::shutdown`).
pub async fn serve(
    listener: Listener,
    app: axum::Router,
    options: ServeOptions,
    shutdown: CancellationToken,
) {
    let builder = Arc::new(options.builder());
    let slots = Arc::new(Semaphore::new(options.max_connections.max(1)));
    let tracker = TaskTracker::new();
    let hard = CancellationToken::new();
    let conn = Conn {
        builder,
        app,
        shutdown: shutdown.clone(),
        hard: hard.clone(),
        first_request: options.header_read_timeout,
    };
    loop {
        let accepted = tokio::select! {
            () = shutdown.cancelled() => break,
            accepted = accept(&listener) => accepted,
        };
        let (io, peer) = match accepted {
            Ok(accepted) => accepted,
            Err(error) => {
                tracing::warn!(%error, "cannot accept a connection");
                // Usually out of file descriptors: do not spin.
                tokio::time::sleep(Duration::from_millis(100)).await;
                continue;
            }
        };
        let Ok(permit) = slots.clone().try_acquire_owned() else {
            tracing::debug!("connection refused: server.max_connections reached");
            drop(io);
            continue;
        };
        tracker.spawn(conn.clone().run(io, peer, permit));
    }
    drop(listener);
    tracker.close();
    if tokio::time::timeout(options.grace + CLOSE_MARGIN, tracker.wait())
        .await
        .is_err()
    {
        tracing::warn!("closing connections still open after server.shutdown_grace");
        hard.cancel();
        tracker.wait().await;
    }
}

/// An accepted stream of either kind.
enum Io {
    Tcp(tokio::net::TcpStream),
    #[cfg(unix)]
    Unix(tokio::net::UnixStream),
}

async fn accept(listener: &Listener) -> io::Result<(Io, Peer)> {
    match listener {
        Listener::Tcp(l) => {
            let (stream, addr) = l.accept().await?;
            let _ = stream.set_nodelay(true);
            Ok((Io::Tcp(stream), Peer::Tcp(addr)))
        }
        #[cfg(unix)]
        Listener::Unix(l, _) => {
            let (stream, _) = l.accept().await?;
            Ok((Io::Unix(stream), Peer::Unix))
        }
    }
}

#[derive(Clone)]
struct Conn {
    builder: Arc<auto::Builder<TokioExecutor>>,
    app: axum::Router,
    shutdown: CancellationToken,
    hard: CancellationToken,
    first_request: Duration,
}

impl Conn {
    async fn run(self, io: Io, peer: Peer, permit: OwnedSemaphorePermit) {
        match io {
            Io::Tcp(s) => self.drive(s, peer).await,
            #[cfg(unix)]
            Io::Unix(s) => self.drive(s, peer).await,
        }
        drop(permit);
    }

    async fn drive<S>(self, stream: S, peer: Peer)
    where
        S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    {
        let started = Arc::new(AtomicBool::new(false));
        let seen = started.clone();
        let app = self.app.clone();
        let service = tower::service_fn(move |mut req: http::Request<Incoming>| {
            seen.store(true, Ordering::Relaxed);
            req.extensions_mut().insert(peer);
            app.clone().oneshot(req)
        });
        let conn = self
            .builder
            .serve_connection(TokioIo::new(stream), TowerToHyperService::new(service));
        tokio::pin!(conn);
        let first = tokio::time::sleep(self.first_request);
        tokio::pin!(first);
        let (mut armed, mut draining) = (true, false);
        loop {
            tokio::select! {
                result = conn.as_mut() => {
                    if let Err(error) = result {
                        tracing::debug!(%error, "connection ended with an error");
                    }
                    return;
                }
                () = &mut first, if armed => {
                    if !started.load(Ordering::Relaxed) {
                        tracing::debug!("connection closed: no request within server.header_read_timeout");
                        return;
                    }
                    armed = false;
                }
                () = self.shutdown.cancelled(), if !draining => {
                    conn.as_mut().graceful_shutdown();
                    draining = true;
                }
                () = self.hard.cancelled() => return,
            }
        }
    }
}
