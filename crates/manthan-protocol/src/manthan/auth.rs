//! `/auth/*` bodies.

use serde::{Deserialize, Serialize};

use super::common::{SignupMode, ThemeFont, ThemeMode};
use super::me::User;

/// Where tokens go: browser cookie or response body.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum TokenDelivery {
    /// Refresh token in an `HttpOnly` cookie (browser).
    #[default]
    Cookie,
    /// Both tokens in the body (CLI, scripts).
    Body,
}

/// `POST /auth/signup`.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct SignupRequest {
    /// Email address.
    pub email: String,
    /// Password.
    pub password: String,
    /// Display name.
    #[serde(default)]
    pub display_name: Option<String>,
    /// Invite code `mki_…`.
    #[serde(default)]
    pub invite_code: Option<String>,
    /// CAPTCHA token.
    #[serde(default)]
    pub captcha_token: Option<String>,
    /// Token delivery.
    #[serde(default)]
    pub token_delivery: TokenDelivery,
}

impl std::fmt::Debug for SignupRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SignupRequest")
            .field("email", &self.email)
            .field("password", &format_args!("<redacted>"))
            .field("display_name", &self.display_name)
            .field("invite_code", &format_args!("<redacted>"))
            .field("captcha_token", &format_args!("<redacted>"))
            .field("token_delivery", &self.token_delivery)
            .finish()
    }
}

/// `202` body of sign-up and of `POST /auth/waitlist`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct WaitlistedResponse {
    /// `waitlisted` (approval mode, the waitlist), or `check_email` for a sign-up while
    /// `auth.signup.hide_existing_accounts` is on, whether or not the address had an account.
    pub status: String,
}

/// `POST /auth/login`.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct LoginRequest {
    /// Email address.
    pub email: String,
    /// Password.
    pub password: String,
    /// CAPTCHA token, needed once the account passed its global failure limit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub captcha_token: Option<String>,
    /// Token delivery.
    #[serde(default)]
    pub token_delivery: TokenDelivery,
}

impl std::fmt::Debug for LoginRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LoginRequest")
            .field("email", &self.email)
            .field("password", &format_args!("<redacted>"))
            .field("captcha_token", &format_args!("<redacted>"))
            .field("token_delivery", &self.token_delivery)
            .finish()
    }
}

/// `POST /auth/refresh` and `POST /auth/logout` (body mode; cookie mode sends `{}`).
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct RefreshRequest {
    /// Refresh token (body mode only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refresh_token: Option<String>,
    /// Token delivery.
    #[serde(default)]
    pub token_delivery: TokenDelivery,
}

impl std::fmt::Debug for RefreshRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RefreshRequest")
            .field("refresh_token", &format_args!("<redacted>"))
            .field("token_delivery", &self.token_delivery)
            .finish()
    }
}

/// Token response (login, signup, refresh, device token).
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct TokenResponse {
    /// `Bearer`.
    pub token_type: String,
    /// Access JWT.
    pub access_token: String,
    /// Access token lifetime, seconds.
    pub expires_in: u64,
    /// Refresh token (body mode only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refresh_token: Option<String>,
    /// CSRF token for cookie routes (cookie mode only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub csrf_token: Option<String>,
    /// The logged-in user.
    pub user: User,
}

impl std::fmt::Debug for TokenResponse {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TokenResponse")
            .field("token_type", &self.token_type)
            .field("access_token", &format_args!("<redacted>"))
            .field("expires_in", &self.expires_in)
            .field("refresh_token", &format_args!("<redacted>"))
            .field("csrf_token", &self.csrf_token)
            .field("user", &self.user)
            .finish()
    }
}

/// `GET /auth/config`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[allow(clippy::struct_excessive_bools)]
pub struct AuthConfig {
    /// Flag `auth.signup.mode`.
    pub signup_mode: SignupMode,
    /// Flag `auth.invites.enabled`.
    pub invites_enabled: bool,
    /// Whether `POST /auth/waitlist` is open.
    pub waitlist_enabled: bool,
    /// Flag `auth.providers.password.enabled`.
    pub password_login: bool,
    /// Flag `auth.email_verification.required`.
    pub email_verification_required: bool,
    /// Flag `auth.password.min_length`.
    pub password_min_length: u32,
    /// Flag `auth.password.max_length`.
    pub password_max_length: u32,
    /// CAPTCHA settings.
    pub captcha: CaptchaConfig,
    /// Flag `auth.device_flow.enabled`.
    pub device_flow: bool,
    /// The web UI's white-label theme (flags `ui.theme.*`). Absent while every theme flag keeps
    /// its default; inside it, a field is absent when its flag keeps the default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub theme: Option<Theme>,
}

/// White-label theme of the web UI, part of [`AuthConfig`]. Every field is optional: the UI keeps
/// its built-in value for any field that is absent. Values are checked when the flag is set:
/// colours are `#rgb` or `#rrggbb`, logos a same-origin path or a base64 PNG/SVG/WebP data URL.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Theme {
    /// Flag `ui.theme.product_name`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub product_name: Option<String>,
    /// Flag `ui.theme.accent`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accent: Option<String>,
    /// Flag `ui.theme.mode`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<ThemeMode>,
    /// Flag `ui.theme.font`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub font: Option<ThemeFont>,
    /// Flag `ui.theme.sign_in_headline`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sign_in_headline: Option<String>,
    /// Flags `ui.theme.logo.light` and `ui.theme.logo.dark`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub logo: Option<ThemeLogo>,
    /// Flags `ui.theme.light.*`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub light: Option<ThemePalette>,
    /// Flags `ui.theme.dark.*`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dark: Option<ThemePalette>,
}

/// Logo part of [`Theme`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ThemeLogo {
    /// Logo on light backgrounds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub light: Option<String>,
    /// Logo on dark backgrounds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dark: Option<String>,
}

/// One colour scheme of [`Theme`]: hex colours, each optional.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ThemePalette {
    /// Page ground.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bg: Option<String>,
    /// Cards, fields and dialogs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub surface: Option<String>,
    /// Text, primary buttons and rules.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fg: Option<String>,
    /// Secondary text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub muted: Option<String>,
    /// Thin rules and borders.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<String>,
    /// Field borders.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field: Option<String>,
    /// The dark instrument plate.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plate: Option<String>,
    /// Text on the plate.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plate_fg: Option<String>,
    /// Secondary text on the plate.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plate_muted: Option<String>,
    /// Rules on the plate.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plate_line: Option<String>,
    /// Success text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ok: Option<String>,
    /// Error text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub err: Option<String>,
    /// Code and highlight backgrounds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hl: Option<String>,
}

impl ThemePalette {
    /// The palette's field names, as in the flag keys `ui.theme.<scheme>.<name>`.
    pub const FIELDS: [&'static str; 13] = [
        "bg",
        "surface",
        "fg",
        "muted",
        "line",
        "field",
        "plate",
        "plate_fg",
        "plate_muted",
        "plate_line",
        "ok",
        "err",
        "hl",
    ];

    /// The field called `name` (one of [`ThemePalette::FIELDS`]).
    pub fn field_mut(&mut self, name: &str) -> Option<&mut Option<String>> {
        Some(match name {
            "bg" => &mut self.bg,
            "surface" => &mut self.surface,
            "fg" => &mut self.fg,
            "muted" => &mut self.muted,
            "line" => &mut self.line,
            "field" => &mut self.field,
            "plate" => &mut self.plate,
            "plate_fg" => &mut self.plate_fg,
            "plate_muted" => &mut self.plate_muted,
            "plate_line" => &mut self.plate_line,
            "ok" => &mut self.ok,
            "err" => &mut self.err,
            "hl" => &mut self.hl,
            _ => return None,
        })
    }
}

/// CAPTCHA part of [`AuthConfig`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct CaptchaConfig {
    /// What sign-up requires (flag `auth.signup.captcha`): `off` | `turnstile` | `hcaptcha`.
    pub provider: String,
    /// Public site key; set whenever a captcha is configured, because a login can also ask for
    /// one (after `auth.login.max_failures_per_account_global`).
    #[serde(default)]
    pub site_key: Option<String>,
    /// The widget script to load (its origin is allowed by the SPA CSP); set with `site_key`.
    #[serde(default)]
    pub script_url: Option<String>,
}

/// `POST /auth/verify-email`.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct VerifyEmailRequest {
    /// Token from the email link.
    pub token: String,
}

impl std::fmt::Debug for VerifyEmailRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VerifyEmailRequest")
            .field("token", &format_args!("<redacted>"))
            .finish()
    }
}

/// `POST /auth/password/forgot`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ForgotPasswordRequest {
    /// Email address.
    pub email: String,
}

/// `POST /auth/password/reset`.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ResetPasswordRequest {
    /// Token from the email link.
    pub token: String,
    /// New password.
    pub new_password: String,
}

impl std::fmt::Debug for ResetPasswordRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ResetPasswordRequest")
            .field("token", &format_args!("<redacted>"))
            .field("new_password", &format_args!("<redacted>"))
            .finish()
    }
}

/// `POST /auth/password/change`.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ChangePasswordRequest {
    /// Current password.
    pub current_password: String,
    /// New password.
    pub new_password: String,
    /// Also revoke every API key (default true).
    #[serde(default = "default_true")]
    pub revoke_api_keys: bool,
}

impl std::fmt::Debug for ChangePasswordRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ChangePasswordRequest")
            .field("current_password", &format_args!("<redacted>"))
            .field("new_password", &format_args!("<redacted>"))
            .field("revoke_api_keys", &self.revoke_api_keys)
            .finish()
    }
}

const fn default_true() -> bool {
    true
}

/// `POST /auth/waitlist`.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct WaitlistRequest {
    /// Email address.
    pub email: String,
    /// Display name.
    #[serde(default)]
    pub display_name: Option<String>,
    /// Free text, at most 1000 chars.
    #[serde(default)]
    pub message: Option<String>,
    /// CAPTCHA token.
    #[serde(default)]
    pub captcha_token: Option<String>,
}

impl std::fmt::Debug for WaitlistRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WaitlistRequest")
            .field("email", &self.email)
            .field("display_name", &self.display_name)
            .field("message", &self.message)
            .field("captcha_token", &format_args!("<redacted>"))
            .finish()
    }
}

/// `POST /auth/device/code` (JSON or form).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct DeviceCodeRequest {
    /// Public client id, e.g. `manthan-cli`.
    pub client_id: String,
    /// Space-separated scopes (ignored for now).
    #[serde(default)]
    pub scope: Option<String>,
}

/// RFC 8628 §3.2 device authorization response.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct DeviceCodeResponse {
    /// Secret polled by the device.
    pub device_code: String,
    /// Code the user types, e.g. `WDJB-MJHT`.
    pub user_code: String,
    /// Page where the user approves.
    pub verification_uri: String,
    /// Same with the code filled in. Admins must still type the code.
    pub verification_uri_complete: String,
    /// Seconds until the codes expire.
    pub expires_in: u64,
    /// Minimum polling interval, seconds.
    pub interval: u64,
}

impl std::fmt::Debug for DeviceCodeResponse {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DeviceCodeResponse")
            .field("device_code", &format_args!("<redacted>"))
            .field("user_code", &format_args!("<redacted>"))
            .field("verification_uri", &self.verification_uri)
            .field("verification_uri_complete", &self.verification_uri_complete)
            .field("expires_in", &self.expires_in)
            .field("interval", &self.interval)
            .finish()
    }
}

/// RFC 8628 §3.4 token request (JSON or form).
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct DeviceTokenRequest {
    /// `urn:ietf:params:oauth:grant-type:device_code`.
    pub grant_type: String,
    /// The device code.
    pub device_code: String,
    /// Public client id.
    pub client_id: String,
}

impl std::fmt::Debug for DeviceTokenRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DeviceTokenRequest")
            .field("grant_type", &self.grant_type)
            .field("device_code", &format_args!("<redacted>"))
            .field("client_id", &self.client_id)
            .finish()
    }
}

/// The RFC 8628 grant type string.
pub const DEVICE_CODE_GRANT_TYPE: &str = "urn:ietf:params:oauth:grant-type:device_code";

/// User decision on a device request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum DeviceDecision {
    /// Issue tokens to the device.
    Approve,
    /// Refuse.
    Deny,
}

/// `POST /auth/device/approve`.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct DeviceApproveRequest {
    /// The user code (case-insensitive, dash optional).
    pub user_code: String,
    /// Approve or deny.
    pub decision: DeviceDecision,
}

impl std::fmt::Debug for DeviceApproveRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DeviceApproveRequest")
            .field("user_code", &format_args!("<redacted>"))
            .field("decision", &self.decision)
            .finish()
    }
}

/// `GET /auth/device/lookup` response.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct DeviceLookupResponse {
    /// Normalized user code, `WDJB-MJHT`.
    pub user_code: String,
    /// Client that asked.
    pub client_id: String,
    /// `pending`.
    pub status: String,
    /// IP that requested the code.
    pub ip: String,
    /// Unix seconds.
    pub created_at: i64,
    /// Unix seconds.
    pub expires_at: i64,
}

impl std::fmt::Debug for DeviceLookupResponse {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DeviceLookupResponse")
            .field("user_code", &format_args!("<redacted>"))
            .field("client_id", &self.client_id)
            .field("status", &self.status)
            .field("ip", &self.ip)
            .field("created_at", &self.created_at)
            .field("expires_at", &self.expires_at)
            .finish()
    }
}

/// `POST /auth/device/approve` response.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct DeviceApproveResponse {
    /// `approved` | `denied`.
    pub status: String,
}
