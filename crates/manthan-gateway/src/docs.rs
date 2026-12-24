//! The embedded documentation site at [`DOCS_BASE`] (`docs/site`, Astro Starlight).
//!
//! The files come from `docs/site/dist`, built by `just docs`. When that folder is missing or has
//! no `index.html`, a placeholder page is served, so the server builds without Node (like the
//! admin UI, `ui.rs`). The pages are static and public: no sign-in, no cookies read, nothing
//! about the caller in them. The docs CSP is set by the edge layer (`edge::DOCS_CSP`).
//!
//! The base path is fixed because the site is built for it (Astro `base`); every link inside it
//! is a same-origin path, so no host or port is written anywhere.

use std::borrow::Cow;

use axum::extract::State;
use axum::response::{IntoResponse, Response};
use http::{HeaderValue, StatusCode, header};
use manthan_flags::{EvalContext, FlagsExt as _};
use manthan_protocol::error::ErrorCode;
use rust_embed::RustEmbed;

use crate::AppState;
use crate::body::ApiPath;
use crate::error::ApiError;

/// Where the documentation is served.
pub const DOCS_BASE: &str = "/docs";

/// The build output of `docs/site`.
#[derive(RustEmbed)]
#[folder = "../../docs/site/dist"] // relative to this crate
#[allow_missing = true]
struct Docs;

/// Served at `/docs/` when the site was not built.
const PLACEHOLDER: &str = "<!doctype html>
<html lang=\"en\">
  <head>
    <meta charset=\"utf-8\">
    <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">
    <meta name=\"referrer\" content=\"no-referrer\">
    <title>Manthan documentation</title>
  </head>
  <body>
    <h1>Manthan documentation</h1>
    <p>The documentation site is not built into this server. Run <code>just docs</code> and rebuild.</p>
    <p>The same pages are in the source repository under <code>docs/site/src/content/docs</code>.</p>
  </body>
</html>
";

/// Served for a missing page when the site has no `404.html`.
const NOT_FOUND_PAGE: &str = "<!doctype html>
<html lang=\"en\">
  <head><meta charset=\"utf-8\"><title>Page not found</title></head>
  <body><h1>Page not found</h1><p><a href=\"/docs/\">Manthan documentation</a></p></body>
</html>
";

/// Cache rule of files whose names carry a content hash.
const IMMUTABLE: &str = "public, max-age=31536000, immutable";
/// Cache rule of everything else: pages, the search entry points, images.
const REVALIDATE: &str = "no-cache";

fn enabled(state: &AppState) -> Result<(), ApiError> {
    if state.flags.features_docs(&EvalContext::default()) {
        Ok(())
    } else {
        Err(ApiError::new(ErrorCode::NotFound))
    }
}

/// `GET /docs`: 302 to `/docs/`, so the site's relative URLs resolve.
///
/// # Errors
/// 404 while `features.docs` is off.
pub async fn bare(State(state): State<AppState>) -> Result<Response, ApiError> {
    enabled(&state)?;
    Ok(redirect(&format!("{DOCS_BASE}/"), StatusCode::FOUND))
}

/// `GET /docs/`: the home page.
///
/// # Errors
/// 404 while `features.docs` is off.
pub async fn index(State(state): State<AppState>) -> Result<Response, ApiError> {
    enabled(&state)?;
    Ok(resolve(""))
}

/// `GET /docs/{*path}`: a file of the build, a page (`<path>/index.html`), a redirect that adds
/// the trailing slash, or the site's 404 page.
///
/// # Errors
/// 404 while `features.docs` is off.
pub async fn file(
    State(state): State<AppState>,
    ApiPath(path): ApiPath<String>,
) -> Result<Response, ApiError> {
    enabled(&state)?;
    Ok(resolve(&path))
}

/// What the docs answer for `path` (relative to the base, no leading slash).
#[must_use]
pub fn resolve(path: &str) -> Response {
    if path.is_empty() || path.ends_with('/') {
        let page = format!("{path}index.html");
        if let Some(found) = Docs::get(&page) {
            return with_headers(found.data, "text/html; charset=utf-8", REVALIDATE);
        }
        if path.is_empty() {
            return with_headers(
                Cow::Borrowed(PLACEHOLDER.as_bytes()),
                "text/html; charset=utf-8",
                REVALIDATE,
            );
        }
        return not_found();
    }
    if let Some(found) = Docs::get(path) {
        let mime = mime_guess::from_path(path).first_or_octet_stream();
        let mime = if mime.type_() == "text" || mime.subtype() == "javascript" {
            format!("{mime}; charset=utf-8")
        } else {
            mime.to_string()
        };
        return with_headers(found.data, &mime, cache_control(path));
    }
    // `/docs/connect` → `/docs/connect/` when that page exists (the form Starlight links to).
    if Docs::get(&format!("{path}/index.html")).is_some() {
        let last = path.rsplit('/').next().unwrap_or(path);
        // A relative target keeps the redirect free of any host; `./connect/` from `/docs/connect`.
        return redirect(&format!("./{last}/"), StatusCode::PERMANENT_REDIRECT);
    }
    not_found()
}

/// Hashed files (Astro's `_astro/`, Pagefind's fragments and index chunks) never change; the rest
/// is revalidated.
#[must_use]
pub fn cache_control(path: &str) -> &'static str {
    let hashed = ["_astro/", "pagefind/fragment/", "pagefind/index/"];
    if hashed.iter().any(|prefix| path.starts_with(prefix)) {
        IMMUTABLE
    } else {
        REVALIDATE
    }
}

fn not_found() -> Response {
    let body = Docs::get("404.html").map_or(Cow::Borrowed(NOT_FOUND_PAGE.as_bytes()), |f| f.data);
    let mut response = with_headers(body, "text/html; charset=utf-8", REVALIDATE);
    *response.status_mut() = StatusCode::NOT_FOUND;
    response
}

fn redirect(target: &str, status: StatusCode) -> Response {
    match HeaderValue::from_str(target) {
        Ok(location) => (status, [(header::LOCATION, location)]).into_response(),
        Err(_) => not_found(),
    }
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

/// Whether the docs were built into this binary.
#[must_use]
pub fn built() -> bool {
    Docs::get("index.html").is_some()
}

#[cfg(test)]
mod tests {
    use super::cache_control;

    #[test]
    fn hashed_files_are_immutable_and_the_rest_revalidated() {
        let immutable = "public, max-age=31536000, immutable";
        assert_eq!(cache_control("_astro/page.Bq1.js"), immutable);
        assert_eq!(
            cache_control("pagefind/fragment/en_1a2b.pf_fragment"),
            immutable
        );
        assert_eq!(cache_control("pagefind/index/en_1a2b.pf_index"), immutable);
        assert_eq!(cache_control("pagefind/pagefind.js"), "no-cache");
        assert_eq!(cache_control("pagefind/pagefind-entry.json"), "no-cache");
        assert_eq!(cache_control("brand/mark.svg"), "no-cache");
    }
}
