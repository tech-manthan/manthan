//! Abuse reports (`docs/specs/server-v1.md` § Abuse controls): rows and [`ReportRepo`].

#![allow(missing_docs)]

use async_trait::async_trait;
use manthan_protocol::time::UnixMillis;
use uuid::Uuid;

use crate::repo::RepoError;
use crate::rows::{NewAuditRow, Page, PageReq};

text_enum! {
    /// `abuse_reports.target_kind`.
    ReportTarget {
        Conversation => "conversation", Message => "message", ShareLink => "share_link",
        User => "user",
    }
}
text_enum! {
    /// `abuse_reports.reason`.
    ReportReason {
        Spam => "spam", Harassment => "harassment", Illegal => "illegal", Sexual => "sexual",
        Other => "other",
    }
}
text_enum! {
    /// `abuse_reports.status`.
    ReportStatus { Open => "open", Resolved => "resolved", Dismissed => "dismissed" }
}
text_enum! {
    /// `abuse_reports.action`: what the admin did on deciding.
    ReportAction { None => "none", RevokeShare => "revoke_share", DisableUser => "disable_user" }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AbuseReportRow {
    pub id: Uuid,
    pub reporter_id: Option<Uuid>,
    pub target_kind: ReportTarget,
    /// Public id of the target (`cnv_…`, `msg_…`, `shr_…`, `usr_…`).
    pub target_id: String,
    pub reason: ReportReason,
    pub details: String,
    pub status: ReportStatus,
    pub action: ReportAction,
    pub resolved_by: Option<Uuid>,
    pub resolution_note: String,
    pub created_at: UnixMillis,
    pub resolved_at: Option<UnixMillis>,
}

/// Filters of the admin's report queue.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ReportFilter {
    pub status: Option<ReportStatus>,
    pub kind: Option<ReportTarget>,
}

/// What a report points at, for the admin: whose it is and a short text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReportSubject {
    /// The person behind it: the account itself, the owner of the chat, the maker of the link.
    pub owner_id: Option<Uuid>,
    /// Display name of a person, title of a chat or shared chat, the text of a message.
    /// At most [`EXCERPT_CHARS`] characters.
    pub excerpt: String,
}

/// Longest [`ReportSubject::excerpt`].
pub const EXCERPT_CHARS: usize = 500;

/// The decision on a report.
#[derive(Clone, Debug, PartialEq)]
pub struct ReportDecision {
    /// `resolved` or `dismissed` (`Constraint` for `open`).
    pub status: ReportStatus,
    pub action: ReportAction,
    pub by: Uuid,
    pub note: String,
    pub now: UnixMillis,
    /// With [`ReportAction::RevokeShare`]: the link to revoke in the same transaction. A link
    /// that is already gone (its chat was deleted) is not an error.
    pub revoke_share: Option<Uuid>,
    /// Stored in the same transaction.
    pub audit: NewAuditRow,
}

#[async_trait]
pub trait ReportRepo: Send + Sync + 'static {
    /// Stores the report unless its reporter already filed `max` since `since`
    /// (`Conflict("daily_limit")`); the count and the insert are one transaction.
    async fn create(
        &self,
        row: AbuseReportRow,
        since: UnixMillis,
        max: u64,
    ) -> Result<AbuseReportRow, RepoError>;
    async fn get(&self, id: Uuid) -> Result<AbuseReportRow, RepoError>;
    /// Newest first.
    async fn list(
        &self,
        filter: ReportFilter,
        page: PageReq,
    ) -> Result<Page<AbuseReportRow>, RepoError>;
    /// Moves an open report to `resolved` or `dismissed`, with the share revocation and the
    /// audit row of `decision`. `Conflict("already_decided")`, `NotFound`.
    async fn decide(&self, id: Uuid, decision: ReportDecision)
    -> Result<AbuseReportRow, RepoError>;
    /// Reports filed by one user since `since` (any status).
    async fn count_by_reporter(&self, reporter: Uuid, since: UnixMillis) -> Result<u64, RepoError>;
    /// The target of a report, by kind and id; `NotFound` when it does not exist (any more).
    /// Deleted accounts are not found.
    async fn subject(&self, kind: ReportTarget, id: Uuid) -> Result<ReportSubject, RepoError>;
}

/// The text parts of a stored message's content, cut to [`EXCERPT_CHARS`].
#[must_use]
pub fn message_excerpt(content: &serde_json::Value) -> String {
    let mut text = String::new();
    for part in content.as_array().into_iter().flatten() {
        if part.get("type").and_then(serde_json::Value::as_str) == Some("text")
            && let Some(t) = part.get("text").and_then(serde_json::Value::as_str)
        {
            if !text.is_empty() {
                text.push('\n');
            }
            text.push_str(t);
        }
    }
    cut(&text)
}

/// At most [`EXCERPT_CHARS`] characters.
#[must_use]
pub fn cut(text: &str) -> String {
    text.chars().take(EXCERPT_CHARS).collect()
}
