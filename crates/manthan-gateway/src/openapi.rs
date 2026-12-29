//! `GET /openapi.json`: the OpenAPI 3.1 document of the HTTP API, built with `utoipa` (ADR-0011).
//!
//! [`ENDPOINTS`] is the one list of routes with their authentication. A test checks that it equals
//! the endpoint tables of `docs/specs/api.md` and that the router serves every entry, so the
//! document, the spec and the code cannot drift apart. Request and response bodies are component
//! schemas generated from the `manthan-protocol` types (`utoipa::ToSchema`, feature `openapi`),
//! listed per endpoint in [`bodies`]. Endpoints whose bodies are types of the gateway
//! itself (admin model create, plans create/update, catalog, aliases) point to api.md only.

use axum::Json;
use axum::extract::State;
use manthan_flags::{EvalContext, FlagsExt as _};
use utoipa::ToSchema;
use utoipa::openapi::path::{HttpMethod, OperationBuilder, ParameterBuilder, ParameterIn};
use utoipa::openapi::request_body::RequestBodyBuilder;
use utoipa::openapi::schema::{ArrayBuilder, ObjectBuilder, Schema, SchemaType, Type};
use utoipa::openapi::security::{HttpAuthScheme, HttpBuilder, SecurityRequirement, SecurityScheme};
use utoipa::openapi::{
    ComponentsBuilder, Content, InfoBuilder, OpenApi, OpenApiBuilder, Paths, Ref, RefOr, Required,
    ResponseBuilder, ServerBuilder,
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
    /// An organisation's SCIM token.
    Scim,
    /// An inference worker's token.
    Worker,
    /// Nothing, or an access JWT where the resource needs a signed-in member.
    OptionalJwt,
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
            Self::Scim => "scim token",
            Self::Worker => "worker token",
            Self::OptionalJwt => "none, or jwt for org shares",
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
    (
        "GET",
        "/",
        Auth::None,
        "Front page, or redirect to the admin UI",
    ),
    (
        "GET",
        "{ui.base_path}/{path}",
        Auth::None,
        "Embedded admin UI",
    ),
    (
        "GET",
        "/docs/{path}",
        Auth::None,
        "Embedded documentation site",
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
    (
        "GET",
        "/v1/agent/policy",
        Auth::KeyOrJwt,
        "The coding agent's org settings",
    ),
    (
        "POST",
        "/v1/agent/web_search",
        Auth::KeyOrJwt,
        "Web search for the coding agent",
    ),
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
    ("GET", "/public/info", Auth::None, "Front page data"),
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
    (
        "GET",
        "/admin/email/status",
        Auth::Admin,
        "Mailer in use and delivery health",
    ),
    (
        "POST",
        "/admin/email/test",
        Auth::Admin,
        "Send a test email",
    ),
    (
        "GET",
        "/auth/providers",
        Auth::None,
        "Sign-in methods that are on",
    ),
    (
        "POST",
        "/auth/mfa/verify",
        Auth::None,
        "Complete the second sign-in step",
    ),
    (
        "POST",
        "/auth/totp/setup",
        Auth::Jwt,
        "Start authenticator app setup",
    ),
    (
        "POST",
        "/auth/totp/enable",
        Auth::Jwt,
        "Confirm the authenticator app",
    ),
    (
        "POST",
        "/auth/totp/disable",
        Auth::Jwt,
        "Turn off the authenticator app",
    ),
    (
        "POST",
        "/auth/recovery-codes/regenerate",
        Auth::Jwt,
        "New recovery codes",
    ),
    (
        "POST",
        "/auth/passkeys/register/start",
        Auth::Jwt,
        "Start adding a passkey",
    ),
    (
        "POST",
        "/auth/passkeys/register/finish",
        Auth::Jwt,
        "Finish adding a passkey",
    ),
    (
        "POST",
        "/auth/passkeys/login/start",
        Auth::None,
        "Start a passkey sign-in",
    ),
    (
        "POST",
        "/auth/passkeys/login/finish",
        Auth::None,
        "Finish a passkey sign-in",
    ),
    ("GET", "/v1/me/passkeys", Auth::Jwt, "Own passkeys"),
    (
        "PATCH",
        "/v1/me/passkeys/{passkey_id}",
        Auth::Jwt,
        "Rename a passkey",
    ),
    (
        "DELETE",
        "/v1/me/passkeys/{passkey_id}",
        Auth::Jwt,
        "Remove a passkey",
    ),
    (
        "POST",
        "/auth/email-login/start",
        Auth::None,
        "Send a sign-in link or code",
    ),
    (
        "POST",
        "/auth/email-login/finish",
        Auth::None,
        "Sign in with the link or code",
    ),
    (
        "GET",
        "/auth/sso/{provider}/start",
        Auth::None,
        "Start company or social sign-in",
    ),
    (
        "GET",
        "/auth/callback/{provider}",
        Auth::None,
        "Return from the provider",
    ),
    (
        "POST",
        "/auth/callback/{provider}",
        Auth::None,
        "Return from the provider (form post)",
    ),
    (
        "GET",
        "/auth/saml/{provider}/metadata",
        Auth::None,
        "SAML service provider metadata",
    ),
    (
        "POST",
        "/auth/ldap/{provider}/login",
        Auth::None,
        "Sign in with a directory password",
    ),
    (
        "GET",
        "/v1/me/identities",
        Auth::Jwt,
        "Linked external sign-ins",
    ),
    (
        "DELETE",
        "/v1/me/identities/{identity_id}",
        Auth::Jwt,
        "Unlink an external sign-in",
    ),
    (
        "GET",
        "/admin/identity-providers",
        Auth::Admin,
        "List identity providers",
    ),
    (
        "POST",
        "/admin/identity-providers",
        Auth::Admin,
        "Add an identity provider",
    ),
    (
        "GET",
        "/admin/identity-providers/{idp_id}",
        Auth::Admin,
        "One identity provider",
    ),
    (
        "PATCH",
        "/admin/identity-providers/{idp_id}",
        Auth::Admin,
        "Change an identity provider",
    ),
    (
        "DELETE",
        "/admin/identity-providers/{idp_id}",
        Auth::Admin,
        "Remove an identity provider",
    ),
    ("GET", "/v1/orgs", Auth::Jwt, "Own organisations"),
    ("POST", "/v1/orgs", Auth::Jwt, "Create an organisation"),
    ("GET", "/v1/orgs/{org_id}", Auth::Jwt, "One organisation"),
    (
        "PATCH",
        "/v1/orgs/{org_id}",
        Auth::Jwt,
        "Change an organisation",
    ),
    (
        "DELETE",
        "/v1/orgs/{org_id}",
        Auth::Jwt,
        "Delete an organisation",
    ),
    ("GET", "/v1/orgs/{org_id}/members", Auth::Jwt, "Members"),
    (
        "POST",
        "/v1/orgs/{org_id}/members",
        Auth::Jwt,
        "Add a member",
    ),
    (
        "PATCH",
        "/v1/orgs/{org_id}/members/{user_id}",
        Auth::Jwt,
        "Change a member's role",
    ),
    (
        "DELETE",
        "/v1/orgs/{org_id}/members/{user_id}",
        Auth::Jwt,
        "Remove a member",
    ),
    ("GET", "/v1/orgs/{org_id}/teams", Auth::Jwt, "Teams"),
    (
        "POST",
        "/v1/orgs/{org_id}/teams",
        Auth::Jwt,
        "Create a team",
    ),
    (
        "PATCH",
        "/v1/orgs/{org_id}/teams/{team_id}",
        Auth::Jwt,
        "Change a team",
    ),
    (
        "DELETE",
        "/v1/orgs/{org_id}/teams/{team_id}",
        Auth::Jwt,
        "Delete a team",
    ),
    (
        "GET",
        "/v1/orgs/{org_id}/teams/{team_id}/members",
        Auth::Jwt,
        "Team members",
    ),
    (
        "POST",
        "/v1/orgs/{org_id}/teams/{team_id}/members",
        Auth::Jwt,
        "Add a team member",
    ),
    (
        "DELETE",
        "/v1/orgs/{org_id}/teams/{team_id}/members/{user_id}",
        Auth::Jwt,
        "Remove a team member",
    ),
    (
        "GET",
        "/v1/orgs/{org_id}/usage",
        Auth::Jwt,
        "Organisation usage",
    ),
    (
        "GET",
        "/v1/orgs/{org_id}/scim-tokens",
        Auth::Jwt,
        "SCIM tokens",
    ),
    (
        "POST",
        "/v1/orgs/{org_id}/scim-tokens",
        Auth::Jwt,
        "Create a SCIM token",
    ),
    (
        "DELETE",
        "/v1/orgs/{org_id}/scim-tokens/{token_id}",
        Auth::Jwt,
        "Revoke a SCIM token",
    ),
    ("GET", "/admin/orgs", Auth::Admin, "All organisations"),
    (
        "POST",
        "/admin/orgs",
        Auth::Admin,
        "Create an organisation for someone",
    ),
    (
        "GET",
        "/scim/v2/ServiceProviderConfig",
        Auth::Scim,
        "SCIM capabilities",
    ),
    (
        "GET",
        "/scim/v2/ResourceTypes",
        Auth::Scim,
        "SCIM resource types",
    ),
    ("GET", "/scim/v2/Schemas", Auth::Scim, "SCIM schemas"),
    ("GET", "/scim/v2/Users", Auth::Scim, "SCIM users of the org"),
    ("POST", "/scim/v2/Users", Auth::Scim, "Provision a user"),
    (
        "GET",
        "/scim/v2/Users/{scim_id}",
        Auth::Scim,
        "One SCIM user",
    ),
    (
        "PUT",
        "/scim/v2/Users/{scim_id}",
        Auth::Scim,
        "Replace a SCIM user",
    ),
    (
        "PATCH",
        "/scim/v2/Users/{scim_id}",
        Auth::Scim,
        "Change a SCIM user",
    ),
    (
        "DELETE",
        "/scim/v2/Users/{scim_id}",
        Auth::Scim,
        "Deprovision a user",
    ),
    ("GET", "/scim/v2/Groups", Auth::Scim, "SCIM groups (teams)"),
    (
        "POST",
        "/scim/v2/Groups",
        Auth::Scim,
        "Create a team from a group",
    ),
    (
        "GET",
        "/scim/v2/Groups/{scim_id}",
        Auth::Scim,
        "One SCIM group",
    ),
    (
        "PATCH",
        "/scim/v2/Groups/{scim_id}",
        Auth::Scim,
        "Change a group's members",
    ),
    (
        "DELETE",
        "/scim/v2/Groups/{scim_id}",
        Auth::Scim,
        "Delete a team",
    ),
    ("GET", "/v1/conversations", Auth::Jwt, "Own conversations"),
    (
        "DELETE",
        "/v1/conversations",
        Auth::Jwt,
        "Delete all own personal conversations",
    ),
    (
        "POST",
        "/v1/conversations",
        Auth::Jwt,
        "Start a conversation",
    ),
    (
        "GET",
        "/v1/conversations/{conversation_id}",
        Auth::Jwt,
        "A conversation and its messages",
    ),
    (
        "PATCH",
        "/v1/conversations/{conversation_id}",
        Auth::Jwt,
        "Rename, pin, archive, move",
    ),
    (
        "DELETE",
        "/v1/conversations/{conversation_id}",
        Auth::Jwt,
        "Delete a conversation",
    ),
    (
        "POST",
        "/v1/conversations/{conversation_id}/messages",
        Auth::Jwt,
        "Send a message and get the answer",
    ),
    (
        "POST",
        "/v1/conversations/{conversation_id}/messages/{message_id}/regenerate",
        Auth::Jwt,
        "Answer again (a new branch)",
    ),
    (
        "POST",
        "/v1/conversations/{conversation_id}/stop",
        Auth::Jwt,
        "Stop the answer being written",
    ),
    (
        "GET",
        "/v1/conversations/{conversation_id}/export",
        Auth::Jwt,
        "Export a conversation",
    ),
    (
        "GET",
        "/v1/conversations/{conversation_id}/artifacts",
        Auth::Jwt,
        "Artifacts of a conversation",
    ),
    (
        "GET",
        "/v1/conversations/{conversation_id}/shares",
        Auth::Jwt,
        "Share links of a conversation",
    ),
    (
        "POST",
        "/v1/conversations/{conversation_id}/shares",
        Auth::Jwt,
        "Share a conversation",
    ),
    (
        "DELETE",
        "/v1/shares/{share_id}",
        Auth::Jwt,
        "Revoke a share link",
    ),
    (
        "GET",
        "/public/shares/{token}",
        Auth::OptionalJwt,
        "Open a shared conversation",
    ),
    ("GET", "/v1/projects", Auth::Jwt, "Own projects"),
    ("POST", "/v1/projects", Auth::Jwt, "Create a project"),
    ("GET", "/v1/projects/{project_id}", Auth::Jwt, "One project"),
    (
        "PATCH",
        "/v1/projects/{project_id}",
        Auth::Jwt,
        "Change a project",
    ),
    (
        "DELETE",
        "/v1/projects/{project_id}",
        Auth::Jwt,
        "Delete a project",
    ),
    (
        "POST",
        "/v1/projects/{project_id}/files",
        Auth::Jwt,
        "Attach a file to a project",
    ),
    (
        "DELETE",
        "/v1/projects/{project_id}/files/{file_id}",
        Auth::Jwt,
        "Detach a file from a project",
    ),
    ("GET", "/v1/me/memory", Auth::Jwt, "What the chat remembers"),
    ("POST", "/v1/me/memory", Auth::Jwt, "Add a memory"),
    ("DELETE", "/v1/me/memory", Auth::Jwt, "Forget everything"),
    (
        "DELETE",
        "/v1/me/memory/{memory_id}",
        Auth::Jwt,
        "Forget one memory",
    ),
    (
        "GET",
        "/v1/me/chat-settings",
        Auth::Jwt,
        "Own chat settings",
    ),
    (
        "PATCH",
        "/v1/me/chat-settings",
        Auth::Jwt,
        "Change own chat settings",
    ),
    ("POST", "/v1/me/export", Auth::Jwt, "Download own data"),
    ("POST", "/v1/me/delete", Auth::Jwt, "Delete own account"),
    ("GET", "/v1/me/preferences", Auth::Jwt, "Own preferences"),
    (
        "PATCH",
        "/v1/me/preferences",
        Auth::Jwt,
        "Change own preferences",
    ),
    ("POST", "/v1/rerank", Auth::KeyOrJwt, "Rerank documents"),
    (
        "POST",
        "/v1/audio/transcriptions",
        Auth::KeyOrJwt,
        "Transcribe audio",
    ),
    ("POST", "/v1/files", Auth::KeyOrJwt, "Upload a file"),
    ("GET", "/v1/files", Auth::KeyOrJwt, "Own files"),
    ("GET", "/v1/files/{file_id}", Auth::KeyOrJwt, "One file"),
    (
        "DELETE",
        "/v1/files/{file_id}",
        Auth::KeyOrJwt,
        "Delete a file",
    ),
    (
        "GET",
        "/v1/files/{file_id}/content",
        Auth::KeyOrJwt,
        "Download a file",
    ),
    ("POST", "/v1/responses", Auth::KeyOrJwt, "Create a response"),
    (
        "GET",
        "/v1/responses/{response_id}",
        Auth::KeyOrJwt,
        "A stored response",
    ),
    (
        "DELETE",
        "/v1/responses/{response_id}",
        Auth::KeyOrJwt,
        "Delete a stored response",
    ),
    (
        "POST",
        "/v1/messages",
        Auth::KeyOrJwt,
        "Anthropic-style messages",
    ),
    (
        "POST",
        "/internal/workers/register",
        Auth::Worker,
        "Register an inference worker",
    ),
    (
        "POST",
        "/internal/workers/heartbeat",
        Auth::Worker,
        "Worker heartbeat",
    ),
    ("GET", "/admin/workers", Auth::Admin, "Inference workers"),
    (
        "DELETE",
        "/admin/workers/{worker_id}",
        Auth::Admin,
        "Remove a worker",
    ),
    (
        "GET",
        "/admin/cluster",
        Auth::Admin,
        "Replicas and the shared store",
    ),
    ("POST", "/v1/reports", Auth::Jwt, "Report abuse"),
    ("GET", "/admin/reports", Auth::Admin, "Abuse reports"),
    (
        "POST",
        "/admin/reports/{report_id}/resolve",
        Auth::Admin,
        "Resolve a report",
    ),
    ("GET", "/admin/connectors", Auth::Admin, "MCP connectors"),
    (
        "POST",
        "/admin/connectors",
        Auth::Admin,
        "Add an MCP connector",
    ),
    (
        "GET",
        "/admin/connectors/{connector_id}",
        Auth::Admin,
        "An MCP connector",
    ),
    (
        "PATCH",
        "/admin/connectors/{connector_id}",
        Auth::Admin,
        "Change an MCP connector",
    ),
    (
        "DELETE",
        "/admin/connectors/{connector_id}",
        Auth::Admin,
        "Remove an MCP connector",
    ),
    (
        "POST",
        "/admin/connectors/{connector_id}/test",
        Auth::Admin,
        "Test an MCP connector and list its tools",
    ),
    (
        "POST",
        "/v1/conversations/{conversation_id}/tool-calls/{call_id}/approval",
        Auth::Jwt,
        "Allow or deny a waiting tool call",
    ),
    ("GET", "/public/status", Auth::None, "Public service status"),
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

/// Component schemas, collected while the operations refer to them.
#[derive(Default)]
struct Schemas(Vec<(String, RefOr<Schema>)>);

impl Schemas {
    /// A reference to `T`, registering it and every schema it refers to.
    fn of<T: ToSchema>(&mut self) -> RefOr<Schema> {
        let name = T::name().into_owned();
        self.0.push((name.clone(), T::schema()));
        T::schemas(&mut self.0);
        RefOr::Ref(Ref::from_schema_name(name))
    }

    /// `ListPage<T>` (api.md § Pagination), inline, so each item type gets its own.
    fn page<T: ToSchema>(&mut self) -> RefOr<Schema> {
        let item = self.of::<T>();
        let string = || ObjectBuilder::new().schema_type(Type::String);
        ObjectBuilder::new()
            .property("object", string())
            .property("data", ArrayBuilder::new().items(item))
            .property("has_more", ObjectBuilder::new().schema_type(Type::Boolean))
            .property(
                "last_id",
                ObjectBuilder::new().schema_type(SchemaType::from_iter([Type::String, Type::Null])),
            )
            .required("object")
            .required("data")
            .required("has_more")
            .into()
    }
}

/// The bodies of one endpoint: request, and responses by status with their media type.
#[derive(Default)]
struct Bodies {
    request: Option<RefOr<Schema>>,
    /// `multipart/form-data` instead of JSON.
    multipart: bool,
    responses: Vec<(&'static str, &'static str, RefOr<Schema>)>,
}

impl Bodies {
    fn request(mut self, schema: RefOr<Schema>) -> Self {
        self.request = Some(schema);
        self
    }

    fn form(mut self, schema: RefOr<Schema>) -> Self {
        self.request = Some(schema);
        self.multipart = true;
        self
    }

    fn json(mut self, status: &'static str, schema: RefOr<Schema>) -> Self {
        self.responses.push((status, JSON, schema));
        self
    }

    /// A response that is not JSON: text (`text/*`) or bytes (anything else).
    fn text(mut self, status: &'static str, media: &'static str) -> Self {
        let mut schema = ObjectBuilder::new().schema_type(Type::String);
        if !media.starts_with("text/") {
            schema = schema.format(Some(utoipa::openapi::SchemaFormat::KnownFormat(
                utoipa::openapi::KnownFormat::Binary,
            )));
        }
        self.responses.push((status, media, schema.into()));
        self
    }

    fn stream(mut self, schema: RefOr<Schema>) -> Self {
        self.responses.push(("200", "text/event-stream", schema));
        self
    }
}

const JSON: &str = "application/json";

/// Request and response schemas of the endpoints whose bodies are protocol types.
#[allow(clippy::too_many_lines)] // one arm per endpoint
fn bodies(verb: &str, path: &str, s: &mut Schemas) -> Bodies {
    use manthan_protocol::error::DeviceTokenError;
    use manthan_protocol::manthan::admin::{
        AdminModel, AdminStats, AdminUser, AuditEntry, CreateUserRequest, EmailStatus,
        EmailTestRequest, EmailTestResult, ModelAlias, UpdateModelRequest, UpdateUserRequest,
        UsageBucket, UsageEvent, WaitlistDecisionRequest, WaitlistEntry,
    };
    use manthan_protocol::manthan::auth::{
        AuthConfig, ChangePasswordRequest, DeviceApproveRequest, DeviceApproveResponse,
        DeviceCodeRequest, DeviceCodeResponse, DeviceLookupResponse, DeviceTokenRequest,
        ForgotPasswordRequest, LoginRequest, RefreshRequest, ResetPasswordRequest, SignupRequest,
        TokenResponse, VerifyEmailRequest, WaitlistRequest, WaitlistedResponse,
    };
    use manthan_protocol::manthan::common::HealthStatus;
    use manthan_protocol::manthan::flags::{
        ClientFlags, FlagExplanation, FlagRule, FlagView, RuleRequest, SetOverrideRequest,
    };
    use manthan_protocol::manthan::me::{
        ApiKey, CreateApiKeyRequest, CreateInviteRequest, CreatedApiKey, CreatedInvite, Invite,
        Plan, Preferences, UpdatePreferences, User,
    };
    use manthan_protocol::manthan::public::PublicInfo;
    use manthan_protocol::openai::audio::{Transcription, TranscriptionUpload};
    use manthan_protocol::openai::chat::{
        ChatCompletion, ChatCompletionChunk, ChatCompletionRequest,
    };
    use manthan_protocol::openai::completions::{CompletionRequest, TextCompletion};
    use manthan_protocol::openai::embeddings::{EmbeddingRequest, EmbeddingResponse};
    use manthan_protocol::openai::files::{FileDeleted, FileObject, FileUpload};
    use manthan_protocol::openai::models::{Model, ModelList};
    use manthan_protocol::openai::rerank::{RerankRequest, RerankResponse};

    let b = Bodies::default();
    match (verb, path) {
        ("POST", "/v1/rerank") => b
            .request(s.of::<RerankRequest>())
            .json("200", s.of::<RerankResponse>()),
        ("POST", "/v1/audio/transcriptions") => b
            .form(s.of::<TranscriptionUpload>())
            .json("200", s.of::<Transcription>())
            .text("200", "text/plain")
            .text("200", "text/vtt"),
        ("POST", "/v1/files") => b
            .form(s.of::<FileUpload>())
            .json("200", s.of::<FileObject>()),
        ("GET", "/v1/files") => b.json("200", s.page::<FileObject>()),
        ("GET", "/v1/files/{file_id}") => b.json("200", s.of::<FileObject>()),
        ("DELETE", "/v1/files/{file_id}") => b.json("200", s.of::<FileDeleted>()),
        ("GET", "/v1/files/{file_id}/content") => b.text("200", "application/octet-stream"),
        ("GET", "/healthz" | "/readyz") => b.json("200", s.of::<HealthStatus>()),
        ("POST", "/v1/chat/completions") => b
            .request(s.of::<ChatCompletionRequest>())
            .json("200", s.of::<ChatCompletion>())
            .stream(s.of::<ChatCompletionChunk>()),
        ("POST", "/v1/completions") => b
            .request(s.of::<CompletionRequest>())
            .json("200", s.of::<TextCompletion>())
            .stream(s.of::<TextCompletion>()),
        ("POST", "/v1/embeddings") => b
            .request(s.of::<EmbeddingRequest>())
            .json("200", s.of::<EmbeddingResponse>()),
        ("GET", "/v1/models") => b.json("200", s.of::<ModelList>()),
        ("GET", "/v1/models/{model}") => b.json("200", s.of::<Model>()),
        ("GET", "/v1/flags") => b.json("200", s.of::<ClientFlags>()),
        // A settings file as JSON (docs/specs/agent-settings.md), an open object here.
        ("GET", "/v1/agent/policy") => b.json(
            "200",
            ObjectBuilder::new()
                .schema_type(Type::Object)
                .additional_properties(Some(ObjectBuilder::new()))
                .into(),
        ),
        ("POST", "/v1/agent/web_search") => b
            .request(s.of::<crate::agent_search::WebSearchRequest>())
            .json("200", s.of::<crate::agent_search::WebSearchResults>()),
        ("GET", "/v1/me") => b.json("200", s.of::<User>()),
        ("GET", "/v1/me/preferences") => b.json("200", s.of::<Preferences>()),
        ("PATCH", "/v1/me/preferences") => b
            .request(s.of::<UpdatePreferences>())
            .json("200", s.of::<Preferences>()),
        ("GET", "/v1/me/api-keys" | "/admin/users/{user_id}/api-keys") => {
            b.json("200", s.page::<ApiKey>())
        }
        ("POST", "/v1/me/api-keys") => b
            .request(s.of::<CreateApiKeyRequest>())
            .json("201", s.of::<CreatedApiKey>()),
        ("GET", "/v1/me/invites" | "/admin/invites") => b.json("200", s.page::<Invite>()),
        ("POST", "/v1/me/invites" | "/admin/invites") => b
            .request(s.of::<CreateInviteRequest>())
            .json("201", s.of::<CreatedInvite>()),
        ("GET", "/auth/config") => b.json("200", s.of::<AuthConfig>()),
        ("GET", "/public/info") => b.json("200", s.of::<PublicInfo>()),
        ("POST", "/auth/signup") => b
            .request(s.of::<SignupRequest>())
            .json("201", s.of::<TokenResponse>())
            .json("202", s.of::<WaitlistedResponse>()),
        ("POST", "/auth/login") => b
            .request(s.of::<LoginRequest>())
            .json("200", s.of::<TokenResponse>())
            .json(
                "202",
                s.of::<manthan_protocol::manthan::signin::MfaRequired>(),
            ),
        ("POST", "/auth/refresh") => b
            .request(s.of::<RefreshRequest>())
            .json("200", s.of::<TokenResponse>()),
        ("POST", "/auth/verify-email") => b.request(s.of::<VerifyEmailRequest>()),
        ("POST", "/auth/password/forgot") => b.request(s.of::<ForgotPasswordRequest>()),
        ("POST", "/auth/password/reset") => b.request(s.of::<ResetPasswordRequest>()),
        ("POST", "/auth/password/change") => b.request(s.of::<ChangePasswordRequest>()),
        ("POST", "/auth/waitlist") => b
            .request(s.of::<WaitlistRequest>())
            .json("202", s.of::<WaitlistedResponse>()),
        ("POST", "/auth/device/code") => b
            .request(s.of::<DeviceCodeRequest>())
            .json("200", s.of::<DeviceCodeResponse>()),
        ("POST", "/auth/device/token") => b
            .request(s.of::<DeviceTokenRequest>())
            .json("200", s.of::<TokenResponse>())
            .json("400", s.of::<DeviceTokenError>()),
        ("POST", "/auth/device/approve") => b
            .request(s.of::<DeviceApproveRequest>())
            .json("200", s.of::<DeviceApproveResponse>()),
        ("GET", "/auth/device/lookup") => b.json("200", s.of::<DeviceLookupResponse>()),
        ("GET", "/admin/users") => b.json("200", s.page::<AdminUser>()),
        ("POST", "/admin/users") => b
            .request(s.of::<CreateUserRequest>())
            .json("201", s.of::<AdminUser>()),
        ("GET", "/admin/users/{user_id}") => b.json("200", s.of::<AdminUser>()),
        ("PATCH", "/admin/users/{user_id}") => b
            .request(s.of::<UpdateUserRequest>())
            .json("200", s.of::<AdminUser>()),
        ("GET", "/admin/waitlist") => b.json("200", s.page::<WaitlistEntry>()),
        ("POST", "/admin/waitlist/{wl_id}/approve" | "/admin/waitlist/{wl_id}/deny") => b
            .request(s.of::<WaitlistDecisionRequest>())
            .json("200", s.of::<WaitlistEntry>()),
        ("GET", "/admin/models") => b.json("200", s.page::<AdminModel>()),
        ("POST", "/admin/models") => b.json("201", s.of::<AdminModel>()),
        ("GET", "/admin/models/{model_id}") => b.json("200", s.of::<AdminModel>()),
        ("PATCH", "/admin/models/{model_id}") => b
            .request(s.of::<UpdateModelRequest>())
            .json("200", s.of::<AdminModel>()),
        ("POST", "/admin/models/{model_id}/load" | "/admin/models/{model_id}/unload") => {
            b.json("202", s.of::<AdminModel>())
        }
        ("GET", "/admin/model-aliases") => b.json("200", s.page::<ModelAlias>()),
        ("PUT", "/admin/model-aliases/{alias}") => b.json("200", s.of::<ModelAlias>()),
        ("GET", "/admin/plans") => b.json("200", s.page::<Plan>()),
        ("POST", "/admin/plans") => b.json("201", s.of::<Plan>()),
        ("GET" | "PATCH", "/admin/plans/{plan_id}") => b.json("200", s.of::<Plan>()),
        ("GET", "/admin/flags") => b.json("200", s.page::<FlagView>()),
        ("GET", "/admin/flags/{key}") | ("DELETE", "/admin/flags/{key}/override") => {
            b.json("200", s.of::<FlagView>())
        }
        ("PUT", "/admin/flags/{key}/override") => b
            .request(s.of::<SetOverrideRequest>())
            .json("200", s.of::<FlagView>()),
        ("GET", "/admin/flags/{key}/explain") => b.json("200", s.of::<FlagExplanation>()),
        ("POST", "/admin/flags/{key}/rules") => b.json("201", s.of::<FlagRule>()),
        ("PATCH", "/admin/flags/{key}/rules/{rule_id}") => b
            .request(s.of::<RuleRequest>())
            .json("200", s.of::<FlagRule>()),
        ("GET", "/admin/flags/{key}/history" | "/admin/audit") => {
            b.json("200", s.page::<AuditEntry>())
        }
        ("GET", "/admin/usage") => b.json("200", s.page::<UsageBucket>()),
        ("GET", "/admin/usage/events") => b.json("200", s.page::<UsageEvent>()),
        ("GET", "/admin/stats") => b.json("200", s.of::<AdminStats>()),
        ("GET", "/admin/email/status") => b.json("200", s.of::<EmailStatus>()),
        ("POST", "/admin/email/test") => b
            .request(s.of::<EmailTestRequest>())
            .json("200", s.of::<EmailTestResult>()),
        _ => planned_bodies(verb, path, s, b),
    }
}

/// Bodies of the routes of `docs/specs/server-v1.md`, built or still in [`crate::planned::GATES`].
#[allow(clippy::too_many_lines)] // one arm per endpoint
fn planned_bodies(verb: &str, path: &str, s: &mut Schemas, b: Bodies) -> Bodies {
    use manthan_protocol::anthropic::{MessagesRequest, MessagesResponse, MessagesStreamEvent};
    use manthan_protocol::manthan::auth::TokenResponse;
    use manthan_protocol::manthan::chat::{
        AddProjectFile, Artifact, ChatSettings, Conversation, ConversationDetail,
        ConversationEvent, ConversationExport, ConversationsDeleted, CreateConversation,
        CreateMemory, CreateProject, CreateShare, CreatedShare, MemoryItem, Project,
        RegenerateMessage, SendMessage, Share, SharedConversation, UpdateChatSettings,
        UpdateConversation, UpdateProject,
    };
    use manthan_protocol::manthan::cluster::{
        ClusterStatus, RegisterWorker, RegisteredWorker, Worker, WorkerHeartbeat,
    };
    use manthan_protocol::manthan::connectors::{
        Connector, ConnectorTest, CreateConnector, ToolApproval, ToolApprovalResult,
        UpdateConnector,
    };
    use manthan_protocol::manthan::orgs::{
        AddOrgMember, AddTeamMember, CreateOrganization, CreateScimToken, CreateTeam,
        CreatedScimToken, OrgMember, OrgUsage, Organization, ScimToken, Team, TeamMember,
        UpdateOrgMember, UpdateOrganization, UpdateTeam,
    };
    use manthan_protocol::manthan::reports::{CreateReport, PublicStatus, Report, ResolveReport};
    use manthan_protocol::manthan::scim::{
        ScimGroup, ScimListResponse, ScimPatchRequest, ScimUser,
    };
    use manthan_protocol::manthan::signin::{
        CreateIdentityProvider, EmailLoginFinish, EmailLoginStart, EmailLoginStarted,
        IdentityProvider, LdapLoginRequest, LinkedIdentity, MfaRequired, MfaVerifyRequest, Passkey,
        PasskeyLoginFinish, PasskeyLoginStart, PasskeyOptions, PasskeyRegisterFinish,
        RecoveryCodes, RenamePasskey, SignInMethods, TotpCodeRequest, TotpDisableRequest,
        TotpSetup, TotpSetupRequest, UpdateIdentityProvider,
    };
    use manthan_protocol::openai::responses::{
        CreateResponse, ResponseDeleted, ResponseObject, ResponseStreamEvent,
    };

    let signed_in = |b: Bodies, s: &mut Schemas| {
        b.json("200", s.of::<TokenResponse>())
            .json("202", s.of::<MfaRequired>())
    };
    match (verb, path) {
        ("GET", "/auth/providers") => b.json("200", s.of::<SignInMethods>()),
        ("POST", "/auth/mfa/verify") => b
            .request(s.of::<MfaVerifyRequest>())
            .json("200", s.of::<TokenResponse>()),
        ("POST", "/auth/totp/setup") => b
            .request(s.of::<TotpSetupRequest>())
            .json("200", s.of::<TotpSetup>()),
        ("POST", "/auth/totp/enable" | "/auth/recovery-codes/regenerate") => b
            .request(s.of::<TotpCodeRequest>())
            .json("200", s.of::<RecoveryCodes>()),
        ("POST", "/auth/totp/disable") => b.request(s.of::<TotpDisableRequest>()),
        ("POST", "/auth/passkeys/register/start") => b.json("200", s.of::<PasskeyOptions>()),
        ("POST", "/auth/passkeys/register/finish") => b
            .request(s.of::<PasskeyRegisterFinish>())
            .json("201", s.of::<Passkey>()),
        ("POST", "/auth/passkeys/login/start") => b
            .request(s.of::<PasskeyLoginStart>())
            .json("200", s.of::<PasskeyOptions>()),
        ("POST", "/auth/passkeys/login/finish") => {
            signed_in(b.request(s.of::<PasskeyLoginFinish>()), s)
        }
        ("GET", "/v1/me/passkeys") => b.json("200", s.page::<Passkey>()),
        ("PATCH", "/v1/me/passkeys/{passkey_id}") => b
            .request(s.of::<RenamePasskey>())
            .json("200", s.of::<Passkey>()),
        ("POST", "/auth/email-login/start") => b
            .request(s.of::<EmailLoginStart>())
            .json("202", s.of::<EmailLoginStarted>()),
        ("POST", "/auth/email-login/finish") => signed_in(b.request(s.of::<EmailLoginFinish>()), s),
        ("GET" | "POST", "/auth/callback/{provider}") => signed_in(b, s),
        ("POST", "/auth/ldap/{provider}/login") => {
            signed_in(b.request(s.of::<LdapLoginRequest>()), s)
        }
        ("GET", "/v1/me/identities") => b.json("200", s.page::<LinkedIdentity>()),
        ("GET", "/admin/identity-providers") => b.json("200", s.page::<IdentityProvider>()),
        ("POST", "/admin/identity-providers") => b
            .request(s.of::<CreateIdentityProvider>())
            .json("201", s.of::<IdentityProvider>()),
        ("GET", "/admin/identity-providers/{idp_id}") => b.json("200", s.of::<IdentityProvider>()),
        ("PATCH", "/admin/identity-providers/{idp_id}") => b
            .request(s.of::<UpdateIdentityProvider>())
            .json("200", s.of::<IdentityProvider>()),
        ("GET", "/v1/orgs" | "/admin/orgs") => b.json("200", s.page::<Organization>()),
        ("POST", "/v1/orgs" | "/admin/orgs") => b
            .request(s.of::<CreateOrganization>())
            .json("201", s.of::<Organization>()),
        ("GET", "/v1/orgs/{org_id}") => b.json("200", s.of::<Organization>()),
        ("PATCH", "/v1/orgs/{org_id}") => b
            .request(s.of::<UpdateOrganization>())
            .json("200", s.of::<Organization>()),
        ("GET", "/v1/orgs/{org_id}/members") => b.json("200", s.page::<OrgMember>()),
        ("POST", "/v1/orgs/{org_id}/members") => b
            .request(s.of::<AddOrgMember>())
            .json("201", s.of::<OrgMember>()),
        ("PATCH", "/v1/orgs/{org_id}/members/{user_id}") => b
            .request(s.of::<UpdateOrgMember>())
            .json("200", s.of::<OrgMember>()),
        ("GET", "/v1/orgs/{org_id}/teams") => b.json("200", s.page::<Team>()),
        ("POST", "/v1/orgs/{org_id}/teams") => {
            b.request(s.of::<CreateTeam>()).json("201", s.of::<Team>())
        }
        ("PATCH", "/v1/orgs/{org_id}/teams/{team_id}") => {
            b.request(s.of::<UpdateTeam>()).json("200", s.of::<Team>())
        }
        ("GET", "/v1/orgs/{org_id}/teams/{team_id}/members") => {
            b.json("200", s.page::<TeamMember>())
        }
        ("POST", "/v1/orgs/{org_id}/teams/{team_id}/members") => b
            .request(s.of::<AddTeamMember>())
            .json("201", s.of::<TeamMember>()),
        ("GET", "/v1/orgs/{org_id}/usage") => b.json("200", s.of::<OrgUsage>()),
        ("GET", "/v1/orgs/{org_id}/scim-tokens") => b.json("200", s.page::<ScimToken>()),
        ("POST", "/v1/orgs/{org_id}/scim-tokens") => b
            .request(s.of::<CreateScimToken>())
            .json("201", s.of::<CreatedScimToken>()),
        ("GET", "/scim/v2/Users" | "/scim/v2/Groups") => b.json("200", s.of::<ScimListResponse>()),
        ("POST", "/scim/v2/Users") => b
            .request(s.of::<ScimUser>())
            .json("201", s.of::<ScimUser>()),
        ("PUT", "/scim/v2/Users/{scim_id}") => b
            .request(s.of::<ScimUser>())
            .json("200", s.of::<ScimUser>()),
        ("GET", "/scim/v2/Users/{scim_id}") => b.json("200", s.of::<ScimUser>()),
        ("PATCH", "/scim/v2/Users/{scim_id}") => b
            .request(s.of::<ScimPatchRequest>())
            .json("200", s.of::<ScimUser>()),
        ("POST", "/scim/v2/Groups") => b
            .request(s.of::<ScimGroup>())
            .json("201", s.of::<ScimGroup>()),
        ("GET", "/scim/v2/Groups/{scim_id}") => b.json("200", s.of::<ScimGroup>()),
        ("PATCH", "/scim/v2/Groups/{scim_id}") => b
            .request(s.of::<ScimPatchRequest>())
            .json("200", s.of::<ScimGroup>()),
        ("GET", "/v1/conversations") => b.json("200", s.page::<Conversation>()),
        ("DELETE", "/v1/conversations") => b.json("200", s.of::<ConversationsDeleted>()),
        ("POST", "/v1/conversations") => b
            .request(s.of::<CreateConversation>())
            .json("201", s.of::<Conversation>()),
        ("GET", "/v1/conversations/{conversation_id}") => {
            b.json("200", s.of::<ConversationDetail>())
        }
        ("PATCH", "/v1/conversations/{conversation_id}") => b
            .request(s.of::<UpdateConversation>())
            .json("200", s.of::<Conversation>()),
        ("POST", "/v1/conversations/{conversation_id}/messages") => b
            .request(s.of::<SendMessage>())
            .json("200", s.of::<ConversationDetail>())
            .stream(s.of::<ConversationEvent>()),
        ("POST", "/v1/conversations/{conversation_id}/messages/{message_id}/regenerate") => b
            .request(s.of::<RegenerateMessage>())
            .json("200", s.of::<ConversationDetail>())
            .stream(s.of::<ConversationEvent>()),
        ("GET", "/v1/conversations/{conversation_id}/export") => {
            b.json("200", s.of::<ConversationExport>())
        }
        ("GET", "/v1/conversations/{conversation_id}/artifacts") => {
            b.json("200", s.page::<Artifact>())
        }
        ("GET", "/v1/conversations/{conversation_id}/shares") => b.json("200", s.page::<Share>()),
        ("POST", "/v1/conversations/{conversation_id}/shares") => b
            .request(s.of::<CreateShare>())
            .json("201", s.of::<CreatedShare>()),
        ("GET", "/public/shares/{token}") => b.json("200", s.of::<SharedConversation>()),
        ("GET", "/v1/projects") => b.json("200", s.page::<Project>()),
        ("POST", "/v1/projects") => b
            .request(s.of::<CreateProject>())
            .json("201", s.of::<Project>()),
        ("GET", "/v1/projects/{project_id}") => b.json("200", s.of::<Project>()),
        ("PATCH", "/v1/projects/{project_id}") => b
            .request(s.of::<UpdateProject>())
            .json("200", s.of::<Project>()),
        ("POST", "/v1/projects/{project_id}/files") => b
            .request(s.of::<AddProjectFile>())
            .json("200", s.of::<Project>()),
        ("GET", "/v1/me/memory") => b.json("200", s.page::<MemoryItem>()),
        ("POST", "/v1/me/memory") => b
            .request(s.of::<CreateMemory>())
            .json("201", s.of::<MemoryItem>()),
        ("GET", "/v1/me/chat-settings") => b.json("200", s.of::<ChatSettings>()),
        ("PATCH", "/v1/me/chat-settings") => b
            .request(s.of::<UpdateChatSettings>())
            .json("200", s.of::<ChatSettings>()),
        ("POST", "/v1/responses") => b
            .request(s.of::<CreateResponse>())
            .json("200", s.of::<ResponseObject>())
            .stream(s.of::<ResponseStreamEvent>()),
        ("GET", "/v1/responses/{response_id}") => b.json("200", s.of::<ResponseObject>()),
        ("DELETE", "/v1/responses/{response_id}") => b.json("200", s.of::<ResponseDeleted>()),
        ("POST", "/v1/messages") => b
            .request(s.of::<MessagesRequest>())
            .json("200", s.of::<MessagesResponse>())
            .stream(s.of::<MessagesStreamEvent>()),
        ("POST", "/internal/workers/register") => b
            .request(s.of::<RegisterWorker>())
            .json("200", s.of::<RegisteredWorker>()),
        ("POST", "/internal/workers/heartbeat") => b.request(s.of::<WorkerHeartbeat>()),
        ("GET", "/admin/workers") => b.json("200", s.page::<Worker>()),
        ("GET", "/admin/cluster") => b.json("200", s.of::<ClusterStatus>()),
        ("POST", "/v1/reports") => b
            .request(s.of::<CreateReport>())
            .json("201", s.of::<Report>()),
        ("GET", "/admin/reports") => b.json("200", s.page::<Report>()),
        ("POST", "/admin/reports/{report_id}/resolve") => b
            .request(s.of::<ResolveReport>())
            .json("200", s.of::<Report>()),
        ("GET", "/admin/connectors") => b.json("200", s.page::<Connector>()),
        ("POST", "/admin/connectors") => b
            .request(s.of::<CreateConnector>())
            .json("201", s.of::<Connector>()),
        ("GET", "/admin/connectors/{connector_id}") => b.json("200", s.of::<Connector>()),
        ("PATCH", "/admin/connectors/{connector_id}") => b
            .request(s.of::<UpdateConnector>())
            .json("200", s.of::<Connector>()),
        ("POST", "/admin/connectors/{connector_id}/test") => b.json("200", s.of::<ConnectorTest>()),
        ("POST", "/v1/conversations/{conversation_id}/tool-calls/{call_id}/approval") => b
            .request(s.of::<ToolApproval>())
            .json("200", s.of::<ToolApprovalResult>()),
        ("GET", "/public/status") => b.json("200", s.of::<PublicStatus>()),
        _ => b,
    }
}

/// The document for a server whose SPA is at `ui_base` (no trailing slash).
#[must_use]
pub fn document(ui_base: &str) -> OpenApi {
    let mut schemas = Schemas::default();
    let error = schemas.of::<manthan_protocol::error::ErrorBody>();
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
                ResponseBuilder::new()
                    .description("An error (errors.md); see docs/specs/api.md")
                    .content(JSON, Content::new(Some(error.clone()))),
            );
        let io = bodies(verb, template, &mut schemas);
        if let Some(request) = io.request {
            let media = if io.multipart {
                "multipart/form-data"
            } else {
                JSON
            };
            let body = RequestBodyBuilder::new()
                .content(media, Content::new(Some(request)))
                .required(Some(Required::True));
            op = op.request_body(Some(body.build()));
        }
        let mut statuses: Vec<(&str, ResponseBuilder)> = Vec::new();
        for (status, media, schema) in io.responses {
            let content = Content::new(Some(schema));
            match statuses.iter_mut().find(|(s, _)| *s == status) {
                Some((_, builder)) => *builder = std::mem::take(builder).content(media, content),
                None => statuses.push((
                    status,
                    ResponseBuilder::new()
                        .description("See docs/specs/api.md")
                        .content(media, content),
                )),
            }
        }
        for (status, builder) in statuses {
            op = op.response(status, builder);
        }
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
                .schemas_from_iter(schemas.0)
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
