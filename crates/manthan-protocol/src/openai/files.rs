//! The Files API: `POST /v1/files` (multipart), `GET /v1/files`, `GET`/`DELETE
//! /v1/files/{file_id}`, `GET /v1/files/{file_id}/content` (`docs/specs/server-v1.md` § Files).

use serde::{Deserialize, Serialize};

use crate::ids::FileId;

wire_enum! {
    /// What a file is for.
    pub enum FilePurpose {
        /// Attached to a chat message.
        Chat,
        /// Part of a project.
        Project,
        /// An image for a vision model.
        Vision,
        /// Audio to transcribe.
        Audio,
        /// Anything else the caller keeps (OpenAI's `user_data`).
        UserData,
    }
}

wire_enum! {
    /// Processing state.
    pub enum FileStatus {
        /// Stored.
        Uploaded,
        /// Text extracted and ready to use.
        Processed,
        /// Could not be read.
        Error,
    }
}

/// A file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct FileObject {
    /// `file_…`.
    pub id: FileId,
    /// Always `file`.
    pub object: String,
    /// Size.
    pub bytes: u64,
    /// Unix seconds.
    pub created_at: i64,
    /// Unix seconds; `null` = kept until deleted.
    #[serde(default)]
    pub expires_at: Option<i64>,
    /// Name given at upload.
    pub filename: String,
    /// Purpose.
    pub purpose: FilePurpose,
    /// State.
    pub status: FileStatus,
    /// Detected media type.
    pub content_type: String,
}

/// The multipart form of `POST /v1/files`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct FileUpload {
    /// The file (at most `files.max_bytes`).
    #[cfg_attr(feature = "openapi", schema(value_type = String, format = Binary))]
    pub file: String,
    /// Purpose.
    pub purpose: FilePurpose,
    /// Delete after this many seconds (at most the `files.default_ttl` cap, when set).
    #[serde(default)]
    pub expires_after_seconds: Option<u64>,
}

/// `DELETE /v1/files/{file_id}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct FileDeleted {
    /// The file.
    pub id: FileId,
    /// Always `file`.
    pub object: String,
    /// Always `true`.
    pub deleted: bool,
}
