//! Web chat storage (`docs/specs/server-v1.md` § Web chat): projects, conversations, the message
//! tree, artifacts, share links, memory, per-user chat settings and stored `/v1/responses`
//! objects. Rows and [`ConversationRepo`], [`ResponseRepo`].
//!
//! Every write names the owner (`user_id`): another user's conversation is `NotFound`, so a
//! handler cannot leak one by forgetting a check. Reads name a [`Reader`]: the owner, or an
//! organisation whose owners and admins may read everything made in it (the handler checks the
//! caller's live membership and role first). Org shares are read through
//! [`ConversationRepo::shared`], which checks the link, not the owner.

#![allow(missing_docs)]

use async_trait::async_trait;
use manthan_protocol::time::UnixMillis;
use serde_json::Value;
use uuid::Uuid;

use crate::repo::RepoError;
use crate::rows::{Page, PageReq};

text_enum! {
    /// `messages.role`.
    MessageRole { System => "system", User => "user", Assistant => "assistant", Tool => "tool" }
}
text_enum! {
    /// `messages.status`.
    MessageStatus {
        Complete => "complete", Streaming => "streaming", Stopped => "stopped", Error => "error",
    }
}
text_enum! {
    /// `artifacts.kind`.
    ArtifactKind {
        Code => "code", Document => "document", Html => "html", Svg => "svg", Diagram => "diagram",
    }
}
text_enum! {
    /// `share_links.visibility`.
    ShareVisibility { Org => "org", Public => "public" }
}
text_enum! {
    /// `memory_items.source`.
    MemorySource { User => "user", Assistant => "assistant" }
}

/// Whose rows a read may see.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reader {
    /// Rows this user made.
    Owner(Uuid),
    /// Every row made in this organisation, by any member, also by people who left.
    Org(Uuid),
}

impl Reader {
    /// `(user_id, org_id)` filters for SQL: exactly one is set.
    #[must_use]
    pub const fn split(self) -> (Option<Uuid>, Option<Uuid>) {
        match self {
            Self::Owner(u) => (Some(u), None),
            Self::Org(o) => (None, Some(o)),
        }
    }

    /// Whether a row with this owner and org is visible.
    #[must_use]
    pub fn sees(self, user_id: Uuid, org_id: Option<Uuid>) -> bool {
        match self {
            Self::Owner(u) => u == user_id,
            Self::Org(o) => org_id == Some(o),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectRow {
    pub id: Uuid,
    pub user_id: Uuid,
    pub org_id: Option<Uuid>,
    pub name: String,
    pub instructions: String,
    pub archived_at: Option<UnixMillis>,
    pub created_at: UnixMillis,
    pub updated_at: UnixMillis,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProjectPatch {
    pub name: Option<String>,
    pub instructions: Option<String>,
    pub archived_at: Option<Option<UnixMillis>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConversationRow {
    pub id: Uuid,
    pub user_id: Uuid,
    pub org_id: Option<Uuid>,
    pub project_id: Option<Uuid>,
    pub title: String,
    pub model: String,
    pub instructions: String,
    pub pinned: bool,
    pub archived_at: Option<UnixMillis>,
    pub current_leaf_id: Option<Uuid>,
    pub created_at: UnixMillis,
    pub updated_at: UnixMillis,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ConversationPatch {
    pub title: Option<String>,
    pub model: Option<String>,
    pub instructions: Option<String>,
    pub pinned: Option<bool>,
    pub archived_at: Option<Option<UnixMillis>>,
    pub project_id: Option<Option<Uuid>>,
    /// Must be a message of this conversation (`ForeignKey` otherwise).
    pub current_leaf_id: Option<Uuid>,
}

/// `ConversationRepo::list` filter. `q` matches titles and message text (case-insensitive for
/// ASCII; never `LIKE` on user input without escaping).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ConversationFilter {
    pub q: Option<String>,
    pub project_id: Option<Uuid>,
    /// For [`Reader::Owner`]: the org the rows were made in; `None` = personal rows only (no
    /// org). Ignored for [`Reader::Org`].
    pub org_id: Option<Uuid>,
    pub archived: bool,
    pub pinned_only: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct MessageRow {
    pub id: Uuid,
    pub conversation_id: Uuid,
    pub parent_id: Option<Uuid>,
    pub role: MessageRole,
    /// JSON array of content parts (server-v1.md § Message content).
    pub content: Value,
    pub model: Option<String>,
    pub status: MessageStatus,
    pub error_code: Option<String>,
    pub prompt_tokens: u32,
    pub completion_tokens: u32,
    /// Why the model stopped (`stop`, `length`, `content_filter`, ...); set when an answer ends.
    pub finish_reason: Option<String>,
    pub created_at: UnixMillis,
}

/// The end state of a streamed assistant message.
#[derive(Clone, Debug, PartialEq)]
pub struct MessageFinish {
    pub content: Value,
    pub status: MessageStatus,
    pub error_code: Option<String>,
    pub prompt_tokens: u32,
    pub completion_tokens: u32,
    pub finish_reason: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ArtifactRow {
    pub id: Uuid,
    pub conversation_id: Uuid,
    pub message_id: Uuid,
    pub artifact_key: String,
    pub version: u32,
    pub kind: ArtifactKind,
    pub title: String,
    pub language: String,
    pub content: String,
    pub created_at: UnixMillis,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShareLinkRow {
    pub id: Uuid,
    pub conversation_id: Uuid,
    pub created_by: Uuid,
    pub visibility: ShareVisibility,
    pub org_id: Option<Uuid>,
    pub token_hash: String,
    pub upto_message_id: Uuid,
    /// The shared page names the person who shared it.
    pub show_name: bool,
    pub created_at: UnixMillis,
    pub expires_at: Option<UnixMillis>,
    pub revoked_at: Option<UnixMillis>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MemoryItemRow {
    pub id: Uuid,
    pub user_id: Uuid,
    pub content: String,
    pub source: MemorySource,
    pub conversation_id: Option<Uuid>,
    pub created_at: UnixMillis,
    pub updated_at: UnixMillis,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ChatSettingsRow {
    pub user_id: Uuid,
    pub custom_instructions: String,
    pub memory_enabled: bool,
    pub settings: Value,
    pub updated_at: UnixMillis,
}

/// Projects, conversations, messages, artifacts, shares, memory and chat settings.
#[async_trait]
pub trait ConversationRepo: Send + Sync + 'static {
    async fn create_project(&self, row: ProjectRow) -> Result<ProjectRow, RepoError>;
    async fn project(&self, reader: Reader, id: Uuid) -> Result<ProjectRow, RepoError>;
    /// Newest first. For [`Reader::Owner`], `org_id` is the org they were made in (`None` =
    /// personal); ignored for [`Reader::Org`].
    async fn projects(
        &self,
        reader: Reader,
        org_id: Option<Uuid>,
        archived: bool,
    ) -> Result<Vec<ProjectRow>, RepoError>;
    async fn update_project(
        &self,
        user_id: Uuid,
        id: Uuid,
        patch: ProjectPatch,
        now: UnixMillis,
    ) -> Result<ProjectRow, RepoError>;
    /// Deletes the project; its conversations stay, without a project.
    async fn delete_project(&self, user_id: Uuid, id: Uuid) -> Result<(), RepoError>;
    /// The file must belong to the same user (`NotFound` otherwise).
    async fn add_project_file(
        &self,
        user_id: Uuid,
        project_id: Uuid,
        file_id: Uuid,
        now: UnixMillis,
    ) -> Result<(), RepoError>;
    async fn remove_project_file(
        &self,
        user_id: Uuid,
        project_id: Uuid,
        file_id: Uuid,
    ) -> Result<(), RepoError>;
    async fn project_files(&self, reader: Reader, project_id: Uuid)
    -> Result<Vec<Uuid>, RepoError>;

    async fn create_conversation(&self, row: ConversationRow)
    -> Result<ConversationRow, RepoError>;
    async fn conversation(&self, reader: Reader, id: Uuid) -> Result<ConversationRow, RepoError>;
    /// Pinned first, then newest `updated_at`, then newest id; `page.after` is the id of the
    /// last row of the previous page.
    async fn list(
        &self,
        reader: Reader,
        filter: ConversationFilter,
        page: PageReq,
    ) -> Result<Page<ConversationRow>, RepoError>;
    async fn update_conversation(
        &self,
        user_id: Uuid,
        id: Uuid,
        patch: ConversationPatch,
        now: UnixMillis,
    ) -> Result<ConversationRow, RepoError>;
    /// Hard delete with messages, artifacts and share links.
    async fn delete_conversation(&self, user_id: Uuid, id: Uuid) -> Result<(), RepoError>;
    /// Deletes every personal conversation of the user (not those made in an org, which belong
    /// to the org); returns how many.
    async fn delete_personal_conversations(&self, user_id: Uuid) -> Result<u64, RepoError>;
    /// Retention: deletes conversations not updated since `before`; returns how many.
    async fn delete_older_than(&self, before: UnixMillis) -> Result<u64, RepoError>;

    /// Atomic: inserts the message and makes it the conversation's current leaf. `parent_id`
    /// must be in the same conversation (`ForeignKey`). An edit or regenerate is a new message
    /// with the same parent as the one it replaces.
    async fn append_message(&self, user_id: Uuid, row: MessageRow)
    -> Result<MessageRow, RepoError>;
    /// Sets the final content of a `streaming` message. `Conflict("finished")` if it is no longer
    /// streaming.
    async fn finish_message(
        &self,
        user_id: Uuid,
        id: Uuid,
        finish: MessageFinish,
    ) -> Result<MessageRow, RepoError>;
    /// Every message of the conversation (the whole tree), oldest first.
    async fn messages(
        &self,
        reader: Reader,
        conversation_id: Uuid,
    ) -> Result<Vec<MessageRow>, RepoError>;
    /// Marks `streaming` messages older than `before` as `error` with `error_code`
    /// `shutting_down` (after a crash or restart); returns how many.
    async fn stop_stale_streams(&self, before: UnixMillis) -> Result<u64, RepoError>;

    /// `version` must be one more than the latest of the key (`Conflict("version")`).
    async fn add_artifact(&self, user_id: Uuid, row: ArtifactRow)
    -> Result<ArtifactRow, RepoError>;
    async fn artifacts(
        &self,
        reader: Reader,
        conversation_id: Uuid,
    ) -> Result<Vec<ArtifactRow>, RepoError>;

    /// The creator must own the conversation.
    async fn create_share(&self, row: ShareLinkRow) -> Result<ShareLinkRow, RepoError>;
    async fn shares(
        &self,
        user_id: Uuid,
        conversation_id: Uuid,
    ) -> Result<Vec<ShareLinkRow>, RepoError>;
    async fn revoke_share(&self, user_id: Uuid, id: Uuid, now: UnixMillis)
    -> Result<(), RepoError>;
    /// A live link by token hash, with the conversation and the messages on the path from the
    /// root to `upto_message_id`. The caller checks visibility (org membership) itself.
    async fn shared(
        &self,
        token_hash: &str,
        now: UnixMillis,
    ) -> Result<(ShareLinkRow, ConversationRow, Vec<MessageRow>), RepoError>;

    async fn add_memory(&self, row: MemoryItemRow) -> Result<MemoryItemRow, RepoError>;
    async fn memory(&self, user_id: Uuid) -> Result<Vec<MemoryItemRow>, RepoError>;
    async fn delete_memory(&self, user_id: Uuid, id: Uuid) -> Result<(), RepoError>;
    async fn clear_memory(&self, user_id: Uuid) -> Result<u64, RepoError>;

    /// Defaults (empty, memory off) when the user has no row yet.
    async fn settings(&self, user_id: Uuid, now: UnixMillis) -> Result<ChatSettingsRow, RepoError>;
    async fn put_settings(&self, row: ChatSettingsRow) -> Result<ChatSettingsRow, RepoError>;
}

#[derive(Clone, Debug, PartialEq)]
pub struct StoredResponseRow {
    pub id: Uuid,
    pub user_id: Uuid,
    pub org_id: Option<Uuid>,
    pub previous_id: Option<Uuid>,
    pub model: String,
    pub body: Value,
    pub created_at: UnixMillis,
    pub expires_at: UnixMillis,
}

/// Stored `/v1/responses` objects (`store: true`), for `previous_response_id`.
#[async_trait]
pub trait ResponseRepo: Send + Sync + 'static {
    /// `previous_id` must belong to the same user (`NotFound`).
    async fn put(&self, row: StoredResponseRow) -> Result<StoredResponseRow, RepoError>;
    /// Unexpired and owned by `user_id`.
    async fn get(
        &self,
        user_id: Uuid,
        id: Uuid,
        now: UnixMillis,
    ) -> Result<StoredResponseRow, RepoError>;
    async fn delete(&self, user_id: Uuid, id: Uuid) -> Result<(), RepoError>;
    async fn purge_expired(&self, now: UnixMillis) -> Result<u64, RepoError>;
}
