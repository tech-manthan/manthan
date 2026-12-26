//! MCP connectors of the web chat: remote MCP servers an admin registered, with
//! [`ConnectorRepo`].

#![allow(missing_docs)]

use async_trait::async_trait;
use manthan_protocol::time::UnixMillis;
use serde_json::Value;
use uuid::Uuid;

use crate::repo::RepoError;
use crate::rows::NewAuditRow;

text_enum! {
    /// `mcp_connectors.auth_kind`.
    ConnectorAuth {
        None => "none", Bearer => "bearer", OauthClientCredentials => "oauth_client_credentials",
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ConnectorRow {
    pub id: Uuid,
    /// Lowercase slug, unique; the prefix of the model's tool names.
    pub name: String,
    pub title: String,
    pub url: String,
    pub enabled: bool,
    pub auth_kind: ConnectorAuth,
    /// The bearer token or OAuth client secret, sealed. Required unless `auth_kind` is `none`.
    pub secret_sealed: Option<String>,
    /// JSON object of non-secret settings.
    pub settings: Value,
    /// JSON array: the tools listed at the last test.
    pub tools: Value,
    pub tools_checked_at: Option<UnixMillis>,
    pub created_by: Option<Uuid>,
    pub created_at: UnixMillis,
    pub updated_at: UnixMillis,
}

#[async_trait]
pub trait ConnectorRepo: Send + Sync + 'static {
    /// Stores a new connector with its audit row. `Conflict("connector_name")` when the name is
    /// taken.
    async fn create(
        &self,
        row: ConnectorRow,
        audit: NewAuditRow,
    ) -> Result<ConnectorRow, RepoError>;
    async fn get(&self, id: Uuid) -> Result<ConnectorRow, RepoError>;
    /// By name.
    async fn list(&self) -> Result<Vec<ConnectorRow>, RepoError>;
    /// Replaces every column but `id`, `created_by` and `created_at`, with its audit row.
    /// `NotFound`, `Conflict("connector_name")`.
    async fn update(
        &self,
        row: ConnectorRow,
        audit: NewAuditRow,
    ) -> Result<ConnectorRow, RepoError>;
    /// Stores the tools of the last test.
    async fn set_tools(
        &self,
        id: Uuid,
        tools: Value,
        now: UnixMillis,
    ) -> Result<ConnectorRow, RepoError>;
    /// Removes the connector, with its audit row. `NotFound`.
    async fn delete(&self, id: Uuid, audit: NewAuditRow) -> Result<(), RepoError>;
}
