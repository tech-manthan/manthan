//! Web chat: projects, conversations, the message tree, artifacts, share links, memory and chat
//! settings ([`ConversationRepo`]).
//!
//! Writes name the owner and check it inside the same transaction as the write. Reads name a
//! [`Reader`]: `(user_id, org_id)` filters of which exactly one is set.

use std::collections::HashMap;

use async_trait::async_trait;
use manthan_protocol::time::UnixMillis;
use serde_json::Value;
use uuid::Uuid;

use super::{FromRow, Result, Row, SqlRepos, Tx, args, contains, json, limit, page};
use crate::chat::{
    ArtifactRow, ChatSettingsRow, ConversationFilter, ConversationPatch, ConversationRepo,
    ConversationRow, MemoryItemRow, MessageFinish, MessageRow, MessageStatus, ProjectPatch,
    ProjectRow, Reader, ShareLinkRow,
};
use crate::repo::RepoError;
use crate::rows::{Page, PageReq};

impl FromRow for ProjectRow {
    fn from_row(r: &Row) -> Result<Self> {
        Ok(Self {
            id: r.get("id")?,
            user_id: r.get("user_id")?,
            org_id: r.get("org_id")?,
            name: r.get("name")?,
            instructions: r.get("instructions")?,
            archived_at: r.get("archived_at")?,
            created_at: r.get("created_at")?,
            updated_at: r.get("updated_at")?,
        })
    }
}

impl FromRow for ConversationRow {
    fn from_row(r: &Row) -> Result<Self> {
        Ok(Self {
            id: r.get("id")?,
            user_id: r.get("user_id")?,
            org_id: r.get("org_id")?,
            project_id: r.get("project_id")?,
            title: r.get("title")?,
            model: r.get("model")?,
            instructions: r.get("instructions")?,
            pinned: r.get("pinned")?,
            archived_at: r.get("archived_at")?,
            current_leaf_id: r.get("current_leaf_id")?,
            created_at: r.get("created_at")?,
            updated_at: r.get("updated_at")?,
        })
    }
}

impl FromRow for MessageRow {
    fn from_row(r: &Row) -> Result<Self> {
        Ok(Self {
            id: r.get("id")?,
            conversation_id: r.get("conversation_id")?,
            parent_id: r.get("parent_id")?,
            role: r.parse("role")?,
            content: r.json("content")?,
            model: r.get("model")?,
            status: r.parse("status")?,
            error_code: r.get("error_code")?,
            prompt_tokens: r.get("prompt_tokens")?,
            completion_tokens: r.get("completion_tokens")?,
            finish_reason: r.get("finish_reason")?,
            created_at: r.get("created_at")?,
        })
    }
}

impl FromRow for ArtifactRow {
    fn from_row(r: &Row) -> Result<Self> {
        Ok(Self {
            id: r.get("id")?,
            conversation_id: r.get("conversation_id")?,
            message_id: r.get("message_id")?,
            artifact_key: r.get("artifact_key")?,
            version: r.get("version")?,
            kind: r.parse("kind")?,
            title: r.get("title")?,
            language: r.get("language")?,
            content: r.get("content")?,
            created_at: r.get("created_at")?,
        })
    }
}

impl FromRow for ShareLinkRow {
    fn from_row(r: &Row) -> Result<Self> {
        Ok(Self {
            id: r.get("id")?,
            conversation_id: r.get("conversation_id")?,
            created_by: r.get("created_by")?,
            visibility: r.parse("visibility")?,
            org_id: r.get("org_id")?,
            token_hash: r.get("token_hash")?,
            upto_message_id: r.get("upto_message_id")?,
            show_name: r.get("show_name")?,
            created_at: r.get("created_at")?,
            expires_at: r.get("expires_at")?,
            revoked_at: r.get("revoked_at")?,
        })
    }
}

impl FromRow for MemoryItemRow {
    fn from_row(r: &Row) -> Result<Self> {
        Ok(Self {
            id: r.get("id")?,
            user_id: r.get("user_id")?,
            content: r.get("content")?,
            source: r.parse("source")?,
            conversation_id: r.get("conversation_id")?,
            created_at: r.get("created_at")?,
            updated_at: r.get("updated_at")?,
        })
    }
}

impl FromRow for ChatSettingsRow {
    fn from_row(r: &Row) -> Result<Self> {
        Ok(Self {
            user_id: r.get("user_id")?,
            custom_instructions: r.get("custom_instructions")?,
            memory_enabled: r.get("memory_enabled")?,
            settings: r.json("settings")?,
            updated_at: r.get("updated_at")?,
        })
    }
}

/// The owner's conversation, inside the transaction.
async fn own_conversation(tx: &mut Tx, user_id: Uuid, id: Uuid) -> Result<ConversationRow> {
    let sql = "SELECT * FROM conversations WHERE id = $1 AND user_id = $2";
    tx.one(sql, args![id, user_id]).await
}

async fn own_project(tx: &mut Tx, user_id: Uuid, id: Uuid) -> Result<ProjectRow> {
    let sql = "SELECT * FROM projects WHERE id = $1 AND user_id = $2";
    tx.one(sql, args![id, user_id]).await
}

/// Whether the message belongs to the conversation.
async fn in_conversation(tx: &mut Tx, conversation_id: Uuid, message_id: Uuid) -> Result<bool> {
    let sql = "SELECT COUNT(*) AS n FROM messages WHERE id = $1 AND conversation_id = $2";
    Ok(tx.number(sql, args![message_id, conversation_id]).await? > 0)
}

/// The `LIKE` pattern for a search: lower case, and spelled as the stored JSON spells text, so a
/// quote or backslash in the query matches the escaped form in `messages.content`.
fn search_pattern(q: &str) -> String {
    let lower = q.to_lowercase();
    let quoted = serde_json::to_string(&lower).unwrap_or_default();
    let inner = quoted
        .strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .unwrap_or(&lower);
    contains(inner)
}

fn content_text(content: &Value) -> Result<String> {
    if !content.is_array() {
        return Err(RepoError::Constraint(
            "messages.content must be an array".into(),
        ));
    }
    json(content)
}

#[async_trait]
#[allow(clippy::too_many_lines)]
impl ConversationRepo for SqlRepos {
    async fn create_project(&self, row: ProjectRow) -> Result<ProjectRow> {
        let sql = "INSERT INTO projects (id, user_id, org_id, name, instructions, archived_at,
                created_at, updated_at)
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8) RETURNING *";
        self.one(
            sql,
            args![
                row.id,
                row.user_id,
                row.org_id,
                row.name,
                row.instructions,
                row.archived_at,
                row.created_at,
                row.updated_at,
            ],
        )
        .await
    }

    async fn project(&self, reader: Reader, id: Uuid) -> Result<ProjectRow> {
        let (user, org) = reader.split();
        let sql = "SELECT * FROM projects WHERE id = $1
            AND ($2 IS NULL OR user_id = $2) AND ($3 IS NULL OR org_id = $3)";
        self.one(sql, args![id, user, org]).await
    }

    async fn projects(
        &self,
        reader: Reader,
        org_id: Option<Uuid>,
        archived: bool,
    ) -> Result<Vec<ProjectRow>> {
        let rows: Vec<ProjectRow> = match reader {
            Reader::Owner(user) => {
                let sql = "SELECT * FROM projects WHERE user_id = $1
                    AND (($2 IS NULL AND org_id IS NULL) OR org_id = $2)
                    AND ((archived_at IS NOT NULL) = $3) ORDER BY id DESC";
                self.all(sql, args![user, org_id, archived]).await?
            }
            Reader::Org(org) => {
                let sql = "SELECT * FROM projects WHERE org_id = $1
                    AND ((archived_at IS NOT NULL) = $2) ORDER BY id DESC";
                self.all(sql, args![org, archived]).await?
            }
        };
        Ok(rows)
    }

    async fn update_project(
        &self,
        user_id: Uuid,
        id: Uuid,
        patch: ProjectPatch,
        now: UnixMillis,
    ) -> Result<ProjectRow> {
        let mut tx = self.begin().await?;
        let mut p = own_project(&mut tx, user_id, id).await?;
        if let Some(v) = patch.name {
            p.name = v;
        }
        if let Some(v) = patch.instructions {
            p.instructions = v;
        }
        if let Some(v) = patch.archived_at {
            p.archived_at = v;
        }
        let sql = "UPDATE projects SET name = $2, instructions = $3, archived_at = $4,
                updated_at = $5 WHERE id = $1 RETURNING *";
        let row = tx
            .one(sql, args![id, p.name, p.instructions, p.archived_at, now])
            .await?;
        tx.commit().await?;
        Ok(row)
    }

    async fn delete_project(&self, user_id: Uuid, id: Uuid) -> Result<()> {
        let mut tx = self.begin().await?;
        own_project(&mut tx, user_id, id).await?;
        tx.execute(
            "UPDATE conversations SET project_id = NULL WHERE project_id = $1",
            args![id],
        )
        .await?;
        tx.execute("DELETE FROM projects WHERE id = $1", args![id])
            .await?;
        tx.commit().await
    }

    async fn add_project_file(
        &self,
        user_id: Uuid,
        project_id: Uuid,
        file_id: Uuid,
        now: UnixMillis,
    ) -> Result<()> {
        let mut tx = self.begin().await?;
        own_project(&mut tx, user_id, project_id).await?;
        let owned = "SELECT COUNT(*) AS n FROM files WHERE id = $1 AND user_id = $2";
        if tx.number(owned, args![file_id, user_id]).await? == 0 {
            return Err(RepoError::NotFound);
        }
        let sql = "INSERT INTO project_files (project_id, file_id, added_at) VALUES ($1, $2, $3)
            ON CONFLICT DO NOTHING";
        tx.execute(sql, args![project_id, file_id, now]).await?;
        tx.commit().await
    }

    async fn remove_project_file(
        &self,
        user_id: Uuid,
        project_id: Uuid,
        file_id: Uuid,
    ) -> Result<()> {
        let mut tx = self.begin().await?;
        own_project(&mut tx, user_id, project_id).await?;
        let sql = "DELETE FROM project_files WHERE project_id = $1 AND file_id = $2";
        if tx.execute(sql, args![project_id, file_id]).await? == 0 {
            return Err(RepoError::NotFound);
        }
        tx.commit().await
    }

    async fn project_files(&self, reader: Reader, project_id: Uuid) -> Result<Vec<Uuid>> {
        self.project(reader, project_id).await?;
        let sql =
            "SELECT file_id FROM project_files WHERE project_id = $1 ORDER BY added_at, file_id";
        let rows = self.rows(sql, args![project_id]).await?;
        rows.iter().map(|r| r.get("file_id")).collect()
    }

    async fn create_conversation(&self, row: ConversationRow) -> Result<ConversationRow> {
        let mut tx = self.begin().await?;
        if let Some(project) = row.project_id
            && own_project(&mut tx, row.user_id, project).await.is_err()
        {
            return Err(RepoError::ForeignKey("project_id".into()));
        }
        let sql = "INSERT INTO conversations (id, user_id, org_id, project_id, title, model,
                instructions, pinned, archived_at, current_leaf_id, created_at, updated_at)
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12) RETURNING *";
        let out = tx
            .one(
                sql,
                args![
                    row.id,
                    row.user_id,
                    row.org_id,
                    row.project_id,
                    row.title,
                    row.model,
                    row.instructions,
                    row.pinned,
                    row.archived_at,
                    row.current_leaf_id,
                    row.created_at,
                    row.updated_at,
                ],
            )
            .await?;
        tx.commit().await?;
        Ok(out)
    }

    async fn conversation(&self, reader: Reader, id: Uuid) -> Result<ConversationRow> {
        let (user, org) = reader.split();
        let sql = "SELECT * FROM conversations WHERE id = $1
            AND ($2 IS NULL OR user_id = $2) AND ($3 IS NULL OR org_id = $3)";
        self.one(sql, args![id, user, org]).await
    }

    async fn list(
        &self,
        reader: Reader,
        filter: ConversationFilter,
        req: PageReq,
    ) -> Result<Page<ConversationRow>> {
        let (user, org) = reader.split();
        // For an owner, the org scope is exact: NULL means personal rows only.
        let scope_org = if user.is_some() { filter.org_id } else { None };
        let q = filter
            .q
            .as_deref()
            .map(str::trim)
            .filter(|q| !q.is_empty())
            .map(search_pattern);
        let sql = "SELECT c.* FROM conversations c WHERE
                ($1 IS NULL OR c.user_id = $1)
            AND ($2 IS NULL OR c.org_id = $2)
            AND ($1 IS NULL OR ($3 IS NULL AND c.org_id IS NULL) OR c.org_id = $3)
            AND ((c.archived_at IS NOT NULL) = $4)
            AND ($5 = FALSE OR c.pinned = TRUE)
            AND ($6 IS NULL OR c.project_id = $6)
            AND ($7 IS NULL OR LOWER(c.title) LIKE $7 ESCAPE '\\' OR EXISTS (
                SELECT 1 FROM messages m WHERE m.conversation_id = c.id
                    AND LOWER(m.content) LIKE $7 ESCAPE '\\'))
            AND ($8 IS NULL OR EXISTS (SELECT 1 FROM conversations k WHERE k.id = $8 AND (
                    c.pinned < k.pinned
                 OR (c.pinned = k.pinned AND c.updated_at < k.updated_at)
                 OR (c.pinned = k.pinned AND c.updated_at = k.updated_at AND c.id < k.id))))
            ORDER BY c.pinned DESC, c.updated_at DESC, c.id DESC LIMIT $9";
        let args = args![
            user,
            org,
            scope_org,
            filter.archived,
            filter.pinned_only,
            filter.project_id,
            q,
            req.after,
            limit(req),
        ];
        Ok(page(self.all(sql, args).await?, req))
    }

    async fn update_conversation(
        &self,
        user_id: Uuid,
        id: Uuid,
        patch: ConversationPatch,
        now: UnixMillis,
    ) -> Result<ConversationRow> {
        let mut tx = self.begin().await?;
        let mut c = own_conversation(&mut tx, user_id, id).await?;
        if let Some(leaf) = patch.current_leaf_id {
            if !in_conversation(&mut tx, id, leaf).await? {
                return Err(RepoError::ForeignKey("current_leaf_id".into()));
            }
            c.current_leaf_id = Some(leaf);
        }
        if let Some(Some(project)) = patch.project_id
            && own_project(&mut tx, user_id, project).await.is_err()
        {
            return Err(RepoError::ForeignKey("project_id".into()));
        }
        if let Some(v) = patch.title {
            c.title = v;
        }
        if let Some(v) = patch.model {
            c.model = v;
        }
        if let Some(v) = patch.instructions {
            c.instructions = v;
        }
        if let Some(v) = patch.pinned {
            c.pinned = v;
        }
        if let Some(v) = patch.archived_at {
            c.archived_at = v;
        }
        if let Some(v) = patch.project_id {
            c.project_id = v;
        }
        let sql = "UPDATE conversations SET title = $2, model = $3, instructions = $4, pinned = $5,
                archived_at = $6, project_id = $7, current_leaf_id = $8, updated_at = $9
            WHERE id = $1 RETURNING *";
        let row = tx
            .one(
                sql,
                args![
                    id,
                    c.title,
                    c.model,
                    c.instructions,
                    c.pinned,
                    c.archived_at,
                    c.project_id,
                    c.current_leaf_id,
                    now,
                ],
            )
            .await?;
        tx.commit().await?;
        Ok(row)
    }

    async fn delete_conversation(&self, user_id: Uuid, id: Uuid) -> Result<()> {
        let sql = "DELETE FROM conversations WHERE id = $1 AND user_id = $2";
        match self.execute(sql, args![id, user_id]).await? {
            0 => Err(RepoError::NotFound),
            _ => Ok(()),
        }
    }

    async fn delete_personal_conversations(&self, user_id: Uuid) -> Result<u64> {
        let sql = "DELETE FROM conversations WHERE user_id = $1 AND org_id IS NULL";
        self.execute(sql, args![user_id]).await
    }

    async fn delete_older_than(&self, before: UnixMillis) -> Result<u64> {
        let sql = "DELETE FROM conversations WHERE updated_at < $1";
        self.execute(sql, args![before]).await
    }

    async fn append_message(&self, user_id: Uuid, row: MessageRow) -> Result<MessageRow> {
        let content = content_text(&row.content)?;
        let mut tx = self.begin().await?;
        own_conversation(&mut tx, user_id, row.conversation_id).await?;
        if let Some(parent) = row.parent_id
            && !in_conversation(&mut tx, row.conversation_id, parent).await?
        {
            return Err(RepoError::ForeignKey("parent_id".into()));
        }
        let sql = "INSERT INTO messages (id, conversation_id, parent_id, role, content, model,
                status, error_code, prompt_tokens, completion_tokens, created_at)
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11) RETURNING *";
        let out: MessageRow = tx
            .one(
                sql,
                args![
                    row.id,
                    row.conversation_id,
                    row.parent_id,
                    row.role.as_str(),
                    content,
                    row.model,
                    row.status.as_str(),
                    row.error_code,
                    row.prompt_tokens,
                    row.completion_tokens,
                    row.created_at,
                ],
            )
            .await?;
        let sql = "UPDATE conversations SET current_leaf_id = $2, updated_at = $3 WHERE id = $1";
        tx.execute(sql, args![row.conversation_id, row.id, row.created_at])
            .await?;
        tx.commit().await?;
        Ok(out)
    }

    async fn finish_message(
        &self,
        user_id: Uuid,
        id: Uuid,
        finish: MessageFinish,
    ) -> Result<MessageRow> {
        let content = content_text(&finish.content)?;
        let mut tx = self.begin().await?;
        let sql = "SELECT m.* FROM messages m JOIN conversations c ON c.id = m.conversation_id
            WHERE m.id = $1 AND c.user_id = $2";
        let current: MessageRow = tx.one(sql, args![id, user_id]).await?;
        if current.status != MessageStatus::Streaming {
            return Err(RepoError::Conflict("finished"));
        }
        let sql = "UPDATE messages SET content = $2, status = $3, error_code = $4,
                prompt_tokens = $5, completion_tokens = $6, finish_reason = $7
            WHERE id = $1 AND status = 'streaming' RETURNING *";
        let row = tx
            .opt(
                sql,
                args![
                    id,
                    content,
                    finish.status.as_str(),
                    finish.error_code,
                    finish.prompt_tokens,
                    finish.completion_tokens,
                    finish.finish_reason,
                ],
            )
            .await?
            .ok_or(RepoError::Conflict("finished"))?;
        tx.commit().await?;
        Ok(row)
    }

    async fn messages(&self, reader: Reader, conversation_id: Uuid) -> Result<Vec<MessageRow>> {
        self.conversation(reader, conversation_id).await?;
        let sql = "SELECT * FROM messages WHERE conversation_id = $1 ORDER BY id";
        self.all(sql, args![conversation_id]).await
    }

    async fn stop_stale_streams(&self, before: UnixMillis) -> Result<u64> {
        let sql = "UPDATE messages SET status = 'error', error_code = 'shutting_down'
            WHERE status = 'streaming' AND created_at < $1";
        self.execute(sql, args![before]).await
    }

    async fn add_artifact(&self, user_id: Uuid, row: ArtifactRow) -> Result<ArtifactRow> {
        let mut tx = self.begin().await?;
        own_conversation(&mut tx, user_id, row.conversation_id).await?;
        if !in_conversation(&mut tx, row.conversation_id, row.message_id).await? {
            return Err(RepoError::ForeignKey("message_id".into()));
        }
        let sql = "SELECT CAST(COALESCE(MAX(version), 0) AS BIGINT) AS n FROM artifacts
            WHERE conversation_id = $1 AND artifact_key = $2";
        let latest = tx
            .number(sql, args![row.conversation_id, row.artifact_key.clone()])
            .await?;
        if u64::from(row.version) != latest + 1 {
            return Err(RepoError::Conflict("version"));
        }
        let sql = "INSERT INTO artifacts (id, conversation_id, message_id, artifact_key, version,
                kind, title, language, content, created_at)
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10) RETURNING *";
        let out = tx
            .one(
                sql,
                args![
                    row.id,
                    row.conversation_id,
                    row.message_id,
                    row.artifact_key,
                    row.version,
                    row.kind.as_str(),
                    row.title,
                    row.language,
                    row.content,
                    row.created_at,
                ],
            )
            .await?;
        tx.commit().await?;
        Ok(out)
    }

    async fn artifacts(&self, reader: Reader, conversation_id: Uuid) -> Result<Vec<ArtifactRow>> {
        self.conversation(reader, conversation_id).await?;
        let sql = "SELECT * FROM artifacts WHERE conversation_id = $1
            ORDER BY artifact_key, version";
        self.all(sql, args![conversation_id]).await
    }

    async fn create_share(&self, row: ShareLinkRow) -> Result<ShareLinkRow> {
        let mut tx = self.begin().await?;
        own_conversation(&mut tx, row.created_by, row.conversation_id).await?;
        if !in_conversation(&mut tx, row.conversation_id, row.upto_message_id).await? {
            return Err(RepoError::ForeignKey("upto_message_id".into()));
        }
        let sql = "INSERT INTO share_links (id, conversation_id, created_by, visibility, org_id,
                token_hash, upto_message_id, show_name, created_at, expires_at, revoked_at)
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11) RETURNING *";
        let out = tx
            .one(
                sql,
                args![
                    row.id,
                    row.conversation_id,
                    row.created_by,
                    row.visibility.as_str(),
                    row.org_id,
                    row.token_hash,
                    row.upto_message_id,
                    row.show_name,
                    row.created_at,
                    row.expires_at,
                    row.revoked_at,
                ],
            )
            .await?;
        tx.commit().await?;
        Ok(out)
    }

    async fn shares(&self, user_id: Uuid, conversation_id: Uuid) -> Result<Vec<ShareLinkRow>> {
        self.conversation(Reader::Owner(user_id), conversation_id)
            .await?;
        let sql = "SELECT * FROM share_links WHERE conversation_id = $1 ORDER BY id";
        self.all(sql, args![conversation_id]).await
    }

    async fn revoke_share(&self, user_id: Uuid, id: Uuid, now: UnixMillis) -> Result<()> {
        let sql = "UPDATE share_links SET revoked_at = COALESCE(revoked_at, $3)
            WHERE id = $1 AND created_by = $2";
        match self.execute(sql, args![id, user_id, now]).await? {
            0 => Err(RepoError::NotFound),
            _ => Ok(()),
        }
    }

    async fn shared(
        &self,
        token_hash: &str,
        now: UnixMillis,
    ) -> Result<(ShareLinkRow, ConversationRow, Vec<MessageRow>)> {
        let sql = "SELECT * FROM share_links WHERE token_hash = $1 AND revoked_at IS NULL
            AND (expires_at IS NULL OR expires_at > $2)";
        let share: ShareLinkRow = self.one(sql, args![token_hash, now]).await?;
        let sql = "SELECT * FROM conversations WHERE id = $1";
        let conversation: ConversationRow = self.one(sql, args![share.conversation_id]).await?;
        let sql = "SELECT * FROM messages WHERE conversation_id = $1";
        let all: Vec<MessageRow> = self.all(sql, args![conversation.id]).await?;
        let by_id: HashMap<Uuid, &MessageRow> = all.iter().map(|m| (m.id, m)).collect();
        let mut path = Vec::new();
        let mut next = Some(share.upto_message_id);
        while let Some(id) = next {
            let m = by_id.get(&id).ok_or(RepoError::NotFound)?;
            path.push((*m).clone());
            next = m.parent_id;
            if path.len() > all.len() {
                return Err(RepoError::Database("message tree has a cycle".into()));
            }
        }
        path.reverse();
        Ok((share, conversation, path))
    }

    async fn add_memory(&self, row: MemoryItemRow) -> Result<MemoryItemRow> {
        let sql = "INSERT INTO memory_items (id, user_id, content, source, conversation_id,
                created_at, updated_at)
            VALUES ($1, $2, $3, $4, $5, $6, $7) RETURNING *";
        self.one(
            sql,
            args![
                row.id,
                row.user_id,
                row.content,
                row.source.as_str(),
                row.conversation_id,
                row.created_at,
                row.updated_at,
            ],
        )
        .await
    }

    async fn memory(&self, user_id: Uuid) -> Result<Vec<MemoryItemRow>> {
        let sql = "SELECT * FROM memory_items WHERE user_id = $1 ORDER BY id";
        self.all(sql, args![user_id]).await
    }

    async fn delete_memory(&self, user_id: Uuid, id: Uuid) -> Result<()> {
        let sql = "DELETE FROM memory_items WHERE id = $1 AND user_id = $2";
        match self.execute(sql, args![id, user_id]).await? {
            0 => Err(RepoError::NotFound),
            _ => Ok(()),
        }
    }

    async fn clear_memory(&self, user_id: Uuid) -> Result<u64> {
        let sql = "DELETE FROM memory_items WHERE user_id = $1";
        self.execute(sql, args![user_id]).await
    }

    async fn settings(&self, user_id: Uuid, now: UnixMillis) -> Result<ChatSettingsRow> {
        let sql = "SELECT * FROM chat_settings WHERE user_id = $1";
        Ok(self
            .opt(sql, args![user_id])
            .await?
            .unwrap_or(ChatSettingsRow {
                user_id,
                custom_instructions: String::new(),
                memory_enabled: false,
                settings: Value::Object(serde_json::Map::new()),
                updated_at: now,
            }))
    }

    async fn put_settings(&self, row: ChatSettingsRow) -> Result<ChatSettingsRow> {
        if !row.settings.is_object() {
            return Err(RepoError::Constraint(
                "chat_settings.settings must be an object".into(),
            ));
        }
        let sql = "INSERT INTO chat_settings (user_id, custom_instructions, memory_enabled,
                settings, updated_at)
            VALUES ($1, $2, $3, $4, $5)
            ON CONFLICT (user_id) DO UPDATE SET custom_instructions = excluded.custom_instructions,
                memory_enabled = excluded.memory_enabled, settings = excluded.settings,
                updated_at = excluded.updated_at
            RETURNING *";
        self.one(
            sql,
            args![
                row.user_id,
                row.custom_instructions,
                row.memory_enabled,
                json(&row.settings)?,
                row.updated_at,
            ],
        )
        .await
    }
}
