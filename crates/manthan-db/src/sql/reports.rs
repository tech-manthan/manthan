//! `abuse_reports`: reports about content or people, for the admin's report queue.

use async_trait::async_trait;
use manthan_protocol::time::UnixMillis;
use uuid::Uuid;

use super::{FromRow, Result, Row, SqlRepos, args, limit, page};
use crate::repo::RepoError;
use crate::reports::{
    AbuseReportRow, ReportAction, ReportDecision, ReportFilter, ReportRepo, ReportStatus,
    ReportSubject, ReportTarget, cut, message_excerpt,
};
use crate::rows::{Page, PageReq};

impl FromRow for AbuseReportRow {
    fn from_row(r: &Row) -> Result<Self> {
        Ok(Self {
            id: r.get("id")?,
            reporter_id: r.get("reporter_id")?,
            target_kind: r.parse("target_kind")?,
            target_id: r.get("target_id")?,
            reason: r.parse("reason")?,
            details: r.get("details")?,
            status: r.parse("status")?,
            action: r.parse("action")?,
            resolved_by: r.get("resolved_by")?,
            resolution_note: r.get("resolution_note")?,
            created_at: r.get("created_at")?,
            resolved_at: r.get("resolved_at")?,
        })
    }
}

/// Owner and text of a report's target.
struct Subject {
    owner_id: Option<Uuid>,
    text: String,
}

impl FromRow for Subject {
    fn from_row(r: &Row) -> Result<Self> {
        Ok(Self {
            owner_id: r.get("owner_id")?,
            text: r.get("text")?,
        })
    }
}

#[async_trait]
impl ReportRepo for SqlRepos {
    async fn create(
        &self,
        row: AbuseReportRow,
        since: UnixMillis,
        max: u64,
    ) -> Result<AbuseReportRow> {
        let mut tx = self.begin().await?;
        if let Some(reporter) = row.reporter_id {
            // Two reports of one person at once must see each other's count.
            tx.lock_user(reporter).await?;
            let sql = "SELECT COUNT(*) AS n FROM abuse_reports
                WHERE reporter_id = $1 AND created_at >= $2";
            if tx.number(sql, args![reporter, since]).await? >= max {
                return Err(RepoError::Conflict("daily_limit"));
            }
        }
        let sql = "INSERT INTO abuse_reports (id, reporter_id, target_kind, target_id, reason,
                details, status, action, resolved_by, resolution_note, created_at, resolved_at)
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12)
            RETURNING *";
        let args = args![
            row.id,
            row.reporter_id,
            row.target_kind.as_str(),
            row.target_id,
            row.reason.as_str(),
            row.details,
            row.status.as_str(),
            row.action.as_str(),
            row.resolved_by,
            row.resolution_note,
            row.created_at,
            row.resolved_at,
        ];
        let stored = tx.one(sql, args).await?;
        tx.commit().await?;
        Ok(stored)
    }

    async fn get(&self, id: Uuid) -> Result<AbuseReportRow> {
        self.one("SELECT * FROM abuse_reports WHERE id = $1", args![id])
            .await
    }

    async fn list(&self, filter: ReportFilter, req: PageReq) -> Result<Page<AbuseReportRow>> {
        let sql = "SELECT * FROM abuse_reports
            WHERE ($1 IS NULL OR status = $1) AND ($2 IS NULL OR target_kind = $2)
                AND ($3 IS NULL OR id < $3)
            ORDER BY id DESC LIMIT $4";
        let args = args![
            filter.status.map(ReportStatus::as_str),
            filter.kind.map(ReportTarget::as_str),
            req.after,
            limit(req),
        ];
        Ok(page(self.all(sql, args).await?, req))
    }

    async fn decide(&self, id: Uuid, d: ReportDecision) -> Result<AbuseReportRow> {
        if d.status == ReportStatus::Open {
            return Err(RepoError::Constraint("abuse_reports.status".into()));
        }
        let mut tx = self.begin().await?;
        let sql = "UPDATE abuse_reports SET status = $2, action = $3, resolved_by = $4,
                resolution_note = $5, resolved_at = $6
            WHERE id = $1 AND status = 'open' RETURNING *";
        let args = args![
            id,
            d.status.as_str(),
            d.action.as_str(),
            d.by,
            d.note,
            d.now
        ];
        let Some(row) = tx.opt::<AbuseReportRow>(sql, args).await? else {
            let sql = "SELECT COUNT(*) AS n FROM abuse_reports WHERE id = $1";
            return Err(match tx.number(sql, args![id]).await? {
                0 => RepoError::NotFound,
                _ => RepoError::Conflict("already_decided"),
            });
        };
        if let Some(share) = d
            .revoke_share
            .filter(|_| d.action == ReportAction::RevokeShare)
        {
            let sql = "UPDATE share_links SET revoked_at = COALESCE(revoked_at, $2) WHERE id = $1";
            tx.execute(sql, args![share, d.now]).await?;
        }
        tx.insert_audit(d.audit).await?;
        tx.commit().await?;
        Ok(row)
    }

    async fn count_by_reporter(&self, reporter: Uuid, since: UnixMillis) -> Result<u64> {
        let sql = "SELECT COUNT(*) AS n FROM abuse_reports
            WHERE reporter_id = $1 AND created_at >= $2";
        self.number(sql, args![reporter, since]).await
    }

    async fn subject(&self, kind: ReportTarget, id: Uuid) -> Result<ReportSubject> {
        let sql = match kind {
            ReportTarget::User => {
                "SELECT id AS owner_id, display_name AS text FROM users
                WHERE id = $1 AND deleted_at IS NULL"
            }
            ReportTarget::Conversation => {
                "SELECT user_id AS owner_id, title AS text FROM conversations WHERE id = $1"
            }
            ReportTarget::Message => {
                "SELECT c.user_id AS owner_id, m.content AS text FROM messages m
                JOIN conversations c ON c.id = m.conversation_id WHERE m.id = $1"
            }
            ReportTarget::ShareLink => {
                "SELECT s.created_by AS owner_id, c.title AS text FROM share_links s
                JOIN conversations c ON c.id = s.conversation_id WHERE s.id = $1"
            }
        };
        let found: Subject = self.one(sql, args![id]).await?;
        let excerpt = if kind == ReportTarget::Message {
            let content = serde_json::from_str(&found.text).unwrap_or_default();
            message_excerpt(&content)
        } else {
            cut(&found.text)
        };
        Ok(ReportSubject {
            owner_id: found.owner_id,
            excerpt,
        })
    }
}
