//! The embedded admin SPA at `{ui.base_path}` (ADR-0013), and `/`: the public front page (flag
//! `features.front_page`, part of the same SPA) or a redirect to the console.
//!
//! The files come from `web/admin/dist`, built by `just web`. When that folder is missing or
//! has no `index.html`, a placeholder page is served, so the server builds without Node.
//! The SPA CSP is set by the edge layer for every path under the base (`edge::SPA_CSP`).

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

/// The build output of `web/admin`.
#[derive(RustEmbed)]
#[folder = "../../web/admin/dist"] // relative to this crate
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

/// `GET /`: the SPA's front page while `features.front_page` is on (the SPA sends a signed-in
/// visitor on to the console), else 302 to `{ui.base_path}/`, a fixed target (T-UI-03).
///
/// # Errors
/// 404 while `features.admin_ui` is off.
pub async fn root(
    State(state): State<AppState>,
    Extension(index): Extension<Index>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    enabled(&state)?;
    if state.flags.features_front_page(&EvalContext::default()) {
        return Ok(index.response(&headers));
    }
    redirect(&state)
}

/// `GET {ui.base_path}`: 302 to the same path with a slash, so relative URLs resolve.
///
/// # Errors
/// 404 while the flag is off.
pub async fn bare(State(state): State<AppState>) -> Result<Response, ApiError> {
    enabled(&state)?;
    redirect(&state)
}

fn redirect(state: &AppState) -> Result<Response, ApiError> {
    // 302 as api.md says; axum's `Redirect::to` would be 303.
    let target = format!("{}/", base(state));
    let location = HeaderValue::from_str(&target).map_err(|_| ApiError::internal("ui base"))?;
    Ok((StatusCode::FOUND, [(header::LOCATION, location)]).into_response())
}

/// `index.html` with the base path filled in, prepared once when the router is built.
#[derive(Debug, Clone)]
pub struct Index(Arc<str>);

impl Index {
    /// The embedded `index.html` (or the placeholder) for the SPA at `base`.
    #[must_use]
    pub fn new(base: &str) -> Self {
        Self::with_chat(base, "")
    }

    /// The same, with the web chat's base in `<meta name="manthan-chat">` (empty = no chat), so
    /// the console can link to it and send people back to it after signing in.
    #[must_use]
    pub fn with_chat(base: &str, chat: &str) -> Self {
        let raw = Assets::get("index.html").map_or_else(
            || PLACEHOLDER.to_owned(),
            |f| String::from_utf8_lossy(&f.data).into_owned(),
        );
        Self(set_meta(&prepare_index(&raw, base), "manthan-chat", chat).into())
    }

    /// The page, with `data-theme` on `<html>` when the person chose light or dark (the
    /// `manthan_theme` cookie the app writes), so the first paint has the right colours.
    fn response(&self, headers: &HeaderMap) -> Response {
        let html = with_theme(&self.0, theme_choice(headers, &[THEME_COOKIE]));
        let mut response = with_headers(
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

/// The cookie with the person's light, dark or system choice, shared by the front page, the
/// console and the web chat. Not secret; written by the apps with `Path=/`.
pub const THEME_COOKIE: &str = "manthan_theme";

/// The person's light or dark choice from the first of the cookies `names` that holds a valid
/// choice; `None` for `system`, no choice, or a value that is not a choice.
#[must_use]
pub fn theme_choice(headers: &HeaderMap, names: &[&str]) -> Option<&'static str> {
    let pairs: Vec<(&str, &str)> = headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|pair| pair.trim().split_once('='))
        .map(|(name, value)| (name.trim(), value.trim()))
        .collect();
    for name in names {
        let found = pairs
            .iter()
            .filter(|(n, _)| n == name)
            .find_map(|(_, value)| match *value {
                "light" => Some(Some("light")),
                "dark" => Some(Some("dark")),
                "system" => Some(None),
                _ => None,
            });
        if let Some(mode) = found {
            return mode;
        }
    }
    None
}

/// `html` with `data-theme="{mode}"` on its `<html>` tag, or unchanged for `None`.
#[must_use]
pub fn with_theme(html: &str, mode: Option<&'static str>) -> String {
    match mode {
        Some(mode) if html.contains("<html ") => {
            html.replacen("<html ", &format!("<html data-theme=\"{mode}\" "), 1)
        }
        Some(mode) => html.replacen("<html>", &format!("<html data-theme=\"{mode}\">"), 1),
        None => html.to_owned(),
    }
}

/// `GET {ui.base_path}/`.
///
/// # Errors
/// 404 while the flag is off.
pub async fn index(
    State(state): State<AppState>,
    Extension(index): Extension<Index>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    enabled(&state)?;
    Ok(index.response(&headers))
}

/// `GET {ui.base_path}/{*path}`: a file of the build, or `index.html` for the SPA's own routes.
///
/// # Errors
/// 404 while the flag is off, or for a missing file under `assets/`.
pub async fn file(
    State(state): State<AppState>,
    Extension(index): Extension<Index>,
    ApiPath(path): ApiPath<String>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    enabled(&state)?;
    if path == "index.html" {
        return Ok(index.response(&headers));
    }
    if let Some(found) = Assets::get(&path) {
        let mime = mime_guess::from_path(&path).first_or_octet_stream();
        return Ok(with_headers(
            found.data,
            mime.as_ref(),
            cache_control(&path),
        ));
    }
    // A missing bundle file is an error, not the SPA: HTML would be run as a script otherwise.
    if path.starts_with("assets/") || path.contains("/assets/") {
        return Err(ApiError::new(ErrorCode::NotFound));
    }
    Ok(index.response(&headers))
}

/// Hashed bundle files under `assets/` never change; anything else is revalidated.
#[must_use]
pub fn cache_control(path: &str) -> &'static str {
    if path.starts_with("assets/") {
        IMMUTABLE
    } else {
        "no-cache"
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
    // Every `"./assets/`, whatever attribute it is in.
    for quote in ['"', '\''] {
        out = out.replace(
            &format!("{quote}./assets/"),
            &format!("{quote}{base}/assets/"),
        );
        for attr_name in ["src", "href"] {
            let from = format!("{attr_name}={quote}./");
            let to = format!("{attr_name}={quote}{base}/");
            out = out.replace(&from, &to);
        }
    }
    out
}

/// Sets `<meta name="{name}" content="{value}">`, replacing the tag or adding it after
/// `<head>`.
#[must_use]
pub fn set_meta(html: &str, name: &str, value: &str) -> String {
    let meta = format!("<meta name=\"{name}\" content=\"{}\">", attr(value));
    match find_named_meta(html, name) {
        Some((start, end)) => format!("{}{meta}{}", &html[..start], &html[end..]),
        None => match html.find("<head>") {
            Some(at) => {
                let at = at + "<head>".len();
                format!("{}\n    {meta}{}", &html[..at], &html[at..])
            }
            None => format!("{meta}{html}"),
        },
    }
}

fn find_named_meta(html: &str, name: &str) -> Option<(usize, usize)> {
    let needle = format!("name=\"{name}\"");
    let at = html.find(&needle)?;
    let start = html[..at].rfind("<meta")?;
    let end = at + html[at..].find('>')? + 1;
    Some((start, end))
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
    use super::{THEME_COOKIE, prepare_index, theme_choice, with_theme};
    use http::{HeaderMap, HeaderValue, header};

    fn cookies(values: &[&str]) -> HeaderMap {
        let mut headers = HeaderMap::new();
        for v in values {
            headers.append(header::COOKIE, HeaderValue::from_str(v).unwrap());
        }
        headers
    }

    #[test]
    fn theme_choice_reads_light_or_dark_and_ignores_the_rest() {
        let names = [THEME_COOKIE];
        assert_eq!(
            theme_choice(&cookies(&["manthan_theme=dark"]), &names),
            Some("dark")
        );
        assert_eq!(
            theme_choice(&cookies(&["a=b; manthan_theme = light ; c=d"]), &names),
            Some("light")
        );
        assert_eq!(
            theme_choice(&cookies(&["a=b", "manthan_theme=dark"]), &names),
            Some("dark")
        );
        for bad in [
            "manthan_theme=system",
            "manthan_theme=Dark",
            "manthan_theme=\"><script>",
            "manthan_theme=",
            "other_manthan_theme=dark",
            "xmanthan_theme=dark",
        ] {
            assert_eq!(theme_choice(&cookies(&[bad]), &names), None, "{bad}");
        }
        assert_eq!(theme_choice(&HeaderMap::new(), &names), None);
    }

    #[test]
    fn theme_choice_takes_the_first_cookie_with_a_choice() {
        let names = ["manthan_chat_theme", THEME_COOKIE];
        let h = cookies(&["manthan_theme=dark; manthan_chat_theme=light"]);
        assert_eq!(theme_choice(&h, &names), Some("light"));
        // An explicit system choice stops there: the device decides.
        let h = cookies(&["manthan_theme=dark; manthan_chat_theme=system"]);
        assert_eq!(theme_choice(&h, &names), None);
        // A bad or missing first value falls back to the next cookie.
        let h = cookies(&["manthan_chat_theme=purple; manthan_theme=dark"]);
        assert_eq!(theme_choice(&h, &names), Some("dark"));
        assert_eq!(
            theme_choice(&cookies(&["manthan_theme=light"]), &names),
            Some("light")
        );
    }

    #[test]
    fn with_theme_marks_the_html_tag_once() {
        let html = "<!doctype html>\n<html lang=\"en\"><body><p>&lt;html x&gt;</p></body></html>";
        let out = with_theme(html, Some("dark"));
        assert!(
            out.contains("<html data-theme=\"dark\" lang=\"en\">"),
            "{out}"
        );
        assert_eq!(out.matches("data-theme").count(), 1);
        assert_eq!(with_theme(html, None), html);
        assert_eq!(
            with_theme("<html><head></head></html>", Some("light")),
            "<html data-theme=\"light\"><head></head></html>"
        );
    }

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

    /// The exact tag the admin UI build emits, and preload links.
    #[test]
    fn the_built_index_is_rewritten_for_the_base() {
        let html = "<head>\n    <meta name=\"manthan-base\" content=\"\" />\n    \
                    <link rel=\"modulepreload\" crossorigin href=\"./assets/vendor-1.js\">\n    \
                    <script type=\"module\" crossorigin src=\"./assets/index-2.js\"></script>\n</head>";
        let out = prepare_index(html, "/console");
        assert!(
            out.contains("<meta name=\"manthan-base\" content=\"/console\">"),
            "{out}"
        );
        assert!(!out.contains("\"./assets/"), "{out}");
        assert!(out.contains("href=\"/console/assets/vendor-1.js\""));
        assert!(out.contains("src=\"/console/assets/index-2.js\""));
        assert!(!out.contains("<base"));
    }

    /// Hashed assets are cached as immutable; everything else is revalidated.
    #[test]
    fn hashed_assets_are_immutable_and_the_rest_revalidated() {
        assert_eq!(
            super::cache_control("assets/index-2.js"),
            "public, max-age=31536000, immutable"
        );
        assert_eq!(super::cache_control("favicon.svg"), "no-cache");
    }

    #[test]
    fn meta_is_added_when_missing() {
        let out = prepare_index("<html><head><title>x</title></head></html>", "/a\"b");
        assert!(out.contains("<meta name=\"manthan-base\" content=\"/a&quot;b\">"));
    }
}
