//! The embedded admin SPA at `{ui.base_path}` (ADR-0013) and the `/` redirect.
//!
//! The files come from `web/admin/dist`, built by `just web` (1.H). When that folder is missing or
//! has no `index.html`, a placeholder page is served, so the server builds without Node.
//! The SPA CSP is set by the edge layer for every path under the base (`edge::SPA_CSP`).

use std::borrow::Cow;

use axum::extract::{Path, State};
use axum::response::{IntoResponse, Redirect, Response};
use http::{HeaderValue, StatusCode, header};
use manthan_flags::{EvalContext, FlagsExt as _};
use manthan_protocol::error::ErrorCode;
use rust_embed::RustEmbed;

use crate::AppState;
use crate::error::ApiError;

/// The build output of `web/admin`.
#[derive(RustEmbed)]
#[folder = "$CARGO_MANIFEST_DIR/../../web/admin/dist"]
#[allow_missing = true]
struct Assets;

/// Served when the SPA was not built.
const PLACEHOLDER: &str = "<!doctype html>
<html lang=\"en\">
  <head>
    <meta charset=\"utf-8\">
    <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">
    <meta name=\"referrer\" content=\"no-referrer\">
    <meta name=\"manthan-base\" content=\"\">
    <title>Manthan</title>
  </head>
  <body>
    <h1>Manthan</h1>
    <p>The admin UI is not built into this server. Run <code>just web</code> and rebuild.</p>
    <p>The HTTP API works without it.</p>
  </body>
</html>
";

/// Cache rule of the hashed files under `assets/`.
const IMMUTABLE: &str = "public, max-age=31536000, immutable";

fn enabled(state: &AppState) -> Result<(), ApiError> {
    if state.flags.features_admin_ui(&EvalContext::default()) {
        Ok(())
    } else {
        Err(ApiError::new(ErrorCode::NotFound))
    }
}

/// The base path without a trailing slash, e.g. `/ui`.
fn base(state: &AppState) -> &str {
    state.site.ui_base.as_str()
}

/// `GET /`: 302 to `{ui.base_path}/` while `features.admin_ui` is on, a fixed target (T-UI-03).
///
/// # Errors
/// 404 while the flag is off.
pub async fn root(State(state): State<AppState>) -> Result<Response, ApiError> {
    enabled(&state)?;
    Ok(Redirect::to(&format!("{}/", base(&state))).into_response())
}

/// `GET {ui.base_path}`: 302 to the same path with a slash, so relative URLs resolve.
///
/// # Errors
/// 404 while the flag is off.
pub async fn bare(State(state): State<AppState>) -> Result<Response, ApiError> {
    root(State(state)).await
}

/// `GET {ui.base_path}/`.
///
/// # Errors
/// 404 while the flag is off.
pub async fn index(State(state): State<AppState>) -> Result<Response, ApiError> {
    enabled(&state)?;
    Ok(index_response(base(&state)))
}

/// `GET {ui.base_path}/{*path}`: a file of the build, or `index.html` for the SPA's own routes.
///
/// # Errors
/// 404 while the flag is off, or for a missing file under `assets/`.
pub async fn file(
    State(state): State<AppState>,
    Path(path): Path<String>,
) -> Result<Response, ApiError> {
    enabled(&state)?;
    if path == "index.html" {
        return Ok(index_response(base(&state)));
    }
    if let Some(found) = Assets::get(&path) {
        let mime = mime_guess::from_path(&path).first_or_octet_stream();
        let cache = if path.starts_with("assets/") {
            IMMUTABLE
        } else {
            "no-cache"
        };
        return Ok(with_headers(found.data, mime.as_ref(), cache));
    }
    // A missing bundle file is an error, not the SPA: HTML would be run as a script otherwise.
    if path.starts_with("assets/") || path.contains("/assets/") {
        return Err(ApiError::new(ErrorCode::NotFound));
    }
    Ok(index_response(base(&state)))
}

fn with_headers(body: Cow<'static, [u8]>, mime: &str, cache: &'static str) -> Response {
    let mut response = (StatusCode::OK, body.into_owned()).into_response();
    let headers = response.headers_mut();
    if let Ok(value) = HeaderValue::from_str(mime) {
        headers.insert(header::CONTENT_TYPE, value);
    }
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static(cache));
    response
}

fn index_response(base: &str) -> Response {
    let raw = Assets::get("index.html").map_or_else(
        || PLACEHOLDER.to_owned(),
        |f| String::from_utf8_lossy(&f.data).into_owned(),
    );
    with_headers(
        Cow::Owned(prepare_index(&raw, base).into_bytes()),
        "text/html; charset=utf-8",
        "no-cache",
    )
}

/// Sets `<meta name="manthan-base">` to the base path and makes the build's relative URLs
/// (`./assets/…`) absolute, so `index.html` works when served for a deep path such as
/// `/ui/admin/users`. No inline script is added, so the CSP holds (no `<base>`: `base-uri 'none'`).
#[must_use]
pub fn prepare_index(html: &str, base: &str) -> String {
    let meta = format!("<meta name=\"manthan-base\" content=\"{}\">", attr(base));
    let mut out = match find_meta(html) {
        Some((start, end)) => format!("{}{meta}{}", &html[..start], &html[end..]),
        None => match html.find("<head>") {
            Some(at) => {
                let at = at + "<head>".len();
                format!("{}\n    {meta}{}", &html[..at], &html[at..])
            }
            None => format!("{meta}{html}"),
        },
    };
    for quote in ['"', '\''] {
        for attr_name in ["src", "href"] {
            let from = format!("{attr_name}={quote}./");
            let to = format!("{attr_name}={quote}{base}/");
            out = out.replace(&from, &to);
        }
    }
    out
}

/// The byte range of the `<meta …>` tag with `name="manthan-base"`.
fn find_meta(html: &str) -> Option<(usize, usize)> {
    let name = html.find("name=\"manthan-base\"")?;
    let start = html[..name].rfind("<meta")?;
    let end = name + html[name..].find('>')? + 1;
    Some((start, end))
}

/// Escapes a value for a double-quoted HTML attribute.
fn attr(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('"', "&quot;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

#[cfg(test)]
mod tests {
    use super::prepare_index;

    #[test]
    fn index_gets_the_base_and_absolute_asset_urls() {
        let html = "<html><head>\n<meta name=\"manthan-base\" content=\"\" />\n\
                    <script type=\"module\" src=\"./assets/a.js\"></script>\
                    <link rel=\"stylesheet\" href=\"./assets/a.css\"></head></html>";
        let out = prepare_index(html, "/ui");
        assert!(out.contains("<meta name=\"manthan-base\" content=\"/ui\">"));
        assert!(!out.contains("content=\"\""));
        assert!(out.contains("src=\"/ui/assets/a.js\""));
        assert!(out.contains("href=\"/ui/assets/a.css\""));
    }

    #[test]
    fn meta_is_added_when_missing() {
        let out = prepare_index("<html><head><title>x</title></head></html>", "/a\"b");
        assert!(out.contains("<meta name=\"manthan-base\" content=\"/a&quot;b\">"));
    }
}
