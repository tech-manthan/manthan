//! The axum router: every route of `docs/specs/api.md` and the layers around them.

use std::time::Duration;

use axum::Router;
use axum::extract::DefaultBodyLimit;
use axum::middleware::{from_fn, from_fn_with_state};
use axum::routing::{delete, get, patch, post, put};
use http::{HeaderName, HeaderValue, Method, header};
use tower_http::cors::{AllowOrigin, CorsLayer};

use crate::{
    AppState, admin, admin_catalog as catalog, admin_flags as flags, admin_models as models,
    agent_policy, agent_search, auth_routes as auth, connectors, docs, edge, extra_apis, files_api,
    health, me, messages_api, openapi, orgs, planned, public, reports, responses_api, scim,
    signin_routes as signin, ui, v1, workers,
};

/// Headers a browser may send cross-origin.
const ALLOWED_HEADERS: [HeaderName; 9] = [
    header::AUTHORIZATION,
    // `GET /v1/flags` and `GET /v1/agent/policy` answer 304 to a matching `If-None-Match`.
    header::IF_NONE_MATCH,
    header::CONTENT_TYPE,
    HeaderName::from_static("x-csrf-token"),
    HeaderName::from_static("x-request-id"),
    HeaderName::from_static("x-manthan-priority"),
    HeaderName::from_static("x-manthan-org"),
    HeaderName::from_static("x-manthan-team"),
    header::ACCEPT,
];

/// Headers a browser script may read.
const EXPOSED_HEADERS: [HeaderName; 4] = [
    HeaderName::from_static("x-request-id"),
    HeaderName::from_static("x-manthan-model"),
    header::RETRY_AFTER,
    header::ETAG,
];

/// CORS from config: the origin of `public_url` plus `exposure.extra_origins`, with
/// credentials, preflight cached 10 min (api.md § General rules).
fn cors(state: &AppState) -> CorsLayer {
    let origins: Vec<HeaderValue> = state
        .site
        .cors_origins
        .iter()
        .filter_map(|o| HeaderValue::from_str(o).ok())
        .collect();
    CorsLayer::new()
        .allow_origin(AllowOrigin::list(origins))
        .allow_credentials(true)
        .allow_methods([
            Method::GET,
            Method::POST,
            Method::PUT,
            Method::PATCH,
            Method::DELETE,
        ])
        .allow_headers(ALLOWED_HEADERS)
        .expose_headers(EXPOSED_HEADERS)
        .max_age(Duration::from_secs(600))
}

/// The route templates, for the metrics `route` label.
pub const ROUTES: &[&str] = &[
    "/healthz",
    "/readyz",
    "/metrics",
    "/openapi.json",
    "/",
    "/docs",
    "/docs/",
    "/docs/{*path}",
    "/v1/chat/completions",
    "/v1/completions",
    "/v1/embeddings",
    "/v1/models",
    "/v1/models/{model}",
    "/v1/flags",
    "/v1/agent/policy",
    "/v1/agent/web_search",
    "/v1/me",
    "/v1/me/preferences",
    "/v1/me/export",
    "/v1/me/delete",
    "/v1/me/api-keys",
    "/v1/me/api-keys/{key_id}",
    "/v1/me/invites",
    "/v1/me/invites/{invite_id}",
    "/auth/config",
    "/public/info",
    "/auth/signup",
    "/auth/login",
    "/auth/logout",
    "/auth/refresh",
    "/auth/verify-email",
    "/auth/verify-email/resend",
    "/auth/password/forgot",
    "/auth/password/reset",
    "/auth/password/change",
    "/auth/waitlist",
    "/auth/device/code",
    "/auth/device/token",
    "/auth/device/approve",
    "/auth/device/lookup",
    "/auth/providers",
    "/auth/mfa/verify",
    "/auth/totp/setup",
    "/auth/totp/enable",
    "/auth/totp/disable",
    "/auth/recovery-codes/regenerate",
    "/auth/passkeys/register/start",
    "/auth/passkeys/register/finish",
    "/auth/passkeys/login/start",
    "/auth/passkeys/login/finish",
    "/v1/me/passkeys",
    "/v1/me/passkeys/{passkey_id}",
    "/auth/email-login/start",
    "/auth/email-login/finish",
    "/auth/sso/{provider}/start",
    "/auth/callback/{provider}",
    "/auth/ldap/{provider}/login",
    "/v1/me/identities",
    "/v1/me/identities/{identity_id}",
    "/admin/identity-providers",
    "/admin/identity-providers/{idp_id}",
    "/admin/users",
    "/admin/users/{user_id}",
    "/admin/users/{user_id}/revoke-sessions",
    "/admin/users/{user_id}/anonymise",
    "/admin/users/{user_id}/password-reset",
    "/admin/users/{user_id}/api-keys",
    "/admin/api-keys/{key_id}",
    "/admin/invites",
    "/admin/invites/{invite_id}",
    "/admin/waitlist",
    "/admin/waitlist/{wl_id}/approve",
    "/admin/waitlist/{wl_id}/deny",
    "/admin/models",
    "/admin/models/{model_id}",
    "/admin/models/{model_id}/load",
    "/admin/models/{model_id}/unload",
    "/admin/model-aliases",
    "/admin/model-aliases/{alias}",
    "/admin/plans",
    "/admin/plans/{plan_id}",
    "/admin/flags",
    "/admin/flags/{key}",
    "/admin/flags/{key}/override",
    "/admin/flags/{key}/explain",
    "/admin/flags/{key}/rules",
    "/admin/flags/{key}/rules/{rule_id}",
    "/admin/flags/{key}/history",
    "/admin/usage",
    "/admin/usage/events",
    "/admin/audit",
    "/admin/stats",
    "/admin/email/status",
    "/admin/email/test",
    "/admin/catalog/curated",
    "/admin/catalog/search",
    "/admin/catalog/repos/{owner}/{repo}/files",
    "/admin/catalog/downloads",
    "/admin/catalog/downloads/{download_id}",
    "/admin/catalog/ollama",
    "/admin/catalog/ollama/import",
    // Contract routes not built yet (`planned`).
    "/auth/providers",
    "/auth/mfa/verify",
    "/auth/totp/setup",
    "/auth/totp/enable",
    "/auth/totp/disable",
    "/auth/recovery-codes/regenerate",
    "/auth/passkeys/register/start",
    "/auth/passkeys/register/finish",
    "/auth/passkeys/login/start",
    "/auth/passkeys/login/finish",
    "/v1/me/passkeys",
    "/v1/me/passkeys/{passkey_id}",
    "/auth/email-login/start",
    "/auth/email-login/finish",
    "/auth/sso/{provider}/start",
    "/auth/callback/{provider}",
    "/auth/saml/{provider}/metadata",
    "/auth/ldap/{provider}/login",
    "/v1/me/identities",
    "/v1/me/identities/{identity_id}",
    "/admin/identity-providers",
    "/admin/identity-providers/{idp_id}",
    "/v1/orgs",
    "/v1/orgs/{org_id}",
    "/v1/orgs/{org_id}/members",
    "/v1/orgs/{org_id}/members/{user_id}",
    "/v1/orgs/{org_id}/teams",
    "/v1/orgs/{org_id}/teams/{team_id}",
    "/v1/orgs/{org_id}/teams/{team_id}/members",
    "/v1/orgs/{org_id}/teams/{team_id}/members/{user_id}",
    "/v1/orgs/{org_id}/usage",
    "/v1/orgs/{org_id}/scim-tokens",
    "/v1/orgs/{org_id}/scim-tokens/{token_id}",
    "/admin/orgs",
    "/scim/v2/ServiceProviderConfig",
    "/scim/v2/ResourceTypes",
    "/scim/v2/Schemas",
    "/scim/v2/Users",
    "/scim/v2/Users/{scim_id}",
    "/scim/v2/Groups",
    "/scim/v2/Groups/{scim_id}",
    "/v1/conversations",
    "/v1/conversations/{conversation_id}",
    "/v1/conversations/{conversation_id}/messages",
    "/v1/conversations/{conversation_id}/messages/{message_id}/regenerate",
    "/v1/conversations/{conversation_id}/stop",
    "/v1/conversations/{conversation_id}/export",
    "/v1/conversations/{conversation_id}/artifacts",
    "/v1/conversations/{conversation_id}/shares",
    "/v1/shares/{share_id}",
    "/public/shares/{token}",
    "/v1/projects",
    "/v1/projects/{project_id}",
    "/v1/projects/{project_id}/files",
    "/v1/projects/{project_id}/files/{file_id}",
    "/v1/me/memory",
    "/v1/me/memory/{memory_id}",
    "/v1/me/chat-settings",
    "/v1/rerank",
    "/v1/audio/transcriptions",
    "/v1/files",
    "/v1/files/{file_id}",
    "/v1/files/{file_id}/content",
    "/v1/responses",
    "/v1/responses/{response_id}",
    "/v1/messages",
    "/internal/workers/register",
    "/internal/workers/heartbeat",
    "/admin/workers",
    "/admin/workers/{worker_id}",
    "/admin/cluster",
    "/v1/reports",
    "/admin/reports",
    "/admin/reports/{report_id}/resolve",
    "/admin/connectors",
    "/admin/connectors/{connector_id}",
    "/admin/connectors/{connector_id}/test",
    "/v1/conversations/{conversation_id}/tool-calls/{call_id}/approval",
    "/public/status",
];

/// The whole HTTP API on one router.
pub fn router(state: AppState) -> Router {
    let base = state.site.ui_base.clone();
    let chat_base = crate::chat_ui::base(&state);
    let routes = Router::new()
        .route("/healthz", get(health::healthz))
        .route("/readyz", get(health::readyz))
        .route("/metrics", get(health::metrics))
        .route("/openapi.json", get(openapi::openapi))
        .route("/", get(ui::root))
        .route(&base, get(ui::bare))
        .route(&format!("{base}/"), get(ui::index))
        .route(&format!("{base}/{{*path}}"), get(ui::file))
        .layer(axum::Extension(ui::Index::with_chat(&base, &chat_base)))
        .route(&chat_base, get(crate::chat_ui::bare))
        .route(&format!("{chat_base}/"), get(crate::chat_ui::index))
        .route(&format!("{chat_base}/{{*path}}"), get(crate::chat_ui::file))
        .layer(axum::Extension(crate::chat_ui::ChatIndex::new(
            &chat_base, &base,
        )))
        .route(docs::DOCS_BASE, get(docs::bare))
        .route(&format!("{}/", docs::DOCS_BASE), get(docs::index))
        .route(&format!("{}/{{*path}}", docs::DOCS_BASE), get(docs::file))
        .route("/v1/chat/completions", post(v1::chat))
        .route("/v1/completions", post(v1::completions))
        .route("/v1/embeddings", post(v1::embeddings))
        .route("/v1/rerank", post(extra_apis::rerank))
        .route(
            "/v1/audio/transcriptions",
            post(extra_apis::transcriptions).layer(DefaultBodyLimit::disable()),
        )
        .route(
            "/v1/files",
            get(files_api::list_files)
                .post(files_api::upload)
                .layer(DefaultBodyLimit::disable()),
        )
        .route(
            "/v1/files/{file_id}",
            get(files_api::get_file).delete(files_api::delete_file),
        )
        .route("/v1/files/{file_id}/content", get(files_api::file_content))
        .route("/v1/responses", post(responses_api::create))
        .route(
            "/v1/responses/{response_id}",
            get(responses_api::get).delete(responses_api::delete),
        )
        .route(
            "/v1/messages",
            post(messages_api::messages).layer(axum::middleware::from_fn(messages_api::layer)),
        )
        .route("/v1/models", get(v1::models))
        .route("/v1/models/{model}", get(v1::model))
        .route("/v1/flags", get(me::flags))
        .route("/v1/agent/policy", get(agent_policy::policy))
        .route("/v1/agent/web_search", post(agent_search::web_search))
        .route("/v1/me", get(me::me))
        .route(
            "/v1/me/preferences",
            get(me::preferences).patch(me::update_preferences),
        )
        .route("/v1/me/export", post(crate::account::export))
        .route("/v1/me/delete", post(crate::account::delete))
        .route("/v1/me/api-keys", get(me::list_keys).post(me::create_key))
        .route("/v1/me/api-keys/{key_id}", delete(me::revoke_key))
        .route(
            "/v1/me/invites",
            get(me::list_invites).post(me::create_invite),
        )
        .route("/v1/me/invites/{invite_id}", delete(me::revoke_invite))
        .route("/auth/config", get(auth::config))
        .route("/public/info", get(public::info))
        .route("/public/status", get(public::status))
        .route("/auth/signup", post(auth::signup))
        .route("/auth/login", post(signin::login))
        .route("/auth/logout", post(auth::logout))
        .route("/auth/refresh", post(auth::refresh))
        .route("/auth/verify-email", post(auth::verify_email))
        .route("/auth/verify-email/resend", post(auth::resend))
        .route("/auth/password/forgot", post(auth::forgot))
        .route("/auth/password/reset", post(auth::reset))
        .route("/auth/password/change", post(auth::change))
        .route("/auth/waitlist", post(auth::waitlist))
        .route("/auth/device/code", post(auth::device_code))
        .route("/auth/device/token", post(auth::device_token))
        .route("/auth/device/approve", post(auth::device_approve))
        .route("/auth/device/lookup", get(auth::device_lookup))
        .merge(signin_routes())
        .merge(admin_routes())
        .merge(crate::chat::routes())
        .merge(planned::routes());
    routes
        .fallback(edge::not_found)
        .layer(from_fn(edge::method_not_allowed))
        .layer(cors(&state))
        .layer(from_fn_with_state(state.clone(), edge::edge))
        .with_state(state)
}

/// `/admin/*` (api.md § Admin API).
fn signin_routes() -> Router<AppState> {
    Router::new()
        .route("/auth/providers", get(signin::providers))
        .route("/auth/mfa/verify", post(signin::mfa_verify))
        .route("/auth/totp/setup", post(signin::totp_setup))
        .route("/auth/totp/enable", post(signin::totp_enable))
        .route("/auth/totp/disable", post(signin::totp_disable))
        .route(
            "/auth/recovery-codes/regenerate",
            post(signin::regenerate_recovery_codes),
        )
        .route(
            "/auth/passkeys/register/start",
            post(signin::passkey_register_start),
        )
        .route(
            "/auth/passkeys/register/finish",
            post(signin::passkey_register_finish),
        )
        .route(
            "/auth/passkeys/login/start",
            post(signin::passkey_login_start),
        )
        .route(
            "/auth/passkeys/login/finish",
            post(signin::passkey_login_finish),
        )
        .route("/v1/me/passkeys", get(signin::passkeys))
        .route(
            "/v1/me/passkeys/{passkey_id}",
            patch(signin::rename_passkey).delete(signin::delete_passkey),
        )
        .route("/auth/email-login/start", post(signin::email_login_start))
        .route("/auth/email-login/finish", post(signin::email_login_finish))
        .route("/auth/sso/{provider}/start", get(signin::sso_start))
        .route(
            "/auth/callback/{provider}",
            get(signin::callback_get).post(signin::callback_post),
        )
        .route("/auth/ldap/{provider}/login", post(signin::ldap_login))
        .route("/v1/me/identities", get(signin::identities))
        .route(
            "/v1/me/identities/{identity_id}",
            delete(signin::unlink_identity),
        )
        .route(
            "/admin/identity-providers",
            get(signin::admin_providers).post(signin::create_provider),
        )
        .route(
            "/admin/identity-providers/{idp_id}",
            get(signin::admin_provider)
                .patch(signin::update_provider)
                .delete(signin::delete_provider),
        )
}

#[allow(clippy::too_many_lines)] // One table of routes.
fn admin_routes() -> Router<AppState> {
    Router::new()
        .route("/internal/workers/register", post(workers::register))
        .route("/internal/workers/heartbeat", post(workers::heartbeat))
        .route("/admin/workers", get(workers::list))
        .route("/admin/cluster", get(crate::cluster::status))
        .route("/admin/workers/{worker_id}", delete(workers::remove))
        .route("/v1/reports", post(reports::create))
        .route("/admin/reports", get(reports::list))
        .route("/admin/reports/{report_id}/resolve", post(reports::resolve))
        .route(
            "/admin/connectors",
            get(connectors::list).post(connectors::create),
        )
        .route(
            "/admin/connectors/{connector_id}",
            get(connectors::get)
                .patch(connectors::update)
                .delete(connectors::remove),
        )
        .route(
            "/admin/connectors/{connector_id}/test",
            post(connectors::test),
        )
        .route("/admin/users", get(admin::users).post(admin::create_user))
        .route(
            "/admin/users/{user_id}",
            get(admin::user)
                .patch(admin::update_user)
                .delete(admin::delete_user),
        )
        .route(
            "/admin/users/{user_id}/revoke-sessions",
            post(admin::revoke_sessions),
        )
        .route("/admin/catalog/curated", get(catalog::curated))
        .route("/admin/catalog/search", get(catalog::search))
        .route(
            "/admin/catalog/repos/{owner}/{repo}/files",
            get(catalog::files),
        )
        .route(
            "/admin/catalog/downloads",
            get(catalog::list).post(catalog::start),
        )
        .route(
            "/admin/catalog/downloads/{download_id}",
            get(catalog::get).delete(catalog::cancel),
        )
        .route("/admin/catalog/ollama", get(catalog::ollama))
        .route("/admin/catalog/ollama/import", post(catalog::ollama_import))
        .route(
            "/admin/users/{user_id}/anonymise",
            post(admin::anonymise_user),
        )
        .route(
            "/admin/users/{user_id}/password-reset",
            post(admin::password_reset),
        )
        .route("/admin/users/{user_id}/api-keys", get(admin::user_keys))
        .route("/admin/api-keys/{key_id}", delete(admin::revoke_key))
        .route(
            "/admin/invites",
            get(admin::invites).post(admin::create_invite),
        )
        .route(
            "/admin/invites/{invite_id}",
            get(admin::invite).delete(admin::revoke_invite),
        )
        .route("/admin/waitlist", get(admin::waitlist))
        .route("/admin/waitlist/{wl_id}/approve", post(admin::approve))
        .route("/admin/waitlist/{wl_id}/deny", post(admin::deny))
        .route("/admin/models", get(models::list).post(models::create))
        .route(
            "/admin/models/{model_id}",
            get(models::get)
                .patch(models::update)
                .delete(models::delete),
        )
        .route("/admin/models/{model_id}/load", post(models::load))
        .route("/admin/models/{model_id}/unload", post(models::unload))
        .route("/admin/model-aliases", get(models::aliases))
        .route(
            "/admin/model-aliases/{alias}",
            put(models::set_alias).delete(models::delete_alias),
        )
        .route("/admin/plans", get(admin::plans).post(admin::create_plan))
        .route(
            "/admin/plans/{plan_id}",
            get(admin::plan)
                .patch(admin::update_plan)
                .delete(admin::delete_plan),
        )
        .route("/admin/flags", get(flags::list))
        .route("/admin/flags/{key}", get(flags::get))
        .route(
            "/admin/flags/{key}/override",
            put(flags::set_override).delete(flags::clear_override),
        )
        .route("/admin/flags/{key}/explain", get(flags::explain))
        .route("/admin/flags/{key}/rules", post(flags::create_rule))
        .route(
            "/admin/flags/{key}/rules/{rule_id}",
            patch(flags::update_rule).delete(flags::delete_rule),
        )
        .route("/admin/flags/{key}/history", get(flags::history))
        .route("/admin/usage", get(admin::usage))
        .route("/admin/usage/events", get(admin::usage_events))
        .route("/admin/audit", get(admin::audit_log))
        .route("/admin/stats", get(admin::stats))
        .route("/admin/email/status", get(admin::email_status))
        .route("/admin/email/test", post(admin::email_test))
        .merge(org_routes())
}

/// `/v1/orgs*`, `/admin/orgs` and `/scim/v2/*`.
fn org_routes() -> Router<AppState> {
    Router::new()
        .route("/v1/orgs", get(orgs::list_mine).post(orgs::create_mine))
        .route(
            "/v1/orgs/{org_id}",
            get(orgs::get_org)
                .patch(orgs::update_org)
                .delete(orgs::delete_org),
        )
        .route(
            "/v1/orgs/{org_id}/members",
            get(orgs::members).post(orgs::add_member),
        )
        .route(
            "/v1/orgs/{org_id}/members/{user_id}",
            patch(orgs::update_member).delete(orgs::remove_member),
        )
        .route(
            "/v1/orgs/{org_id}/teams",
            get(orgs::teams).post(orgs::create_team),
        )
        .route(
            "/v1/orgs/{org_id}/teams/{team_id}",
            patch(orgs::update_team).delete(orgs::delete_team),
        )
        .route(
            "/v1/orgs/{org_id}/teams/{team_id}/members",
            get(orgs::team_members).post(orgs::add_team_member),
        )
        .route(
            "/v1/orgs/{org_id}/teams/{team_id}/members/{user_id}",
            delete(orgs::remove_team_member),
        )
        .route("/v1/orgs/{org_id}/usage", get(orgs::usage))
        .route(
            "/v1/orgs/{org_id}/scim-tokens",
            get(orgs::scim_tokens).post(orgs::create_scim_token),
        )
        .route(
            "/v1/orgs/{org_id}/scim-tokens/{token_id}",
            delete(orgs::revoke_scim_token),
        )
        .route(
            "/admin/orgs",
            get(orgs::admin_list).post(orgs::admin_create),
        )
        .route(
            "/scim/v2/ServiceProviderConfig",
            get(scim::service_provider_config),
        )
        .route("/scim/v2/ResourceTypes", get(scim::resource_types))
        .route("/scim/v2/Schemas", get(scim::schemas))
        .route(
            "/scim/v2/Users",
            get(scim::list_users).post(scim::create_user),
        )
        .route(
            "/scim/v2/Users/{scim_id}",
            get(scim::get_user)
                .put(scim::replace_user)
                .patch(scim::patch_user)
                .delete(scim::delete_user),
        )
        .route(
            "/scim/v2/Groups",
            get(scim::list_groups).post(scim::create_group),
        )
        .route(
            "/scim/v2/Groups/{scim_id}",
            get(scim::get_group)
                .patch(scim::patch_group)
                .delete(scim::delete_group),
        )
}
