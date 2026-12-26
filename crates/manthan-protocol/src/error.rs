//! OpenAI-compatible error bodies and the Manthan error-code catalogue (ADR-0012,
//! `docs/specs/errors.md`).

use serde::{Deserialize, Serialize};

open_enum! {
    /// The `type` field of an error object.
    pub enum ErrorType {
        /// 400/405/413/415/421/422: malformed or invalid request.
        InvalidRequest => "invalid_request_error",
        /// 401: missing, invalid or expired credentials.
        Authentication => "authentication_error",
        /// 403: authenticated but not allowed.
        Permission => "permission_error",
        /// 404: unknown route, resource or model.
        NotFound => "not_found_error",
        /// 409: state conflict (Manthan addition).
        Conflict => "conflict_error",
        /// 429: rate, quota, concurrency or queue limit.
        RateLimit => "rate_limit_error",
        /// 500/502/504: Manthan or the backend failed.
        Server => "server_error",
        /// 503: maintenance, not ready, model unavailable (Manthan addition).
        ServiceUnavailable => "service_unavailable_error",
    }
}

/// `{ "error": { … } }`: the body of every error response.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ErrorBody {
    /// The error object.
    pub error: ErrorObject,
}

/// The error object. `code` and `param` are always serialized (as `null` when empty).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ErrorObject {
    /// Human-readable message, safe to show to end users.
    pub message: String,
    /// Error type.
    #[serde(rename = "type")]
    pub error_type: ErrorType,
    /// Stable machine-readable code. Kept as a string so foreign (backend/OpenAI) codes parse.
    #[serde(default)]
    pub code: Option<String>,
    /// Offending request field as a JSON path, if any.
    #[serde(default)]
    pub param: Option<String>,
}

macro_rules! error_codes {
    ($( $(#[$meta:meta])* $variant:ident => $code:literal, $status:literal, $ty:ident; )+) => {
        /// Every error code Manthan produces (one row per code in `docs/specs/errors.md`).
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum ErrorCode {
            $( $(#[$meta])* $variant, )+
        }

        impl ErrorCode {
            /// All codes, in catalogue order.
            pub const ALL: &'static [ErrorCode] = &[$( ErrorCode::$variant, )+];

            /// The `code` string.
            #[must_use]
            pub const fn as_str(self) -> &'static str {
                match self { $( Self::$variant => $code, )+ }
            }

            /// HTTP status for this code.
            #[must_use]
            pub const fn status(self) -> u16 {
                match self { $( Self::$variant => $status, )+ }
            }

            /// Error `type` for this code.
            #[must_use]
            pub fn error_type(self) -> ErrorType {
                match self { $( Self::$variant => ErrorType::$ty, )+ }
            }

            /// Looks a code up by its string.
            #[must_use]
            pub fn from_code(code: &str) -> Option<Self> {
                match code { $( $code => Some(Self::$variant), )+ _ => None }
            }
        }
    };
}

error_codes! {
    /// Body is not valid JSON or not an object.
    InvalidJson => "invalid_json", 400, InvalidRequest;
    /// A field has the wrong type, is missing or out of range.
    InvalidBody => "invalid_body", 400, InvalidRequest;
    /// Parameter value Manthan does not support.
    UnsupportedParameter => "unsupported_parameter", 400, InvalidRequest;
    /// Content part the model cannot take.
    UnsupportedContentPart => "unsupported_content_part", 400, InvalidRequest;
    /// Prompt + `max_tokens` exceed the context cap.
    ContextLengthExceeded => "context_length_exceeded", 400, InvalidRequest;
    /// `max_tokens` above the cap.
    MaxTokensTooLarge => "max_tokens_too_large", 400, InvalidRequest;
    /// Invalid `response_format` schema.
    InvalidResponseFormat => "invalid_response_format", 400, InvalidRequest;
    /// Invalid tool definitions or `tool_choice`.
    InvalidTools => "invalid_tools", 400, InvalidRequest;
    /// Malformed pagination cursor.
    InvalidCursor => "invalid_cursor", 400, InvalidRequest;
    /// Flag value does not match its type.
    InvalidFlagValue => "invalid_flag_value", 400, InvalidRequest;
    /// Email address invalid.
    InvalidEmail => "invalid_email", 400, InvalidRequest;
    /// Password violates the length policy.
    PasswordPolicy => "password_policy", 400, InvalidRequest;
    /// CAPTCHA missing or rejected.
    CaptchaFailed => "captcha_failed", 400, InvalidRequest;
    /// Email/reset token unknown, used or expired.
    InvalidToken => "invalid_token", 400, InvalidRequest;
    /// Device user code unknown, expired or decided.
    InvalidUserCode => "invalid_user_code", 400, InvalidRequest;
    /// Model path escapes the models dir or does not exist.
    InvalidModelPath => "invalid_model_path", 400, InvalidRequest;
    /// Catalog download or import without `accept_license: true`.
    LicenseNotAccepted => "license_not_accepted", 400, InvalidRequest;
    /// Catalog download over `models.catalog.max_download_bytes`.
    DownloadTooLarge => "download_too_large", 422, InvalidRequest;
    /// Ollama blob that llama.cpp cannot read.
    IncompatibleModelFile => "incompatible_model_file", 422, InvalidRequest;
    /// Route exists, method does not.
    MethodNotAllowed => "method_not_allowed", 405, InvalidRequest;
    /// `Host` header not allowed.
    MisdirectedRequest => "misdirected_request", 421, InvalidRequest;
    /// Body too large.
    RequestTooLarge => "request_too_large", 413, InvalidRequest;
    /// Body is not JSON.
    UnsupportedMediaType => "unsupported_media_type", 415, InvalidRequest;
    /// Semantically invalid admin change.
    InvalidStateChange => "invalid_state_change", 422, InvalidRequest;
    /// The moderation check flagged the prompt (flag `abuse.moderation.enabled`).
    ContentFlagged => "content_flagged", 400, InvalidRequest;
    /// No credentials.
    MissingCredentials => "missing_credentials", 401, Authentication;
    /// API key unknown, revoked or expired.
    InvalidApiKey => "invalid_api_key", 401, Authentication;
    /// Access JWT invalid or session revoked.
    InvalidAccessToken => "invalid_access_token", 401, Authentication;
    /// Access JWT expired; refresh.
    AccessTokenExpired => "access_token_expired", 401, Authentication;
    /// Login failed.
    InvalidCredentials => "invalid_credentials", 401, Authentication;
    /// Refresh token invalid or reused.
    InvalidRefreshToken => "invalid_refresh_token", 401, Authentication;
    /// API key lacks a scope.
    InsufficientScope => "insufficient_scope", 403, Permission;
    /// Route does not accept API keys.
    ApiKeyNotAllowed => "api_key_not_allowed", 403, Permission;
    /// Admin role required.
    AdminRequired => "admin_required", 403, Permission;
    /// Sessions from the device flow may not use this route.
    DeviceSessionNotAllowed => "device_session_not_allowed", 403, Permission;
    /// The route needs a recent password login or `current_password`.
    ReauthenticationRequired => "reauthentication_required", 403, Permission;
    /// Account disabled.
    AccountDisabled => "account_disabled", 403, Permission;
    /// Email not verified.
    EmailNotVerified => "email_not_verified", 403, Permission;
    /// Plan may not use the model.
    ModelNotAllowed => "model_not_allowed", 403, Permission;
    /// Sign-up closed.
    SignupClosed => "signup_closed", 403, Permission;
    /// Email domain not allowed.
    EmailDomainNotAllowed => "email_domain_not_allowed", 403, Permission;
    /// Invites disabled or caller may not invite.
    InvitesDisabled => "invites_disabled", 403, Permission;
    /// Invite not usable.
    InviteInvalid => "invite_invalid", 403, Permission;
    /// Too many active invites.
    InviteLimitReached => "invite_limit_reached", 403, Permission;
    /// Too many active API keys.
    ApiKeyLimitReached => "api_key_limit_reached", 403, Permission;
    /// Turned off by a flag.
    FeatureDisabled => "feature_disabled", 403, Permission;
    /// CSRF check failed.
    CsrfFailed => "csrf_failed", 403, Permission;
    /// Priority above the plan's maximum.
    PriorityNotAllowed => "priority_not_allowed", 403, Permission;
    /// The caller's role in the organisation does not allow this.
    OrgRoleRequired => "org_role_required", 403, Permission;
    /// Unknown route or resource.
    NotFound => "not_found", 404, NotFound;
    /// Unknown model.
    ModelNotFound => "model_not_found", 404, NotFound;
    /// Unknown flag key.
    FlagNotFound => "flag_not_found", 404, NotFound;
    /// Email already registered.
    EmailTaken => "email_taken", 409, Conflict;
    /// Duplicate name.
    AlreadyExists => "already_exists", 409, Conflict;
    /// Plan still referenced.
    PlanInUse => "plan_in_use", 409, Conflict;
    /// Builtin plan cannot be deleted.
    PlanBuiltin => "plan_builtin", 409, Conflict;
    /// Already approved/denied.
    AlreadyDecided => "already_decided", 409, Conflict;
    /// Config-sourced resource is read-only.
    ReadOnlyResource => "read_only_resource", 409, Conflict;
    /// Removing the account's last way to sign in (password, passkey or linked provider).
    LastSignInMethod => "last_sign_in_method", 409, Conflict;
    /// The catalog download already finished.
    DownloadFinished => "download_finished", 409, Conflict;
    /// The organisation would be left without an owner.
    LastOwner => "last_owner", 409, Conflict;
    /// Plan RPM exceeded.
    RateLimitExceeded => "rate_limit_exceeded", 429, RateLimit;
    /// Daily tokens used up.
    TokensPerDayExceeded => "tokens_per_day_exceeded", 429, RateLimit;
    /// Concurrency limit reached.
    ConcurrencyLimitExceeded => "concurrency_limit_exceeded", 429, RateLimit;
    /// Model queue full.
    QueueFull => "queue_full", 429, RateLimit;
    /// Auth throttle.
    TooManyAttempts => "too_many_attempts", 429, RateLimit;
    /// Unexpected failure.
    InternalError => "internal_error", 500, Server;
    /// Backend failed.
    BackendError => "backend_error", 502, Server;
    /// Hugging Face or a download host failed.
    UpstreamError => "upstream_error", 502, Server;
    /// Not enough free disk space for a download.
    InsufficientStorage => "insufficient_storage", 507, Server;
    /// The route is defined and switched on but not built yet.
    NotImplemented => "not_implemented", 501, Server;
    /// Maintenance mode.
    Maintenance => "maintenance", 503, ServiceUnavailable;
    /// Model cannot be served right now.
    ModelUnavailable => "model_unavailable", 503, ServiceUnavailable;
    /// Not ready.
    NotReady => "not_ready", 503, ServiceUnavailable;
    /// Draining for shutdown.
    ShuttingDown => "shutting_down", 503, ServiceUnavailable;
    /// The moderation check could not be made and `abuse.moderation.fail_open` is off.
    ModerationUnavailable => "moderation_unavailable", 503, ServiceUnavailable;
    /// Queue wait too long.
    QueueTimeout => "queue_timeout", 504, Server;
    /// Backend silent or request too long.
    BackendTimeout => "backend_timeout", 504, Server;
}

impl ErrorCode {
    /// Codes allowed in a mid-stream error event (`docs/specs/streaming.md`).
    pub const MID_STREAM: &'static [ErrorCode] = &[
        ErrorCode::QueueTimeout,
        ErrorCode::BackendError,
        ErrorCode::BackendTimeout,
        ErrorCode::ModelUnavailable,
        ErrorCode::ShuttingDown,
        ErrorCode::InternalError,
    ];

    /// Builds the error body for this code.
    #[must_use]
    pub fn body(self, message: impl Into<String>, param: Option<String>) -> ErrorBody {
        ErrorBody {
            error: ErrorObject {
                message: message.into(),
                error_type: self.error_type(),
                code: Some(self.as_str().to_owned()),
                param,
            },
        }
    }
}

open_enum! {
    /// RFC 8628 / RFC 6749 error codes, used only by `POST /auth/device/token`.
    pub enum DeviceTokenErrorCode {
        /// The user has not decided yet.
        AuthorizationPending => "authorization_pending",
        /// Polling too fast.
        SlowDown => "slow_down",
        /// The user denied the request.
        AccessDenied => "access_denied",
        /// The device code expired.
        ExpiredToken => "expired_token",
        /// Unknown or consumed device code.
        InvalidGrant => "invalid_grant",
        /// Malformed request.
        InvalidRequest => "invalid_request",
        /// Wrong `grant_type`.
        UnsupportedGrantType => "unsupported_grant_type",
        /// Unknown `client_id`.
        InvalidClient => "invalid_client",
    }
}

/// RFC 6749 §5.2 error body: `{"error": "...", "error_description": "..."}`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct DeviceTokenError {
    /// Error code.
    pub error: DeviceTokenErrorCode,
    /// Human-readable description.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_description: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_are_unique_and_consistent() {
        let mut seen = std::collections::HashSet::new();
        for code in ErrorCode::ALL {
            assert!(seen.insert(code.as_str()), "duplicate {}", code.as_str());
            assert_eq!(ErrorCode::from_code(code.as_str()), Some(*code));
            let expected = match code.status() {
                401 => ErrorType::Authentication,
                403 => ErrorType::Permission,
                404 => ErrorType::NotFound,
                409 => ErrorType::Conflict,
                429 => ErrorType::RateLimit,
                503 => ErrorType::ServiceUnavailable,
                500..=502 | 504 | 507 => ErrorType::Server,
                _ => ErrorType::InvalidRequest,
            };
            assert_eq!(code.error_type(), expected, "{}", code.as_str());
        }
    }

    #[test]
    fn body_always_has_code_and_param() {
        let body = ErrorCode::ModelNotFound.body("nope", None);
        let v = serde_json::to_value(&body).unwrap();
        assert_eq!(
            v,
            serde_json::json!({"error": {"message": "nope", "type": "not_found_error", "code": "model_not_found", "param": null}})
        );
    }
}
