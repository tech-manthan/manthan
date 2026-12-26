//! Sinks that keep what they receive.

use std::sync::{Mutex, MutexGuard, PoisonError};

use async_trait::async_trait;
use manthan_db::{NewAuditRow, NewUsageEvent, RepoError};
use manthan_protocol::time::UnixMillis;

use crate::{AuditEvent, AuditSink, UsageSink};

/// Keeps audit events in memory.
#[derive(Debug, Default)]
pub struct RecordingAuditSink(Mutex<Vec<AuditEvent>>);

impl RecordingAuditSink {
    /// Everything recorded so far, oldest first.
    pub fn events(&self) -> Vec<AuditEvent> {
        lock(&self.0).clone()
    }

    /// The recorded action names, oldest first.
    pub fn actions(&self) -> Vec<&'static str> {
        lock(&self.0).iter().map(|e| e.action).collect()
    }
}

#[async_trait]
impl AuditSink for RecordingAuditSink {
    async fn record(&self, event: AuditEvent) -> Result<(), RepoError> {
        lock(&self.0).push(event);
        Ok(())
    }

    /// Remembers the event as if it were recorded, also when its unit of work is not committed.
    fn row(&self, event: AuditEvent, now: UnixMillis) -> NewAuditRow {
        lock(&self.0).push(event.clone());
        crate::audit_row(event, now)
    }
}

/// Keeps usage events in memory.
#[derive(Debug, Default)]
pub struct RecordingUsageSink(Mutex<Vec<NewUsageEvent>>, Mutex<Vec<NewUsageEvent>>);

impl RecordingUsageSink {
    /// Everything recorded so far, oldest first: rows and counted refusals.
    pub fn events(&self) -> Vec<NewUsageEvent> {
        lock(&self.0).clone()
    }

    /// The events of [`Self::events`] that came as counted refusals
    /// ([`UsageSink::record_rejection`]), oldest first.
    pub fn counted_rejections(&self) -> Vec<NewUsageEvent> {
        lock(&self.1).clone()
    }
}

impl UsageSink for RecordingUsageSink {
    fn record(&self, event: NewUsageEvent) {
        lock(&self.0).push(event);
    }

    fn record_rejection(&self, event: NewUsageEvent) {
        lock(&self.1).push(event.clone());
        lock(&self.0).push(event);
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use manthan_db::{Actor, Outcome};

    use super::*;

    #[tokio::test]
    async fn audit_events_are_kept_in_order() {
        let sink = RecordingAuditSink::default();
        for action in ["invite.create", "invite.revoke"] {
            let event = AuditEvent {
                actor: Actor::Cli,
                action,
                target_kind: "invite",
                target_id: String::new(),
                outcome: Outcome::Success,
                ip: None,
                user_agent: None,
                request_id: None,
                details: serde_json::json!({}),
            };
            sink.record(event).await.unwrap();
        }
        assert_eq!(sink.actions(), ["invite.create", "invite.revoke"]);
    }
}
