//! `model_downloads` (1.K): catalog download and import jobs.

use async_trait::async_trait;
use manthan_protocol::time::UnixMillis;
use uuid::Uuid;

use super::{FromRow, Result, Row, SqlRepos, args, json, limit, page, text};
use crate::repo::{DownloadRepo, RepoError};
use crate::rows::{DownloadRow, DownloadStatus, NewDownload, Page, PageReq};

impl FromRow for DownloadRow {
    fn from_row(r: &Row) -> Result<Self> {
        Ok(Self {
            id: r.get("id")?,
            source: r.parse("source")?,
            repo: r.get("repo")?,
            revision: r.get("revision")?,
            files: r.json("files")?,
            model_name: r.get("model_name")?,
            request: r.json("request")?,
            status: r.parse("status")?,
            bytes_total: r.get("bytes_total")?,
            bytes_done: r.get("bytes_done")?,
            error_code: r.get("error_code")?,
            error_message: r.get("error_message")?,
            license: r.get("license")?,
            license_accepted: r.get("license_accepted")?,
            model_id: r.get("model_id")?,
            created_by: r.get("created_by")?,
            created_at: r.get("created_at")?,
            updated_at: r.get("updated_at")?,
            finished_at: r.get("finished_at")?,
        })
    }
}

#[async_trait]
impl DownloadRepo for SqlRepos {
    async fn create(&self, new: NewDownload) -> Result<DownloadRow> {
        let sql = "INSERT INTO model_downloads (id, source, repo, revision, files, model_name,
                request, status, bytes_total, bytes_done, license, license_accepted, created_by,
                created_at, updated_at)
            VALUES ($1, $2, $3, $4, $5, $6, $7, 'queued', $8, 0, $9, TRUE, $10, $11, $11)
            RETURNING *";
        self.one(
            sql,
            args![
                new.id,
                text(&new.source),
                new.repo,
                new.revision,
                json(&new.files)?,
                new.model_name,
                json(&new.request)?,
                new.bytes_total,
                new.license,
                new.created_by,
                new.created_at,
            ],
        )
        .await
    }

    async fn get(&self, id: Uuid) -> Result<DownloadRow> {
        self.one("SELECT * FROM model_downloads WHERE id = $1", args![id])
            .await
    }

    async fn list(
        &self,
        status: Option<DownloadStatus>,
        req: PageReq,
    ) -> Result<Page<DownloadRow>> {
        let rows = self.all(
            "SELECT * FROM model_downloads WHERE ($1 IS NULL OR id < $1)
              AND ($2 IS NULL OR status = $2) ORDER BY id DESC LIMIT $3",
            args![req.after, status.map(DownloadStatus::as_str), limit(req)],
        );
        Ok(page(rows.await?, req))
    }

    async fn unfinished(&self) -> Result<Vec<DownloadRow>> {
        self.all(
            "SELECT * FROM model_downloads
            WHERE status IN ('queued', 'running', 'verifying', 'registering') ORDER BY id",
            args![],
        )
        .await
    }

    async fn progress(&self, id: Uuid, bytes_done: u64, now: UnixMillis) -> Result<()> {
        let sql = "UPDATE model_downloads SET bytes_done = $2, updated_at = $3
            WHERE id = $1 AND status NOT IN ('done', 'failed', 'cancelled')";
        self.execute(sql, args![id, bytes_done, now]).await?;
        Ok(())
    }

    async fn set_status(
        &self,
        id: Uuid,
        status: DownloadStatus,
        error: Option<(String, String)>,
        model_id: Option<Uuid>,
        now: UnixMillis,
    ) -> Result<DownloadRow> {
        let finished = status.is_finished().then_some(now);
        let (code, message) = error.unzip();
        let sql = "UPDATE model_downloads SET status = $2, error_code = $3, error_message = $4,
                model_id = COALESCE($5, model_id), updated_at = $6, finished_at = $7
            WHERE id = $1 AND status NOT IN ('done', 'failed', 'cancelled')";
        let args = args![id, status.as_str(), code, message, model_id, now, finished];
        if self.execute(sql, args).await? == 0 {
            // Missing, or already finished.
            DownloadRepo::get(self, id).await?;
            return Err(RepoError::Conflict("finished"));
        }
        DownloadRepo::get(self, id).await
    }
}
