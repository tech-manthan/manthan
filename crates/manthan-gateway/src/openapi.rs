//! `GET /openapi.json`: the OpenAPI 3.1 document of the HTTP API, built with `utoipa` (ADR-0011).
//!
//! [`ENDPOINTS`] is the one list of routes with their authentication. A test checks that it equals
//! the endpoint tables of `docs/specs/api.md` and that the router serves every entry, so the
//! document, the spec and the code cannot drift apart. Bodies are described in api.md and in the
//! types of `manthan-protocol`; component schemas are not generated yet.

use axum::Json;
use axum::extract::State;
use manthan_flags::{EvalContext, FlagsExt as _};
use utoipa::openapi::path::{HttpMethod, OperationBuilder, ParameterBuilder, ParameterIn};
use utoipa::openapi::security::{HttpAuthScheme, HttpBuilder, SecurityRequirement, SecurityScheme};
use utoipa::openapi::{
    ComponentsBuilder, InfoBuilder, OpenApi, OpenApiBuilder, Paths, Required, Response,
    ServerBuilder,
};

use crate::AppState;
use crate::authz::Caller;
use crate::error::ApiError;

/// Who may call an endpoint (api.md § Authentication).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Auth {
    /// Public.
    None,
    /// `key[scope]|jwt`.
    KeyOrJwt,
    /// An access JWT.
    Jwt,
    /// An admin's access JWT.
    Admin,
    /// The refresh cookie with the CSRF check, or a refresh token in the body.
    CookieOrBody,
    /// `jwt`, or nothing while `api.openapi.public` is on.
    JwtUnlessPublic,
}

impl Auth {
    const fn text(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::KeyOrJwt => "key|jwt",
            Self::Jwt => "jwt",
            Self::Admin => "admin",
            Self::CookieOrBody => "cookie|body token",
            Self::JwtUnlessPublic => "jwt (none if api.openapi.public)",
        }
    }
}

/// The base-path placeholder in [`ENDPOINTS`]; replaced by `ui.base_path`.
pub const UI_BASE: &str = "{ui.base_path}";

/// Every endpoint of api.md: method, path template, authentication, summary.
pub const ENDPOINTS: &[(&str, &str, Auth, &str)] = &[
    ("GET", "/healthz", Auth::None, "Liveness"),
    ("GET", "/readyz", Auth::None, "Readiness"),
    ("GET", "/metrics", Auth::Admin, "Prometheus metrics"),
    (
        "GET",
        "/openapi.json",
        Auth::JwtUnlessPublic,
        "This document",
    ),
    ("GET", "/", Auth::None, "Redirect to the admin UI"),
    (
        "GET",
        "{ui.base_path}/{path}",
        Auth::None,
        "Embedded admin UI",
    ),
    (
        "POST",
        "/v1/chat/completions",
        Auth::KeyOrJwt,
        "Chat completion",
    ),
    (
        "POST",
        "/v1/completions",
        Auth::KeyOrJwt,
        "Legacy completion",
    ),
    ("POST", "/v1/embeddings", Auth::KeyOrJwt, "Embeddings"),
    ("GET", "/v1/models", Auth::KeyOrJwt, "List models"),
    ("GET", "/v1/models/{model}", Auth::KeyOrJwt, "One model"),
    ("GET", "/v1/flags", Auth::KeyOrJwt, "Client-visible flags"),
    ("GET", "/v1/me", Auth::KeyOrJwt, "The caller"),
    ("GET", "/v1/me/api-keys", Auth::Jwt, "Own API keys"),
    ("POST", "/v1/me/api-keys", Auth::Jwt, "Create an API key"),
    (
        "DELETE",
        "/v1/me/api-keys/{key_id}",
        Auth::Jwt,
        "Revoke an API key",
    ),
    ("GET", "/v1/me/invites", Auth::Jwt, "Own invites"),
    ("POST", "/v1/me/invites", Auth::Jwt, "Create an invite"),
    (
        "DELETE",
        "/v1/me/invites/{invite_id}",
        Auth::Jwt,
        "Revoke an invite",
    ),
    ("GET", "/auth/config", Auth::None, "Public sign-up settings"),
    ("POST", "/auth/signup", Auth::None, "Sign up"),
    ("POST", "/auth/login", Auth::None, "Log in"),
    ("POST", "/auth/logout", Auth::CookieOrBody, "Log out"),
    (
        "POST",
        "/auth/refresh",
        Auth::CookieOrBody,
        "Refresh tokens",
    ),
    ("POST", "/auth/verify-email", Auth::None, "Verify an email"),
    (
        "POST",
        "/auth/verify-email/resend",
        Auth::Jwt,
        "Resend the verification mail",
    ),
    (
        "POST",
        "/auth/password/forgot",
        Auth::None,
        "Ask for a reset link",
    ),
    (
        "POST",
        "/auth/password/reset",
        Auth::None,
        "Reset a password",
    ),
    (
        "POST",
        "/auth/password/change",
        Auth::Jwt,
        "Change the password",
    ),
    ("POST", "/auth/waitlist", Auth::None, "Join the waitlist"),
    (
        "POST",
        "/auth/device/code",
        Auth::None,
        "Device code (RFC 8628)",
    ),
    (
        "POST",
        "/auth/device/token",
        Auth::None,
        "Device token (RFC 8628)",
    ),
    (
        "POST",
        "/auth/device/approve",
        Auth::Jwt,
        "Approve a device",
    ),
    (
        "GET",
        "/auth/device/lookup",
        Auth::Jwt,
        "Device request details",
    ),
    ("GET", "/admin/users", Auth::Admin, "List users"),
    ("POST", "/admin/users", Auth::Admin, "Create a user"),
    ("GET", "/admin/users/{user_id}", Auth::Admin, "One user"),
    (
        "PATCH",
        "/admin/users/{user_id}",
        Auth::Admin,
        "Update a user",
    ),
    (
        "DELETE",
        "/admin/users/{user_id}",
        Auth::Admin,
        "Delete a user",
    ),
    (
        "POST",
        "/admin/users/{user_id}/revoke-sessions",
        Auth::Admin,
        "Revoke sessions",
    ),
    (
        "GET",
        "/admin/catalog/curated",
        Auth::Admin,
        "Curated models",
    ),
    (
        "GET",
        "/admin/catalog/search",
        Auth::Admin,
        "Search Hugging Face GGUF models",
    ),
    (
        "GET",
        "/admin/catalog/repos/{owner}/{repo}/files",
        Auth::Admin,
        "Installable files of a repo",
    ),
    (
        "POST",
        "/admin/catalog/downloads",
        Auth::Admin,
        "Download and install a model",
    ),
    (
        "GET",
        "/admin/catalog/downloads",
        Auth::Admin,
        "List catalog downloads",
    ),
    (
        "GET",
        "/admin/catalog/downloads/{download_id}",
        Auth::Admin,
        "One catalog download",
    ),
    (
        "DELETE",
        "/admin/catalog/downloads/{download_id}",
        Auth::Admin,
        "Cancel a catalog download",
    ),
    (
        "GET",
        "/admin/catalog/ollama",
        Auth::Admin,
        "Models in the local Ollama store",
    ),
    (
        "POST",
        "/admin/catalog/ollama/import",
        Auth::Admin,
        "Import a model from Ollama",
    ),
    (
        "POST",
        "/admin/users/{user_id}/anonymise",
        Auth::Admin,
        "Erase a user's personal data",
    ),
    (
        "POST",
        "/admin/users/{user_id}/password-reset",
        Auth::Admin,
        "Mail a reset link",
    ),
    (
        "GET",
        "/admin/users/{user_id}/api-keys",
        Auth::Admin,
        "A user's API keys",
    ),
    (
        "DELETE",
        "/admin/api-keys/{key_id}",
        Auth::Admin,
        "Revoke an API key",
    ),
    ("GET", "/admin/invites", Auth::Admin, "List invites"),
    ("POST", "/admin/invites", Auth::Admin, "Create an invite"),
    (
        "GET",
        "/admin/invites/{invite_id}",
        Auth::Admin,
        "One invite",
    ),
    (
        "DELETE",
        "/admin/invites/{invite_id}",
        Auth::Admin,
        "Revoke an invite",
    ),
    ("GET", "/admin/waitlist", Auth::Admin, "List the waitlist"),
    (
        "POST",
        "/admin/waitlist/{wl_id}/approve",
        Auth::Admin,
        "Approve an entry",
    ),
    (
        "POST",
        "/admin/waitlist/{wl_id}/deny",
        Auth::Admin,
        "Deny an entry",
    ),
    ("GET", "/admin/models", Auth::Admin, "List models"),
    ("POST", "/admin/models", Auth::Admin, "Register a model"),
    ("GET", "/admin/models/{model_id}", Auth::Admin, "One model"),
    (
        "PATCH",
        "/admin/models/{model_id}",
        Auth::Admin,
        "Update a model",
    ),
    (
        "DELETE",
        "/admin/models/{model_id}",
        Auth::Admin,
        "Delete a model",
    ),
    (
        "POST",
        "/admin/models/{model_id}/load",
        Auth::Admin,
        "Load a model",
    ),
    (
        "POST",
        "/admin/models/{model_id}/unload",
        Auth::Admin,
        "Unload a model",
    ),
    ("GET", "/admin/model-aliases", Auth::Admin, "List aliases"),
    (
        "PUT",
        "/admin/model-aliases/{alias}",
        Auth::Admin,
        "Set an alias",
    ),
    (
        "DELETE",
        "/admin/model-aliases/{alias}",
        Auth::Admin,
        "Delete an alias",
    ),
    ("GET", "/admin/plans", Auth::Admin, "List plans"),
    ("POST", "/admin/plans", Auth::Admin, "Create a plan"),
    ("GET", "/admin/plans/{plan_id}", Auth::Admin, "One plan"),
    (
        "PATCH",
        "/admin/plans/{plan_id}",
        Auth::Admin,
        "Update a plan",
    ),
    (
        "DELETE",
        "/admin/plans/{plan_id}",
        Auth::Admin,
        "Delete a plan",
    ),
    ("GET", "/admin/flags", Auth::Admin, "List flags"),
    ("GET", "/admin/flags/{key}", Auth::Admin, "One flag"),
    (
        "PUT",
        "/admin/flags/{key}/override",
        Auth::Admin,
        "Set an override",
    ),
    (
        "DELETE",
        "/admin/flags/{key}/override",
        Auth::Admin,
        "Clear an override",
    ),
    (
        "GET",
        "/admin/flags/{key}/explain",
        Auth::Admin,
        "Explain a flag",
    ),
    (
        "POST",
        "/admin/flags/{key}/rules",
        Auth::Admin,
        "Create a rule",
    ),
    (
        "PATCH",
        "/admin/flags/{key}/rules/{rule_id}",
        Auth::Admin,
        "Update a rule",
    ),
    (
        "DELETE",
        "/admin/flags/{key}/rules/{rule_id}",
        Auth::Admin,
        "Delete a rule",
    ),
    (
        "GET",
        "/admin/flags/{key}/history",
        Auth::Admin,
        "Flag history",
    ),
    ("GET", "/admin/usage", Auth::Admin, "Usage totals"),
    ("GET", "/admin/usage/events", Auth::Admin, "Usage events"),
    ("GET", "/admin/audit", Auth::Admin, "Audit log"),
    ("GET", "/admin/stats", Auth::Admin, "Dashboard numbers"),
];

fn method(name: &str) -> HttpMethod {
    match name {
        "POST" => HttpMethod::Post,
        "PUT" => HttpMethod::Put,
        "PATCH" => HttpMethod::Patch,
        "DELETE" => HttpMethod::Delete,
        _ => HttpMethod::Get,
    }
}

/// The names in `{…}` of a path template.
fn path_params(path: &str) -> impl Iterator<Item = &str> {
    path.split('/')
        .filter_map(|s| s.strip_prefix('{').and_then(|s| s.strip_suffix('}')))
}

/// The document for a server whose SPA is at `ui_base` (no trailing slash).
#[must_use]
pub fn document(ui_base: &str) -> OpenApi {
    let mut paths = Paths::new();
    for (verb, template, auth, summary) in ENDPOINTS {
        let path = template.replace(UI_BASE, ui_base);
        let mut op = OperationBuilder::new()
            .summary(Some(*summary))
            .description(Some(format!(
                "Auth: {}. See docs/specs/api.md.",
                auth.text()
            )))
            .operation_id(Some(format!(
                "{}{}",
                verb.to_ascii_lowercase(),
                template.replace(['/', '{', '}', '.', '-'], "_")
            )))
            .tag(
                template
                    .split('/')
                    .nth(1)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("meta"),
            )
            .response(
                "default",
                Response::new("See docs/specs/api.md and errors.md"),
            );
        for name in path_params(&path) {
            op = op.parameter(
                ParameterBuilder::new()
                    .name(name)
                    .parameter_in(ParameterIn::Path)
                    .required(Required::True),
            );
        }
        if !matches!(auth, Auth::None | Auth::CookieOrBody) {
            op = op.security(SecurityRequirement::new("bearer", Vec::<String>::new()));
        }
        paths.add_path_operation(&path, vec![method(verb)], op);
    }
    let bearer = HttpBuilder::new()
        .scheme(HttpAuthScheme::Bearer)
        .description(Some(
            "An access JWT, or an API key `mk_live_…` where allowed",
        ))
        .build();
    OpenApiBuilder::new()
        .info(
            InfoBuilder::new()
                .title("Manthan Server")
                .version(env!("CARGO_PKG_VERSION"))
                .description(Some(
                    "OpenAI-compatible gateway; the contract is docs/specs/api.md",
                ))
                .build(),
        )
        // Relative: the document never names a host (api.md § Base URL).
        .servers(Some([ServerBuilder::new().url("/").build()]))
        .paths(paths)
        .components(Some(
            ComponentsBuilder::new()
                .security_scheme("bearer", SecurityScheme::Http(bearer))
                .build(),
        ))
        .build()
}

/// `GET /openapi.json`: needs a JWT unless the flag `api.openapi.public` is on (T-EXPO-03).
///
/// # Errors
/// 401 without credentials, 403 `api_key_not_allowed` for an API key.
pub async fn openapi(
    State(state): State<AppState>,
    caller: Result<Caller, ApiError>,
) -> Result<Json<OpenApi>, ApiError> {
    if !state.flags.api_openapi_public(&EvalContext::default()) {
        caller?.jwt()?;
    }
    Ok(Json(document(&state.site.ui_base)))
}
