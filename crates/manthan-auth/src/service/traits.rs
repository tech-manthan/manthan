//! The trait methods, each handing over to [`Inner`](super::Inner).
//!
//! Everything that changes state runs in its own task: a client that hangs up drops the handler's
//! future, and half of a flow (a rotated token nobody remembers, a revocation that the caches did
//! not see, a failed guess that is not counted) must not be possible.

use std::sync::Arc;

use async_trait::async_trait;
use manthan_config::Secret;
use manthan_protocol::error::{DeviceTokenError, DeviceTokenErrorCode, ErrorCode};
use manthan_protocol::ids::{ApiKeyId, InviteId, UserId, WaitlistId};
use manthan_protocol::manthan::admin::{
    AdminUser, CreateUserRequest, EmailStatus, EmailTestRequest, EmailTestResult,
    UpdateUserRequest, WaitlistDecisionRequest, WaitlistEntry,
};
use manthan_protocol::manthan::auth::{
    ChangePasswordRequest, DeviceApproveRequest, DeviceApproveResponse, DeviceCodeRequest,
    DeviceCodeResponse, DeviceLookupResponse, DeviceTokenRequest, LoginRequest,
    ResetPasswordRequest, SignupRequest, WaitlistRequest,
};
use manthan_protocol::manthan::me::{
    CreateApiKeyRequest, CreateInviteRequest, CreatedApiKey, CreatedInvite, User,
};
use tracing::Instrument as _;

use super::AuthService;
use crate::{
    Accounts, Auth, AuthError, Caller, IssuedTokens, Principal, RequestMeta, SignupOutcome,
};

type Result<T, E = AuthError> = std::result::Result<T, E>;

/// Runs `work` to its end even if the caller goes away. `None` if it panicked.
async fn detached<T: Send + 'static>(work: impl Future<Output = T> + Send + 'static) -> Option<T> {
    let done = tokio::spawn(work.in_current_span()).await;
    done.inspect_err(|_| tracing::error!("an account operation panicked"))
        .ok()
}

pub(super) async fn finish<T: Send + 'static>(
    work: impl Future<Output = Result<T>> + Send + 'static,
) -> Result<T> {
    let done = detached(work).await;
    done.unwrap_or_else(|| Err(ErrorCode::InternalError.into()))
}

#[async_trait]
impl Auth for AuthService {
    async fn authenticate_bearer(&self, bearer: &str, meta: &RequestMeta) -> Result<Principal> {
        self.0.authenticate(bearer, meta).await
    }

    async fn signup(&self, req: SignupRequest, meta: &RequestMeta) -> Result<SignupOutcome> {
        let inner = Arc::clone(&self.0);
        let meta = meta.clone();
        finish(async move { inner.signup(req, &meta).await }).await
    }

    /// A second step cannot be done through this call: such accounts are refused here and sign
    /// in through [`crate::SignIn::password_login`].
    async fn login(&self, req: LoginRequest, meta: &RequestMeta) -> Result<IssuedTokens> {
        let inner = Arc::clone(&self.0);
        let meta = meta.clone();
        let done = finish(async move { inner.login(req, &meta).await }).await;
        let done = crate::counters::login_result(crate::counters::LoginMethod::Password, done);
        match done? {
            crate::SignedIn::Tokens(tokens) => Ok(tokens),
            crate::SignedIn::SecondStep(_) => {
                Err(AuthError::new(ErrorCode::ReauthenticationRequired)
                    .message("This account needs a second sign-in step."))
            }
        }
    }

    async fn refresh(&self, token: Secret<String>, meta: &RequestMeta) -> Result<IssuedTokens> {
        let inner = Arc::clone(&self.0);
        let meta = meta.clone();
        finish(async move { inner.refresh(&token, &meta).await }).await
    }

    async fn logout(&self, token: Secret<String>, meta: &RequestMeta) -> Result<()> {
        let inner = Arc::clone(&self.0);
        let meta = meta.clone();
        finish(async move { inner.logout(&token, &meta).await }).await
    }

    async fn verify_email(&self, token: Secret<String>, meta: &RequestMeta) -> Result<()> {
        let inner = Arc::clone(&self.0);
        let meta = meta.clone();
        finish(async move { inner.verify_email(&token, &meta).await }).await
    }

    async fn resend_verification(&self, who: &Principal, _meta: &RequestMeta) -> Result<()> {
        let inner = Arc::clone(&self.0);
        let who = who.clone();
        finish(async move { inner.resend_verification(&who).await }).await
    }

    async fn forgot_password(&self, email: &str, meta: &RequestMeta) -> Result<()> {
        self.0.forgot_password(email, meta)
    }

    async fn reset_password(&self, req: ResetPasswordRequest, meta: &RequestMeta) -> Result<()> {
        let inner = Arc::clone(&self.0);
        let meta = meta.clone();
        finish(async move { inner.reset_password(req, &meta).await }).await
    }

    async fn change_password(
        &self,
        who: &Principal,
        req: ChangePasswordRequest,
        meta: &RequestMeta,
    ) -> Result<()> {
        let inner = Arc::clone(&self.0);
        let meta = meta.clone();
        let who = who.clone();
        finish(async move { inner.change_password(&who, req, &meta).await }).await
    }

    /// An unknown `client_id` is `invalid_body` with param `client_id`; the gateway answers it as
    /// `invalid_client` in the RFC format.
    async fn device_start(
        &self,
        req: DeviceCodeRequest,
        meta: &RequestMeta,
    ) -> Result<DeviceCodeResponse> {
        let inner = Arc::clone(&self.0);
        let meta = meta.clone();
        finish(async move { inner.device_start(req, &meta).await }).await
    }

    async fn device_lookup(
        &self,
        who: &Principal,
        user_code: &str,
        meta: &RequestMeta,
    ) -> Result<DeviceLookupResponse> {
        let inner = Arc::clone(&self.0);
        let meta = meta.clone();
        let who = who.clone();
        let user_code = user_code.to_owned();
        finish(async move { inner.device_lookup(&who, &user_code, &meta).await }).await
    }

    async fn device_decide(
        &self,
        who: &Principal,
        req: DeviceApproveRequest,
        meta: &RequestMeta,
    ) -> Result<DeviceApproveResponse> {
        let inner = Arc::clone(&self.0);
        let meta = meta.clone();
        let who = who.clone();
        finish(async move { inner.device_decide(&who, &req, &meta).await }).await
    }

    async fn device_token(
        &self,
        req: DeviceTokenRequest,
        meta: &RequestMeta,
    ) -> Result<IssuedTokens, DeviceTokenError> {
        let (inner, meta) = (Arc::clone(&self.0), meta.clone());
        let work = async move { inner.device_token(&req, &meta).await };
        detached(work).await.unwrap_or_else(|| {
            Err(DeviceTokenError {
                error: DeviceTokenErrorCode::SlowDown,
                error_description: Some("Temporary problem. Try again later.".to_owned()),
            })
        })
    }
}

#[async_trait]
impl Accounts for AuthService {
    async fn join_waitlist(&self, req: WaitlistRequest, meta: &RequestMeta) -> Result<()> {
        let inner = Arc::clone(&self.0);
        let meta = meta.clone();
        finish(async move { inner.join_waitlist(req, &meta).await }).await
    }

    async fn approve_waitlist(
        &self,
        caller: &Caller,
        id: WaitlistId,
        req: WaitlistDecisionRequest,
        meta: &RequestMeta,
    ) -> Result<WaitlistEntry> {
        let inner = Arc::clone(&self.0);
        let meta = meta.clone();
        let caller = caller.clone();
        finish(async move { inner.approve_waitlist(&caller, id, req, &meta).await }).await
    }

    async fn deny_waitlist(
        &self,
        caller: &Caller,
        id: WaitlistId,
        req: WaitlistDecisionRequest,
        meta: &RequestMeta,
    ) -> Result<WaitlistEntry> {
        let inner = Arc::clone(&self.0);
        let meta = meta.clone();
        let caller = caller.clone();
        finish(async move { inner.deny_waitlist(&caller, id, req, &meta).await }).await
    }

    async fn create_api_key(
        &self,
        caller: &Caller,
        owner: UserId,
        req: CreateApiKeyRequest,
        meta: &RequestMeta,
    ) -> Result<CreatedApiKey> {
        let inner = Arc::clone(&self.0);
        let meta = meta.clone();
        let caller = caller.clone();
        finish(async move { inner.create_api_key(&caller, owner, req, &meta).await }).await
    }

    async fn revoke_api_key(
        &self,
        caller: &Caller,
        owner: Option<UserId>,
        id: ApiKeyId,
        meta: &RequestMeta,
    ) -> Result<()> {
        let inner = Arc::clone(&self.0);
        let meta = meta.clone();
        let caller = caller.clone();
        finish(async move { inner.revoke_api_key(&caller, owner, id, &meta).await }).await
    }

    async fn create_invite(
        &self,
        caller: &Caller,
        req: CreateInviteRequest,
        meta: &RequestMeta,
    ) -> Result<CreatedInvite> {
        let inner = Arc::clone(&self.0);
        let meta = meta.clone();
        let caller = caller.clone();
        finish(async move { inner.create_invite(&caller, req, &meta).await }).await
    }

    async fn revoke_invite(
        &self,
        caller: &Caller,
        creator: Option<UserId>,
        id: InviteId,
        meta: &RequestMeta,
    ) -> Result<()> {
        let inner = Arc::clone(&self.0);
        let meta = meta.clone();
        let caller = caller.clone();
        finish(async move { inner.revoke_invite(&caller, creator, id, &meta).await }).await
    }

    async fn create_user(
        &self,
        caller: &Caller,
        req: CreateUserRequest,
        meta: &RequestMeta,
    ) -> Result<AdminUser> {
        let inner = Arc::clone(&self.0);
        let meta = meta.clone();
        let caller = caller.clone();
        finish(async move { inner.create_user(&caller, req, &meta).await }).await
    }

    async fn update_user(
        &self,
        caller: &Caller,
        id: UserId,
        req: UpdateUserRequest,
        meta: &RequestMeta,
    ) -> Result<AdminUser> {
        let inner = Arc::clone(&self.0);
        let meta = meta.clone();
        let caller = caller.clone();
        finish(async move { inner.update_user(&caller, id, req, &meta).await }).await
    }

    async fn delete_user(&self, caller: &Caller, id: UserId, meta: &RequestMeta) -> Result<()> {
        let inner = Arc::clone(&self.0);
        let meta = meta.clone();
        let caller = caller.clone();
        finish(async move { inner.delete_user(&caller, id, &meta).await }).await
    }

    async fn confirm_recent_login(
        &self,
        who: &Principal,
        current_password: Option<String>,
        meta: &RequestMeta,
    ) -> Result<()> {
        let inner = Arc::clone(&self.0);
        let meta = meta.clone();
        let who = who.clone();
        finish(async move {
            inner
                .confirm_recent_login(&who, current_password, &meta)
                .await
        })
        .await
    }

    async fn delete_own_account(&self, who: &Principal, meta: &RequestMeta) -> Result<()> {
        let inner = Arc::clone(&self.0);
        let meta = meta.clone();
        let who = who.clone();
        finish(async move { inner.delete_own_account(&who, &meta).await }).await
    }

    async fn revoke_sessions(
        &self,
        caller: &Caller,
        id: UserId,
        meta: &RequestMeta,
    ) -> Result<u64> {
        let inner = Arc::clone(&self.0);
        let meta = meta.clone();
        let caller = caller.clone();
        finish(async move { inner.revoke_sessions(&caller, id, &meta).await }).await
    }

    async fn send_password_reset(
        &self,
        caller: &Caller,
        id: UserId,
        meta: &RequestMeta,
    ) -> Result<()> {
        let inner = Arc::clone(&self.0);
        let meta = meta.clone();
        let caller = caller.clone();
        finish(async move { inner.send_password_reset(&caller, id, &meta).await }).await
    }

    async fn email_status(&self, caller: &Caller) -> Result<EmailStatus> {
        self.0.email_status(caller)
    }

    async fn send_test_email(
        &self,
        caller: &Caller,
        req: EmailTestRequest,
        meta: &RequestMeta,
    ) -> Result<EmailTestResult> {
        let inner = Arc::clone(&self.0);
        let meta = meta.clone();
        let caller = caller.clone();
        finish(async move { inner.send_test_email(&caller, req, &meta).await }).await
    }

    async fn user_view(&self, id: UserId) -> Result<User> {
        let account = self.0.live_account(id.uuid()).await?;
        self.0.user_view_of(&account).await
    }

    async fn admin_user_view(&self, id: UserId) -> Result<AdminUser> {
        let account = self.0.account(id.uuid()).await?;
        self.0.admin_view_of(&account).await
    }

    fn mail_budget_alert(&self, alert: crate::BudgetAlertMail) {
        let when = crate::text::utc(self.0.now());
        let letters = self.0.letters();
        for to in &alert.to {
            let mail = letters.budget_alert(
                to,
                &alert.org_name,
                alert.used,
                alert.budget,
                alert.percent,
                &when,
            );
            self.0.outbox.send(mail);
        }
    }
}
