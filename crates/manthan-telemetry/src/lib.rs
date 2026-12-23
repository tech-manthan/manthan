//! Tracing, OpenTelemetry export, Prometheus metrics and the audit-log writer.
//!
//! - [`Telemetry`] sets up the log (JSON or pretty, on stderr) and the optional OTLP export.
//!   Everything it writes is cleaned of secrets and prompt text.
//! - [`Metrics`] collects what `GET /metrics` shows; [`serve_metrics`] is its separate listener.
//! - [`DbAuditSink`] and [`DbUsageSink`] implement the sink traits of
//!   `docs/specs/interfaces.md` § Audit and usage sinks.

mod audit;
mod logging;
mod metrics;
mod metrics_listener;
mod otlp;
mod redact;
mod sinks;
mod telemetry;
#[cfg(feature = "test-util")]
pub mod testing;
mod usage;

pub use audit::{AUDIT_ACTIONS, DbAuditSink, FlagChange, audit_row};
pub use logging::{log_completion, log_prompt, request_span};
pub use metrics::{DisconnectPhase, METRICS_CONTENT_TYPE, Metrics, ModelMetrics, StreamGuard};
pub use metrics_listener::serve_metrics;
pub use sinks::{AuditEvent, AuditSink, UsageSink};
pub use telemetry::{Telemetry, TelemetryError};
pub use usage::DbUsageSink;
