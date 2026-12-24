//! `GET /openapi.json`: the OpenAPI 3.1 document of the HTTP API, built with `utoipa` (ADR-0011).
//!
//! [`ENDPOINTS`] is the one list of routes with their authentication. A test checks that it equals
//! the endpoint tables of `docs/specs/api.md` and that the router serves every entry, so the
//! document, the spec and the code cannot drift apart. Request and response bodies are component
//! schemas generated from the `manthan-protocol` types (`utoipa::ToSchema`, feature `openapi`,
//! request 72), listed per endpoint in [`bodies`]. Endpoints whose bodies are types of the gateway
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
    responses: Vec<(&'static str, &'static str, RefOr<Schema>)>,
}

impl Bodies {
    fn request(mut self, schema: RefOr<Schema>) -> Self {
        self.request = Some(schema);
        self
    }

    fn json(mut self, status: &'static str, schema: RefOr<Schema>) -> Self {
        self.responses.push((status, JSON, schema));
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
        Plan, User,
    };
    use manthan_protocol::manthan::public::PublicInfo;
    use manthan_protocol::openai::chat::{
        ChatCompletion, ChatCompletionChunk, ChatCompletionRequest,
    };
    use manthan_protocol::openai::completions::{CompletionRequest, TextCompletion};
    use manthan_protocol::openai::embeddings::{EmbeddingRequest, EmbeddingResponse};
    use manthan_protocol::openai::models::{Model, ModelList};

    let b = Bodies::default();
    match (verb, path) {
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
        ("GET", "/v1/me") => b.json("200", s.of::<User>()),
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
            .json("200", s.of::<TokenResponse>()),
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
            let body = RequestBodyBuilder::new()
                .content(JSON, Content::new(Some(request)))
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
