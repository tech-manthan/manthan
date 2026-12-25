//! Abuse reports (`docs/specs/server-v1.md` § Abuse controls): rows and [`ReportRepo`].

#![allow(missing_docs)]

use async_trait::async_trait;
use manthan_protocol::time::UnixMillis;
use uuid::Uuid;

use crate::repo::RepoError;
use crate::rows::{Page, PageReq};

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
    pub resolved_by: Option<Uuid>,
    pub resolution_note: String,
    pub created_at: UnixMillis,
    pub resolved_at: Option<UnixMillis>,
}

#[async_trait]
pub trait ReportRepo: Send + Sync + 'static {
    async fn create(&self, row: AbuseReportRow) -> Result<AbuseReportRow, RepoError>;
    async fn get(&self, id: Uuid) -> Result<AbuseReportRow, RepoError>;
    async fn list(
        &self,
        status: Option<ReportStatus>,
        page: PageReq,
    ) -> Result<Page<AbuseReportRow>, RepoError>;
    /// Moves an open report to `resolved` or `dismissed`. `Conflict("already_decided")`.
    async fn decide(
        &self,
        id: Uuid,
        status: ReportStatus,
        by: Uuid,
        note: &str,
        now: UnixMillis,
    ) -> Result<AbuseReportRow, RepoError>;
    /// Open reports filed by one user since `since` (rate limit).
    async fn count_by_reporter(&self, reporter: Uuid, since: UnixMillis) -> Result<u64, RepoError>;
}
