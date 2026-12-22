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

/// Starts the server: services (row 61 a order: telemetry is already up), the global metrics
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
    let core = Core::start(
        loaded,
        env,
        CoreOptions {
            migrate: false,
            watch_flags: true,
        },
    )
    .await?;
    // Before the router and backends, which emit through the global recorder (row 61 a).
    core.metrics.install();
    if let Some(telemetry) = telemetry {
        watch_log_level(&core, telemetry);
    }
    let server = Server::start(core).await?;
    let state = server.state.clone();
    let config = state.config.clone();

    let listener = Listener::bind(&config.server.bind)
        .await
        .map_err(|e| fail(format!("server.bind: {e}")))?;
    let addr = listener.local_addr();
    let app = manthan_gateway::router(state.clone());
    let options = ServeOptions::from_config(&config.server);
    let listener = tokio::spawn(serve(listener, app, options, state.shutdown.clone()));

    let mut metrics = None;
    let mut metrics_addr = None;
    let bind = config.telemetry.metrics.bind.trim();
    if !bind.is_empty() && state.flags.ops_metrics_enabled(&EvalContext::default()) {
        let tcp = TcpListener::bind(bind)
            .await
            .map_err(|e| fail(format!("telemetry.metrics.bind: {e}")))?;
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

/// `ops.log_level` is a flag: apply it now and whenever the flags change (row 61 b).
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
    /// stops accepting; streams get `server.shutdown_grace`; then sidecars stop, mail and usage are
    /// flushed and the database is closed.
    pub async fn shutdown(self) {
        tracing::info!("shutting down");
        self.state.shutdown.cancel();
        let _ = self.listener.await;
        if let Some(metrics) = self.metrics {
            let _ = tokio::time::timeout(Duration::from_secs(2), metrics).await;
        }
        self.server.sidecars.shutdown().await;
        self.server.core.finish().await;
        tracing::info!("stopped");
    }
}

/// Resolves on SIGINT or SIGTERM.
///
/// # Errors
/// The signal handlers cannot be installed.
pub async fn signal() -> Result<(), Error> {
    use tokio::signal::unix::{SignalKind, signal};
    let mut term = signal(SignalKind::terminate())?;
    let mut int = signal(SignalKind::interrupt())?;
    tokio::select! {
        _ = term.recv() => {}
        _ = int.recv() => {}
    }
    Ok(())
}
