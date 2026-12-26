//! `mcp_connectors`: the web chat's remote MCP servers.

use async_trait::async_trait;
use manthan_protocol::time::UnixMillis;
use serde_json::Value;
use uuid::Uuid;

use super::{FromRow, Result, Row, SqlRepos, args, json};
use crate::connectors::{ConnectorRepo, ConnectorRow};
use crate::repo::RepoError;
use crate::rows::NewAuditRow;

impl FromRow for ConnectorRow {
    fn from_row(r: &Row) -> Result<Self> {
        Ok(Self {
            id: r.get("id")?,
            name: r.get("name")?,
            title: r.get("title")?,
            url: r.get("url")?,
            enabled: r.get("enabled")?,
            auth_kind: r.parse("auth_kind")?,
            secret_sealed: r.get("secret_sealed")?,
            settings: r.json("settings")?,
            tools: r.json("tools")?,
            tools_checked_at: r.get("tools_checked_at")?,
            created_by: r.get("created_by")?,
            created_at: r.get("created_at")?,
            updated_at: r.get("updated_at")?,
        })
    }
}

fn object(v: &Value) -> Result<String> {
    if v.is_object() {
        json(v)
    } else {
        Err(RepoError::Constraint("mcp_connectors.settings".into()))
    }
}

fn array(v: &Value) -> Result<String> {
    if v.is_array() {
        json(v)
    } else {
        Err(RepoError::Constraint("mcp_connectors.tools".into()))
    }
}

#[async_trait]
impl ConnectorRepo for SqlRepos {
    async fn create(&self, row: ConnectorRow, audit: NewAuditRow) -> Result<ConnectorRow> {
        let mut tx = self.begin().await?;
        let sql = "INSERT INTO mcp_connectors (id, name, title, url, enabled, auth_kind,
                secret_sealed, settings, tools, tools_checked_at, created_by, created_at,
                updated_at)
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13)
            RETURNING *";
        let args = args![
            row.id,
            row.name,
            row.title,
            row.url,
            row.enabled,
            row.auth_kind.as_str(),
            row.secret_sealed,
            object(&row.settings)?,
            array(&row.tools)?,
            row.tools_checked_at,
            row.created_by,
            row.created_at,
            row.updated_at,
        ];
        let stored = tx.one(sql, args).await?;
        tx.insert_audit(audit).await?;
        tx.commit().await?;
        Ok(stored)
    }

    async fn get(&self, id: Uuid) -> Result<ConnectorRow> {
        self.one("SELECT * FROM mcp_connectors WHERE id = $1", args![id])
            .await
    }

    async fn list(&self) -> Result<Vec<ConnectorRow>> {
        self.all("SELECT * FROM mcp_connectors ORDER BY name", args![])
            .await
    }

    async fn update(&self, row: ConnectorRow, audit: NewAuditRow) -> Result<ConnectorRow> {
        let mut tx = self.begin().await?;
        let sql = "UPDATE mcp_connectors SET name = $2, title = $3, url = $4, enabled = $5,
                auth_kind = $6, secret_sealed = $7, settings = $8, tools = $9,
                tools_checked_at = $10, updated_at = $11
            WHERE id = $1 RETURNING *";
        let args = args![
            row.id,
            row.name,
            row.title,
            row.url,
            row.enabled,
            row.auth_kind.as_str(),
            row.secret_sealed,
            object(&row.settings)?,
            array(&row.tools)?,
            row.tools_checked_at,
            row.updated_at,
        ];
        let Some(stored) = tx.opt::<ConnectorRow>(sql, args).await? else {
            return Err(RepoError::NotFound);
        };
        tx.insert_audit(audit).await?;
        tx.commit().await?;
        Ok(stored)
    }

    async fn set_tools(&self, id: Uuid, tools: Value, now: UnixMillis) -> Result<ConnectorRow> {
        let sql = "UPDATE mcp_connectors SET tools = $2, tools_checked_at = $3
            WHERE id = $1 RETURNING *";
        self.one(sql, args![id, array(&tools)?, now]).await
    }

    async fn delete(&self, id: Uuid, audit: NewAuditRow) -> Result<()> {
        let mut tx = self.begin().await?;
        let n = tx
            .execute("DELETE FROM mcp_connectors WHERE id = $1", args![id])
            .await?;
        if n == 0 {
            return Err(RepoError::NotFound);
        }
        tx.insert_audit(audit).await?;
        tx.commit().await?;
        Ok(())
    }
}
