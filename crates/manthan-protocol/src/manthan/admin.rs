//! `/admin/*` bodies not shared with `/v1/me*`.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::common::{Priority, Role, SignupSource, UserStatus};
use super::me::User;
use crate::ids::{ApiKeyId, AuditId, InviteId, ModelId, UsageEventId, UserId, WaitlistId};

/// A user in the admin API.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct AdminUser {
    /// Fields shared with `GET /v1/me`.
    #[serde(flatten)]
    pub user: User,
    /// How the account was created.
    pub signup_source: SignupSource,
    /// Inviter.
    #[serde(default)]
    pub invited_by: Option<UserId>,
    /// Unix seconds.
    #[serde(default)]
    pub deleted_at: Option<i64>,
    /// Unix seconds.
    pub updated_at: i64,
    /// Count of active keys.
    pub active_api_keys: u32,
}

/// `POST /admin/users`.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct CreateUserRequest {
    /// Email.
    pub email: String,
    /// Display name.
    #[serde(default)]
    pub display_name: Option<String>,
    /// Role.
    pub role: Role,
    /// Plan name (default `plans.invited`).
    #[serde(default)]
    pub plan: Option<String>,
    /// Initial password.
    #[serde(default)]
    pub password: Option<String>,
    /// Mail a reset link instead of setting a password.
    #[serde(default)]
    pub send_reset_link: Option<bool>,
    /// Mark the email verified.
    #[serde(default)]
    pub email_verified: Option<bool>,
}

impl std::fmt::Debug for CreateUserRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CreateUserRequest")
            .field("email", &self.email)
            .field("display_name", &self.display_name)
            .field("role", &self.role)
            .field("plan", &self.plan)
            .field("password", &format_args!("<redacted>"))
            .field("send_reset_link", &self.send_reset_link)
            .field("email_verified", &self.email_verified)
            .finish()
    }
}

/// `PATCH /admin/users/{id}`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct UpdateUserRequest {
    /// Display name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    /// Role.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<Role>,
    /// Plan name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan: Option<String>,
    /// Status.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<UserStatus>,
    /// Email verified.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub email_verified: Option<bool>,
}

/// Waitlist entry status.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum WaitlistStatus {
    /// Waiting for a decision.
    Pending,
    /// Approved (invite sent).
    Approved,
    /// Denied.
    Denied,
}

/// A waitlist entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct WaitlistEntry {
    /// `wl_…`.
    pub id: WaitlistId,
    /// `waitlist_entry`.
    pub object: String,
    /// Email.
    pub email: String,
    /// Display name.
    pub display_name: String,
    /// Requester's message.
    pub message: String,
    /// Status.
    pub status: WaitlistStatus,
    /// Unix seconds.
    pub created_at: i64,
    /// Unix seconds.
    #[serde(default)]
    pub decided_at: Option<i64>,
    /// Admin who decided.
    #[serde(default)]
    pub decided_by: Option<UserId>,
    /// Admin note.
    pub decision_note: String,
    /// Invite created on approval.
    #[serde(default)]
    pub invite_id: Option<InviteId>,
}

/// `POST /admin/waitlist/{id}/approve` and `/deny`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct WaitlistDecisionRequest {
    /// Plan for the invite (approve only).
    #[serde(default)]
    pub plan: Option<String>,
    /// Role for the invite (approve only).
    #[serde(default)]
    pub role: Option<Role>,
    /// Note.
    #[serde(default)]
    pub note: Option<String>,
    /// Invite expiry (approve only).
    #[serde(default)]
    pub expires_in: Option<String>,
}

/// Model runtime state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum ModelState {
    /// Not loaded.
    Unloaded,
    /// Sidecar starting.
    Loading,
    /// Serving.
    Ready,
    /// Draining and stopping.
    Unloading,
    /// Last load failed or crashed.
    Error,
    /// Disabled by flag.
    Disabled,
}

/// Backend kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum BackendKind {
    /// Managed `llama-server` sidecar.
    LlamaServer,
    /// Remote OpenAI-compatible URL (config only in Phase 1).
    OpenaiCompat,
    /// Deterministic test backend.
    Mock,
}

/// Load mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum LoadMode {
    /// Loaded at start, never idles out.
    Always,
    /// Loaded on first request.
    OnDemand,
}

/// Flag-resolved values of a model.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ModelEffective {
    /// `models.<name>.enabled`.
    pub enabled: bool,
    /// `models.<name>.allowed_plans`.
    pub allowed_plans: Vec<String>,
    /// `models.<name>.load_mode`.
    pub load_mode: LoadMode,
    /// `models.<name>.idle_unload`.
    pub idle_unload: String,
    /// `models.<name>.max_context`.
    pub max_context: u32,
}

/// Live runtime info of a model.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ModelRuntime {
    /// State.
    pub state: ModelState,
    /// Slots.
    pub slots_total: u32,
    /// Busy slots.
    pub slots_busy: u32,
    /// Waiting requests.
    pub queue_depth: u32,
    /// Unix seconds.
    #[serde(default)]
    pub loaded_at: Option<i64>,
    /// Last error message.
    #[serde(default)]
    pub last_error: Option<String>,
}

/// A model in the admin API.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct AdminModel {
    /// `mdl_…`.
    pub id: ModelId,
    /// `model`.
    pub object: String,
    /// OpenAI-visible name.
    pub name: String,
    /// Display name.
    pub display_name: String,
    /// `config` | `admin`.
    pub source: String,
    /// Backend.
    pub backend: BackendKind,
    /// Capabilities.
    pub capabilities: Vec<String>,
    /// GGUF path relative to the models dir.
    #[serde(default)]
    pub path: Option<String>,
    /// Vision projector path.
    #[serde(default)]
    pub mmproj_path: Option<String>,
    /// Remote URL (`openai_compat`).
    #[serde(default)]
    pub url: Option<String>,
    /// `--ctx-size`.
    pub ctx_size: u32,
    /// `--parallel`.
    pub parallel: u32,
    /// Model-level `max_tokens` cap.
    pub max_output_tokens: u32,
    /// Estimated memory, MiB.
    pub memory_estimate_mb: u32,
    /// Aliases.
    pub aliases: Vec<String>,
    /// `owned_by`.
    pub owned_by: String,
    /// Flag-resolved values.
    pub effective: ModelEffective,
    /// Where a catalog-installed model came from (`settings.origin`, api.md § Model catalog).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<serde_json::Value>,
    /// Runtime info.
    pub runtime: ModelRuntime,
    /// Unix seconds.
    pub created_at: i64,
    /// Unix seconds.
    pub updated_at: i64,
}

/// `PATCH /admin/models/{id}`: flag-backed fields, plus `settings` with static fields for
/// `source = admin` models.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct UpdateModelRequest {
    /// Writes override `models.<name>.enabled`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    /// Writes override `models.<name>.allowed_plans`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allowed_plans: Option<Vec<String>>,
    /// Writes override `models.<name>.load_mode`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub load_mode: Option<LoadMode>,
    /// Writes override `models.<name>.idle_unload`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub idle_unload: Option<String>,
    /// Writes override `models.<name>.max_context`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_context: Option<u32>,
    /// Static fields (only for `source = admin` models), same names as [`AdminModel`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settings: Option<Value>,
}

/// Model alias.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ModelAlias {
    /// Alias.
    pub alias: String,
    /// Target model name.
    pub model: String,
    /// `config` | `admin`.
    pub source: String,
    /// Unix seconds.
    pub created_at: i64,
}

/// One row of `GET /admin/usage`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct UsageBucket {
    /// Day (`YYYY-MM-DD`), user id, model name or key id, by `group_by`.
    pub bucket: String,
    /// Requests.
    pub requests: u64,
    /// Prompt tokens.
    pub prompt_tokens: u64,
    /// Completion tokens.
    pub completion_tokens: u64,
    /// Requests that failed.
    pub errors: u64,
    /// Requests cancelled by the client.
    pub cancelled: u64,
    /// Requests rejected by limits.
    pub rejected: u64,
}

/// One row of `GET /admin/usage/events`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct UsageEvent {
    /// `use_…`.
    pub id: UsageEventId,
    /// `req_…`.
    pub request_id: String,
    /// User.
    pub user_id: UserId,
    /// Key, if used.
    #[serde(default)]
    pub api_key_id: Option<ApiKeyId>,
    /// Resolved model.
    pub model: String,
    /// Requested model or alias.
    pub requested_model: String,
    /// `chat` | `completions` | `embeddings`.
    pub endpoint: String,
    /// Streamed.
    pub stream: bool,
    /// Priority.
    pub priority: Priority,
    /// `ok` | `error` | `cancelled` | `rejected`.
    pub status: String,
    /// Error code.
    #[serde(default)]
    pub error_code: Option<String>,
    /// Prompt tokens.
    pub prompt_tokens: u64,
    /// Completion tokens.
    pub completion_tokens: u64,
    /// Cached prompt tokens.
    pub cached_tokens: u64,
    /// Queue wait.
    pub queue_ms: u64,
    /// Time to first token.
    #[serde(default)]
    pub ttft_ms: Option<u64>,
    /// Total duration.
    pub duration_ms: u64,
    /// Unix seconds.
    pub created_at: i64,
}

/// One audit-log entry.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct AuditEntry {
    /// `aud_…`.
    pub id: AuditId,
    /// Unix seconds.
    pub occurred_at: i64,
    /// `user` | `api_key` | `system` | `cli` | `anonymous`.
    pub actor_kind: String,
    /// Acting user.
    #[serde(default)]
    pub actor_user_id: Option<UserId>,
    /// Acting key.
    #[serde(default)]
    pub actor_api_key_id: Option<ApiKeyId>,
    /// Dotted action (api.md § Audit actions).
    pub action: String,
    /// Target kind.
    pub target_kind: String,
    /// Target id or flag key.
    pub target_id: String,
    /// `success` | `failure`.
    pub outcome: String,
    /// Client IP.
    pub ip: String,
    /// User agent.
    pub user_agent: String,
    /// Request id.
    pub request_id: String,
    /// Details (never secrets).
    pub details: Value,
}

/// `GET /admin/stats`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct AdminStats {
    /// Model counts.
    pub models: ModelCounts,
    /// Streams in progress.
    pub active_streams: u32,
    /// Requests waiting.
    pub queued: u32,
    /// Tokens since UTC midnight.
    pub tokens_today: u64,
    /// Requests since UTC midnight.
    pub requests_today: u64,
    /// User counts.
    pub users: UserCounts,
    /// Readiness checks (`ok` or an error text).
    pub checks: std::collections::BTreeMap<String, String>,
    /// Server version.
    pub version: String,
    /// Uptime, seconds.
    pub uptime_s: u64,
}

/// Model counts in [`AdminStats`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ModelCounts {
    /// Ready.
    pub ready: u32,
    /// Loading.
    pub loading: u32,
    /// Registered.
    pub total: u32,
}

/// User counts in [`AdminStats`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct UserCounts {
    /// Non-deleted users.
    pub total: u64,
    /// Users with a request today.
    pub active_today: u64,
}

/// Why a mail was not delivered: a class, never the server's own words (they may quote the
/// recipient).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum EmailErrorClass {
    /// The mail server could not be reached.
    Connect,
    /// The mail server did not answer in time.
    Timeout,
    /// TLS could not be negotiated or the certificate was not trusted.
    Tls,
    /// The username or password was refused.
    Auth,
    /// A temporary refusal (4xx): tried again later.
    Temporary,
    /// A permanent refusal (5xx), e.g. an unverified sender or recipient.
    Rejected,
    /// The message could not be built, e.g. an invalid recipient address.
    Invalid,
}

/// `GET /admin/email/status`. Never carries the SMTP password.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct EmailStatus {
    /// `log` or `smtp` (`email.mailer`).
    pub mailer: String,
    /// `email.from`.
    pub from: String,
    /// `email.reply_to`, if set.
    #[serde(default)]
    pub reply_to: Option<String>,
    /// SMTP host (`smtp` only).
    #[serde(default)]
    pub host: Option<String>,
    /// SMTP port (`smtp` only).
    #[serde(default)]
    pub port: Option<u16>,
    /// `starttls`, `tls` or `none` (`smtp` only).
    #[serde(default)]
    pub tls: Option<String>,
    /// Whether a username (and so a password) is configured.
    pub authenticated: bool,
    /// Flag `email.html`: mails carry an HTML part.
    pub html: bool,
    /// Mails delivered since the server started.
    pub sent: u64,
    /// Mails given up on since the server started.
    pub failed: u64,
    /// Unix seconds of the last delivery.
    #[serde(default)]
    pub last_success_at: Option<i64>,
    /// Unix seconds of the last failed attempt.
    #[serde(default)]
    pub last_failure_at: Option<i64>,
    /// Class of the last failed attempt.
    #[serde(default)]
    pub last_error: Option<EmailErrorClass>,
}

/// `POST /admin/email/test`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct EmailTestRequest {
    /// Recipient; default the signed-in admin's own address.
    #[serde(default)]
    pub to: Option<String>,
}

/// Answer of `POST /admin/email/test`: whether the mail server accepted the message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct EmailTestResult {
    /// The mail server accepted it (`log`: it was written to `mail.log`).
    pub sent: bool,
    /// The recipient.
    pub to: String,
    /// Why it was not sent.
    #[serde(default)]
    pub error: Option<EmailErrorClass>,
    /// What to check, in words, when it was not sent.
    #[serde(default)]
    pub hint: Option<String>,
}
