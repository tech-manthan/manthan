//! The Files API: `/v1/files` (api.md § Files). Upload once, then refer to the file by id.
//!
//! Metadata is a `files` row; the bytes go to the [`manthan_db::FileStore`] under a random key,
//! never the file name, with the SHA-256 taken while streaming. Another person's file answers 404
//! like a missing one. Content is always a download (`Content-Disposition: attachment`,
//! `nosniff`), never rendered inline.

use std::fmt::Write as _;
use std::time::Duration;

use axum::Json;
use axum::body::Body;
use axum::extract::{Request, State};
use axum::response::{IntoResponse, Response};
use futures::StreamExt as _;
use manthan_db::{FilePurpose as DbPurpose, FileRow, FileStatus as DbStatus, FileStoreError};
use manthan_flags::{EvalContext, FlagsExt as _};
use manthan_protocol::error::ErrorCode;
use manthan_protocol::ids::{FileId, FileKind};
use manthan_protocol::manthan::common::ListPage;
use manthan_protocol::openai::files::{FileDeleted, FileObject, FilePurpose, FileStatus};
use manthan_protocol::time::UnixMillis;
use serde::Deserialize;

use crate::AppState;
use crate::authz::Caller;
use crate::body::{ApiPath, ApiQuery};
use crate::error::ApiError;
use crate::me::{Paging, list};
use crate::upload;
use crate::v1::admit_caller;

const MAX_PARAM: &str = "files.max_bytes";
const QUOTA_PARAM: &str = "files.storage_per_user_mb";

fn enabled(state: &AppState, caller: &Caller) -> Result<EvalContext, ApiError> {
    let who = admit_caller(state, caller)?;
    if !state.flags.features_files(&who) {
        return Err(ApiError::new(ErrorCode::FeatureDisabled).param("features.files"));
    }
    Ok(who)
}

const fn to_db(p: FilePurpose) -> DbPurpose {
    match p {
        FilePurpose::Chat => DbPurpose::Chat,
        FilePurpose::Project => DbPurpose::Project,
        FilePurpose::Vision => DbPurpose::Vision,
        FilePurpose::Audio => DbPurpose::Audio,
        FilePurpose::UserData => DbPurpose::UserData,
    }
}

const fn from_db(p: DbPurpose) -> FilePurpose {
    match p {
        DbPurpose::Chat => FilePurpose::Chat,
        DbPurpose::Project => FilePurpose::Project,
        DbPurpose::Vision => FilePurpose::Vision,
        DbPurpose::Audio => FilePurpose::Audio,
        DbPurpose::UserData => FilePurpose::UserData,
    }
}

/// The API view of a row.
#[must_use]
pub fn view(row: &FileRow) -> FileObject {
    FileObject {
        id: FileId::from_uuid(row.id),
        object: "file".to_owned(),
        bytes: row.bytes,
        created_at: row.created_at.as_secs(),
        expires_at: row.expires_at.map(UnixMillis::as_secs),
        filename: row.filename.clone(),
        purpose: from_db(row.purpose),
        status: match row.status {
            DbStatus::Uploaded => FileStatus::Uploaded,
            DbStatus::Processed => FileStatus::Processed,
            DbStatus::Error => FileStatus::Error,
        },
        content_type: row.media_type.clone(),
    }
}

/// What was stored before the rest of the form was read.
struct Stored {
    key: String,
    filename: String,
    media_type: String,
    bytes: u64,
    sha256: String,
}

#[derive(Default)]
struct UploadForm {
    file: Option<Stored>,
    purpose: Option<FilePurpose>,
    expires_after: Option<u64>,
}

/// Streams the `file` field into the store while hashing it; `limit` is the smaller of the
/// upload cap and the room left in the person's storage.
async fn store_field(
    state: &AppState,
    mut field: axum::extract::multipart::Field<'_>,
    limit: u64,
    param: &'static str,
) -> Result<Stored, ApiError> {
    let filename = upload::clean_filename(field.file_name());
    let declared = upload::declared_type(field.content_type());
    let key = uuid::Uuid::now_v7().simple().to_string();
    let (tx, rx) = tokio::sync::mpsc::channel::<Result<bytes::Bytes, FileStoreError>>(4);
    let body = Box::pin(futures::stream::unfold(rx, |mut rx| async move {
        rx.recv().await.map(|item| (item, rx))
    }));
    let mut head = Vec::new();
    let mut failure = None;
    let feed = async {
        loop {
            match field.chunk().await {
                Ok(Some(chunk)) => {
                    if head.len() < 16 {
                        head.extend(chunk.iter().take(16 - head.len()));
                    }
                    if tx.send(Ok(chunk)).await.is_err() {
                        break; // The store stopped (too large, or a disk error).
                    }
                }
                Ok(None) => break,
                Err(error) => {
                    failure = Some(upload::read_error(&error, param));
                    let _ = tx
                        .send(Err(FileStoreError::Io("upload interrupted".into())))
                        .await;
                    break;
                }
            }
        }
        drop(tx);
    };
    let (stored, ()) = tokio::join!(state.files.put(&key, body, limit), feed);
    if let Some(error) = failure {
        return Err(error);
    }
    let blob = match stored {
        Ok(blob) => blob,
        Err(FileStoreError::TooLarge { .. }) => return Err(upload::too_large(param)),
        Err(error) => {
            tracing::warn!(%error, "file store");
            return Err(ApiError::new(ErrorCode::InsufficientStorage));
        }
    };
    let media_type = upload::sniff(&head).map_or(declared, str::to_owned);
    Ok(Stored {
        key,
        filename,
        media_type,
        bytes: blob.bytes,
        sha256: blob.sha256,
    })
}

async fn read_upload(
    state: &AppState,
    req: Request,
    limit: u64,
    param: &'static str,
) -> Result<UploadForm, ApiError> {
    let mut form = upload::open(state, req, limit, param).await?;
    let mut out = UploadForm::default();
    while let Some(field) = upload::next(&mut form, param).await? {
        let name = field.name().unwrap_or_default().to_owned();
        match name.as_str() {
            "file" if out.file.is_none() => {
                out.file = Some(store_field(state, field, limit, param).await?);
            }
            "purpose" => {
                let value = upload::text(field, param).await?;
                let parsed = serde_json::from_value(serde_json::Value::String(value));
                out.purpose = Some(parsed.map_err(|_| {
                    ApiError::new(ErrorCode::InvalidBody)
                        .param("purpose")
                        .message("`purpose` must be chat, project, vision, audio or user_data.")
                })?);
            }
            // The OpenAI SDKs send `expires_after[anchor]=created_at` and `expires_after[seconds]`.
            "expires_after[anchor]" => {
                if upload::text(field, param).await?.trim() != "created_at" {
                    return Err(ApiError::new(ErrorCode::InvalidBody)
                        .param("expires_after[anchor]")
                        .message("`expires_after[anchor]` must be created_at."));
                }
            }
            "expires_after_seconds" | "expires_after[seconds]" => {
                let value = upload::text(field, param).await?;
                let seconds = value.trim().parse::<u64>().ok().filter(|s| *s > 0);
                out.expires_after = Some(seconds.ok_or_else(|| {
                    ApiError::new(ErrorCode::InvalidBody)
                        .param("expires_after_seconds")
                        .message("`expires_after_seconds` must be a whole number above 0.")
                })?);
            }
            other => {
                return Err(ApiError::new(ErrorCode::InvalidBody)
                    .param(other)
                    .message("Unknown form field."));
            }
        }
    }
    Ok(out)
}

/// When an upload expires: what was asked, at most `files.default_ttl` when that is set.
fn expiry(now: UnixMillis, asked: Option<u64>, ttl: Duration) -> Option<UnixMillis> {
    let asked = asked.map(Duration::from_secs);
    let keep = if ttl.is_zero() {
        asked
    } else {
        Some(asked.map_or(ttl, |a| a.min(ttl)))
    };
    keep.map(|d| now.saturating_add(d))
}

/// `POST /v1/files` (multipart: `file`, `purpose`, optional `expires_after_seconds`).
///
/// # Errors
/// 403 `feature_disabled`; 413 `request_too_large` with `param` = `files.max_bytes` or
/// `files.storage_per_user_mb`; 400 for a bad form; 507 when the store fails.
pub async fn upload(
    State(state): State<AppState>,
    caller: Caller,
    req: Request,
) -> Result<Json<FileObject>, ApiError> {
    let who = enabled(&state, &caller)?;
    // A file uploaded in an organisation belongs to it (`X-Manthan-Org`).
    let org_id = crate::chat::making_in(&state, &caller, req.headers(), None).await?;
    let user = caller.user_id().uuid();
    let max = u64::from(state.flags.files_max_bytes(&who));
    let quota = u64::from(state.flags.files_storage_per_user_mb(&who)) * 1024 * 1024;
    let stored_bytes = state.repos.files.bytes_used(user).await?;
    let room = quota.saturating_sub(stored_bytes);
    if room == 0 {
        return Err(upload::too_large(QUOTA_PARAM));
    }
    let (limit, param) = if room < max {
        (room, QUOTA_PARAM)
    } else {
        (max, MAX_PARAM)
    };
    let timeout = state.config.server.body_read_timeout;
    let read = tokio::time::timeout(timeout, read_upload(&state, req, limit, param)).await;
    let form = match read {
        Ok(form) => form,
        Err(_) => {
            Err(ApiError::new(ErrorCode::InvalidBody).message("The body arrived too slowly."))
        }
    };
    // From here on a refused upload must not leave its bytes behind.
    let (stored, purpose, expires_after) = match form {
        Ok(UploadForm {
            file: Some(file),
            purpose: Some(purpose),
            expires_after,
        }) => (file, purpose, expires_after),
        Ok(form) => {
            if let Some(file) = &form.file {
                let _ = state.files.delete(&file.key).await;
            }
            let missing = if form.file.is_none() {
                "file"
            } else {
                "purpose"
            };
            return Err(ApiError::new(ErrorCode::InvalidBody)
                .param(missing)
                .message(format!("The form needs a `{missing}`.")));
        }
        Err(error) => return Err(error),
    };
    let now = state.clock.now();
    let row = FileRow {
        id: uuid::Uuid::now_v7(),
        user_id: user,
        org_id,
        purpose: to_db(purpose),
        filename: stored.filename,
        media_type: stored.media_type,
        bytes: stored.bytes,
        sha256: stored.sha256,
        storage_key: stored.key.clone(),
        status: DbStatus::Uploaded,
        created_at: now,
        expires_at: expiry(now, expires_after, state.flags.files_default_ttl(&who)),
    };
    let row = match state.repos.files.create(row).await {
        Ok(row) => row,
        Err(error) => {
            let _ = state.files.delete(&stored.key).await;
            return Err(error.into());
        }
    };
    // Two uploads at once may both have fit the room that was left; the later one goes.
    if state.repos.files.bytes_used(user).await? > quota {
        let _ = state.repos.files.delete(user, row.id).await;
        let _ = state.files.delete(&row.storage_key).await;
        return Err(upload::too_large(QUOTA_PARAM));
    }
    Ok(Json(view(&row)))
}

/// `?limit=&after=&purpose=`.
#[derive(Debug, Default, Deserialize)]
pub struct FilesQuery {
    /// 1–200, default 50.
    pub limit: Option<u32>,
    /// The `last_id` of the previous page.
    pub after: Option<String>,
    /// Only files with this purpose.
    pub purpose: Option<FilePurpose>,
    /// `org`: every file of the org named by `X-Manthan-Org` (its owners and admins).
    pub scope: Option<String>,
}

/// `GET /v1/files`: own files, newest first.
///
/// # Errors
/// 403 `feature_disabled`; 400 for bad paging.
pub async fn list_files(
    State(state): State<AppState>,
    headers: http::HeaderMap,
    caller: Caller,
    ApiQuery(query): ApiQuery<FilesQuery>,
) -> Result<Json<ListPage<FileObject>>, ApiError> {
    enabled(&state, &caller)?;
    let paging = Paging {
        limit: query.limit,
        after: query.after,
    };
    let page = paging.request::<FileKind>()?;
    if query.scope.as_deref() == Some("org") {
        let org = crate::chat::reading_org(&state, &caller, &headers)
            .await?
            .ok_or_else(|| ApiError::new(ErrorCode::OrgRoleRequired))?;
        let rows = state
            .repos
            .files
            .org_list(org, query.purpose.map(to_db), page)
            .await?;
        crate::chat::audit_read(
            &state,
            &caller,
            "org",
            manthan_protocol::ids::OrgId::from_uuid(org).to_string(),
            org,
            "list files",
        )
        .await?;
        return Ok(Json(list(
            rows,
            |r| FileId::from_uuid(r.id).to_string(),
            view,
        )));
    }
    let mut rows = state
        .repos
        .files
        .list(caller.user_id().uuid(), query.purpose.map(to_db), page)
        .await?;
    // Files uploaded in an org the caller left belong to the org, not to them any more.
    let mut left = std::collections::HashMap::new();
    let mut kept = Vec::with_capacity(rows.items.len());
    for row in rows.items {
        let Some(org) = row.org_id else {
            kept.push(row);
            continue;
        };
        let member = if let Some(member) = left.get(&org) {
            *member
        } else {
            let member = crate::chat::role_in(&state, org, caller.user_id().uuid())
                .await?
                .is_some();
            left.insert(org, member);
            member
        };
        if member {
            kept.push(row);
        }
    }
    rows.items = kept;
    Ok(Json(list(
        rows,
        |r| FileId::from_uuid(r.id).to_string(),
        view,
    )))
}

/// A file the caller may read that has not expired; anything else is 404. Their own (while
/// still a member of the org it was uploaded in), or for an org owner or admin naming the org
/// in `X-Manthan-Org`, any file of the org (audited).
async fn own(
    state: &AppState,
    caller: &Caller,
    headers: &http::HeaderMap,
    id: &str,
) -> Result<FileRow, ApiError> {
    let id: FileId = id.parse().map_err(|_| ApiError::new(ErrorCode::NotFound))?;
    let row = crate::chat::org_file(state, caller, headers, id.uuid(), false).await?;
    if row.expires_at.is_some_and(|at| at <= state.clock.now()) {
        return Err(ApiError::new(ErrorCode::NotFound));
    }
    Ok(row)
}

/// `GET /v1/files/{file_id}`.
///
/// # Errors
/// 403 `feature_disabled`; 404 `not_found`, also for another person's file.
pub async fn get_file(
    State(state): State<AppState>,
    headers: http::HeaderMap,
    caller: Caller,
    ApiPath(id): ApiPath<String>,
) -> Result<Json<FileObject>, ApiError> {
    enabled(&state, &caller)?;
    Ok(Json(view(&own(&state, &caller, &headers, &id).await?)))
}

/// `DELETE /v1/files/{file_id}`: the row, then the bytes.
///
/// # Errors
/// 403 `feature_disabled`; 404 `not_found`.
pub async fn delete_file(
    State(state): State<AppState>,
    caller: Caller,
    ApiPath(id): ApiPath<String>,
) -> Result<Json<FileDeleted>, ApiError> {
    enabled(&state, &caller)?;
    let id: FileId = id.parse().map_err(|_| ApiError::new(ErrorCode::NotFound))?;
    // Only the uploader deletes, and only while still a member of the file's org.
    crate::chat::org_file(&state, &caller, &http::HeaderMap::new(), id.uuid(), true).await?;
    let row = state
        .repos
        .files
        .delete(caller.user_id().uuid(), id.uuid())
        .await?;
    if let Err(error) = state.files.delete(&row.storage_key).await {
        // The row is gone, so nobody can read it; the sweep cannot find it either.
        tracing::warn!(%error, "file bytes not deleted");
    }
    Ok(Json(FileDeleted {
        id,
        object: "file".to_owned(),
        deleted: true,
    }))
}

/// `attachment; filename="…"; filename*=UTF-8''…`, with only safe characters in the plain form.
fn disposition(name: &str) -> String {
    let plain: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || " ._-()[]+,".contains(c) {
                c
            } else {
                '_'
            }
        })
        .collect();
    let mut encoded = String::new();
    for b in name.bytes() {
        if b.is_ascii_alphanumeric() || b"._-".contains(&b) {
            encoded.push(char::from(b));
        } else {
            let _ = write!(encoded, "%{b:02X}");
        }
    }
    format!("attachment; filename=\"{plain}\"; filename*=UTF-8''{encoded}")
}

/// `GET /v1/files/{file_id}/content`: always a download.
///
/// # Errors
/// 403 `feature_disabled`; 404 `not_found`.
pub async fn file_content(
    State(state): State<AppState>,
    headers: http::HeaderMap,
    caller: Caller,
    ApiPath(id): ApiPath<String>,
) -> Result<Response, ApiError> {
    enabled(&state, &caller)?;
    let row = own(&state, &caller, &headers, &id).await?;
    let stream = match state.files.get(&row.storage_key).await {
        Ok(stream) => stream,
        Err(FileStoreError::NotFound) => return Err(ApiError::new(ErrorCode::NotFound)),
        Err(error) => {
            tracing::warn!(%error, "file store");
            return Err(ApiError::new(ErrorCode::InternalError));
        }
    };
    let body = Body::from_stream(stream.map(|chunk| chunk.map_err(std::io::Error::other)));
    let headers = [
        (http::header::CONTENT_TYPE, row.media_type.clone()),
        (http::header::CONTENT_LENGTH, row.bytes.to_string()),
        (
            http::header::CONTENT_DISPOSITION,
            disposition(&row.filename),
        ),
        (http::header::X_CONTENT_TYPE_OPTIONS, "nosniff".to_owned()),
        (http::header::CACHE_CONTROL, "private, no-store".to_owned()),
    ];
    Ok((headers, body).into_response())
}

/// Deletes expired uploads, bytes first, until `state.shutdown`; every `every`.
pub async fn sweep_expired(state: AppState, every: Duration) {
    loop {
        tokio::select! {
            () = state.shutdown.cancelled() => return,
            () = tokio::time::sleep(every) => {}
        }
        match sweep_once(&state).await {
            Ok(0) => {}
            Ok(n) => tracing::info!(deleted = n, "expired uploads deleted"),
            Err(error) => tracing::warn!(%error, "expired upload sweep failed"),
        }
    }
}

/// One pass of [`sweep_expired`]; returns how many files went.
///
/// # Errors
/// The repository failed.
pub async fn sweep_once(state: &AppState) -> Result<usize, manthan_db::RepoError> {
    let mut deleted = 0;
    loop {
        let rows = state.repos.files.expired(state.clock.now(), 100).await?;
        if rows.is_empty() {
            return Ok(deleted);
        }
        for row in rows {
            if let Err(error) = state.files.delete(&row.storage_key).await {
                tracing::warn!(%error, "expired file bytes not deleted");
                return Ok(deleted);
            }
            match state.repos.files.delete(row.user_id, row.id).await {
                Ok(_) | Err(manthan_db::RepoError::NotFound) => deleted += 1,
                Err(error) => return Err(error),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expiry_is_capped_by_the_default_ttl() {
        let now = UnixMillis(1_000);
        let day = Duration::from_hours(24);
        assert_eq!(expiry(now, None, Duration::ZERO), None);
        assert_eq!(
            expiry(now, Some(10), Duration::ZERO),
            Some(UnixMillis(11_000))
        );
        assert_eq!(expiry(now, None, day), Some(UnixMillis(86_401_000)));
        assert_eq!(expiry(now, Some(10), day), Some(UnixMillis(11_000)));
        assert_eq!(
            expiry(now, Some(10 * 86_400), day),
            Some(UnixMillis(86_401_000))
        );
    }

    #[test]
    fn download_names_are_quoted_safely() {
        assert_eq!(
            disposition("a\"b;c.txt"),
            "attachment; filename=\"a_b_c.txt\"; filename*=UTF-8''a%22b%3Bc.txt"
        );
        assert!(disposition("résumé.pdf").contains("filename*=UTF-8''r%C3%A9sum%C3%A9.pdf"));
    }
}
