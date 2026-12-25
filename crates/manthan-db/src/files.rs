//! Uploaded files (`docs/specs/server-v1.md` § Files): metadata rows ([`FileRepo`]) and the bytes
//! ([`FileStore`]). One file store holds the bytes under an opaque key; a local directory for one
//! server, an object store for a cluster. The database never holds file bytes.

#![allow(missing_docs)]

use std::pin::Pin;

use async_trait::async_trait;
use futures::Stream;
use manthan_protocol::time::UnixMillis;
use uuid::Uuid;

use crate::repo::RepoError;
use crate::rows::{Page, PageReq};

text_enum! {
    /// `files.purpose`.
    FilePurpose {
        Chat => "chat", Project => "project", Vision => "vision", Audio => "audio",
        UserData => "user_data",
    }
}
text_enum! {
    /// `files.status`.
    FileStatus { Uploaded => "uploaded", Processed => "processed", Error => "error" }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileRow {
    pub id: Uuid,
    pub user_id: Uuid,
    pub org_id: Option<Uuid>,
    pub purpose: FilePurpose,
    pub filename: String,
    pub media_type: String,
    pub bytes: u64,
    pub sha256: String,
    pub storage_key: String,
    pub status: FileStatus,
    pub created_at: UnixMillis,
    pub expires_at: Option<UnixMillis>,
}

/// File metadata. Reads and deletes name the owner; another user's file is `NotFound`.
#[async_trait]
pub trait FileRepo: Send + Sync + 'static {
    /// `Conflict("storage_key")`.
    async fn create(&self, row: FileRow) -> Result<FileRow, RepoError>;
    async fn get(&self, user_id: Uuid, id: Uuid) -> Result<FileRow, RepoError>;
    async fn list(
        &self,
        user_id: Uuid,
        purpose: Option<FilePurpose>,
        page: PageReq,
    ) -> Result<Page<FileRow>, RepoError>;
    async fn set_status(&self, id: Uuid, status: FileStatus) -> Result<(), RepoError>;
    /// Deletes the row and returns it, so the caller can delete the bytes.
    async fn delete(&self, user_id: Uuid, id: Uuid) -> Result<FileRow, RepoError>;
    /// Bytes stored by one user, for the per-plan storage cap.
    async fn bytes_used(&self, user_id: Uuid) -> Result<u64, RepoError>;
    /// Rows that expired before `now`, oldest first, at most `limit` (the cleanup job deletes
    /// their bytes, then the rows).
    async fn expired(&self, now: UnixMillis, limit: u32) -> Result<Vec<FileRow>, RepoError>;
    /// A file made in this organisation, whoever uploaded it (for its owners and admins; the
    /// handler checks the role).
    async fn org_get(&self, org_id: Uuid, id: Uuid) -> Result<FileRow, RepoError>;
    /// Every file made in this organisation, newest first.
    async fn org_list(
        &self,
        org_id: Uuid,
        purpose: Option<FilePurpose>,
        page: PageReq,
    ) -> Result<Page<FileRow>, RepoError>;
}

/// Why the file store failed.
#[derive(thiserror::Error, Debug, Clone, PartialEq, Eq)]
pub enum FileStoreError {
    #[error("no such file")]
    NotFound,
    /// More bytes than the caller allowed; nothing was kept.
    #[error("file larger than {limit} bytes")]
    TooLarge { limit: u64 },
    /// Disk full, permission, network: the message has no paths or credentials.
    #[error("file store: {0}")]
    Io(String),
}

/// A stream of file bytes.
pub type ByteStream =
    Pin<Box<dyn Stream<Item = Result<bytes::Bytes, FileStoreError>> + Send + 'static>>;

/// What [`FileStore::put`] stored.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredBlob {
    pub bytes: u64,
    /// Lowercase hex SHA-256 of the content.
    pub sha256: String,
}

/// Where file bytes live. Keys are opaque, chosen by the caller (the file's UUID), and never a
/// path from a user. An implementation writes to a temporary name and renames, so a reader never
/// sees half a file.
#[async_trait]
pub trait FileStore: Send + Sync + 'static {
    /// Stores the stream under `key`; stops with `TooLarge` past `max_bytes` and keeps nothing.
    async fn put(
        &self,
        key: &str,
        body: ByteStream,
        max_bytes: u64,
    ) -> Result<StoredBlob, FileStoreError>;
    async fn get(&self, key: &str) -> Result<ByteStream, FileStoreError>;
    /// Deleting a missing key is not an error.
    async fn delete(&self, key: &str) -> Result<(), FileStoreError>;
    /// For `doctor` and `/readyz`.
    async fn check(&self) -> Result<(), FileStoreError>;
}
