//! Tracing, OpenTelemetry export, Prometheus metrics and the audit-log writer.
//!
//! The sink traits are the contract of `docs/specs/interfaces.md` § Audit and usage sinks.
//! Workstream 1.G implements the audit writer and the exporters, 1.B the usage writer.

mod sinks;
#[cfg(feature = "test-util")]
pub mod testing;

pub use sinks::{AuditEvent, AuditSink, UsageSink};
