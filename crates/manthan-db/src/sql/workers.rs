//! `workers`: inference engines that registered themselves, and `stored_responses`: kept
//! `/v1/responses` objects.

use async_trait::async_trait;
use manthan_protocol::time::UnixMillis;
use serde_json::Value;
use uuid::Uuid;

use super::{FromRow, Result, Row, SqlRepos, args, json};
use crate::chat::{ResponseRepo, StoredResponseRow};
use crate::cluster::{WorkerRepo, WorkerRow, WorkerStatus};
use crate::repo::RepoError;

impl FromRow for WorkerRow {
    fn from_row(r: &Row) -> Result<Self> {
        Ok(Self {
            id: r.get("id")?,
            name: r.get("name")?,
            engine: r.parse("engine")?,
            base_url: r.get("base_url")?,
            models: r.json("models")?,
            status: r.parse("status")?,
            capacity: r.json("capacity")?,
            token_hash: r.get("token_hash")?,
            registered_at: r.get("registered_at")?,
            last_heartbeat_at: r.get("last_heartbeat_at")?,
        })
    }
}

fn object(value: &Value) -> Result<String> {
    if value.is_object() {
        json(value)
    } else {
        json(&serde_json::Map::new())
    }
}

#[async_trait]
impl WorkerRepo for SqlRepos {
    async fn register(&self, row: WorkerRow) -> Result<WorkerRow> {
        let sql = "INSERT INTO workers (id, name, engine, base_url, models, status, capacity,
                token_hash, registered_at, last_heartbeat_at)
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)
            ON CONFLICT (name) DO UPDATE SET id = excluded.id, engine = excluded.engine,
                base_url = excluded.base_url, models = excluded.models, status = excluded.status,
                capacity = excluded.capacity, token_hash = excluded.token_hash,
                registered_at = excluded.registered_at,
                last_heartbeat_at = excluded.last_heartbeat_at
            RETURNING *";
        let args = args![
            row.id,
            row.name,
            row.engine.as_str(),
            row.base_url,
            json(&row.models)?,
            row.status.as_str(),
            object(&row.capacity)?,
            row.token_hash,
            row.registered_at,
            row.last_heartbeat_at,
        ];
        self.one(sql, args).await
    }

    async fn by_token(&self, token_hash: &str) -> Result<WorkerRow> {
        let sql = "SELECT * FROM workers WHERE token_hash = $1";
        self.one(sql, args![token_hash]).await
    }

    async fn heartbeat(
        &self,
        id: Uuid,
        status: WorkerStatus,
        models: Vec<String>,
        capacity: Value,
        now: UnixMillis,
    ) -> Result<WorkerRow> {
        let sql = "UPDATE workers SET status = $2, models = $3, capacity = $4,
                last_heartbeat_at = $5 WHERE id = $1 RETURNING *";
        let args = args![
            id,
            status.as_str(),
            json(&models)?,
            object(&capacity)?,
            now
        ];
        self.one(sql, args).await
    }

    async fn list(&self) -> Result<Vec<WorkerRow>> {
        self.all("SELECT * FROM workers ORDER BY name", args![])
            .await
    }

    async fn remove(&self, id: Uuid) -> Result<()> {
        match self
            .execute("DELETE FROM workers WHERE id = $1", args![id])
            .await?
        {
            0 => Err(RepoError::NotFound),
            _ => Ok(()),
        }
    }

    async fn mark_silent_down(&self, before: UnixMillis) -> Result<u64> {
        let sql = "UPDATE workers SET status = 'down'
            WHERE status <> 'down' AND last_heartbeat_at < $1";
        self.execute(sql, args![before]).await
    }
}

impl FromRow for StoredResponseRow {
    fn from_row(r: &Row) -> Result<Self> {
        Ok(Self {
            id: r.get("id")?,
            user_id: r.get("user_id")?,
            org_id: r.get("org_id")?,
            previous_id: r.get("previous_id")?,
            model: r.get("model")?,
            body: r.json("body")?,
            created_at: r.get("created_at")?,
            expires_at: r.get("expires_at")?,
        })
    }
}

#[async_trait]
impl ResponseRepo for SqlRepos {
    async fn put(&self, row: StoredResponseRow) -> Result<StoredResponseRow> {
        let mut tx = self.begin().await?;
        if let Some(previous) = row.previous_id {
            let sql = "SELECT COUNT(*) AS n FROM stored_responses WHERE id = $1 AND user_id = $2";
            if tx.number(sql, args![previous, row.user_id]).await? == 0 {
                return Err(RepoError::NotFound);
            }
        }
        let sql = "INSERT INTO stored_responses (id, user_id, org_id, previous_id, model, body,
                created_at, expires_at)
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
            ON CONFLICT (id) DO UPDATE SET body = excluded.body, model = excluded.model,
                expires_at = excluded.expires_at
            WHERE stored_responses.user_id = excluded.user_id
            RETURNING *";
        let args = args![
            row.id,
            row.user_id,
            row.org_id,
            row.previous_id,
            row.model,
            object(&row.body)?,
            row.created_at,
            row.expires_at,
        ];
        let stored = tx.opt(sql, args).await?.ok_or(RepoError::NotFound)?;
        tx.commit().await?;
        Ok(stored)
    }

    async fn get(&self, user_id: Uuid, id: Uuid, now: UnixMillis) -> Result<StoredResponseRow> {
        let sql =
            "SELECT * FROM stored_responses WHERE id = $1 AND user_id = $2 AND expires_at > $3";
        self.one(sql, args![id, user_id, now]).await
    }

    async fn delete(&self, user_id: Uuid, id: Uuid) -> Result<()> {
        let sql = "DELETE FROM stored_responses WHERE id = $1 AND user_id = $2";
        match self.execute(sql, args![id, user_id]).await? {
            0 => Err(RepoError::NotFound),
            _ => Ok(()),
        }
    }

    async fn purge_expired(&self, now: UnixMillis) -> Result<u64> {
        let sql = "DELETE FROM stored_responses WHERE expires_at <= $1";
        self.execute(sql, args![now]).await
    }
}
