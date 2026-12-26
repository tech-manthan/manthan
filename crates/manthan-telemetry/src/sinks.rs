use std::net::IpAddr;

use async_trait::async_trait;
use manthan_db::{Actor, NewAuditRow, NewUsageEvent, Outcome, RepoError};
use manthan_protocol::ids::RequestId;
use manthan_protocol::time::UnixMillis;
use serde_json::Value;

/// One audited action. The sink adds the row id and the time.
#[derive(Clone, Debug, PartialEq)]
pub struct AuditEvent {
    /// Who acted.
    pub actor: Actor,
    /// Dotted verb from `docs/specs/api.md` § Audit actions.
    pub action: &'static str,
    /// Kind of the target: `user`, `invite`, `flag`, ...
    pub target_kind: &'static str,
    /// Public id or flag key.
    pub target_id: String,
    /// Whether the action took effect.
    pub outcome: Outcome,
    /// Client IP, if the action came over HTTP.
    pub ip: Option<IpAddr>,
    /// Client user agent, if any.
    pub user_agent: Option<String>,
    /// The HTTP request, if any.
    pub request_id: Option<RequestId>,
    /// JSON object with old and new values. Never secrets.
    pub details: Value,
}

/// Writes the audit log.
#[async_trait]
pub trait AuditSink: Send + Sync + 'static {
    /// Durable: returns after the row is written, because admin actions must not be lost.
    async fn record(&self, event: AuditEvent) -> Result<(), RepoError>;

    /// The row of `event`, for a caller that writes it in its own transaction together with the
    /// change it describes ([`manthan_db::UnitOfWork::audit`]). The default is
    /// [`crate::audit_row`]; test sinks also remember the event.
    fn row(&self, event: AuditEvent, now: UnixMillis) -> NewAuditRow {
        crate::audit_row(event, now)
    }
}

/// Collects usage events for batched writes.
pub trait UsageSink: Send + Sync + 'static {
    /// Never blocks: pushes into a bounded channel. When it is full, the event is counted in a
    /// metric and dropped.
    fn record(&self, event: NewUsageEvent);

    /// A refused request (status `rejected`) that is counted per bucket instead of stored as a
    /// row of its own. Same contract as [`Self::record`]; by default it is recorded like any
    /// other event.
    fn record_rejection(&self, event: NewUsageEvent) {
        self.record(event);
    }
}
