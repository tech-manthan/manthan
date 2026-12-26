//! `files`: metadata of uploads (the bytes are in a [`crate::FileStore`]).

use async_trait::async_trait;
use manthan_protocol::time::UnixMillis;
use uuid::Uuid;

use super::{FromRow, Result, Row, SqlRepos, args, limit, page};
use crate::files::{FilePurpose, FileRepo, FileRow, FileStatus};
use crate::repo::RepoError;
use crate::rows::{Page, PageReq};

impl FromRow for FileRow {
    fn from_row(r: &Row) -> Result<Self> {
        Ok(Self {
            id: r.get("id")?,
            user_id: r.get("user_id")?,
            org_id: r.get("org_id")?,
            purpose: r.parse("purpose")?,
            filename: r.get("filename")?,
            media_type: r.get("media_type")?,
            bytes: r.get("bytes")?,
            sha256: r.get("sha256")?,
            storage_key: r.get("storage_key")?,
            status: r.parse("status")?,
            created_at: r.get("created_at")?,
            expires_at: r.get("expires_at")?,
        })
    }
}

#[async_trait]
impl FileRepo for SqlRepos {
    async fn create(&self, row: FileRow) -> Result<FileRow> {
        let sql = "INSERT INTO files (id, user_id, org_id, purpose, filename, media_type, bytes,
                sha256, storage_key, status, created_at, expires_at)
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12)
            RETURNING *";
        self.one(
            sql,
            args![
                row.id,
                row.user_id,
                row.org_id,
                row.purpose.as_str(),
                row.filename,
                row.media_type,
                row.bytes,
                row.sha256,
                row.storage_key,
                row.status.as_str(),
                row.created_at,
                row.expires_at,
            ],
        )
        .await
    }

    async fn get(&self, user_id: Uuid, id: Uuid) -> Result<FileRow> {
        let sql = "SELECT * FROM files WHERE id = $1 AND user_id = $2";
        self.one(sql, args![id, user_id]).await
    }

    async fn list(
        &self,
        user_id: Uuid,
        purpose: Option<FilePurpose>,
        req: PageReq,
    ) -> Result<Page<FileRow>> {
        let sql = "SELECT * FROM files WHERE user_id = $1 AND ($2 IS NULL OR id < $2)
              AND ($3 IS NULL OR purpose = $3) ORDER BY id DESC LIMIT $4";
        let args = args![
            user_id,
            req.after,
            purpose.map(FilePurpose::as_str),
            limit(req)
        ];
        Ok(page(self.all(sql, args).await?, req))
    }

    async fn set_status(&self, id: Uuid, status: FileStatus) -> Result<()> {
        let sql = "UPDATE files SET status = $2 WHERE id = $1";
        match self.execute(sql, args![id, status.as_str()]).await? {
            0 => Err(RepoError::NotFound),
            _ => Ok(()),
        }
    }

    async fn delete(&self, user_id: Uuid, id: Uuid) -> Result<FileRow> {
        let sql = "DELETE FROM files WHERE id = $1 AND user_id = $2 RETURNING *";
        self.one(sql, args![id, user_id]).await
    }

    async fn bytes_used(&self, user_id: Uuid) -> Result<u64> {
        let sql =
            "SELECT CAST(COALESCE(SUM(bytes), 0) AS BIGINT) AS n FROM files WHERE user_id = $1";
        self.number(sql, args![user_id]).await
    }

    async fn expired(&self, now: UnixMillis, limit: u32) -> Result<Vec<FileRow>> {
        let sql = "SELECT * FROM files WHERE expires_at IS NOT NULL AND expires_at <= $1
            ORDER BY expires_at, id LIMIT $2";
        self.all(sql, args![now, limit]).await
    }

    async fn org_get(&self, org_id: Uuid, id: Uuid) -> Result<FileRow> {
        let sql = "SELECT * FROM files WHERE id = $1 AND org_id = $2";
        self.one(sql, args![id, org_id]).await
    }

    async fn org_list(
        &self,
        org_id: Uuid,
        purpose: Option<FilePurpose>,
        req: PageReq,
    ) -> Result<Page<FileRow>> {
        let sql = "SELECT * FROM files WHERE org_id = $1 AND ($2 IS NULL OR id < $2)
              AND ($3 IS NULL OR purpose = $3) ORDER BY id DESC LIMIT $4";
        let args = args![
            org_id,
            req.after,
            purpose.map(FilePurpose::as_str),
            limit(req)
        ];
        Ok(page(self.all(sql, args).await?, req))
    }
}
