//! Puts the tracing subscriber together and controls it at run time.

use std::io::{self, IsTerminal};
use std::time::Duration;

use manthan_config::{LogFormat, TelemetryConfig};
use opentelemetry::trace::TracerProvider;
use opentelemetry_sdk::trace::SdkTracerProvider;
use tracing::Dispatch;
use tracing::dispatcher::{self, WeakDispatch};
use tracing_subscriber::fmt::MakeWriter;
use tracing_subscriber::layer::{Layered, SubscriberExt};
use tracing_subscriber::util::SubscriberInitExt;
use tracing_subscriber::{EnvFilter, Registry, reload};

use crate::logging::{ClampDependencies, Format, LogLayer};
use crate::otlp;

/// Why telemetry could not be set up or changed.
#[derive(Debug, thiserror::Error)]
pub enum TelemetryError {
    /// `ops.log_level` is not a valid `tracing` filter.
    #[error("invalid log filter: {0}")]
    Filter(String),
    /// The exporter refused `telemetry.otlp.*`.
    #[error("telemetry.otlp: {0}")]
    Otlp(String),
    /// `telemetry.otlp.endpoint` is set but there is no Tokio runtime to export from.
    #[error("telemetry.otlp needs a Tokio runtime")]
    NoRuntime,
    /// The process already has a subscriber.
    #[error("a tracing subscriber is already installed")]
    AlreadyInstalled,
}

/// The running telemetry. Keep it until the process ends, then call [`Self::shutdown`].
pub struct Telemetry {
    filter: reload::Handle<EnvFilter, Layered<ClampDependencies, Registry>>,
    /// The subscriber the filter belongs to; weak, so this does not keep a test's subscriber alive.
    dispatch: WeakDispatch,
    traces: Option<SdkTracerProvider>,
}

impl Telemetry {
    /// Sets up logging to stderr, and trace export if it is configured, for the whole process. Call
    /// once, early. `log_level` is the flag `ops.log_level`.
    pub fn init(config: &TelemetryConfig, log_level: &str) -> Result<Self, TelemetryError> {
        Self::init_with_writer(config, log_level, io::stderr)
    }

    /// Like [`Self::init`], but the log goes to `writer`: a Windows service has no stderr, so
    /// `manthan-server service run` writes to a file.
    pub fn init_with_writer<W>(
        config: &TelemetryConfig,
        log_level: &str,
        writer: W,
    ) -> Result<Self, TelemetryError>
    where
        W: for<'a> MakeWriter<'a> + Send + Sync + 'static,
    {
        let (subscriber, telemetry) = Self::build(config, log_level, writer)?;
        subscriber
            .try_init()
            .map_err(|_| TelemetryError::AlreadyInstalled)?;
        Ok(telemetry)
    }

    /// Like [`Self::init`], but returns the subscriber instead of installing it and writes the log
    /// to `writer`. For tests, with `tracing::dispatcher::with_default` or `set_default`.
    pub fn build<W>(
        config: &TelemetryConfig,
        log_level: &str,
        writer: W,
    ) -> Result<(Dispatch, Self), TelemetryError>
    where
        W: for<'a> MakeWriter<'a> + Send + Sync + 'static,
    {
        let traces = otlp::provider(&config.otlp, &config.service_name)?;
        Self::assemble(config, log_level, writer, traces)
    }

    pub(crate) fn assemble<W>(
        config: &TelemetryConfig,
        log_level: &str,
        writer: W,
        traces: Option<SdkTracerProvider>,
    ) -> Result<(Dispatch, Self), TelemetryError>
    where
        W: for<'a> MakeWriter<'a> + Send + Sync + 'static,
    {
        let (filter, handle) = reload::Layer::new(parse_filter(log_level)?);
        let spans = traces
            .as_ref()
            .map(|provider| tracing_opentelemetry::layer().with_tracer(provider.tracer("manthan")));
        let subscriber = Registry::default()
            .with(ClampDependencies)
            .with(filter)
            .with(LogLayer {
                format: format(config.log_format, io::stderr().is_terminal()),
                writer,
            })
            .with(spans);
        let dispatch = Dispatch::new(subscriber);
        let telemetry = Self {
            filter: handle,
            dispatch: dispatch.downgrade(),
            traces,
        };
        Ok((dispatch, telemetry))
    }

    /// Applies a new `ops.log_level` at once. An invalid filter changes nothing.
    ///
    /// The targets `hyper`, `h2`, `reqwest`, `rustls`, `sqlx` and `tower_http` stay at `info`
    /// whatever it says.
    pub fn set_log_level(&self, log_level: &str) -> Result<(), TelemetryError> {
        let filter = parse_filter(log_level)?;
        let reload = || {
            self.filter
                .reload(filter)
                .map_err(|error| TelemetryError::Filter(error.to_string()))
        };
        // `reload` rebuilds the callsite interest cache. While this is the only `Dispatch` in the
        // process, `tracing-core` asks just the calling thread's default subscriber, which may be
        // another one (or none): every callsite the old filter turned off would stay off. So
        // rebuild with this subscriber as the default.
        match self.dispatch.upgrade() {
            Some(dispatch) => dispatcher::with_default(&dispatch, reload),
            None => reload(),
        }
    }

    /// Exports the spans that are waiting, for at most `within`. Logging goes on.
    pub async fn shutdown(&self, within: Duration) {
        let Some(traces) = self.traces.clone() else {
            return;
        };
        // Blocks while the runtime exports.
        let done = tokio::task::spawn_blocking(move || traces.shutdown_with_timeout(within)).await;
        match done {
            Ok(Ok(())) => {}
            Ok(Err(error)) => tracing::warn!(%error, "some traces were not exported"),
            Err(error) => tracing::warn!(%error, "trace shutdown failed"),
        }
    }
}

fn parse_filter(directives: &str) -> Result<EnvFilter, TelemetryError> {
    EnvFilter::try_new(directives).map_err(|error| TelemetryError::Filter(error.to_string()))
}

fn format(configured: LogFormat, terminal: bool) -> Format {
    match configured {
        LogFormat::Json => Format::Json,
        LogFormat::Auto if !terminal => Format::Json,
        LogFormat::Auto | LogFormat::Pretty => Format::Pretty { colour: terminal },
    }
}

#[cfg(test)]
#[path = "tests/telemetry.rs"]
mod tests;
