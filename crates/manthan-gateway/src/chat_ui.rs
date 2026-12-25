//! The embedded web chat at `{ui.chat_base_path}` (flag `features.web_chat_ui`; off, every
//! page is 404). The files come from `web/chat/dist`; without that build a placeholder page is
//! served, so the server builds without Node. The page gets the chat base in
//! `<meta name="manthan-base">` and the console base in `<meta name="manthan-console">`, where
//! people sign in. The SPA CSP is set by the edge layer.

use std::borrow::Cow;
use std::sync::Arc;

use axum::Extension;
use axum::extract::State;
use axum::response::{IntoResponse, Response};
use http::{HeaderMap, HeaderValue, StatusCode, header};
use manthan_flags::{EvalContext, FlagsExt as _};
use manthan_protocol::error::ErrorCode;
use rust_embed::RustEmbed;

use crate::AppState;
use crate::body::ApiPath;
use crate::error::ApiError;

/// The build output of `web/chat`.
#[derive(RustEmbed)]
#[folder = "../../web/chat/dist"] // relative to this crate
#[allow_missing = true]
struct Assets;

/// Served when the chat was not built.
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
    <p>The web chat is not built into this server. Build <code>web/chat</code> and rebuild.</p>
  </body>
</html>
";

fn enabled(state: &AppState) -> Result<(), ApiError> {
    if state.flags.features_web_chat_ui(&EvalContext::default()) {
        Ok(())
    } else {
        Err(ApiError::new(ErrorCode::NotFound))
    }
}

/// The chat base without a trailing slash, e.g. `/chat`.
#[must_use]
pub fn base(state: &AppState) -> String {
    state
        .config
        .ui
        .chat_base_path
        .trim_end_matches('/')
        .to_owned()
}

/// `index.html` of the chat, prepared once.
#[derive(Debug, Clone)]
pub struct ChatIndex(Arc<str>);

impl ChatIndex {
    /// The embedded `index.html` (or the placeholder) for the chat at `base`, with the console
    /// at `console`.
    #[must_use]
    pub fn new(base: &str, console: &str) -> Self {
        let raw = Assets::get("index.html").map_or_else(
            || PLACEHOLDER.to_owned(),
            |f| String::from_utf8_lossy(&f.data).into_owned(),
        );
        let html = crate::ui::prepare_index(&raw, base);
        Self(crate::ui::set_meta(&html, "manthan-console", console).into())
    }

    /// The page, with `data-theme` on `<html>` when the person chose light or dark (the
    /// `manthan_chat_theme` cookie the app writes), so the first paint has the right colours.
    fn response(&self, headers: &HeaderMap) -> Response {
        let html = match theme_cookie(headers) {
            Some(mode) => self
                .0
                .replacen("<html ", &format!("<html data-theme=\"{mode}\" "), 1),
            None => self.0.to_string(),
        };
        let mut response = page(
            Cow::Owned(html.into_bytes()),
            "text/html; charset=utf-8",
            "no-cache",
        );
        response
            .headers_mut()
            .insert(header::VARY, HeaderValue::from_static("cookie"));
        response
    }
}

/// `light` or `dark` from the `manthan_chat_theme` cookie; anything else is ignored.
fn theme_cookie(headers: &HeaderMap) -> Option<&'static str> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|pair| pair.trim().split_once('='))
        .find(|(name, _)| *name == "manthan_chat_theme")
        .and_then(|(_, value)| match value.trim() {
            "light" => Some("light"),
            "dark" => Some("dark"),
            _ => None,
        })
}

impl ChatIndex {}

fn page(body: Cow<'static, [u8]>, mime: &str, cache: &'static str) -> Response {
    let mut response = (StatusCode::OK, body.into_owned()).into_response();
    let headers = response.headers_mut();
    if let Ok(value) = HeaderValue::from_str(mime) {
        headers.insert(header::CONTENT_TYPE, value);
    }
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static(cache));
    response
}

/// `GET {ui.chat_base_path}`: 302 to the same path with a slash.
///
/// # Errors
/// 404 while the flag is off.
pub async fn bare(State(state): State<AppState>) -> Result<Response, ApiError> {
    enabled(&state)?;
    let target = format!("{}/", base(&state));
    let location = HeaderValue::from_str(&target).map_err(|_| ApiError::internal("chat base"))?;
    Ok((StatusCode::FOUND, [(header::LOCATION, location)]).into_response())
}

/// `GET {ui.chat_base_path}/`.
///
/// # Errors
/// 404 while the flag is off.
pub async fn index(
    State(state): State<AppState>,
    Extension(index): Extension<ChatIndex>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    enabled(&state)?;
    Ok(index.response(&headers))
}

/// `GET {ui.chat_base_path}/{*path}`: a file of the build, or `index.html` for the chat's own
/// routes.
///
/// # Errors
/// 404 while the flag is off, or for a missing file under `assets/`.
pub async fn file(
    State(state): State<AppState>,
    Extension(index): Extension<ChatIndex>,
    ApiPath(path): ApiPath<String>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    enabled(&state)?;
    if path == "index.html" {
        return Ok(index.response(&headers));
    }
    if let Some(found) = Assets::get(&path) {
        let mime = mime_guess::from_path(&path).first_or_octet_stream();
        return Ok(page(
            found.data,
            mime.as_ref(),
            crate::ui::cache_control(&path),
        ));
    }
    if path.starts_with("assets/") || path.contains("/assets/") {
        return Err(ApiError::new(ErrorCode::NotFound));
    }
    Ok(index.response(&headers))
}
