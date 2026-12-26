//! `manthan-server serve`: start everything, listen, and shut down in order.

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use manthan_backends::ModelManager as _;
use manthan_config::Loaded;
use manthan_flags::{EvalContext, Flags as _, FlagsExt as _};
use manthan_gateway::AppState;
use manthan_gateway::server::{Listener, ServeOptions, serve};
use manthan_telemetry::{Telemetry, serve_metrics};
use tokio::net::TcpListener;
use tokio::task::JoinHandle;

use crate::boot::{Core, CoreOptions, Error, Server, fail};

/// A started server.
pub struct Running {
    /// The main listener's TCP address (`None` for a Unix socket).
    pub addr: Option<SocketAddr>,
    /// The metrics listener's address, when it runs.
    pub metrics_addr: Option<SocketAddr>,
    /// What the handlers see.
    pub state: AppState,
    server: Server,
    listener: JoinHandle<()>,
    metrics: Option<JoinHandle<()>>,
}

/// Starts the server: services (telemetry is already up), the global metrics
/// recorder, the log-level watcher, the main listener and the metrics listener.
///
/// # Errors
/// Any startup failure.
pub async fn start(
    loaded: Loaded,
    env: BTreeMap<String, String>,
    telemetry: Option<Arc<Telemetry>>,
) -> Result<Running, Error> {
    for warning in &loaded.warnings {
        tracing::warn!(%warning, "configuration");
    }
    // Boxed: the start-up state is large and would grow every caller's future.
    let core = Box::pin(Core::start(
        loaded,
        env,
        CoreOptions {
            migrate: false,
            watch_flags: true,
        },
    ))
    .await?;
    // Before the router and backends, which emit through the global recorder.
    core.metrics.install();
    if let Some(telemetry) = telemetry {
        watch_log_level(&core, telemetry);
    }
    // Bind first: a taken port fails before any sidecar starts (L11).
    let config = core.loaded.config.clone();
    let listener = Listener::bind(&config.server.bind)
        .await
        .map_err(|e| fail(format!("server.bind: {e}")))?;
    let addr = listener.local_addr();
    let bind = config.telemetry.metrics.bind.trim();
    let metrics_tcp = if !bind.is_empty() && core.flags.ops_metrics_enabled(&EvalContext::default())
    {
        Some(
            TcpListener::bind(bind)
                .await
                .map_err(|e| fail(format!("telemetry.metrics.bind: {e}")))?,
        )
    } else {
        None
    };
    let server = Box::pin(Server::start(core)).await?;
    let state = server.state.clone();
    // Chat answers cut off by the last stop. Answers younger than the request time limit are
    // left alone: another server of a cluster may still be writing them.
    let limit = {
        use manthan_flags::FlagsExt as _;
        state
            .flags
            .limits_request_timeout(&manthan_flags::EvalContext::default())
    };
    match manthan_gateway::chat::stop_stale_streams(&state, limit).await {
        Ok(0) => {}
        Ok(n) => tracing::info!(
            stopped = n,
            "chat answers cut off by the last stop marked failed"
        ),
        Err(error) => tracing::warn!(%error, "could not mark cut-off chat answers"),
    }
    // Expired uploads, sign-in challenges and retention, on one replica at a time.
    crate::cluster::spawn_jobs(
        &state,
        &(server.core.leader.clone() as Arc<dyn manthan_db::LeaderElection>),
        config.cluster.leader_lease,
        config.cluster.job_interval,
    );

    let app = manthan_gateway::router(state.clone());
    let options = ServeOptions::from_config(&config.server);
    let listener = tokio::spawn(serve(listener, app, options, state.shutdown.clone()));

    let mut metrics = None;
    let mut metrics_addr = None;
    if let Some(tcp) = metrics_tcp {
        metrics_addr = tcp.local_addr().ok();
        let token = config.telemetry.metrics.token.clone();
        let stop = state.shutdown.clone();
        metrics = Some(tokio::spawn(serve_metrics(
            tcp,
            state.metrics.clone(),
            token,
            async move { stop.cancelled().await },
        )));
    }
    tracing::info!(
        public_url = %state.public_url,
        listen = ?addr,
        version = env!("CARGO_PKG_VERSION"),
        "manthan-server is ready"
    );
    Ok(Running {
        addr,
        metrics_addr,
        state,
        server,
        listener,
        metrics,
    })
}

/// `ops.log_level` is a flag: apply it now and whenever the flags change.
fn watch_log_level(core: &Core, telemetry: Arc<Telemetry>) {
    let flags = core.flags.clone();
    let mut changes = flags.subscribe();
    let mut current = flags.ops_log_level(&EvalContext::default());
    if let Err(error) = telemetry.set_log_level(&current) {
        tracing::warn!(%error, "ops.log_level");
    }
    tokio::spawn(async move {
        while changes.changed().await.is_ok() {
            let level = flags.ops_log_level(&EvalContext::default());
            if level != current {
                match telemetry.set_log_level(&level) {
                    Ok(()) => tracing::info!(%level, "log level changed"),
                    Err(error) => tracing::warn!(%error, "ops.log_level"),
                }
                current = level;
            }
        }
    });
}

impl Running {
    /// Graceful shutdown: readiness fails and new requests get 503 `shutting_down`; the listener
    /// stops accepting; streams get `server.shutdown_grace`; then sidecars stop, usage and mail
    /// are flushed and the database is closed, which together get another `shutdown_grace`:
    /// nothing waits longer, also not a hanging mail server.
    ///
    /// The future is boxed: it owns the whole server, config included, which is too large to
    /// keep on the caller's stack.
    pub fn shutdown(self) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>> {
        Box::pin(self.shutdown_now())
    }

    async fn shutdown_now(self) {
        tracing::info!("shutting down");
        let grace = self.state.config.server.shutdown_grace;
        self.state.shutdown.cancel();
        // The listener bounds itself by the grace (plus a little for closing connections).
        let _ = self.listener.await;
        let cleanup = tokio::time::Instant::now() + grace.max(Duration::from_secs(1));
        if let Some(metrics) = self.metrics {
            let _ = tokio::time::timeout(Duration::from_secs(2), metrics).await;
        }
        if tokio::time::timeout_at(cleanup, self.server.sidecars.shutdown())
            .await
            .is_err()
        {
            tracing::warn!("sidecars did not stop within the shutdown grace");
        }
        let left = cleanup.saturating_duration_since(tokio::time::Instant::now());
        self.server
            .core
            .finish_within(left.max(Duration::from_millis(500)))
            .await;
        tracing::info!("stopped");
    }
}

/// Resolves on SIGINT or SIGTERM; on Windows on Ctrl-C, Ctrl-Break, closing the console, logoff
/// or shutdown. (As a Windows service, the Service Control Manager's stop ends `serve` instead:
/// `crate::service`.)
///
/// # Errors
/// The signal handlers cannot be installed.
pub async fn signal() -> Result<(), Error> {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        let mut term = signal(SignalKind::terminate())?;
        let mut int = signal(SignalKind::interrupt())?;
        tokio::select! {
            _ = term.recv() => {}
            _ = int.recv() => {}
        }
    }
    #[cfg(windows)]
    {
        use tokio::signal::windows;
        let mut c = windows::ctrl_c()?;
        let mut brk = windows::ctrl_break()?;
        let mut close = windows::ctrl_close()?;
        let mut shutdown = windows::ctrl_shutdown()?;
        let mut logoff = windows::ctrl_logoff()?;
        tokio::select! {
            _ = c.recv() => {}
            _ = brk.recv() => {}
            _ = close.recv() => {}
            _ = shutdown.recv() => {}
            _ = logoff.recv() => {}
        }
    }
    #[cfg(not(any(unix, windows)))]
    tokio::signal::ctrl_c().await?;
    Ok(())
}

/// Where `serve_until` writes the log.
#[derive(Debug, Clone)]
pub enum LogTo {
    /// stderr (`serve`).
    Stderr,
    /// Appended to a private file, `{data.dir}/manthan-server.log` when `None`: a Windows service
    /// has no stderr.
    File(Option<std::path::PathBuf>),
}

/// What a supervisor (the Windows Service Control Manager) is told while `serve_until` runs.
pub trait Lifecycle {
    /// The server listens. `stop_within` is the longest a later shutdown can take.
    fn ready(&self, stop_within: Duration) {
        let _ = stop_within;
    }
    /// `stop` resolved; the graceful shutdown starts and takes at most `stop_within`.
    fn stopping(&self, stop_within: Duration) {
        let _ = stop_within;
    }
}

/// No supervisor.
impl Lifecycle for () {}

/// The longest [`Running::shutdown`] takes: the streams' grace, the same again for the cleanup,
/// and a margin.
#[must_use]
pub fn stop_within(grace: Duration) -> Duration {
    grace.max(Duration::from_secs(1)) * 2 + Duration::from_secs(10)
}

/// `serve` from start to end: loads the config, starts telemetry and the server, waits for `stop`,
/// then shuts down gracefully.
///
/// # Errors
/// The config, the log file, startup, or `stop` failed.
pub async fn serve_until(
    path: Option<std::path::PathBuf>,
    args: crate::cli::ServeArgs,
    log: LogTo,
    stop: impl Future<Output = Result<(), Error>>,
    lifecycle: &dyn Lifecycle,
) -> Result<(), Error> {
    let cli = crate::overrides(
        args.bind,
        args.public_url,
        args.db.database_url,
        args.log_format.map(crate::cli::LogFormatArg::as_str),
    );
    let (loaded, env) = crate::load(path, cli)?;
    // First of all; the level becomes the flag `ops.log_level` once flags load.
    let telemetry = Arc::new(match log {
        LogTo::Stderr => Telemetry::init(&loaded.config.telemetry, "info")?,
        LogTo::File(file) => {
            let file = file.unwrap_or_else(|| loaded.config.data.dir.join("manthan-server.log"));
            if let Some(dir) = file.parent().filter(|d| !d.as_os_str().is_empty()) {
                manthan_os::fs::create_private_dir_all(dir)
                    .map_err(|e| fail(format!("log directory {}: {e}", dir.display())))?;
            }
            let mut options = std::fs::OpenOptions::new();
            let writer = manthan_os::fs::open_private(options.append(true).create(true), &file)
                .map_err(|e| fail(format!("log file {}: {e}", file.display())))?;
            Telemetry::init_with_writer(&loaded.config.telemetry, "info", Arc::new(writer))?
        }
    });
    let within = stop_within(loaded.config.server.shutdown_grace);
    let running = match start(loaded, env, Some(telemetry.clone())).await {
        Ok(running) => running,
        Err(error) => {
            tracing::error!(%error, "startup failed");
            telemetry.shutdown(Duration::from_secs(2)).await;
            return Err(error);
        }
    };
    lifecycle.ready(within);
    let stopped = stop.await;
    lifecycle.stopping(within);
    running.shutdown().await;
    telemetry.shutdown(Duration::from_secs(5)).await;
    stopped
}
