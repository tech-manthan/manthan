//! Routes whose contract is fixed but whose feature is not built yet (`docs/specs/server-v1.md`).
//!
//! Each first checks the caller as its row of [`crate::openapi::ENDPOINTS`] says (`admin`, `jwt`,
//! `key|jwt`), with the usual errors. Then it answers 403 `feature_disabled` (`param` = the first
//! flag) while every flag in its gate is off, and 501 `not_implemented` once one is on. Routes with
//! an empty gate answer 501 always. SCIM and worker tokens are not checked yet: those routes stay
//! behind their flags until built.
//! When a feature lands, its routes move to their own handlers and leave [`GATES`]; the
//! endpoint table in [`crate::openapi::ENDPOINTS`] and `docs/specs/api.md` stay the same.

use axum::Router;
use axum::extract::State;
use axum::routing::{MethodRouter, delete, get, patch, post, put};
use manthan_flags::EvalContext;
use manthan_protocol::error::ErrorCode;
use manthan_protocol::manthan::ApiKeyScope;

use crate::AppState;
use crate::authz::Caller;
use crate::error::ApiError;
use crate::openapi::{Auth, ENDPOINTS};

/// Method, path and the flags that switch the feature on.
pub const GATES: &[(&str, &str, &[&str])] = &[
    ("GET", "/auth/providers", &[]),
    ("POST", "/auth/mfa/verify", &["auth.mfa.totp.enabled"]),
    ("POST", "/auth/totp/setup", &["auth.mfa.totp.enabled"]),
    ("POST", "/auth/totp/enable", &["auth.mfa.totp.enabled"]),
    ("POST", "/auth/totp/disable", &["auth.mfa.totp.enabled"]),
    (
        "POST",
        "/auth/recovery-codes/regenerate",
        &["auth.mfa.totp.enabled"],
    ),
    (
        "POST",
        "/auth/passkeys/register/start",
        &["auth.providers.passkey.enabled"],
    ),
    (
        "POST",
        "/auth/passkeys/register/finish",
        &["auth.providers.passkey.enabled"],
    ),
    (
        "POST",
        "/auth/passkeys/login/start",
        &["auth.providers.passkey.enabled"],
    ),
    (
        "POST",
        "/auth/passkeys/login/finish",
        &["auth.providers.passkey.enabled"],
    ),
    (
        "GET",
        "/v1/me/passkeys",
        &["auth.providers.passkey.enabled"],
    ),
    (
        "PATCH",
        "/v1/me/passkeys/{passkey_id}",
        &["auth.providers.passkey.enabled"],
    ),
    (
        "DELETE",
        "/v1/me/passkeys/{passkey_id}",
        &["auth.providers.passkey.enabled"],
    ),
    (
        "POST",
        "/auth/email-login/start",
        &[
            "auth.providers.magic_link.enabled",
            "auth.providers.email_code.enabled",
        ],
    ),
    (
        "POST",
        "/auth/email-login/finish",
        &[
            "auth.providers.magic_link.enabled",
            "auth.providers.email_code.enabled",
        ],
    ),
    (
        "GET",
        "/auth/sso/{provider}/start",
        &[
            "auth.providers.social.enabled",
            "auth.providers.oidc.enabled",
            "auth.providers.saml.enabled",
        ],
    ),
    (
        "GET",
        "/auth/callback/{provider}",
        &[
            "auth.providers.social.enabled",
            "auth.providers.oidc.enabled",
            "auth.providers.saml.enabled",
        ],
    ),
    (
        "POST",
        "/auth/callback/{provider}",
        &[
            "auth.providers.social.enabled",
            "auth.providers.oidc.enabled",
            "auth.providers.saml.enabled",
        ],
    ),
    (
        "GET",
        "/auth/saml/{provider}/metadata",
        &["auth.providers.saml.enabled"],
    ),
    (
        "POST",
        "/auth/ldap/{provider}/login",
        &["auth.providers.ldap.enabled"],
    ),
    (
        "GET",
        "/v1/me/identities",
        &[
            "auth.providers.social.enabled",
            "auth.providers.oidc.enabled",
            "auth.providers.saml.enabled",
            "auth.providers.ldap.enabled",
        ],
    ),
    (
        "DELETE",
        "/v1/me/identities/{identity_id}",
        &[
            "auth.providers.social.enabled",
            "auth.providers.oidc.enabled",
            "auth.providers.saml.enabled",
            "auth.providers.ldap.enabled",
        ],
    ),
    ("GET", "/admin/identity-providers", &[]),
    ("POST", "/admin/identity-providers", &[]),
    ("GET", "/admin/identity-providers/{idp_id}", &[]),
    ("PATCH", "/admin/identity-providers/{idp_id}", &[]),
    ("DELETE", "/admin/identity-providers/{idp_id}", &[]),
    ("GET", "/v1/orgs", &["orgs.enabled"]),
    ("POST", "/v1/orgs", &["orgs.enabled"]),
    ("GET", "/v1/orgs/{org_id}", &["orgs.enabled"]),
    ("PATCH", "/v1/orgs/{org_id}", &["orgs.enabled"]),
    ("DELETE", "/v1/orgs/{org_id}", &["orgs.enabled"]),
    ("GET", "/v1/orgs/{org_id}/members", &["orgs.enabled"]),
    ("POST", "/v1/orgs/{org_id}/members", &["orgs.enabled"]),
    (
        "PATCH",
        "/v1/orgs/{org_id}/members/{user_id}",
        &["orgs.enabled"],
    ),
    (
        "DELETE",
        "/v1/orgs/{org_id}/members/{user_id}",
        &["orgs.enabled"],
    ),
    ("GET", "/v1/orgs/{org_id}/teams", &["orgs.enabled"]),
    ("POST", "/v1/orgs/{org_id}/teams", &["orgs.enabled"]),
    (
        "PATCH",
        "/v1/orgs/{org_id}/teams/{team_id}",
        &["orgs.enabled"],
    ),
    (
        "DELETE",
        "/v1/orgs/{org_id}/teams/{team_id}",
        &["orgs.enabled"],
    ),
    (
        "GET",
        "/v1/orgs/{org_id}/teams/{team_id}/members",
        &["orgs.enabled"],
    ),
    (
        "POST",
        "/v1/orgs/{org_id}/teams/{team_id}/members",
        &["orgs.enabled"],
    ),
    (
        "DELETE",
        "/v1/orgs/{org_id}/teams/{team_id}/members/{user_id}",
        &["orgs.enabled"],
    ),
    ("GET", "/v1/orgs/{org_id}/usage", &["orgs.enabled"]),
    (
        "GET",
        "/v1/orgs/{org_id}/scim-tokens",
        &["orgs.scim.enabled"],
    ),
    (
        "POST",
        "/v1/orgs/{org_id}/scim-tokens",
        &["orgs.scim.enabled"],
    ),
    (
        "DELETE",
        "/v1/orgs/{org_id}/scim-tokens/{token_id}",
        &["orgs.scim.enabled"],
    ),
    ("GET", "/admin/orgs", &["orgs.enabled"]),
    ("POST", "/admin/orgs", &["orgs.enabled"]),
    (
        "GET",
        "/scim/v2/ServiceProviderConfig",
        &["orgs.scim.enabled"],
    ),
    ("GET", "/scim/v2/ResourceTypes", &["orgs.scim.enabled"]),
    ("GET", "/scim/v2/Schemas", &["orgs.scim.enabled"]),
    ("GET", "/scim/v2/Users", &["orgs.scim.enabled"]),
    ("POST", "/scim/v2/Users", &["orgs.scim.enabled"]),
    ("GET", "/scim/v2/Users/{scim_id}", &["orgs.scim.enabled"]),
    ("PUT", "/scim/v2/Users/{scim_id}", &["orgs.scim.enabled"]),
    ("PATCH", "/scim/v2/Users/{scim_id}", &["orgs.scim.enabled"]),
    ("DELETE", "/scim/v2/Users/{scim_id}", &["orgs.scim.enabled"]),
    ("GET", "/scim/v2/Groups", &["orgs.scim.enabled"]),
    ("POST", "/scim/v2/Groups", &["orgs.scim.enabled"]),
    ("GET", "/scim/v2/Groups/{scim_id}", &["orgs.scim.enabled"]),
    ("PATCH", "/scim/v2/Groups/{scim_id}", &["orgs.scim.enabled"]),
    (
        "DELETE",
        "/scim/v2/Groups/{scim_id}",
        &["orgs.scim.enabled"],
    ),
    ("GET", "/v1/conversations", &["features.web_chat_ui"]),
    ("POST", "/v1/conversations", &["features.web_chat_ui"]),
    (
        "GET",
        "/v1/conversations/{conversation_id}",
        &["features.web_chat_ui"],
    ),
    (
        "PATCH",
        "/v1/conversations/{conversation_id}",
        &["features.web_chat_ui"],
    ),
    (
        "DELETE",
        "/v1/conversations/{conversation_id}",
        &["features.web_chat_ui"],
    ),
    (
        "POST",
        "/v1/conversations/{conversation_id}/messages",
        &["features.web_chat_ui"],
    ),
    (
        "POST",
        "/v1/conversations/{conversation_id}/messages/{message_id}/regenerate",
        &["chat.branches.enabled"],
    ),
    (
        "POST",
        "/v1/conversations/{conversation_id}/stop",
        &["features.web_chat_ui"],
    ),
    (
        "GET",
        "/v1/conversations/{conversation_id}/export",
        &["chat.export.enabled"],
    ),
    (
        "GET",
        "/v1/conversations/{conversation_id}/artifacts",
        &["chat.artifacts.enabled"],
    ),
    (
        "GET",
        "/v1/conversations/{conversation_id}/shares",
        &["chat.share.org.enabled", "chat.share.public.enabled"],
    ),
    (
        "POST",
        "/v1/conversations/{conversation_id}/shares",
        &["chat.share.org.enabled", "chat.share.public.enabled"],
    ),
    (
        "DELETE",
        "/v1/shares/{share_id}",
        &["chat.share.org.enabled", "chat.share.public.enabled"],
    ),
    (
        "GET",
        "/public/shares/{token}",
        &["chat.share.org.enabled", "chat.share.public.enabled"],
    ),
    ("GET", "/v1/projects", &["chat.projects.enabled"]),
    ("POST", "/v1/projects", &["chat.projects.enabled"]),
    (
        "GET",
        "/v1/projects/{project_id}",
        &["chat.projects.enabled"],
    ),
    (
        "PATCH",
        "/v1/projects/{project_id}",
        &["chat.projects.enabled"],
    ),
    (
        "DELETE",
        "/v1/projects/{project_id}",
        &["chat.projects.enabled"],
    ),
    (
        "POST",
        "/v1/projects/{project_id}/files",
        &["chat.projects.enabled"],
    ),
    (
        "DELETE",
        "/v1/projects/{project_id}/files/{file_id}",
        &["chat.projects.enabled"],
    ),
    ("GET", "/v1/me/memory", &["chat.memory.enabled"]),
    ("POST", "/v1/me/memory", &["chat.memory.enabled"]),
    ("DELETE", "/v1/me/memory", &["chat.memory.enabled"]),
    (
        "DELETE",
        "/v1/me/memory/{memory_id}",
        &["chat.memory.enabled"],
    ),
    ("GET", "/v1/me/chat-settings", &["features.web_chat_ui"]),
    ("PATCH", "/v1/me/chat-settings", &["features.web_chat_ui"]),
    ("POST", "/v1/rerank", &["features.rerank"]),
    (
        "POST",
        "/v1/audio/transcriptions",
        &["features.audio_transcriptions"],
    ),
    ("POST", "/v1/files", &["features.files"]),
    ("GET", "/v1/files", &["features.files"]),
    ("GET", "/v1/files/{file_id}", &["features.files"]),
    ("DELETE", "/v1/files/{file_id}", &["features.files"]),
    ("GET", "/v1/files/{file_id}/content", &["features.files"]),
    ("POST", "/v1/responses", &["features.responses_api"]),
    (
        "GET",
        "/v1/responses/{response_id}",
        &["features.responses_api"],
    ),
    (
        "DELETE",
        "/v1/responses/{response_id}",
        &["features.responses_api"],
    ),
    ("POST", "/v1/messages", &["features.anthropic_messages"]),
    (
        "POST",
        "/internal/workers/register",
        &["ops.workers.registration"],
    ),
    (
        "POST",
        "/internal/workers/heartbeat",
        &["ops.workers.registration"],
    ),
    ("GET", "/admin/workers", &[]),
    ("DELETE", "/admin/workers/{worker_id}", &[]),
    ("GET", "/admin/cluster", &[]),
    ("POST", "/v1/reports", &["abuse.reports.enabled"]),
    ("GET", "/admin/reports", &["abuse.reports.enabled"]),
    (
        "POST",
        "/admin/reports/{report_id}/resolve",
        &["abuse.reports.enabled"],
    ),
    ("GET", "/public/status", &["ops.status_page.enabled"]),
];

/// The answer of a planned route: 403 while its feature is off, 501 once it is on.
#[must_use]
pub fn answer(state: &AppState, gate: &[&str]) -> ApiError {
    let ctx = EvalContext::default();
    let on = |key: &&str| {
        state
            .flags
            .evaluate(key, &ctx)
            .ok()
            .and_then(|e| e.value.as_bool())
            .unwrap_or(false)
    };
    match gate.first() {
        Some(first) if !gate.iter().any(on) => {
            ApiError::new(ErrorCode::FeatureDisabled).param(*first)
        }
        _ => ApiError::new(ErrorCode::NotImplemented),
    }
}

/// The caller check of a route's auth kind.
fn authorise(
    state: &AppState,
    auth: Auth,
    caller: Result<Caller, ApiError>,
) -> Result<(), ApiError> {
    match auth {
        Auth::Admin => caller?.admin(state),
        Auth::Jwt => caller?.jwt(),
        Auth::KeyOrJwt => caller?.key_or_jwt(ApiKeyScope::Inference),
        _ => Ok(()),
    }
}

fn auth_of(method: &str, path: &str) -> Auth {
    ENDPOINTS
        .iter()
        .find(|(m, p, ..)| *m == method && *p == path)
        .map_or(Auth::Admin, |(.., auth, _)| *auth)
}

fn stub(method: &str, path: &str, gate: &'static [&'static str]) -> MethodRouter<AppState> {
    let auth = auth_of(method, path);
    let handler = move |State(state): State<AppState>, caller: Result<Caller, ApiError>| async move {
        authorise(&state, auth, caller)?;
        Err::<(), ApiError>(answer(&state, gate))
    };
    match method {
        "POST" => post(handler),
        "PUT" => put(handler),
        "PATCH" => patch(handler),
        "DELETE" => delete(handler),
        _ => get(handler),
    }
}

/// Every planned route, methods of one path merged.
pub fn routes() -> Router<AppState> {
    let mut paths: Vec<(&str, MethodRouter<AppState>)> = Vec::new();
    for (method, path, gate) in GATES {
        let route = stub(method, path, gate);
        match paths.iter_mut().find(|(p, _)| p == path) {
            Some((_, existing)) => *existing = std::mem::take(existing).merge(route),
            None => paths.push((path, route)),
        }
    }
    paths
        .into_iter()
        .fold(Router::new(), |router, (path, route)| {
            router.route(path, route)
        })
}
