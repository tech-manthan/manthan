//! `/v1/me*` bodies (also reused by admin routes).

use serde::{Deserialize, Serialize};

use super::common::{ApiKeyScope, Priority, Role, TokenTotals, UserStatus};
use crate::ids::{ApiKeyId, InviteId, PlanId, UserId};

/// A user as seen by themselves (`GET /v1/me`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct User {
    /// `usr_…`.
    pub id: UserId,
    /// `user`.
    pub object: String,
    /// Email address.
    pub email: String,
    /// Display name.
    pub display_name: String,
    /// Role.
    pub role: Role,
    /// Status.
    pub status: UserStatus,
    /// Email verified.
    pub email_verified: bool,
    /// Plan and its limits.
    pub plan: Plan,
    /// Tokens used in the current UTC day.
    pub usage_today: TokenTotals,
    /// Unix seconds.
    pub created_at: i64,
    /// Unix seconds.
    #[serde(default)]
    pub last_login_at: Option<i64>,
    /// Effective `privacy.log_prompts` for this user.
    #[serde(default)]
    pub prompt_logging: bool,
}

/// Plan with limits. Admin routes add the optional fields.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Plan {
    /// `pln_…`.
    pub id: PlanId,
    /// Slug.
    pub name: String,
    /// Display name.
    pub display_name: String,
    /// Requests per minute.
    pub rpm: u32,
    /// Tokens per UTC day.
    pub tokens_per_day: u64,
    /// Concurrent requests.
    pub concurrent_streams: u32,
    /// Context cap.
    pub max_context: u32,
    /// Default and cap of `max_tokens`.
    pub max_output_tokens: u32,
    /// Model names or `"*"`.
    pub allowed_models: Vec<String>,
    /// Highest priority class.
    pub priority_max: Priority,
    /// Tokens per UTC month; 0 = no monthly cap. Enforced while `plans.monthly_quota.enabled`.
    #[serde(default)]
    pub tokens_per_month: u64,
    /// Admin only: description.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Admin only: seeded plan.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub builtin: Option<bool>,
    /// Admin only: users on this plan.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub users_count: Option<u64>,
    /// Admin only: Unix seconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_at: Option<i64>,
    /// Admin only: Unix seconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<i64>,
}

/// API key record (never contains the secret).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ApiKey {
    /// `key_…`.
    pub id: ApiKeyId,
    /// `api_key`.
    pub object: String,
    /// Name given by the user.
    pub name: String,
    /// Display prefix, `mk_live_` + 12 chars.
    pub prefix: String,
    /// Scopes.
    pub scopes: Vec<ApiKeyScope>,
    /// Default priority class.
    pub priority: Priority,
    /// Unix seconds.
    pub created_at: i64,
    /// Unix seconds; `null` = never.
    #[serde(default)]
    pub expires_at: Option<i64>,
    /// Unix seconds.
    #[serde(default)]
    pub last_used_at: Option<i64>,
    /// Unix seconds.
    #[serde(default)]
    pub revoked_at: Option<i64>,
    /// The organisation the key acts in; absent = the owner's personal context.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub org_id: Option<crate::ids::OrgId>,
}

/// `POST /v1/me/api-keys`.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct CreateApiKeyRequest {
    /// Name.
    pub name: String,
    /// Scopes (default: all).
    #[serde(default)]
    pub scopes: Option<Vec<ApiKeyScope>>,
    /// Days until expiry; `0` = never.
    #[serde(default)]
    pub expires_in_days: Option<u32>,
    /// Default priority class.
    #[serde(default)]
    pub priority: Option<Priority>,
    /// Needed when the session's `auth_time` is more than 5 minutes ago.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_password: Option<String>,
    /// An organisation the caller is a member (or more) of: the key then always acts in it,
    /// and stops working when the caller leaves it. Needs `orgs.enabled`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub org_id: Option<crate::ids::OrgId>,
}

impl std::fmt::Debug for CreateApiKeyRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CreateApiKeyRequest")
            .field("name", &self.name)
            .field("scopes", &self.scopes)
            .field("expires_in_days", &self.expires_in_days)
            .field("priority", &self.priority)
            .field("org_id", &self.org_id)
            .field("current_password", &format_args!("<redacted>"))
            .finish()
    }
}

/// `201` response: the record plus the secret, shown once.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct CreatedApiKey {
    /// The record.
    #[serde(flatten)]
    pub api_key: ApiKey,
    /// `mk_live_…`, shown only here.
    pub key: String,
}

impl std::fmt::Debug for CreatedApiKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CreatedApiKey")
            .field("api_key", &self.api_key)
            .field("key", &format_args!("<redacted>"))
            .finish()
    }
}

/// Invite as listed (`/v1/me/invites`, `/admin/invites`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Invite {
    /// `inv_…`.
    pub id: InviteId,
    /// `invite`.
    pub object: String,
    /// First 4 random chars of the code.
    pub code_hint: String,
    /// Role granted.
    pub role: Role,
    /// Plan name granted.
    pub plan: String,
    /// Max redemptions.
    pub max_uses: u32,
    /// Redemptions so far.
    pub uses_count: u32,
    /// Email lock.
    #[serde(default)]
    pub email: Option<String>,
    /// Note.
    pub note: String,
    /// `admin` | `member` | `cli` | `waitlist`.
    pub source: String,
    /// Creator.
    #[serde(default)]
    pub created_by: Option<UserId>,
    /// Unix seconds.
    pub created_at: i64,
    /// Unix seconds.
    pub expires_at: i64,
    /// Unix seconds.
    #[serde(default)]
    pub revoked_at: Option<i64>,
    /// Derived status.
    pub status: InviteStatus,
}

/// Derived invite status.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum InviteStatus {
    /// Usable.
    Active,
    /// Past `expires_at`.
    Expired,
    /// `uses_count == max_uses`.
    UsedUp,
    /// Revoked.
    Revoked,
}

/// `POST /v1/me/invites` and `POST /admin/invites`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct CreateInviteRequest {
    /// Role (admin route only; members always grant `member`).
    #[serde(default)]
    pub role: Option<Role>,
    /// Plan name (admin route only).
    #[serde(default)]
    pub plan: Option<String>,
    /// Max uses (default 1).
    #[serde(default)]
    pub max_uses: Option<u32>,
    /// Duration string, e.g. `7d`.
    #[serde(default)]
    pub expires_in: Option<String>,
    /// Lock to this email.
    #[serde(default)]
    pub email: Option<String>,
    /// Note.
    #[serde(default)]
    pub note: Option<String>,
}

/// `201` response: the invite plus its code and link, shown once.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct CreatedInvite {
    /// The invite.
    #[serde(flatten)]
    pub invite: Invite,
    /// `mki_…`.
    pub code: String,
    /// `{public_url}{ui.base_path}/signup#invite=…`.
    pub url: String,
}

impl std::fmt::Debug for CreatedInvite {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CreatedInvite")
            .field("invite", &self.invite)
            .field("code", &format_args!("<redacted>"))
            .field("url", &format_args!("<redacted>"))
            .finish()
    }
}

/// The person's light, dark or system choice for the server's pages.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum ThemeChoice {
    /// Always light.
    Light,
    /// Always dark.
    Dark,
    /// Follow the device's light or dark setting.
    System,
}

impl ThemeChoice {
    /// The stored and wire name: `light`, `dark` or `system`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Light => "light",
            Self::Dark => "dark",
            Self::System => "system",
        }
    }

    /// The choice named `s`, or `None` for anything else (case matters).
    #[must_use]
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "light" => Some(Self::Light),
            "dark" => Some(Self::Dark),
            "system" => Some(Self::System),
            _ => None,
        }
    }
}

/// `GET /v1/me/preferences`: what the person chose for themselves, kept with the account.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Preferences {
    /// Always `preferences`.
    pub object: String,
    /// Light, dark or system for the console, the front page and the web chat; `null` until the
    /// person chooses (the pages then follow the server's `ui.theme.mode`).
    #[serde(default)]
    pub theme: Option<ThemeChoice>,
}

/// `PATCH /v1/me/preferences`: fields left out stay as they are.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct UpdatePreferences {
    /// `light`, `dark` or `system`.
    #[serde(default)]
    pub theme: Option<ThemeChoice>,
}
