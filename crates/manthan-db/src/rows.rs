//! Row, `New*`, `*Patch`, `*Filter` and `*Query` structs: the column lists of
//! `docs/specs/db-schema.md`, which documents every column (so fields are not documented twice).
//!
//! UUIDs are `uuid::Uuid`, times are [`UnixMillis`], JSON columns are already parsed. In a `*Patch`,
//! `None` leaves the column alone; for nullable columns `Some(None)` sets NULL. The caller creates
//! ids and times, so tests are deterministic.

#![allow(missing_docs)]

use manthan_config::{GpuLayers, ModelEngine, Pooling, ToolCallFormat};
use manthan_protocol::error::ErrorCode;
use manthan_protocol::ids::RequestId;
use manthan_protocol::manthan::admin::{BackendKind, LoadMode, WaitlistStatus};
use manthan_protocol::manthan::flags::RuleMatch;
use manthan_protocol::manthan::me::InviteStatus;
use manthan_protocol::manthan::{ApiKeyScope, Priority, Role, SignupSource, UserStatus};
use manthan_protocol::time::UnixMillis;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

/// Keyset page: newest first by `id` (UUIDv7), rows with `id < after`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PageReq {
    pub limit: u32,
    pub after: Option<Uuid>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Page<T> {
    pub items: Vec<T>,
    pub has_more: bool,
}

/// A TEXT + CHECK column as a Rust enum, with its stored spelling.
macro_rules! text_enum {
    ($(#[$meta:meta])* $name:ident { $($variant:ident => $text:literal),+ $(,)? }) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, ::serde::Serialize, ::serde::Deserialize)]
        pub enum $name { $(#[serde(rename = $text)] $variant),+ }

        impl $name {
            /// The stored text.
            pub const fn as_str(self) -> &'static str {
                match self { $(Self::$variant => $text),+ }
            }

            /// Parses the stored text.
            pub fn from_db(text: &str) -> Option<Self> {
                match text { $($text => Some(Self::$variant),)+ _ => None }
            }
        }
    };
}

text_enum! { Outcome { Success => "success", Failure => "failure" } }
text_enum! {
    /// `sessions.revoked_reason`.
    RevokeReason {
        Logout => "logout", ReuseDetected => "reuse_detected", PasswordChanged => "password_changed",
        Admin => "admin", UserDisabled => "user_disabled", Expired => "expired",
    }
}
text_enum! { ClientKind { Browser => "browser", Cli => "cli", Device => "device" } }
text_enum! {
    UsageEndpoint {
        Chat => "chat", Completions => "completions", Embeddings => "embeddings",
        Rerank => "rerank", Transcriptions => "transcriptions", Responses => "responses",
        Messages => "messages", WebChat => "web_chat",
    }
}
text_enum! {
    UsageStatus { Ok => "ok", Error => "error", Cancelled => "cancelled", Rejected => "rejected" }
}
text_enum! {
    InviteSource { Admin => "admin", Member => "member", Cli => "cli", Waitlist => "waitlist" }
}
text_enum! {
    /// `models.source` and `model_aliases.source`.
    ModelSource { Config => "config", Admin => "admin" }
}
text_enum! {
    EmailTokenPurpose { VerifyEmail => "verify_email", PasswordReset => "password_reset" }
}
text_enum! {
    DeviceStatus {
        Pending => "pending", Approved => "approved", Denied => "denied", Consumed => "consumed",
        Expired => "expired",
    }
}

/// `audit_log.actor_kind` + `actor_user_id` + `actor_api_key_id`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Actor {
    User(Uuid),
    ApiKey { user_id: Uuid, api_key_id: Uuid },
    System,
    Cli,
    Anonymous,
}

impl Actor {
    /// The stored `actor_kind`.
    pub const fn kind(&self) -> &'static str {
        match self {
            Self::User(_) => "user",
            Self::ApiKey { .. } => "api_key",
            Self::System => "system",
            Self::Cli => "cli",
            Self::Anonymous => "anonymous",
        }
    }

    /// The acting user, if any.
    pub const fn user_id(&self) -> Option<Uuid> {
        match self {
            Self::User(id) | Self::ApiKey { user_id: id, .. } => Some(*id),
            _ => None,
        }
    }
}

// --- plans ---------------------------------------------------------------------------------------

/// The plan as enforced: the `plans` row with the global `limits.*` flag caps applied (min of
/// both). Built by manthan-auth for each `UserAuth`; read by the router and the gateway.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlanLimits {
    pub plan_id: Uuid,
    pub name: String,
    pub rpm: u32,
    pub tokens_per_day: u64,
    pub concurrent_streams: u32,
    pub max_context: u32,
    pub max_output_tokens: u32,
    /// `["*"]` = all.
    pub allowed_models: Vec<String>,
    pub priority_max: Priority,
    /// 0 = no monthly cap (enforced only with `plans.monthly_quota.enabled`).
    pub tokens_per_month: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlanRow {
    pub id: Uuid,
    pub name: String,
    pub display_name: String,
    pub description: String,
    pub rpm: u32,
    pub tokens_per_day: u64,
    pub concurrent_streams: u32,
    pub max_context: u32,
    pub max_output_tokens: u32,
    pub allowed_models: Vec<String>,
    pub priority_max: Priority,
    /// 0 = no monthly cap.
    pub tokens_per_month: u64,
    pub builtin: bool,
    pub created_at: UnixMillis,
    pub updated_at: UnixMillis,
    pub deleted_at: Option<UnixMillis>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewPlan {
    pub id: Uuid,
    pub name: String,
    pub display_name: String,
    pub description: String,
    pub rpm: u32,
    pub tokens_per_day: u64,
    pub concurrent_streams: u32,
    pub max_context: u32,
    pub max_output_tokens: u32,
    pub allowed_models: Vec<String>,
    pub priority_max: Priority,
    pub tokens_per_month: u64,
    pub created_at: UnixMillis,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PlanPatch {
    pub display_name: Option<String>,
    pub description: Option<String>,
    pub rpm: Option<u32>,
    pub tokens_per_day: Option<u64>,
    pub concurrent_streams: Option<u32>,
    pub max_context: Option<u32>,
    pub max_output_tokens: Option<u32>,
    pub allowed_models: Option<Vec<String>>,
    pub priority_max: Option<Priority>,
    pub tokens_per_month: Option<u64>,
}

// --- users ---------------------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UserRow {
    pub id: Uuid,
    pub email: String,
    pub email_normalized: String,
    pub display_name: String,
    pub role: Role,
    pub plan_id: Uuid,
    pub status: UserStatus,
    pub signup_source: SignupSource,
    pub invited_by: Option<Uuid>,
    pub email_verified_at: Option<UnixMillis>,
    pub last_login_at: Option<UnixMillis>,
    pub created_at: UnixMillis,
    pub updated_at: UnixMillis,
    pub deleted_at: Option<UnixMillis>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewUser {
    pub id: Uuid,
    pub email: String,
    pub email_normalized: String,
    pub display_name: String,
    pub role: Role,
    pub plan_id: Uuid,
    pub signup_source: SignupSource,
    pub invited_by: Option<Uuid>,
    pub email_verified_at: Option<UnixMillis>,
    pub created_at: UnixMillis,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UserPatch {
    pub display_name: Option<String>,
    pub role: Option<Role>,
    pub plan_id: Option<Uuid>,
    pub status: Option<UserStatus>,
    pub email_verified_at: Option<Option<UnixMillis>>,
}

impl UserPatch {
    /// Whether this would stop an active admin from being one.
    pub(crate) fn removes_admin(&self) -> bool {
        self.role == Some(Role::Member) || self.status == Some(UserStatus::Disabled)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UserFilter {
    /// Case-insensitive substring of email or display name.
    pub q: Option<String>,
    pub role: Option<Role>,
    pub status: Option<UserStatus>,
    pub plan_id: Option<Uuid>,
    pub include_deleted: bool,
}

/// Passed to `UserRepo::create` to redeem an invite in the same transaction (at `new.created_at`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RedeemInvite {
    pub invite_id: Uuid,
    pub redemption_id: Uuid,
    pub ip: String,
}

// --- sessions ------------------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionRow {
    pub id: Uuid,
    pub family_id: Uuid,
    pub user_id: Uuid,
    pub token_hash: String,
    pub parent_id: Option<Uuid>,
    pub client_kind: ClientKind,
    pub user_agent: String,
    pub ip: String,
    /// Last password check of the family.
    pub auth_time: UnixMillis,
    pub created_at: UnixMillis,
    pub expires_at: UnixMillis,
    pub family_expires_at: UnixMillis,
    pub last_used_at: Option<UnixMillis>,
    pub rotated_at: Option<UnixMillis>,
    pub revoked_at: Option<UnixMillis>,
    pub revoked_reason: Option<RevokeReason>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewSession {
    pub id: Uuid,
    /// Equal to `id` for the first session of a family.
    pub family_id: Uuid,
    pub user_id: Uuid,
    pub token_hash: String,
    pub parent_id: Option<Uuid>,
    pub client_kind: ClientKind,
    pub user_agent: String,
    pub ip: String,
    /// Last password check of the family.
    pub auth_time: UnixMillis,
    pub created_at: UnixMillis,
    pub expires_at: UnixMillis,
    pub family_expires_at: UnixMillis,
}

// --- api keys ------------------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ApiKeyRow {
    pub id: Uuid,
    pub user_id: Uuid,
    pub name: String,
    pub prefix: String,
    pub key_hash: String,
    pub scopes: Vec<ApiKeyScope>,
    pub priority: Priority,
    pub created_at: UnixMillis,
    pub expires_at: Option<UnixMillis>,
    pub last_used_at: Option<UnixMillis>,
    pub last_used_ip: Option<String>,
    pub revoked_at: Option<UnixMillis>,
    /// The organisation the key acts in; `None` = the owner's personal context.
    pub org_id: Option<Uuid>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewApiKey {
    pub id: Uuid,
    pub user_id: Uuid,
    pub name: String,
    pub prefix: String,
    pub key_hash: String,
    pub scopes: Vec<ApiKeyScope>,
    pub priority: Priority,
    pub created_at: UnixMillis,
    pub expires_at: Option<UnixMillis>,
    /// The organisation the key acts in; `None` = personal.
    pub org_id: Option<Uuid>,
}

/// What else must hold when an API key is inserted. The default checks nothing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ApiKeyGuard {
    /// The session that asks for the key: the user must still have an unrevoked, unexpired token in
    /// this family.
    pub session_family: Option<Uuid>,
    /// Keys the user may have that are neither revoked nor expired, including the new one.
    pub max_active: Option<u64>,
}

// --- invites and waitlist ------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InviteRow {
    pub id: Uuid,
    pub code_hash: String,
    pub code_hint: String,
    pub created_by: Option<Uuid>,
    pub role: Role,
    pub plan_id: Uuid,
    pub max_uses: u32,
    pub uses_count: u32,
    pub email_lock: Option<String>,
    pub note: String,
    pub source: InviteSource,
    pub created_at: UnixMillis,
    pub expires_at: UnixMillis,
    pub revoked_at: Option<UnixMillis>,
}

impl InviteRow {
    /// The derived status: revoked, then used up, then expired, else active.
    pub fn status(&self, now: UnixMillis) -> InviteStatus {
        if self.revoked_at.is_some() {
            InviteStatus::Revoked
        } else if self.uses_count >= self.max_uses {
            InviteStatus::UsedUp
        } else if self.expires_at <= now {
            InviteStatus::Expired
        } else {
            InviteStatus::Active
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewInvite {
    pub id: Uuid,
    pub code_hash: String,
    pub code_hint: String,
    pub created_by: Option<Uuid>,
    pub role: Role,
    pub plan_id: Uuid,
    pub max_uses: u32,
    pub email_lock: Option<String>,
    pub note: String,
    pub source: InviteSource,
    pub created_at: UnixMillis,
    pub expires_at: UnixMillis,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InviteFilter {
    pub status: Option<InviteStatus>,
    pub created_by: Option<Uuid>,
    /// `status` is derived from this instant.
    pub now: UnixMillis,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RedemptionRow {
    pub id: Uuid,
    pub invite_id: Uuid,
    pub user_id: Uuid,
    pub ip: String,
    pub redeemed_at: UnixMillis,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WaitlistRow {
    pub id: Uuid,
    pub email: String,
    pub email_normalized: String,
    pub display_name: String,
    pub message: String,
    pub status: WaitlistStatus,
    pub ip: String,
    pub created_at: UnixMillis,
    pub decided_at: Option<UnixMillis>,
    pub decided_by: Option<Uuid>,
    pub decision_note: String,
    pub invite_id: Option<Uuid>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewWaitlistEntry {
    pub id: Uuid,
    pub email: String,
    pub email_normalized: String,
    pub display_name: String,
    pub message: String,
    pub ip: String,
    pub created_at: UnixMillis,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WaitlistDecision {
    /// Inserts `invite` and stores its id on the entry.
    Approve {
        by: Option<Uuid>,
        note: String,
        invite: NewInvite,
    },
    Deny {
        by: Option<Uuid>,
        note: String,
    },
}

// --- models --------------------------------------------------------------------------------------

/// `models.settings` JSON: backend-specific options.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ModelSettings {
    pub parallel: u32,
    pub gpu_layers: GpuLayers,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cache_type_k: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cache_type_v: Option<String>,
    pub jinja: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pooling: Option<Pooling>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub extra_args: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub api_key_env: Option<String>,
    /// Catalog provenance: `{kind, repo, revision, files, license, license_accepted_by,
    /// license_accepted_at, download_id}`. Absent for other models.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub origin: Option<serde_json::Value>,
    /// Every file of a split model with its SHA-256, first shard first. `path` and
    /// `sha256` of the model name the first shard only. Empty for single-file models.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub shards: Vec<ModelShard>,
    /// The engine of an `openai_compat` model (config `models[].engine`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub engine: Option<ModelEngine>,
    /// For `api.tool_call_normalisation`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_call_format: Option<ToolCallFormat>,
    /// Models or aliases tried in order when this one cannot serve.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub fallbacks: Vec<String>,
    /// LoRA adapters served on this model, each a model name of its own.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub lora_adapters: Vec<String>,
}

/// One file of a split model (`ModelSettings::shards`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelShard {
    /// Relative to `backends.models_dir`.
    pub path: String,
    /// Lowercase hex.
    pub sha256: String,
}

impl Default for ModelSettings {
    fn default() -> Self {
        Self {
            parallel: 2,
            gpu_layers: GpuLayers::default(),
            cache_type_k: None,
            cache_type_v: None,
            jinja: true,
            pooling: None,
            extra_args: Vec::new(),
            api_key_env: None,
            origin: None,
            shards: Vec::new(),
            engine: None,
            tool_call_format: None,
            fallbacks: Vec::new(),
            lora_adapters: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ModelRow {
    pub id: Uuid,
    pub name: String,
    pub display_name: String,
    pub source: ModelSource,
    pub backend: BackendKind,
    pub capabilities: Vec<String>,
    pub path: Option<String>,
    pub sha256: Option<String>,
    pub mmproj_path: Option<String>,
    pub mmproj_sha256: Option<String>,
    pub url: Option<String>,
    pub settings: ModelSettings,
    pub ctx_size: u32,
    pub max_context: u32,
    pub max_output_tokens: u32,
    pub load_mode: LoadMode,
    pub idle_unload_ms: u64,
    pub memory_estimate_mb: u32,
    pub allowed_plans: Vec<String>,
    pub enabled: bool,
    pub owned_by: String,
    pub created_at: UnixMillis,
    pub updated_at: UnixMillis,
    pub deleted_at: Option<UnixMillis>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct NewModel {
    pub id: Uuid,
    pub name: String,
    pub display_name: String,
    pub source: ModelSource,
    pub backend: BackendKind,
    pub capabilities: Vec<String>,
    pub path: Option<String>,
    pub sha256: Option<String>,
    pub mmproj_path: Option<String>,
    pub mmproj_sha256: Option<String>,
    pub url: Option<String>,
    pub settings: ModelSettings,
    pub ctx_size: u32,
    pub max_context: u32,
    pub max_output_tokens: u32,
    pub load_mode: LoadMode,
    pub idle_unload_ms: u64,
    pub memory_estimate_mb: u32,
    pub allowed_plans: Vec<String>,
    pub enabled: bool,
    pub owned_by: String,
    pub created_at: UnixMillis,
}

/// Static fields an admin may change on a `source = 'admin'` model. Flag-backed fields (`enabled`,
/// `load_mode`, ...) are never patched here: they are flag overrides.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ModelPatch {
    pub display_name: Option<String>,
    pub capabilities: Option<Vec<String>>,
    pub path: Option<Option<String>>,
    pub sha256: Option<Option<String>>,
    pub mmproj_path: Option<Option<String>>,
    pub mmproj_sha256: Option<Option<String>>,
    pub settings: Option<ModelSettings>,
    pub ctx_size: Option<u32>,
    pub max_output_tokens: Option<u32>,
    pub memory_estimate_mb: Option<u32>,
    pub owned_by: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AliasRow {
    pub id: Uuid,
    pub alias: String,
    pub model_id: Uuid,
    pub source: ModelSource,
    pub created_at: UnixMillis,
    pub updated_at: UnixMillis,
}

// --- flags ---------------------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
pub struct FlagOverrideRow {
    pub id: Uuid,
    pub flag_key: String,
    pub value: Value,
    pub note: String,
    pub updated_by: Option<Uuid>,
    pub created_at: UnixMillis,
    pub updated_at: UnixMillis,
}

/// What a flag table holds, read row by row.
#[derive(Clone, Debug, PartialEq)]
pub struct FlagRows<T> {
    pub rows: Vec<T>,
    pub skipped: Vec<SkippedRow>,
}

/// A stored row that does not decode, e.g. edited by hand or written by a newer version. For the log
/// and for `doctor`; never holds the stored value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SkippedRow {
    /// `flag_overrides` or `flag_rules`.
    pub table: &'static str,
    /// As stored, because the id itself may be what is wrong.
    pub id: String,
    pub flag_key: String,
    /// Names the column.
    pub reason: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct FlagRuleRow {
    pub id: Uuid,
    pub flag_key: String,
    pub priority: i32,
    pub condition: RuleMatch,
    pub value: Value,
    pub enabled: bool,
    pub description: String,
    pub created_by: Option<Uuid>,
    pub created_at: UnixMillis,
    pub updated_at: UnixMillis,
}

#[derive(Clone, Debug, PartialEq)]
pub struct NewFlagRule {
    pub id: Uuid,
    pub flag_key: String,
    pub priority: i32,
    pub condition: RuleMatch,
    pub value: Value,
    pub enabled: bool,
    pub description: String,
    pub created_by: Option<Uuid>,
    pub created_at: UnixMillis,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct FlagRulePatch {
    pub priority: Option<i32>,
    pub condition: Option<RuleMatch>,
    pub value: Option<Value>,
    pub enabled: Option<bool>,
    pub description: Option<String>,
}

// --- usage ---------------------------------------------------------------------------------------

/// One `usage_events` row to insert. `id` is a new UUIDv7 (public form `use_…`); `created_at` is
/// the request's arrival.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewUsageEvent {
    pub id: Uuid,
    pub request_id: RequestId,
    pub user_id: Uuid,
    pub api_key_id: Option<Uuid>,
    pub model_id: Option<Uuid>,
    pub model_name: String,
    pub requested_model: String,
    pub endpoint: UsageEndpoint,
    pub stream: bool,
    pub priority: Priority,
    pub status: UsageStatus,
    pub error_code: Option<ErrorCode>,
    pub prompt_tokens: u32,
    pub completion_tokens: u32,
    pub cached_tokens: u32,
    pub queue_ms: u32,
    pub ttft_ms: Option<u32>,
    pub duration_ms: u32,
    pub created_at: UnixMillis,
    /// The organisation the request acted in.
    pub org_id: Option<Uuid>,
    /// The team the request named (`X-Manthan-Team`), inside `org_id`.
    pub team_id: Option<Uuid>,
}

/// Rows read back have exactly the inserted columns.
pub type UsageEventRow = NewUsageEvent;

/// One minute of one kind of refused request: a `usage_rejections` row without its count.
///
/// `user_id` `None` (and so the other ids) is the "other" bucket of its model, error and minute.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct RejectionBucket {
    /// Start of the minute.
    pub minute: UnixMillis,
    pub user_id: Option<Uuid>,
    pub api_key_id: Option<Uuid>,
    pub org_id: Option<Uuid>,
    pub team_id: Option<Uuid>,
    pub model_name: String,
    pub error_code: Option<ErrorCode>,
}

/// A minute in milliseconds.
pub const MINUTE_MS: i64 = 60_000;

impl RejectionBucket {
    /// The bucket of a refused request.
    pub fn of(event: &NewUsageEvent) -> Self {
        Self {
            minute: UnixMillis(event.created_at.0.div_euclid(MINUTE_MS) * MINUTE_MS),
            user_id: Some(event.user_id),
            api_key_id: event.api_key_id,
            org_id: event.org_id,
            team_id: event.team_id,
            model_name: event.model_name.clone(),
            error_code: event.error_code,
        }
    }

    /// The same model, error and minute without the caller: the "other" bucket.
    #[must_use]
    pub fn other(&self) -> Self {
        Self {
            user_id: None,
            api_key_id: None,
            org_id: None,
            team_id: None,
            ..self.clone()
        }
    }

    /// The row id: the same bucket always has the same id, so writes add to one row.
    pub fn id(&self) -> Uuid {
        use sha2::{Digest as _, Sha256};
        let mut hash = Sha256::new();
        hash.update(self.minute.0.to_be_bytes());
        for id in [self.user_id, self.api_key_id, self.org_id, self.team_id] {
            match id {
                Some(id) => hash.update(id.as_bytes()),
                None => hash.update([0_u8; 16]),
            }
        }
        hash.update(self.model_name.as_bytes());
        hash.update([0]);
        hash.update(self.error_code.map_or("", ErrorCode::as_str).as_bytes());
        let digest = hash.finalize();
        let mut bytes = [0_u8; 16];
        bytes.copy_from_slice(&digest[..16]);
        uuid::Builder::from_custom_bytes(bytes).into_uuid()
    }
}

/// Refused requests of one bucket, added to its `usage_rejections` row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RejectionCount {
    pub bucket: RejectionBucket,
    /// At least 1.
    pub requests: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UsageGroupBy {
    /// Bucket = UTC date, `YYYY-MM-DD`.
    Day,
    /// Bucket = the row UUID text; the gateway turns it into a public id.
    User,
    /// Bucket = `model_name`.
    Model,
    /// Bucket = the row UUID text; empty for JWT callers.
    ApiKey,
    /// Bucket = the org UUID text; empty for personal requests.
    Org,
    /// Bucket = the team UUID text; empty for requests that named no team.
    Team,
}

/// Half-open range `from <= created_at < to`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UsageQuery {
    pub from: UnixMillis,
    pub to: UnixMillis,
    /// Used by `aggregate` only.
    pub group_by: UsageGroupBy,
    pub user_id: Option<Uuid>,
    pub model_name: Option<String>,
    pub status: Option<UsageStatus>,
    /// Only requests that acted in this organisation.
    pub org_id: Option<Uuid>,
    /// Only requests that named this team.
    pub team_id: Option<Uuid>,
}

// Shared by the sqlx and the in-memory repository.
pub(crate) const DAY_MS: i64 = 86_400_000;

/// UTC date of an instant (Howard Hinnant's `civil_from_days`).
pub(crate) fn utc_date(at: UnixMillis) -> String {
    let z = at.0.div_euclid(DAY_MS) + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}")
}

// --- audit ---------------------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
pub struct NewAuditRow {
    pub id: Uuid,
    pub occurred_at: UnixMillis,
    pub actor: Actor,
    pub action: String,
    pub target_kind: String,
    pub target_id: String,
    pub outcome: Outcome,
    pub ip: String,
    pub user_agent: String,
    pub request_id: String,
    pub details: Value,
}

/// Rows read back have exactly the inserted columns.
pub type AuditRow = NewAuditRow;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AuditQuery {
    pub actor_user_id: Option<Uuid>,
    /// Prefix match, e.g. `flag.`.
    pub action_prefix: Option<String>,
    pub target_kind: Option<String>,
    pub target_id: Option<String>,
    pub from: Option<UnixMillis>,
    pub to: Option<UnixMillis>,
}

// --- email tokens and device codes ---------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewEmailToken {
    pub id: Uuid,
    pub user_id: Uuid,
    pub purpose: EmailTokenPurpose,
    pub token_hash: String,
    pub email: String,
    pub created_at: UnixMillis,
    pub expires_at: UnixMillis,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EmailTokenRow {
    pub id: Uuid,
    pub user_id: Uuid,
    pub purpose: EmailTokenPurpose,
    pub token_hash: String,
    pub email: String,
    pub created_at: UnixMillis,
    pub expires_at: UnixMillis,
    pub used_at: Option<UnixMillis>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewDeviceCode {
    pub id: Uuid,
    pub device_code_hash: String,
    /// Uppercase, no dash.
    pub user_code: String,
    pub client_id: String,
    pub scopes: Vec<String>,
    pub interval_secs: u32,
    pub ip: String,
    pub created_at: UnixMillis,
    pub expires_at: UnixMillis,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeviceCodeRow {
    pub id: Uuid,
    pub device_code_hash: String,
    pub user_code: String,
    pub client_id: String,
    pub scopes: Vec<String>,
    pub status: DeviceStatus,
    pub user_id: Option<Uuid>,
    pub interval_secs: u32,
    pub ip: String,
    pub created_at: UnixMillis,
    pub expires_at: UnixMillis,
    pub decided_at: Option<UnixMillis>,
    pub last_polled_at: Option<UnixMillis>,
    /// The session family that approved the code; `None` unless approved (migration 0002).
    pub approved_family_id: Option<Uuid>,
}

// --- model_downloads ------------------------------------------------------------------------

text_enum! {
    /// `model_downloads.source`.
    DownloadSource { HuggingFace => "huggingface", Ollama => "ollama" }
}
text_enum! {
    /// `model_downloads.status`.
    DownloadStatus {
        Queued => "queued", Running => "running", Verifying => "verifying",
        Registering => "registering", Done => "done", Failed => "failed", Cancelled => "cancelled",
    }
}

impl DownloadStatus {
    /// `done`, `failed` or `cancelled`: never moved again.
    pub const fn is_finished(self) -> bool {
        matches!(self, Self::Done | Self::Failed | Self::Cancelled)
    }
}

/// One file of a download job (`model_downloads.files`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DownloadFile {
    /// Path in the repo (Hugging Face) or the blob name (Ollama).
    pub path: String,
    pub size: u64,
    /// Expected SHA-256, lowercase hex.
    pub sha256: String,
    /// Path relative to `backends.models_dir`.
    pub target: String,
    /// `model` or `mmproj`.
    pub kind: String,
}

/// A `model_downloads` row.
#[derive(Clone, Debug, PartialEq)]
pub struct DownloadRow {
    pub id: Uuid,
    pub source: DownloadSource,
    pub repo: String,
    pub revision: String,
    pub files: Vec<DownloadFile>,
    pub model_name: String,
    pub request: serde_json::Value,
    pub status: DownloadStatus,
    pub bytes_total: u64,
    pub bytes_done: u64,
    pub error_code: Option<String>,
    pub error_message: Option<String>,
    pub license: Option<String>,
    pub license_accepted: bool,
    pub model_id: Option<Uuid>,
    pub created_by: Option<Uuid>,
    pub created_at: UnixMillis,
    pub updated_at: UnixMillis,
    pub finished_at: Option<UnixMillis>,
    /// The runner holding the job, and until when (catalog.job_lease).
    pub runner_id: Option<String>,
    pub lease_until: Option<UnixMillis>,
}

/// Insert for `model_downloads` (status `queued`).
#[derive(Clone, Debug, PartialEq)]
pub struct NewDownload {
    pub id: Uuid,
    pub source: DownloadSource,
    pub repo: String,
    pub revision: String,
    pub files: Vec<DownloadFile>,
    pub model_name: String,
    pub request: serde_json::Value,
    pub bytes_total: u64,
    pub license: Option<String>,
    pub created_by: Option<Uuid>,
    pub created_at: UnixMillis,
}
