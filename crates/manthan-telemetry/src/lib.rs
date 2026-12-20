//! Tracing, OpenTelemetry export, Prometheus metrics and the audit-log writer.
//!
//! The sink traits are the contract of `docs/specs/interfaces.md` § Audit and usage sinks.
//! Workstream 1.G implements the audit writer and the exporters, 1.B the usage writer.

mod logging;
mod otlp;
mod redact;
mod sinks;
mod telemetry;
#[cfg(feature = "test-util")]
pub mod testing;

pub use logging::{log_completion, log_prompt, request_span};
pub use sinks::{AuditEvent, AuditSink, UsageSink};
pub use telemetry::{Telemetry, TelemetryError};
