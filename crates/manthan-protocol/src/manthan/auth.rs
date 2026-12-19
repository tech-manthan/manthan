//! `/auth/*` bodies.

use serde::{Deserialize, Serialize};

use super::common::SignupMode;
use super::me::User;

/// Where tokens go: browser cookie or response body.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TokenDelivery {
    /// Refresh token in an `HttpOnly` cookie (browser).
    #[default]
    Cookie,
    /// Both tokens in the body (CLI, scripts).
    Body,
}

/// `POST /auth/signup`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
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

/// `202` body of sign-up in approval mode and of `POST /auth/waitlist`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WaitlistedResponse {
    /// `waitlisted`.
    pub status: String,
}

/// `POST /auth/login`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoginRequest {
    /// Email address.
    pub email: String,
    /// Password.
    pub password: String,
    /// CAPTCHA token, needed once the account passed its global failure limit (R4-4).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub captcha_token: Option<String>,
    /// Token delivery.
    #[serde(default)]
    pub token_delivery: TokenDelivery,
}

/// `POST /auth/refresh` and `POST /auth/logout` (body mode; cookie mode sends `{}`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RefreshRequest {
    /// Refresh token (body mode only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refresh_token: Option<String>,
    /// Token delivery.
    #[serde(default)]
    pub token_delivery: TokenDelivery,
}

/// Token response (login, signup, refresh, device token).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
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

/// `GET /auth/config`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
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
}

/// CAPTCHA part of [`AuthConfig`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CaptchaConfig {
    /// `off` | `turnstile` | `hcaptcha`.
    pub provider: String,
    /// Public site key.
    #[serde(default)]
    pub site_key: Option<String>,
}

/// `POST /auth/verify-email`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VerifyEmailRequest {
    /// Token from the email link.
    pub token: String,
}

/// `POST /auth/password/forgot`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ForgotPasswordRequest {
    /// Email address.
    pub email: String,
}

/// `POST /auth/password/reset`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResetPasswordRequest {
    /// Token from the email link.
    pub token: String,
    /// New password.
    pub new_password: String,
}

/// `POST /auth/password/change`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangePasswordRequest {
    /// Current password.
    pub current_password: String,
    /// New password.
    pub new_password: String,
    /// Also revoke every API key (default true, R4-1).
    #[serde(default = "default_true")]
    pub revoke_api_keys: bool,
}

const fn default_true() -> bool {
    true
}

/// `POST /auth/waitlist`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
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

/// `POST /auth/device/code` (JSON or form).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceCodeRequest {
    /// Public client id, e.g. `manthan-cli`.
    pub client_id: String,
    /// Space-separated scopes (ignored in Phase 1).
    #[serde(default)]
    pub scope: Option<String>,
}

/// RFC 8628 §3.2 device authorization response.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceCodeResponse {
    /// Secret polled by the device.
    pub device_code: String,
    /// Code the user types, e.g. `WDJB-MJHT`.
    pub user_code: String,
    /// Page where the user approves.
    pub verification_uri: String,
    /// Same with the code filled in. Admins must still type the code (R4-2).
    pub verification_uri_complete: String,
    /// Seconds until the codes expire.
    pub expires_in: u64,
    /// Minimum polling interval, seconds.
    pub interval: u64,
}

/// RFC 8628 §3.4 token request (JSON or form).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceTokenRequest {
    /// `urn:ietf:params:oauth:grant-type:device_code`.
    pub grant_type: String,
    /// The device code.
    pub device_code: String,
    /// Public client id.
    pub client_id: String,
}

/// The RFC 8628 grant type string.
pub const DEVICE_CODE_GRANT_TYPE: &str = "urn:ietf:params:oauth:grant-type:device_code";

/// User decision on a device request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeviceDecision {
    /// Issue tokens to the device.
    Approve,
    /// Refuse.
    Deny,
}

/// `POST /auth/device/approve`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceApproveRequest {
    /// The user code (case-insensitive, dash optional).
    pub user_code: String,
    /// Approve or deny.
    pub decision: DeviceDecision,
}

/// `GET /auth/device/lookup` response.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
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

/// `POST /auth/device/approve` response.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceApproveResponse {
    /// `approved` | `denied`.
    pub status: String,
}
