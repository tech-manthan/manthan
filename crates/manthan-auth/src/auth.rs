use std::net::IpAddr;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use manthan_config::Secret;
use manthan_db::{Actor, ClientKind, PlanLimits, RepoError};
use manthan_protocol::error::{DeviceTokenError, ErrorCode};
use manthan_protocol::ids::RequestId;
use manthan_protocol::manthan::auth::{
    ChangePasswordRequest, DeviceApproveRequest, DeviceApproveResponse, DeviceCodeRequest,
    DeviceCodeResponse, DeviceLookupResponse, DeviceTokenRequest, LoginRequest,
    ResetPasswordRequest, SignupRequest,
};
use manthan_protocol::manthan::{ApiKeyScope, Priority, Role, UserStatus, me};
use manthan_protocol::time::UnixMillis;
use uuid::Uuid;

/// Who is calling, after authentication. Built per request; cheap to clone.
#[derive(Clone, Debug)]
pub struct Principal {
    /// The account, as read from the database.
    pub user: Arc<UserAuth>,
    /// The credential that was presented.
    pub via: AuthMethod,
}

impl Principal {
    /// The caller as an audit actor.
    pub fn actor(&self) -> Actor {
        match &self.via {
            AuthMethod::AccessToken { .. } => Actor::User(self.user.id),
            AuthMethod::ApiKey(key) => Actor::ApiKey {
                user_id: self.user.id,
                api_key_id: key.id,
            },
        }
    }
}

/// How the caller authenticated.
#[derive(Clone, Debug)]
pub enum AuthMethod {
    /// `Authorization: Bearer <JWT>` (SPA, CLI, device flow).
    AccessToken {
        /// `sessions.family_id`.
        session_family: Uuid,
        /// Expiry of the JWT.
        expires_at: UnixMillis,
        /// Read from the session, never from the JWT. `Device` sessions are restricted.
        client_kind: ClientKind,
        /// Last password check, for actions that need a recent login.
        auth_time: UnixMillis,
    },
    /// `Authorization: Bearer mk_live_…`.
    ApiKey(Arc<ApiKeyAuth>),
}

/// The authorisation source: always read from the DB (through `CredentialCache`), never from JWT
/// claims.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UserAuth {
    /// `users.id`; the public form is `UserId::from_uuid(id)`.
    pub id: Uuid,
    /// Email as entered.
    pub email: String,
    /// Role.
    pub role: Role,
    /// Only `active` users pass `authenticate_bearer`.
    pub status: UserStatus,
    /// Whether the email address is verified.
    pub email_verified: bool,
    /// Whether the user's prompts may be logged.
    pub prompt_logging: bool,
    /// Plan row with the flag caps applied.
    pub plan: Arc<PlanLimits>,
}

/// An API key as needed to authenticate and authorise a request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ApiKeyAuth {
    /// `api_keys.id`.
    pub id: Uuid,
    /// Owner.
    pub user_id: Uuid,
    /// 12 characters, the lookup key.
    pub prefix: String,
    /// Lowercase hex SHA-256, compared in constant time.
    pub key_hash: String,
    /// What the key may do.
    pub scopes: Vec<ApiKeyScope>,
    /// Default priority class of its requests.
    pub priority: Priority,
    /// `None` = never.
    pub expires_at: Option<UnixMillis>,
    /// Set once revoked.
    pub revoked_at: Option<UnixMillis>,
    /// The organisation the key acts in; `None` = personal.
    pub org_id: Option<Uuid>,
}

/// Request facts that auth needs.
#[derive(Clone, Debug)]
pub struct RequestMeta {
    /// The request id.
    pub request_id: RequestId,
    /// Client IP, already resolved as in `docs/specs/config.md` § Client IP.
    pub ip: Option<IpAddr>,
    /// `User-Agent`, or empty.
    pub user_agent: String,
    /// `Origin`, if sent.
    pub origin: Option<String>,
}

/// Access and refresh tokens for a successful login, refresh or device grant.
#[derive(Clone, Debug)]
pub struct IssuedTokens {
    /// The JWT.
    pub access_token: Secret<String>,
    /// Lifetime of the JWT.
    pub access_expires_in: Duration,
    /// Returned in the body, or set as the `manthan_refresh` cookie.
    pub refresh_token: Secret<String>,
    /// Cookie mode only (`__Host-manthan_csrf`).
    pub csrf_token: Option<Secret<String>>,
    /// The user, for the response body.
    pub user: me::User,
}

/// Every auth failure, already mapped to its `docs/specs/errors.md` code.
#[derive(thiserror::Error, Clone, Debug, PartialEq, Eq)]
#[error("{code:?}")]
pub struct AuthError {
    /// The code sent to the client.
    pub code: ErrorCode,
    /// `Retry-After`, for `too_many_attempts`.
    pub retry_after: Option<Duration>,
    /// The offending field.
    pub param: Option<&'static str>,
    /// Replaces the generic text of `code`, where `docs/specs/errors.md` asks for a reason.
    pub message: Option<&'static str>,
}

impl AuthError {
    pub(crate) fn new(code: ErrorCode) -> Self {
        code.into()
    }

    pub(crate) fn param(mut self, param: &'static str) -> Self {
        self.param = Some(param);
        self
    }

    pub(crate) fn message(mut self, message: &'static str) -> Self {
        self.message = Some(message);
        self
    }

    pub(crate) fn too_many(retry_after: Duration) -> Self {
        Self {
            retry_after: Some(retry_after),
            ..Self::new(ErrorCode::TooManyAttempts)
        }
    }

    /// `feature_disabled`, naming the flag.
    pub(crate) fn disabled(flag: &'static str) -> Self {
        Self::new(ErrorCode::FeatureDisabled).param(flag)
    }
}

/// Callers handle the conflicts they expect first; what is left is a bug or a broken database.
impl From<RepoError> for AuthError {
    fn from(error: RepoError) -> Self {
        match error {
            RepoError::NotFound => ErrorCode::NotFound.into(),
            other => {
                tracing::error!(error = %other, "repository call failed");
                ErrorCode::InternalError.into()
            }
        }
    }
}

impl From<ErrorCode> for AuthError {
    fn from(code: ErrorCode) -> Self {
        Self {
            code,
            retry_after: None,
            param: None,
            message: None,
        }
    }
}

/// Result of a sign-up.
#[derive(Clone, Debug)]
#[allow(clippy::large_enum_variant)] // One short-lived value per sign-up.
pub enum SignupOutcome {
    /// The account exists and is logged in.
    Created(IssuedTokens),
    /// Sign-up mode `approval`: an entry was added to the waitlist.
    Waitlisted,
    /// `auth.signup.hide_existing_accounts`: the answer for a new address (account created,
    /// verification mail sent, no session) and for a taken one (owner notified, nothing changed).
    CheckEmail,
}

/// The auth flows of `docs/specs/api.md` § Auth. Throttling, CAPTCHA, audit and mail are inside.
#[async_trait]
pub trait Auth: Send + Sync + 'static {
    /// Resolves the value after `Bearer `, telling a JWT from `mk_live_…` by prefix.
    /// Errors: `missing_credentials`, `invalid_access_token`, `invalid_api_key`,
    /// `account_disabled`, ...
    async fn authenticate_bearer(
        &self,
        bearer: &str,
        meta: &RequestMeta,
    ) -> Result<Principal, AuthError>;

    /// Creates an account, or a waitlist entry in mode `approval`.
    async fn signup(
        &self,
        req: SignupRequest,
        meta: &RequestMeta,
    ) -> Result<SignupOutcome, AuthError>;

    /// Email and password login.
    async fn login(&self, req: LoginRequest, meta: &RequestMeta)
    -> Result<IssuedTokens, AuthError>;

    /// Rotates the refresh token. Reuse of a rotated token revokes the family, except an
    /// idempotent replay: the same client, inside `auth.session.refresh_replay_window`, with the
    /// successor unused, gets the same `IssuedTokens` again. Serialised per family.
    async fn refresh(
        &self,
        refresh_token: Secret<String>,
        meta: &RequestMeta,
    ) -> Result<IssuedTokens, AuthError>;

    /// Revokes the token's family.
    async fn logout(
        &self,
        refresh_token: Secret<String>,
        meta: &RequestMeta,
    ) -> Result<(), AuthError>;

    /// Consumes a verification token.
    async fn verify_email(
        &self,
        token: Secret<String>,
        meta: &RequestMeta,
    ) -> Result<(), AuthError>;

    /// Mails a new verification link.
    async fn resend_verification(
        &self,
        who: &Principal,
        meta: &RequestMeta,
    ) -> Result<(), AuthError>;

    /// Mails a reset link if the account exists. The caller cannot tell whether it does.
    async fn forgot_password(&self, email: &str, meta: &RequestMeta) -> Result<(), AuthError>;

    /// Sets a new password from a reset token; revokes every session and API key.
    async fn reset_password(
        &self,
        req: ResetPasswordRequest,
        meta: &RequestMeta,
    ) -> Result<(), AuthError>;

    /// Changes the password; keeps only the caller's session family.
    async fn change_password(
        &self,
        who: &Principal,
        req: ChangePasswordRequest,
        meta: &RequestMeta,
    ) -> Result<(), AuthError>;

    /// RFC 8628 device authorization request.
    async fn device_start(
        &self,
        req: DeviceCodeRequest,
        meta: &RequestMeta,
    ) -> Result<DeviceCodeResponse, AuthError>;

    /// What the device page shows before the user decides.
    async fn device_lookup(
        &self,
        who: &Principal,
        user_code: &str,
        meta: &RequestMeta,
    ) -> Result<DeviceLookupResponse, AuthError>;

    /// Approves or denies a pending device.
    async fn device_decide(
        &self,
        who: &Principal,
        req: DeviceApproveRequest,
        meta: &RequestMeta,
    ) -> Result<DeviceApproveResponse, AuthError>;

    /// The polling endpoint. RFC 8628 errors (`authorization_pending`, `slow_down`, ...) are their
    /// own type.
    async fn device_token(
        &self,
        req: DeviceTokenRequest,
        meta: &RequestMeta,
    ) -> Result<IssuedTokens, DeviceTokenError>;
}
