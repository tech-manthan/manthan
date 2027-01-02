//! `manthan app-server`: the agent as a JSON-RPC server for editors, the web UI and the SDKs
//! (`docs/specs/app-server.md`). Off unless `[app_server] enabled = true`; the WebSocket and
//! local-socket listeners need their own switches too.
//!
//! stdout carries protocol messages only (stdio), or the one `{"listening": ...}` line (the
//! other listeners); logs go to stderr. Ctrl-C and SIGTERM stop the server: every thread is
//! closed and the process exits 0.

use std::sync::Arc;

use manthan_agent_core::config::AppServerConfig;
use manthan_app_server::listen::{self, Listen, ListenError, ListenOptions};
use manthan_app_server::methods::PeerInfo;
use manthan_app_server::{AppServer, AppServerDeps, ClientApprovals, Limits, ThreadDefaults};
use manthan_protocol::time::SystemClock;
use tokio_util::sync::CancellationToken;

use crate::CliError;
use crate::runtime::{Runtime, RuntimeSpec};

/// Where the WebSocket bearer token is written, below the Manthan home.
pub const TOKEN_FILE: [&str; 2] = ["run", "app-server.token"];

/// Checks that the switches in `[app_server]` allow listening on `listen`.
pub fn allowed(config: &AppServerConfig, listen: &Listen) -> Result<(), CliError> {
    if !config.enabled {
        return Err(CliError::Config(
            "the app-server is off: set `[app_server] enabled = true` in config.toml".into(),
        ));
    }
    match listen {
        Listen::WebSocket(_) if !config.websocket => Err(CliError::Config(
            "WebSocket listening is off: set `[app_server] websocket = true` in config.toml".into(),
        )),
        Listen::Unix(_) | Listen::Pipe(_) if !config.local_socket => Err(CliError::Config(
            "local sockets are off: set `[app_server] local_socket = true` in config.toml".into(),
        )),
        _ => Ok(()),
    }
}

/// Runs the server until stdin ends (stdio) or a stop signal arrives. Returns the exit code.
pub async fn run(spec: RuntimeSpec, listen: &str) -> Result<i32, CliError> {
    let listen: Listen = listen
        .parse()
        .map_err(|e: ListenError| CliError::Config(e.to_string()))?;
    allowed(&spec.config.app_server, &listen)?;
    let token_path = TOKEN_FILE
        .iter()
        .fold(spec.home.root().to_path_buf(), |p, part| p.join(part));
    spec.home.ensure()?;
    let runtime = Runtime::build(RuntimeSpec {
        approvals: Arc::new(ClientApprovals),
        ..spec
    })
    .await?;
    // Clients get `input_requested` and answer with `provide_input`.
    let mut runtime = runtime;
    runtime.agent = runtime.agent.with_input_requests();
    for warning in &runtime.warnings {
        tracing::warn!("{warning}");
    }
    let server = AppServer::new(AppServerDeps {
        defaults: ThreadDefaults {
            model: runtime.model.clone(),
            mode: runtime.permissions.mode(),
        },
        limits: Limits::from(&runtime.config.app_server),
        home: runtime.home.root().to_path_buf(),
        server_info: PeerInfo {
            name: "manthan".to_owned(),
            version: env!("CARGO_PKG_VERSION").to_owned(),
        },
        sessions: runtime.sessions.clone(),
        transcripts: runtime.transcripts.clone(),
        clock: Arc::new(SystemClock),
        agent: Arc::new(runtime.agent),
    });
    let stop = CancellationToken::new();
    let signals = tokio::spawn(stop_on_signal(stop.clone()));
    let options = ListenOptions { token_path, stop };
    let result = listen::serve(server, &listen, &options, |line| {
        use std::io::Write as _;
        let mut out = std::io::stdout().lock();
        let _ = writeln!(out, "{line}").and_then(|()| out.flush());
    })
    .await;
    signals.abort();
    result.map_err(|e| match e {
        ListenError::Io { .. } => CliError::Server(e.to_string()),
        other => CliError::Config(other.to_string()),
    })?;
    Ok(0)
}

/// Cancels `stop` on Ctrl-C or SIGTERM.
pub(crate) async fn stop_on_signal(stop: CancellationToken) {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        let Ok(mut term) = signal(SignalKind::terminate()) else {
            let _ = tokio::signal::ctrl_c().await;
            stop.cancel();
            return;
        };
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = term.recv() => {}
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
    stop.cancel();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_listener_has_its_switch() {
        let off = AppServerConfig::default();
        let stdio = Listen::Stdio;
        let ws: Listen = "ws://127.0.0.1:0".parse().unwrap();
        let unix = Listen::Unix("/tmp/x.sock".into());
        assert!(allowed(&off, &stdio).is_err());
        let on = AppServerConfig {
            enabled: true,
            ..AppServerConfig::default()
        };
        assert!(allowed(&on, &stdio).is_ok());
        assert!(allowed(&on, &unix).is_ok());
        let Err(CliError::Config(m)) = allowed(&on, &ws) else {
            panic!()
        };
        assert!(m.contains("websocket = true"));
        let no_socket = AppServerConfig {
            local_socket: false,
            websocket: true,
            ..on
        };
        assert!(allowed(&no_socket, &ws).is_ok());
        assert!(allowed(&no_socket, &unix).is_err());
        assert!(allowed(&no_socket, &Listen::Pipe("p".into())).is_err());
    }
}
