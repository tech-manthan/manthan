//! Fakes: canned auth flows, unsigned tokens, plain-text "hashes", recorded mail.
//!
//! `MemoryAttemptLimiter` needs no fake: with a `FakeClock` it is deterministic.

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use manthan_config::Secret;
use manthan_db::testing::{PLAN_ADMIN, PLAN_MEMBER};
use manthan_db::{ClientKind, PlanLimits};
use manthan_protocol::error::{DeviceTokenError, DeviceTokenErrorCode, ErrorCode};
use manthan_protocol::ids::{ApiKeyId, InviteId, PlanId, UserId, WaitlistId};
use manthan_protocol::manthan::admin::{
    AdminUser, CreateUserRequest, EmailStatus, EmailTestRequest, EmailTestResult,
    UpdateUserRequest, WaitlistDecisionRequest, WaitlistEntry, WaitlistStatus,
};
use manthan_protocol::manthan::auth::{
    ChangePasswordRequest, DeviceApproveRequest, DeviceApproveResponse, DeviceCodeRequest,
    DeviceCodeResponse, DeviceDecision, DeviceLookupResponse, DeviceTokenRequest, LoginRequest,
    ResetPasswordRequest, SignupRequest, TokenDelivery, WaitlistRequest,
};
use manthan_protocol::manthan::me::{
    ApiKey, CreateApiKeyRequest, CreateInviteRequest, CreatedApiKey, CreatedInvite, Invite,
    InviteStatus, Plan, User,
};
use manthan_protocol::manthan::{
    ApiKeyScope, Priority, Role, SignupSource, TokenTotals, UserStatus,
};
use manthan_protocol::time::UnixMillis;
use uuid::Uuid;

use crate::{
    AccessClaims, Accounts, ApiKeyAuth, Auth, AuthError, AuthMethod, Caller, CaptchaError,
    CaptchaVerifier, CredentialCache, EmailMessage, IssuedTokens, MailError, Mailer, PasswordCheck,
    PasswordHasher, Principal, RequestMeta, SignupOutcome, TokenService, UserAuth,
};

/// Refresh token that [`StaticAuth`] issues.
pub const REFRESH_TOKEN: &str = "test-refresh";
/// Access token that [`StaticAuth`] issues. Register a principal under it to log in for real.
pub const ACCESS_TOKEN: &str = "test-access";

const CREATED_AT: i64 = 1_797_638_400;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// An active, verified user on the built-in plan of its role.
pub fn user(role: Role) -> UserAuth {
    let (plan_id, name) = match role {
        Role::Admin => (PLAN_ADMIN, "admin"),
        Role::Member => (PLAN_MEMBER, "member"),
    };
    let id = Uuid::now_v7();
    UserAuth {
        id,
        email: format!("{name}-{id}@example.test"),
        role,
        status: UserStatus::Active,
        email_verified: true,
        prompt_logging: false,
        plan: Arc::new(PlanLimits {
            tokens_per_month: 0,
            plan_id,
            name: name.to_owned(),
            rpm: 30,
            tokens_per_day: 300_000,
            concurrent_streams: 2,
            max_context: 16_384,
            max_output_tokens: 4096,
            allowed_models: vec!["*".to_owned()],
            priority_max: Priority::Interactive,
        }),
    }
}

/// `user` in a browser session that never expires and logged in at `auth_time`.
pub fn session(user: UserAuth, auth_time: UnixMillis) -> Principal {
    Principal {
        user: Arc::new(user),
        via: AuthMethod::AccessToken {
            session_family: Uuid::now_v7(),
            expires_at: UnixMillis(i64::MAX),
            client_kind: ClientKind::Browser,
            auth_time,
        },
    }
}

/// `user` with an unexpired API key.
pub fn api_key(user: UserAuth, scopes: Vec<ApiKeyScope>) -> Principal {
    let key = ApiKeyAuth {
        org_id: None,
        id: Uuid::now_v7(),
        user_id: user.id,
        prefix: "testprefix00".to_owned(),
        key_hash: "0".repeat(64),
        scopes,
        priority: Priority::Interactive,
        expires_at: None,
        revoked_at: None,
    };
    Principal {
        user: Arc::new(user),
        via: AuthMethod::ApiKey(Arc::new(key)),
    }
}

/// Knows the registered bearers. Every flow succeeds with a canned value, or fails with the error
/// set by [`StaticAuth::fail_with`]. Nothing is stored or checked.
#[derive(Debug, Default)]
pub struct StaticAuth {
    principals: Mutex<HashMap<String, Principal>>,
    failure: Mutex<Option<AuthError>>,
    device_failure: Mutex<Option<DeviceTokenErrorCode>>,
    budget_alerts: Mutex<Vec<crate::BudgetAlertMail>>,
}

impl StaticAuth {
    /// Knows nobody.
    pub fn new() -> Self {
        Self::default()
    }

    /// The budget alert mails asked for so far.
    pub fn budget_alerts(&self) -> Vec<crate::BudgetAlertMail> {
        lock(&self.budget_alerts).clone()
    }

    /// Accepts `bearer` as `principal`.
    pub fn insert(&self, bearer: &str, principal: Principal) {
        lock(&self.principals).insert(bearer.to_owned(), principal);
    }

    /// Makes every flow fail (`None` = succeed again), except `authenticate_bearer` and
    /// `device_token`.
    pub fn fail_with(&self, error: Option<AuthError>) {
        *lock(&self.failure) = error;
    }

    /// Makes `device_token` fail, e.g. with `authorization_pending` (`None` = succeed again).
    pub fn fail_device_token(&self, error: Option<DeviceTokenErrorCode>) {
        *lock(&self.device_failure) = error;
    }

    fn outcome<T>(&self, value: T) -> Result<T, AuthError> {
        lock(&self.failure).clone().map_or(Ok(value), Err)
    }

    fn known(&self, id: UserId) -> Result<User, AuthError> {
        let principals = lock(&self.principals);
        let found = principals.values().find(|p| p.user.id == id.uuid());
        found
            .map(|p| wire_user(&p.user))
            .ok_or_else(|| ErrorCode::NotFound.into())
    }
}

fn wire_user(u: &UserAuth) -> User {
    User {
        id: UserId::from_uuid(u.id),
        object: "user".to_owned(),
        email: u.email.clone(),
        display_name: String::new(),
        role: u.role,
        status: u.status,
        email_verified: u.email_verified,
        plan: Plan {
            tokens_per_month: 0,
            id: PlanId::from_uuid(u.plan.plan_id),
            name: u.plan.name.clone(),
            display_name: u.plan.name.clone(),
            rpm: u.plan.rpm,
            tokens_per_day: u.plan.tokens_per_day,
            concurrent_streams: u.plan.concurrent_streams,
            max_context: u.plan.max_context,
            max_output_tokens: u.plan.max_output_tokens,
            allowed_models: u.plan.allowed_models.clone(),
            priority_max: u.plan.priority_max,
            description: None,
            builtin: None,
            users_count: None,
            created_at: None,
            updated_at: None,
        },
        usage_today: TokenTotals::default(),
        created_at: CREATED_AT,
        last_login_at: None,
        prompt_logging: u.prompt_logging,
    }
}

fn admin_view(user: User) -> AdminUser {
    AdminUser {
        user,
        signup_source: SignupSource::Admin,
        invited_by: None,
        deleted_at: None,
        updated_at: CREATED_AT,
        active_api_keys: 0,
    }
}

fn tokens(email: &str, delivery: TokenDelivery) -> IssuedTokens {
    let user = UserAuth {
        email: email.to_owned(),
        ..user(Role::Member)
    };
    IssuedTokens {
        access_token: Secret::new(ACCESS_TOKEN.to_owned()),
        access_expires_in: Duration::from_mins(15),
        refresh_token: Secret::new(REFRESH_TOKEN.to_owned()),
        csrf_token: (delivery == TokenDelivery::Cookie)
            .then(|| Secret::new("test-csrf".to_owned())),
        user: wire_user(&user),
    }
}

#[async_trait]
impl Auth for StaticAuth {
    async fn authenticate_bearer(
        &self,
        bearer: &str,
        _meta: &RequestMeta,
    ) -> Result<Principal, AuthError> {
        let unknown = if bearer.starts_with("mk_live_") {
            ErrorCode::InvalidApiKey
        } else {
            ErrorCode::InvalidAccessToken
        };
        let principal = lock(&self.principals).get(bearer).cloned();
        let principal = principal.ok_or(unknown)?;
        match principal.user.status {
            UserStatus::Active => Ok(principal),
            UserStatus::Disabled => Err(ErrorCode::AccountDisabled.into()),
        }
    }

    async fn signup(
        &self,
        req: SignupRequest,
        _meta: &RequestMeta,
    ) -> Result<SignupOutcome, AuthError> {
        self.outcome(SignupOutcome::Created(tokens(
            &req.email,
            req.token_delivery,
        )))
    }

    async fn login(
        &self,
        req: LoginRequest,
        _meta: &RequestMeta,
    ) -> Result<IssuedTokens, AuthError> {
        self.outcome(tokens(&req.email, req.token_delivery))
    }

    async fn refresh(
        &self,
        refresh_token: Secret<String>,
        _meta: &RequestMeta,
    ) -> Result<IssuedTokens, AuthError> {
        if refresh_token.expose() != REFRESH_TOKEN {
            return Err(ErrorCode::InvalidRefreshToken.into());
        }
        self.outcome(tokens("member@example.test", TokenDelivery::Cookie))
    }

    async fn logout(&self, _token: Secret<String>, _meta: &RequestMeta) -> Result<(), AuthError> {
        self.outcome(())
    }

    async fn verify_email(
        &self,
        _token: Secret<String>,
        _meta: &RequestMeta,
    ) -> Result<(), AuthError> {
        self.outcome(())
    }

    async fn resend_verification(
        &self,
        _who: &Principal,
        _meta: &RequestMeta,
    ) -> Result<(), AuthError> {
        self.outcome(())
    }

    async fn forgot_password(&self, _email: &str, _meta: &RequestMeta) -> Result<(), AuthError> {
        self.outcome(())
    }

    async fn reset_password(
        &self,
        _req: ResetPasswordRequest,
        _meta: &RequestMeta,
    ) -> Result<(), AuthError> {
        self.outcome(())
    }

    async fn change_password(
        &self,
        _who: &Principal,
        _req: ChangePasswordRequest,
        _meta: &RequestMeta,
    ) -> Result<(), AuthError> {
        self.outcome(())
    }

    async fn device_start(
        &self,
        _req: DeviceCodeRequest,
        _meta: &RequestMeta,
    ) -> Result<DeviceCodeResponse, AuthError> {
        self.outcome(DeviceCodeResponse {
            device_code: "test-device".to_owned(),
            user_code: "WDJB-MJHT".to_owned(),
            verification_uri: "https://manthan.test/ui/device".to_owned(),
            verification_uri_complete: "https://manthan.test/ui/device?user_code=WDJB-MJHT"
                .to_owned(),
            expires_in: 600,
            interval: 5,
        })
    }

    async fn device_lookup(
        &self,
        _who: &Principal,
        user_code: &str,
        _meta: &RequestMeta,
    ) -> Result<DeviceLookupResponse, AuthError> {
        self.outcome(DeviceLookupResponse {
            user_code: user_code.to_owned(),
            client_id: "manthan-cli".to_owned(),
            status: "pending".to_owned(),
            ip: "192.0.2.1".to_owned(),
            created_at: CREATED_AT,
            expires_at: CREATED_AT + 600,
        })
    }

    async fn device_decide(
        &self,
        _who: &Principal,
        req: DeviceApproveRequest,
        _meta: &RequestMeta,
    ) -> Result<DeviceApproveResponse, AuthError> {
        let status = match req.decision {
            DeviceDecision::Approve => "approved",
            DeviceDecision::Deny => "denied",
        };
        self.outcome(DeviceApproveResponse {
            status: status.to_owned(),
        })
    }

    async fn device_token(
        &self,
        _req: DeviceTokenRequest,
        _meta: &RequestMeta,
    ) -> Result<IssuedTokens, DeviceTokenError> {
        match lock(&self.device_failure).clone() {
            None => Ok(tokens("member@example.test", TokenDelivery::Body)),
            Some(error) => Err(DeviceTokenError {
                error,
                error_description: None,
            }),
        }
    }
}

fn decided(id: WaitlistId, status: WaitlistStatus, note: Option<String>) -> WaitlistEntry {
    WaitlistEntry {
        id,
        object: "waitlist_entry".to_owned(),
        email: "waiting@example.test".to_owned(),
        display_name: String::new(),
        message: String::new(),
        status,
        created_at: CREATED_AT,
        decided_at: Some(CREATED_AT),
        decided_by: None,
        decision_note: note.unwrap_or_default(),
        invite_id: (status == WaitlistStatus::Approved).then(InviteId::new_v7),
    }
}

#[async_trait]
impl Accounts for StaticAuth {
    async fn join_waitlist(
        &self,
        _req: WaitlistRequest,
        _meta: &RequestMeta,
    ) -> Result<(), AuthError> {
        self.outcome(())
    }

    async fn approve_waitlist(
        &self,
        _caller: &Caller,
        id: WaitlistId,
        req: WaitlistDecisionRequest,
        _meta: &RequestMeta,
    ) -> Result<WaitlistEntry, AuthError> {
        self.outcome(decided(id, WaitlistStatus::Approved, req.note))
    }

    async fn deny_waitlist(
        &self,
        _caller: &Caller,
        id: WaitlistId,
        req: WaitlistDecisionRequest,
        _meta: &RequestMeta,
    ) -> Result<WaitlistEntry, AuthError> {
        self.outcome(decided(id, WaitlistStatus::Denied, req.note))
    }

    async fn create_api_key(
        &self,
        _caller: &Caller,
        _owner: UserId,
        req: CreateApiKeyRequest,
        _meta: &RequestMeta,
    ) -> Result<CreatedApiKey, AuthError> {
        let all = vec![
            ApiKeyScope::Inference,
            ApiKeyScope::FlagsRead,
            ApiKeyScope::MeRead,
        ];
        self.outcome(CreatedApiKey {
            api_key: ApiKey {
                org_id: req.org_id,
                id: ApiKeyId::new_v7(),
                object: "api_key".to_owned(),
                name: req.name,
                prefix: "testprefix00".to_owned(),
                scopes: req.scopes.unwrap_or(all),
                priority: req.priority.unwrap_or(Priority::Interactive),
                created_at: CREATED_AT,
                expires_at: None,
                last_used_at: None,
                revoked_at: None,
            },
            key: "mk_live_testprefix00".to_owned(),
        })
    }

    async fn revoke_api_key(
        &self,
        _caller: &Caller,
        _owner: Option<UserId>,
        _id: ApiKeyId,
        _meta: &RequestMeta,
    ) -> Result<(), AuthError> {
        self.outcome(())
    }

    async fn create_invite(
        &self,
        _caller: &Caller,
        req: CreateInviteRequest,
        _meta: &RequestMeta,
    ) -> Result<CreatedInvite, AuthError> {
        self.outcome(CreatedInvite {
            invite: Invite {
                id: InviteId::new_v7(),
                object: "invite".to_owned(),
                code_hint: "test".to_owned(),
                role: req.role.unwrap_or(Role::Member),
                plan: req.plan.unwrap_or_else(|| "member".to_owned()),
                max_uses: req.max_uses.unwrap_or(1),
                uses_count: 0,
                email: req.email,
                note: req.note.unwrap_or_default(),
                source: "admin".to_owned(),
                created_by: None,
                created_at: CREATED_AT,
                expires_at: CREATED_AT + 604_800,
                revoked_at: None,
                status: InviteStatus::Active,
            },
            code: "mki_test".to_owned(),
            url: "https://manthan.test/ui/signup#invite=mki_test".to_owned(),
        })
    }

    async fn revoke_invite(
        &self,
        _caller: &Caller,
        _creator: Option<UserId>,
        _id: InviteId,
        _meta: &RequestMeta,
    ) -> Result<(), AuthError> {
        self.outcome(())
    }

    async fn create_user(
        &self,
        _caller: &Caller,
        req: CreateUserRequest,
        _meta: &RequestMeta,
    ) -> Result<AdminUser, AuthError> {
        let created = UserAuth {
            email: req.email,
            email_verified: req.email_verified.unwrap_or(false),
            ..user(req.role)
        };
        self.outcome(admin_view(wire_user(&created)))
    }

    /// Returns the registered user with the patch applied; the registration does not change.
    async fn update_user(
        &self,
        _caller: &Caller,
        id: UserId,
        req: UpdateUserRequest,
        _meta: &RequestMeta,
    ) -> Result<AdminUser, AuthError> {
        let mut user = self.known(id)?;
        user.display_name = req.display_name.unwrap_or(user.display_name);
        user.role = req.role.unwrap_or(user.role);
        user.status = req.status.unwrap_or(user.status);
        user.email_verified = req.email_verified.unwrap_or(user.email_verified);
        self.outcome(admin_view(user))
    }

    async fn delete_user(
        &self,
        _caller: &Caller,
        id: UserId,
        _meta: &RequestMeta,
    ) -> Result<(), AuthError> {
        self.known(id)?;
        self.outcome(())
    }

    async fn revoke_sessions(
        &self,
        _caller: &Caller,
        id: UserId,
        _meta: &RequestMeta,
    ) -> Result<u64, AuthError> {
        self.known(id)?;
        self.outcome(1)
    }

    async fn send_password_reset(
        &self,
        _caller: &Caller,
        id: UserId,
        _meta: &RequestMeta,
    ) -> Result<(), AuthError> {
        self.known(id)?;
        self.outcome(())
    }

    async fn email_status(&self, _caller: &Caller) -> Result<EmailStatus, AuthError> {
        self.outcome(EmailStatus {
            mailer: "log".to_owned(),
            from: "Manthan <no-reply@example.test>".to_owned(),
            reply_to: None,
            host: None,
            port: None,
            tls: None,
            authenticated: false,
            html: true,
            sent: 0,
            failed: 0,
            last_success_at: None,
            last_failure_at: None,
            last_error: None,
        })
    }

    async fn send_test_email(
        &self,
        caller: &Caller,
        req: EmailTestRequest,
        _meta: &RequestMeta,
    ) -> Result<EmailTestResult, AuthError> {
        let own = match caller {
            Caller::User(who) => who.user.email.clone(),
            Caller::Cli | Caller::System => String::new(),
        };
        self.outcome(EmailTestResult {
            sent: true,
            to: req.to.unwrap_or(own),
            error: None,
            hint: None,
        })
    }

    async fn confirm_recent_login(
        &self,
        _who: &Principal,
        _current_password: Option<String>,
        _meta: &RequestMeta,
    ) -> Result<(), AuthError> {
        self.outcome(())
    }

    async fn delete_own_account(
        &self,
        who: &Principal,
        _meta: &RequestMeta,
    ) -> Result<(), AuthError> {
        self.known(UserId::from_uuid(who.user.id))?;
        self.outcome(())
    }

    async fn user_view(&self, id: UserId) -> Result<User, AuthError> {
        let user = self.known(id)?;
        self.outcome(user)
    }

    async fn admin_user_view(&self, id: UserId) -> Result<AdminUser, AuthError> {
        let user = self.known(id)?;
        self.outcome(admin_view(user))
    }

    fn mail_budget_alert(&self, alert: crate::BudgetAlertMail) {
        lock(&self.budget_alerts).push(alert);
    }
}

/// Unsigned tokens `test.<user>.<family>.<auth_time>.<expires_at>`, valid for 15 minutes.
#[derive(Clone, Copy, Debug, Default)]
pub struct FixedTokenService;

impl TokenService for FixedTokenService {
    fn issue_access(
        &self,
        user: &UserAuth,
        session_family: Uuid,
        auth_time: UnixMillis,
        now: UnixMillis,
    ) -> Result<(Secret<String>, UnixMillis), AuthError> {
        let expires = now.saturating_add(Duration::from_mins(15));
        let token = format!(
            "test.{}.{session_family}.{}.{}",
            user.id, auth_time.0, expires.0
        );
        Ok((Secret::new(token), expires))
    }

    fn verify_access(&self, jwt: &str, now: UnixMillis) -> Result<AccessClaims, AuthError> {
        let claims = parse_token(jwt).ok_or(ErrorCode::InvalidAccessToken)?;
        if claims.expires_at <= now {
            return Err(ErrorCode::AccessTokenExpired.into());
        }
        Ok(claims)
    }
}

fn parse_token(token: &str) -> Option<AccessClaims> {
    let mut parts = token.strip_prefix("test.")?.split('.');
    let claims = AccessClaims {
        user_id: parts.next()?.parse().ok()?,
        session_family: parts.next()?.parse().ok()?,
        auth_time: UnixMillis(parts.next()?.parse().ok()?),
        expires_at: UnixMillis(parts.next()?.parse().ok()?),
        jti: token.to_owned(),
    };
    parts.next().is_none().then_some(claims)
}

/// "Hashes" to `plain$<password>`.
#[derive(Clone, Copy, Debug, Default)]
pub struct PlainHasher;

#[async_trait]
impl PasswordHasher for PlainHasher {
    async fn hash(&self, password: Secret<String>) -> Result<String, AuthError> {
        Ok(format!("plain${}", password.expose()))
    }

    async fn verify(
        &self,
        password: Secret<String>,
        phc: &str,
    ) -> Result<PasswordCheck, AuthError> {
        Ok(PasswordCheck {
            ok: phc.strip_prefix("plain$") == Some(password.expose().as_str()),
            needs_rehash: false,
        })
    }

    async fn verify_dummy(&self, _password: Secret<String>) {}
}

/// Keeps messages in memory.
#[derive(Debug, Default)]
pub struct RecordingMailer {
    sent: Mutex<Vec<EmailMessage>>,
    failure: Mutex<Option<MailError>>,
}

impl RecordingMailer {
    /// Everything sent so far, oldest first.
    pub fn sent(&self) -> Vec<EmailMessage> {
        lock(&self.sent).clone()
    }

    /// Makes every send fail (`None` = succeed again). Failed messages are not recorded.
    pub fn fail_with(&self, error: Option<MailError>) {
        *lock(&self.failure) = error;
    }
}

#[async_trait]
impl Mailer for RecordingMailer {
    async fn send(&self, message: EmailMessage) -> Result<(), MailError> {
        if let Some(error) = lock(&self.failure).clone() {
            return Err(error);
        }
        lock(&self.sent).push(message);
        Ok(())
    }
}

/// Every CAPTCHA is solved.
#[derive(Clone, Copy, Debug, Default)]
pub struct AlwaysPass;

#[async_trait]
impl CaptchaVerifier for AlwaysPass {
    async fn verify(&self, _token: &str, _ip: Option<IpAddr>) -> Result<bool, CaptchaError> {
        Ok(true)
    }
}

/// No CAPTCHA is solved.
#[derive(Clone, Copy, Debug, Default)]
pub struct AlwaysFail;

#[async_trait]
impl CaptchaVerifier for AlwaysFail {
    async fn verify(&self, _token: &str, _ip: Option<IpAddr>) -> Result<bool, CaptchaError> {
        Ok(false)
    }
}

/// Never holds anything, so every lookup reaches the repositories.
#[derive(Clone, Copy, Debug, Default)]
pub struct NoCache;

impl CredentialCache for NoCache {
    fn get_api_key(&self, _prefix: &str) -> Option<Arc<ApiKeyAuth>> {
        None
    }
    fn put_api_key(&self, _prefix: &str, _value: Arc<ApiKeyAuth>) {}
    fn get_user(&self, _id: Uuid) -> Option<Arc<UserAuth>> {
        None
    }
    fn put_user(&self, _id: Uuid, _value: Arc<UserAuth>) {}
    fn invalidate_api_key(&self, _prefix: &str) {}
    fn invalidate_user(&self, _id: Uuid) {}
    fn clear_api_keys(&self) {}
}

#[cfg(test)]
mod tests {
    use manthan_db::Actor;
    use manthan_protocol::ids::RequestId;

    use super::*;

    fn meta() -> RequestMeta {
        RequestMeta {
            request_id: RequestId::new_v7(),
            ip: None,
            user_agent: String::new(),
            origin: None,
        }
    }

    #[tokio::test]
    async fn static_auth_knows_its_bearers() {
        let auth = StaticAuth::new();
        let admin = session(user(Role::Admin), UnixMillis(0));
        auth.insert("a", admin.clone());
        let got = auth.authenticate_bearer("a", &meta()).await.unwrap();
        assert_eq!(got.user, admin.user);
        let code = |r: Result<Principal, AuthError>| r.unwrap_err().code;
        let key = auth.authenticate_bearer("mk_live_x", &meta()).await;
        assert_eq!(code(key), ErrorCode::InvalidApiKey);
        let jwt = auth.authenticate_bearer("x", &meta()).await;
        assert_eq!(code(jwt), ErrorCode::InvalidAccessToken);

        let id = UserId::from_uuid(admin.user.id);
        assert_eq!(auth.user_view(id).await.unwrap().role, Role::Admin);
        assert_eq!(Caller::User(admin).actor(), Actor::User(id.uuid()));
    }

    #[tokio::test]
    async fn static_auth_fails_on_demand() {
        let auth = StaticAuth::new();
        auth.fail_with(Some(ErrorCode::TooManyAttempts.into()));
        assert!(auth.forgot_password("a@x", &meta()).await.is_err());
        auth.fail_device_token(Some(DeviceTokenErrorCode::AuthorizationPending));
        let req = DeviceTokenRequest {
            grant_type: String::new(),
            device_code: String::new(),
            client_id: String::new(),
        };
        let error = auth.device_token(req.clone(), &meta()).await.unwrap_err();
        assert_eq!(error.error, DeviceTokenErrorCode::AuthorizationPending);
        auth.fail_device_token(None);
        assert!(auth.device_token(req, &meta()).await.is_ok());
    }

    #[test]
    fn fixed_tokens_round_trip_and_expire() {
        let (u, family) = (user(Role::Member), Uuid::now_v7());
        let service = FixedTokenService;
        let issued = service.issue_access(&u, family, UnixMillis(5), UnixMillis(10));
        let (token, expires) = issued.unwrap();
        let claims = service.verify_access(token.expose(), UnixMillis(11));
        let claims = claims.unwrap();
        assert_eq!((claims.user_id, claims.session_family), (u.id, family));
        assert_eq!(
            (claims.auth_time, claims.expires_at),
            (UnixMillis(5), expires)
        );
        let late = service.verify_access(token.expose(), expires).unwrap_err();
        assert_eq!(late.code, ErrorCode::AccessTokenExpired);
        assert!(service.verify_access("junk", UnixMillis(0)).is_err());
    }

    #[tokio::test]
    async fn plain_hasher_checks_the_password() {
        let secret = |s: &str| Secret::new(s.to_owned());
        let phc = PlainHasher.hash(secret("pw")).await.unwrap();
        assert!(PlainHasher.verify(secret("pw"), &phc).await.unwrap().ok);
        assert!(!PlainHasher.verify(secret("no"), &phc).await.unwrap().ok);
    }
}

// --- external sign-in --------------------------------------------------------------------------

/// The authorization code that [`FakeIdentityProvider`] accepts in a callback.
pub const FAKE_IDP_CODE: &str = "fake-code";
/// The password that [`FakeIdentityProvider`] accepts for LDAP-style sign-in.
pub const FAKE_IDP_PASSWORD: &str = "fake-password";

/// A provider that speaks no protocol: `start` points at `https://idp.invalid/authorize` with a
/// fresh state, `finish` accepts the matching state with `code = FAKE_IDP_CODE`, and the password
/// check accepts [`FAKE_IDP_PASSWORD`]. Each returns the identity it was built with. No traffic.
#[derive(Debug)]
pub struct FakeIdentityProvider {
    slug: String,
    kind: manthan_db::IdpKind,
    identity: Mutex<crate::identity::ExternalIdentity>,
    starts: Mutex<u32>,
}

impl FakeIdentityProvider {
    /// A provider called `slug` that signs in `subject` with a verified `email`.
    pub fn new(slug: &str, kind: manthan_db::IdpKind, subject: &str, email: &str) -> Arc<Self> {
        Arc::new(Self {
            slug: slug.to_owned(),
            kind,
            identity: Mutex::new(crate::identity::ExternalIdentity {
                subject: subject.to_owned(),
                email: email.to_owned(),
                email_verified: true,
                display_name: String::new(),
                groups: Vec::new(),
            }),
            starts: Mutex::new(0),
        })
    }

    /// Changes who the next sign-in returns (groups, an unverified email, ...).
    pub fn set_identity(&self, identity: crate::identity::ExternalIdentity) {
        *lock(&self.identity) = identity;
    }

    /// How many redirect sign-ins were started.
    pub fn starts(&self) -> u32 {
        *lock(&self.starts)
    }
}

#[async_trait]
impl crate::identity::IdentityProvider for FakeIdentityProvider {
    fn slug(&self) -> &str {
        &self.slug
    }

    fn kind(&self) -> manthan_db::IdpKind {
        self.kind
    }

    async fn start(
        &self,
        redirect_uri: &url::Url,
    ) -> Result<crate::identity::AuthorizationStart, crate::identity::IdentityError> {
        if self.kind == manthan_db::IdpKind::Ldap {
            return Err(crate::identity::IdentityError::Unsupported);
        }
        *lock(&self.starts) += 1;
        let state = Uuid::now_v7().simple().to_string();
        let mut to = url::Url::parse("https://idp.invalid/authorize")
            .map_err(|e| crate::identity::IdentityError::Misconfigured(e.to_string()))?;
        to.query_pairs_mut()
            .append_pair("state", &state)
            .append_pair("redirect_uri", redirect_uri.as_str());
        Ok(crate::identity::AuthorizationStart {
            redirect_to: to,
            pending: crate::identity::PendingLogin {
                state,
                nonce: Some("nonce".into()),
                pkce_verifier: Some("verifier".into()),
                request_id: None,
            },
        })
    }

    async fn finish(
        &self,
        _redirect_uri: &url::Url,
        pending: &crate::identity::PendingLogin,
        callback: &crate::identity::CallbackParams,
    ) -> Result<crate::identity::ExternalIdentity, crate::identity::IdentityError> {
        use crate::identity::IdentityError;
        let get = |k: &str| callback.0.get(k).map(String::as_str);
        if get("error") == Some("access_denied") {
            return Err(IdentityError::Denied);
        }
        if get("state") != Some(pending.state.as_str()) {
            return Err(IdentityError::InvalidResponse("state"));
        }
        if get("code") != Some(FAKE_IDP_CODE) {
            return Err(IdentityError::InvalidResponse("code"));
        }
        Ok(lock(&self.identity).clone())
    }

    async fn authenticate_password(
        &self,
        _username: &str,
        password: &Secret<String>,
    ) -> Result<crate::identity::ExternalIdentity, crate::identity::IdentityError> {
        if self.kind != manthan_db::IdpKind::Ldap {
            return Err(crate::identity::IdentityError::Unsupported);
        }
        if password.expose() != FAKE_IDP_PASSWORD {
            return Err(crate::identity::IdentityError::InvalidCredentials);
        }
        Ok(lock(&self.identity).clone())
    }
}

/// A fixed set of providers.
#[derive(Default)]
pub struct StaticIdentityProviders(Mutex<Vec<Arc<dyn crate::identity::IdentityProvider>>>);

impl StaticIdentityProviders {
    /// Adds a provider.
    pub fn add(&self, provider: Arc<dyn crate::identity::IdentityProvider>) {
        lock(&self.0).push(provider);
    }
}

impl crate::identity::IdentityProviders for StaticIdentityProviders {
    fn get(&self, slug: &str) -> Option<Arc<dyn crate::identity::IdentityProvider>> {
        lock(&self.0).iter().find(|p| p.slug() == slug).cloned()
    }

    fn list(&self) -> Vec<Arc<dyn crate::identity::IdentityProvider>> {
        lock(&self.0).clone()
    }
}

/// Builds the registered provider of a row's slug, whatever the row says, so the sign-in flows
/// run without traffic.
impl crate::signin::ProviderFactory for StaticIdentityProviders {
    fn build(
        &self,
        row: &manthan_db::IdentityProviderRow,
        _secret: Option<Secret<String>>,
    ) -> Result<Arc<dyn crate::identity::IdentityProvider>, crate::identity::IdentityError> {
        use crate::identity::IdentityProviders as _;
        self.get(&row.slug).ok_or_else(|| {
            crate::identity::IdentityError::Misconfigured(format!("no fake for {}", row.slug))
        })
    }
}

/// A sealer that only labels: `fake:<context>:<hex>`. Opening checks the context. Not secret.
#[derive(Debug, Default, Clone, Copy)]
pub struct FakeSealer;

impl crate::identity::SecretSealer for FakeSealer {
    fn seal(&self, plain: &[u8], context: &str) -> Result<String, crate::identity::SealError> {
        let hex: String = plain.iter().fold(String::new(), |mut s, b| {
            use std::fmt::Write as _;
            let _ = write!(s, "{b:02x}");
            s
        });
        Ok(format!("fake:{context}:{hex}"))
    }

    fn open(
        &self,
        sealed: &str,
        context: &str,
    ) -> Result<Secret<Vec<u8>>, crate::identity::SealError> {
        let invalid = crate::identity::SealError::Invalid;
        let rest = sealed.strip_prefix("fake:").ok_or(invalid.clone())?;
        let (ctx, hex) = rest.rsplit_once(':').ok_or(invalid.clone())?;
        if ctx != context || hex.len() % 2 != 0 {
            return Err(invalid);
        }
        let bytes: Result<Vec<u8>, _> = (0..hex.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&hex[i..i + 2], 16))
            .collect();
        bytes.map(Secret::new).map_err(|_| invalid)
    }
}

// --- passkeys ------------------------------------------------------------------------------------

/// A software passkey (ES256) that answers WebAuthn ceremonies like a browser with a platform
/// authenticator: `create` and `get` return what `PublicKeyCredential.toJSON()` would.
pub struct SoftAuthenticator {
    origin: String,
    rp_id: String,
    key: aws_lc_rs::signature::EcdsaKeyPair,
    credential: [u8; 16],
    count: u32,
}

impl std::fmt::Debug for SoftAuthenticator {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SoftAuthenticator")
            .field("rp_id", &self.rp_id)
            .finish_non_exhaustive()
    }
}

impl SoftAuthenticator {
    /// A new key for `rp_id`, used from `origin`.
    pub fn new(origin: &str, rp_id: &str) -> Self {
        use aws_lc_rs::signature::{ECDSA_P256_SHA256_ASN1_SIGNING, EcdsaKeyPair};
        let key = EcdsaKeyPair::generate(&ECDSA_P256_SHA256_ASN1_SIGNING)
            .unwrap_or_else(|_| unreachable!("P-256 key generation"));
        Self {
            origin: origin.to_owned(),
            rp_id: rp_id.to_owned(),
            key,
            credential: *Uuid::now_v7().as_bytes(),
            count: 0,
        }
    }

    /// The credential id, base64url.
    pub fn credential_id(&self) -> String {
        b64(&self.credential)
    }

    fn client_data(&self, kind: &str, challenge: &[u8]) -> Vec<u8> {
        serde_json::json!({
            "type": kind,
            "challenge": b64(challenge),
            "origin": self.origin,
            "crossOrigin": false,
        })
        .to_string()
        .into_bytes()
    }

    fn auth_data(&mut self, attested: Option<Vec<u8>>) -> Vec<u8> {
        use sha2::{Digest as _, Sha256};
        self.count += 1;
        let mut out = Sha256::digest(self.rp_id.as_bytes()).to_vec();
        // UP, UV, BE, BS, and AT when a credential is attached.
        let flags = 0x01 | 0x04 | 0x08 | 0x10 | if attested.is_some() { 0x40 } else { 0 };
        out.push(flags);
        out.extend(self.count.to_be_bytes());
        if let Some(attested) = attested {
            out.extend(attested);
        }
        out
    }

    /// The `navigator.credentials.create()` answer to a challenge.
    pub fn create(&mut self, challenge: &[u8], _user_handle: &[u8]) -> serde_json::Value {
        use crate::webauthn::Cbor;
        use aws_lc_rs::signature::KeyPair as _;
        let point = self.key.public_key().as_ref().to_vec();
        let cose = Cbor::Map(vec![
            (Cbor::Int(1), Cbor::Int(2)),
            (Cbor::Int(3), Cbor::Int(-7)),
            (Cbor::Int(-1), Cbor::Int(1)),
            (Cbor::Int(-2), Cbor::Bytes(point[1..33].to_vec())),
            (Cbor::Int(-3), Cbor::Bytes(point[33..].to_vec())),
        ]);
        let mut attested = vec![0_u8; 16];
        attested.extend(16_u16.to_be_bytes());
        attested.extend(self.credential);
        attested.extend(cose.encode());
        let auth = self.auth_data(Some(attested));
        let object = Cbor::Map(vec![
            (Cbor::Text("fmt".into()), Cbor::Text("none".into())),
            (Cbor::Text("attStmt".into()), Cbor::Map(vec![])),
            (Cbor::Text("authData".into()), Cbor::Bytes(auth)),
        ]);
        serde_json::json!({
            "id": self.credential_id(),
            "rawId": self.credential_id(),
            "type": "public-key",
            "authenticatorAttachment": "platform",
            "clientExtensionResults": {},
            "response": {
                "clientDataJSON": b64(&self.client_data("webauthn.create", challenge)),
                "attestationObject": b64(&object.encode()),
                "transports": ["internal", "hybrid"],
            },
        })
    }

    /// The `navigator.credentials.get()` answer to a challenge.
    pub fn get(&mut self, challenge: &[u8], user_handle: Option<&[u8]>) -> serde_json::Value {
        use sha2::{Digest as _, Sha256};
        let client_data = self.client_data("webauthn.get", challenge);
        let auth = self.auth_data(None);
        let mut signed = auth.clone();
        signed.extend(Sha256::digest(&client_data));
        let rng = aws_lc_rs::rand::SystemRandom::new();
        let signature = self
            .key
            .sign(&rng, &signed)
            .unwrap_or_else(|_| unreachable!("P-256 signature"));
        serde_json::json!({
            "id": self.credential_id(),
            "rawId": self.credential_id(),
            "type": "public-key",
            "clientExtensionResults": {},
            "response": {
                "clientDataJSON": b64(&client_data),
                "authenticatorData": b64(&auth),
                "signature": b64(signature.as_ref()),
                "userHandle": user_handle.map(b64),
            },
        })
    }
}

fn b64(bytes: &[u8]) -> String {
    use base64::Engine as _;
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

// --- sign-in methods on the static fake ----------------------------------------------------------

mod static_sign_in {
    use async_trait::async_trait;
    use manthan_protocol::error::ErrorCode;
    use manthan_protocol::ids::{IdentityId, IdpId, PasskeyId};
    use manthan_protocol::manthan::auth::LoginRequest;
    use manthan_protocol::manthan::signin::{
        CreateIdentityProvider, EmailLoginFinish, EmailLoginStart, EmailLoginStarted,
        IdentityProvider, LdapLoginRequest, LinkedIdentity, MfaVerifyRequest, Passkey,
        PasskeyLoginFinish, PasskeyLoginStart, PasskeyOptions, PasskeyRegisterFinish,
        RecoveryCodes, RenamePasskey, SignInMethods, TotpCodeRequest, TotpDisableRequest,
        TotpSetup, TotpSetupRequest, UpdateIdentityProvider,
    };
    use url::Url;

    use super::StaticAuth;
    use crate::identity::CallbackParams;
    use crate::signin::{SignIn, SignedIn};
    use crate::{Auth as _, AuthError, Principal, RequestMeta};

    type R<T> = Result<T, AuthError>;

    fn off<T>() -> R<T> {
        Err(ErrorCode::NotImplemented.into())
    }

    /// The password login of [`StaticAuth`]; no other method is set up, so the rest answer
    /// `not_implemented`. The real flows are tested against `AuthService`.
    #[async_trait]
    impl SignIn for StaticAuth {
        async fn methods(&self) -> R<SignInMethods> {
            Ok(SignInMethods {
                object: "sign_in_methods".to_owned(),
                password: true,
                passkey: false,
                magic_link: false,
                email_code: false,
                providers: Vec::new(),
            })
        }
        async fn password_login(&self, req: LoginRequest, meta: &RequestMeta) -> R<SignedIn> {
            self.login(req, meta).await.map(SignedIn::Tokens)
        }
        async fn mfa_verify(&self, _: MfaVerifyRequest, _: &RequestMeta) -> R<SignedIn> {
            off()
        }
        async fn totp_setup(
            &self,
            _: Option<&Principal>,
            _: TotpSetupRequest,
            _: &RequestMeta,
        ) -> R<TotpSetup> {
            off()
        }
        async fn totp_enable(
            &self,
            _: Option<&Principal>,
            _: TotpCodeRequest,
            _: &RequestMeta,
        ) -> R<RecoveryCodes> {
            off()
        }
        async fn totp_disable(
            &self,
            _: &Principal,
            _: TotpDisableRequest,
            _: &RequestMeta,
        ) -> R<()> {
            off()
        }
        async fn regenerate_recovery_codes(
            &self,
            _: &Principal,
            _: TotpCodeRequest,
            _: &RequestMeta,
        ) -> R<RecoveryCodes> {
            off()
        }
        async fn passkey_register_start(
            &self,
            _: &Principal,
            _: &RequestMeta,
        ) -> R<PasskeyOptions> {
            off()
        }
        async fn passkey_register_finish(
            &self,
            _: &Principal,
            _: PasskeyRegisterFinish,
            _: &RequestMeta,
        ) -> R<Passkey> {
            off()
        }
        async fn passkey_login_start(
            &self,
            _: PasskeyLoginStart,
            _: &RequestMeta,
        ) -> R<PasskeyOptions> {
            off()
        }
        async fn passkey_login_finish(
            &self,
            _: PasskeyLoginFinish,
            _: &RequestMeta,
        ) -> R<SignedIn> {
            off()
        }
        async fn passkeys(&self, _: &Principal) -> R<Vec<Passkey>> {
            Ok(Vec::new())
        }
        async fn rename_passkey(
            &self,
            _: &Principal,
            _: PasskeyId,
            _: RenamePasskey,
        ) -> R<Passkey> {
            off()
        }
        async fn delete_passkey(&self, _: &Principal, _: PasskeyId, _: &RequestMeta) -> R<()> {
            off()
        }
        async fn email_login_start(
            &self,
            _: EmailLoginStart,
            _: &RequestMeta,
        ) -> R<EmailLoginStarted> {
            off()
        }
        async fn email_login_finish(&self, _: EmailLoginFinish, _: &RequestMeta) -> R<SignedIn> {
            off()
        }
        async fn sso_start(&self, _: &str, _: &RequestMeta) -> R<Url> {
            off()
        }
        async fn sso_finish(&self, _: &str, _: CallbackParams, _: &RequestMeta) -> R<SignedIn> {
            off()
        }
        async fn ldap_login(&self, _: &str, _: LdapLoginRequest, _: &RequestMeta) -> R<SignedIn> {
            off()
        }
        async fn identities(&self, _: &Principal) -> R<Vec<LinkedIdentity>> {
            Ok(Vec::new())
        }
        async fn unlink_identity(&self, _: &Principal, _: IdentityId, _: &RequestMeta) -> R<()> {
            off()
        }
        async fn admin_providers(&self, _: &Principal) -> R<Vec<IdentityProvider>> {
            Ok(Vec::new())
        }
        async fn admin_provider(&self, _: &Principal, _: IdpId) -> R<IdentityProvider> {
            Err(ErrorCode::NotFound.into())
        }
        async fn create_provider(
            &self,
            _: &Principal,
            _: CreateIdentityProvider,
            _: &RequestMeta,
        ) -> R<IdentityProvider> {
            off()
        }
        async fn update_provider(
            &self,
            _: &Principal,
            _: IdpId,
            _: UpdateIdentityProvider,
            _: &RequestMeta,
        ) -> R<IdentityProvider> {
            off()
        }
        async fn delete_provider(&self, _: &Principal, _: IdpId, _: &RequestMeta) -> R<()> {
            off()
        }
    }
}
