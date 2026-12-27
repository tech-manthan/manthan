//! The audit log in the database (api.md § Audit actions, T-ADM-03).

use std::sync::Arc;

use async_trait::async_trait;
use manthan_db::{Actor, AuditRepo, NewAuditRow, Outcome, RepoError};
use manthan_protocol::manthan::flags::RuleMatch;
use manthan_protocol::time::{Clock, UnixMillis};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::logging::clean;
use crate::redact::{self, Prompts};
use crate::{AuditEvent, AuditSink, Metrics};

/// Every audited action, as in api.md § Audit actions.
pub const AUDIT_ACTIONS: [&str; 46] = [
    "auth.login.success",
    "auth.login.failure",
    "auth.logout",
    "auth.refresh.reuse_detected",
    "user.signup",
    "user.signup_existing",
    "user.create",
    "user.admin_created",
    "user.update",
    "user.delete",
    "user.anonymise",
    "user.export",
    "user.email_verified",
    "user.password_reset",
    "user.password_changed",
    "user.sessions_revoked",
    "api_key.create",
    "api_key.revoke",
    "invite.create",
    "invite.revoke",
    "invite.redeem",
    "waitlist.join",
    "waitlist.approve",
    "waitlist.deny",
    "device.approve",
    "device.deny",
    "device.token_issued",
    "model.create",
    "model.update",
    "model.delete",
    "model.load",
    "model.unload",
    "model.alias.set",
    "model.alias.delete",
    "plan.create",
    "plan.update",
    "plan.delete",
    "flag.override.set",
    "flag.override.clear",
    "flag.rule.create",
    "flag.rule.update",
    "flag.rule.delete",
    "catalog.download.start",
    "catalog.download.cancel",
    "catalog.ollama.import",
    "email.test",
];

/// A client chooses its user agent, so it is cut to this many characters.
const MAX_USER_AGENT: usize = 512;

/// Writes audit events to `audit_log`.
pub struct DbAuditSink {
    repo: Arc<dyn AuditRepo>,
    clock: Arc<dyn Clock>,
    metrics: Arc<Metrics>,
}

impl DbAuditSink {
    /// Writes to `repo`; failures are also counted in `metrics`.
    pub fn new(repo: Arc<dyn AuditRepo>, clock: Arc<dyn Clock>, metrics: Arc<Metrics>) -> Self {
        Self {
            repo,
            clock,
            metrics,
        }
    }
}

#[async_trait]
impl AuditSink for DbAuditSink {
    async fn record(&self, event: AuditEvent) -> Result<(), RepoError> {
        let action = event.action;
        let row = audit_row(event, self.clock.now());
        let written = self.repo.insert(row).await;
        if let Err(error) = &written {
            self.metrics.audit_failure();
            tracing::error!(action, %error, "audit entry was not written");
        }
        written
    }
}

/// The `audit_log` row of `event` at `now`: what [`DbAuditSink`] writes, and what a caller
/// writes in its own transaction ([`manthan_db::UnitOfWork::audit`]). Cleans the
/// target and user agent and redacts `details`.
#[must_use]
pub fn audit_row(event: AuditEvent, now: UnixMillis) -> NewAuditRow {
    let action = event.action;
    if !AUDIT_ACTIONS.contains(&action) {
        // A bug, but the entry matters more than its name.
        tracing::error!(action, "audit action is not in the catalogue");
    }
    let row = NewAuditRow {
        id: Uuid::now_v7(),
        occurred_at: now,
        actor: event.actor,
        action: action.to_owned(),
        target_kind: event.target_kind.to_owned(),
        target_id: clean(&event.target_id),
        outcome: event.outcome,
        ip: event.ip.map(|ip| ip.to_string()).unwrap_or_default(),
        user_agent: user_agent(event.user_agent.as_deref().unwrap_or_default()),
        request_id: event
            .request_id
            .map(|id| id.to_string())
            .unwrap_or_default(),
        // Callers must not pass secrets; this is the second check.
        details: redact::field("details", event.details, Prompts::Remove),
    };
    if action == "user.admin_created" && row.outcome == Outcome::Success {
        tracing::warn!(
            user = row.target_id,
            by = row.actor.kind(),
            by_user = ?row.actor.user_id(),
            ip = row.ip,
            "a user became an admin"
        );
    }
    row
}

fn user_agent(text: &str) -> String {
    let text: String = text
        .chars()
        .filter(|c| !c.is_control())
        .take(MAX_USER_AGENT)
        .collect();
    clean(&text)
}

/// What changed in a flag.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FlagChange<'a> {
    /// `flag.override.set`, `flag.override.clear` or `flag.rule.*`.
    pub action: &'static str,
    /// The flag.
    pub key: &'a str,
    /// The rule (`rul_…`) and its condition, for `flag.rule.*`.
    pub rule: Option<(&'a str, &'a RuleMatch)>,
    /// The value before; `null` if there was none.
    pub old: &'a Value,
    /// The value now; `null` if it was removed.
    pub new: &'a Value,
}

impl AuditEvent {
    /// The entry for a flag change, the same for the API and the CLI. The target is the flag, so
    /// `GET /admin/flags/{key}/history` finds rule changes too. Set `ip`, `user_agent` and
    /// `request_id` if the change came over HTTP.
    pub fn flag_change(actor: Actor, change: &FlagChange<'_>) -> Self {
        let mut details = json!({ "old": change.old, "new": change.new });
        if let Some((id, condition)) = change.rule {
            details["rule_id"] = id.into();
            details["match"] = json!(condition);
        }
        Self {
            actor,
            action: change.action,
            target_kind: "flag",
            target_id: change.key.to_owned(),
            outcome: Outcome::Success,
            ip: None,
            user_agent: None,
            request_id: None,
            details,
        }
    }
}

#[cfg(test)]
#[path = "tests/audit.rs"]
mod tests;
