//! `multipart/form-data` bodies of `POST /v1/files` and `POST /v1/audio/transcriptions`.
//!
//! The body is cut off at the caller's limit plus a little room for the other fields, and the
//! whole read must finish within `server.body_read_timeout`.

use axum::body::Body;
use axum::extract::multipart::{Field, MultipartError};
use axum::extract::{FromRequest, Multipart, Request};
use manthan_protocol::error::ErrorCode;

use crate::AppState;
use crate::error::ApiError;

/// Room for the fields that are not the file.
pub(crate) const FORM_OVERHEAD: u64 = 64 * 1024;
/// Largest text field (`model`, `purpose`, `prompt`, …).
const MAX_TEXT_FIELD: usize = 8 * 1024;

/// The routes whose `POST` body is `multipart/form-data`.
pub const MULTIPART_ROUTES: [&str; 2] = ["/v1/files", "/v1/audio/transcriptions"];

/// `multipart/form-data`.
pub(crate) fn is_multipart(headers: &http::HeaderMap) -> bool {
    headers
        .get(http::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(';').next())
        .is_some_and(|m| m.trim().eq_ignore_ascii_case("multipart/form-data"))
}

/// Opens the form; `limit` caps the whole body and `param` names the flag behind it.
///
/// # Errors
/// 413 `request_too_large` (with `param`) when the declared length is over the limit; 415 when
/// the body is not a multipart form.
pub(crate) async fn open(
    state: &AppState,
    req: Request,
    limit: u64,
    param: &str,
) -> Result<Multipart, ApiError> {
    let cap = limit.saturating_add(FORM_OVERHEAD);
    if let Some(length) = req
        .headers()
        .get(http::header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok()?.parse::<u64>().ok())
        && length > cap
    {
        return Err(too_large(param));
    }
    let cap = usize::try_from(cap).unwrap_or(usize::MAX);
    let req = req.map(|body| Body::new(http_body_util::Limited::new(body, cap)));
    Multipart::from_request(req, state)
        .await
        .map_err(|_| ApiError::new(ErrorCode::UnsupportedMediaType))
}

/// 413 `request_too_large` naming the flag.
pub(crate) fn too_large(param: &str) -> ApiError {
    ApiError::new(ErrorCode::RequestTooLarge)
        .param(param)
        .message(format!("The upload is larger than `{param}` allows."))
}

/// A failed read: over the body cap, or a broken body.
pub(crate) fn read_error(error: &MultipartError, param: &str) -> ApiError {
    if error.status() == http::StatusCode::PAYLOAD_TOO_LARGE {
        too_large(param)
    } else {
        ApiError::new(ErrorCode::InvalidBody).message("The multipart body could not be read.")
    }
}

/// The next field.
///
/// # Errors
/// As [`read_error`].
pub(crate) async fn next<'a>(
    form: &'a mut Multipart,
    param: &str,
) -> Result<Option<Field<'a>>, ApiError> {
    form.next_field().await.map_err(|e| read_error(&e, param))
}

/// A short text field.
///
/// # Errors
/// 400 `invalid_body` (with the field's name) when it is too long or not UTF-8.
pub(crate) async fn text(mut field: Field<'_>, param: &str) -> Result<String, ApiError> {
    let name = field.name().unwrap_or_default().to_owned();
    let mut out = Vec::new();
    while let Some(chunk) = field.chunk().await.map_err(|e| read_error(&e, param))? {
        out.extend_from_slice(&chunk);
        if out.len() > MAX_TEXT_FIELD {
            return Err(ApiError::new(ErrorCode::InvalidBody)
                .param(name)
                .message("This field is too long."));
        }
    }
    String::from_utf8(out).map_err(|_| {
        ApiError::new(ErrorCode::InvalidBody)
            .param(name)
            .message("This field is not UTF-8 text.")
    })
}

/// The whole file of a field, at most `max` bytes (413 naming `param` past it).
///
/// # Errors
/// 413 or 400 as [`read_error`].
pub(crate) async fn bytes(
    mut field: Field<'_>,
    max: u64,
    param: &str,
) -> Result<bytes::Bytes, ApiError> {
    let mut out = bytes::BytesMut::new();
    while let Some(chunk) = field.chunk().await.map_err(|e| read_error(&e, param))? {
        if (out.len() + chunk.len()) as u64 > max {
            return Err(too_large(param));
        }
        out.extend_from_slice(&chunk);
    }
    Ok(out.freeze())
}

/// A file name to keep: the last path segment, without control characters, at most 255 chars.
pub(crate) fn clean_filename(name: Option<&str>) -> String {
    let name = name.unwrap_or_default();
    let last = name.rsplit(['/', '\\']).next().unwrap_or_default();
    let clean: String = last.chars().filter(|c| !c.is_control()).take(255).collect();
    let clean = clean.trim();
    if clean.is_empty() || clean == "." || clean == ".." {
        "upload".to_owned()
    } else {
        clean.to_owned()
    }
}

/// The type of well-known content from its first bytes.
pub(crate) fn sniff(head: &[u8]) -> Option<&'static str> {
    let at = |offset: usize, magic: &[u8]| head.get(offset..offset + magic.len()) == Some(magic);
    Some(if at(0, b"\x89PNG\r\n\x1a\n") {
        "image/png"
    } else if at(0, b"\xff\xd8\xff") {
        "image/jpeg"
    } else if at(0, b"GIF87a") || at(0, b"GIF89a") {
        "image/gif"
    } else if at(0, b"RIFF") && at(8, b"WEBP") {
        "image/webp"
    } else if at(0, b"RIFF") && at(8, b"WAVE") {
        "audio/wav"
    } else if at(0, b"ID3") || (head.len() > 1 && head[0] == 0xff && head[1] & 0xe0 == 0xe0) {
        "audio/mpeg"
    } else if at(0, b"fLaC") {
        "audio/flac"
    } else if at(0, b"OggS") {
        "audio/ogg"
    } else if at(4, b"ftyp") {
        "audio/mp4"
    } else if at(0, b"\x1a\x45\xdf\xa3") {
        "audio/webm"
    } else if at(0, b"%PDF-") {
        "application/pdf"
    } else {
        return None;
    })
}

/// A declared media type kept as given when it looks like `type/subtype`, else
/// `application/octet-stream`.
pub(crate) fn declared_type(declared: Option<&str>) -> String {
    let token = |s: &str| {
        !s.is_empty()
            && s.len() <= 64
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"!#$&-^_.+".contains(&b))
    };
    let kind = declared
        .and_then(|d| d.split(';').next())
        .map(|d| d.trim().to_ascii_lowercase())
        .unwrap_or_default();
    match kind.split_once('/') {
        Some((a, b)) if token(a) && token(b) => kind,
        _ => "application/octet-stream".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_types_are_cleaned() {
        assert_eq!(clean_filename(Some("../../etc/passwd")), "passwd");
        assert_eq!(clean_filename(Some("C:\\a\\b.txt")), "b.txt");
        assert_eq!(clean_filename(Some("a\u{0}\nb.png")), "ab.png");
        assert_eq!(clean_filename(Some("..")), "upload");
        assert_eq!(clean_filename(None), "upload");
        assert_eq!(
            declared_type(Some("Text/Plain; charset=utf-8")),
            "text/plain"
        );
        assert_eq!(
            declared_type(Some("text/html<script>")),
            "application/octet-stream"
        );
        assert_eq!(declared_type(None), "application/octet-stream");
        assert_eq!(sniff(b"\x89PNG\r\n\x1a\nxxxx"), Some("image/png"));
        assert_eq!(sniff(b"RIFF\0\0\0\0WAVEfmt "), Some("audio/wav"));
        assert_eq!(sniff(b"ID3\x04"), Some("audio/mpeg"));
        assert_eq!(sniff(b"hello"), None);
    }
}
