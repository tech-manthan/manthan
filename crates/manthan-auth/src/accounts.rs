use async_trait::async_trait;
use manthan_db::Actor;
use manthan_protocol::ids::{ApiKeyId, InviteId, UserId, WaitlistId};
use manthan_protocol::manthan::admin::{
    AdminUser, CreateUserRequest, EmailStatus, EmailTestRequest, EmailTestResult,
    UpdateUserRequest, WaitlistDecisionRequest, WaitlistEntry,
};
use manthan_protocol::manthan::auth::WaitlistRequest;
use manthan_protocol::manthan::me::{
    CreateApiKeyRequest, CreateInviteRequest, CreatedApiKey, CreatedInvite, User,
};

use crate::{AuthError, Principal, RequestMeta};

/// On whose authority an account operation runs.
#[derive(Clone, Debug)]
pub enum Caller {
    /// An authenticated HTTP caller. The operation checks role, session kind and ownership.
    User(Principal),
    /// The operator on the command line: full rights, no reauthentication.
    Cli,
    /// The server itself.
    System,
}

impl Caller {
    /// The caller as an audit actor.
    pub fn actor(&self) -> Actor {
        match self {
            Self::User(principal) => principal.actor(),
            Self::Cli => Actor::Cli,
            Self::System => Actor::System,
        }
    }
}

/// The mail to an organisation's owners and admins when it passes its budget alert threshold.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BudgetAlertMail {
    /// The organisation's display name.
    pub org_name: String,
    /// Tokens used this month.
    pub used: u64,
    /// The monthly budget in tokens.
    pub budget: u64,
    /// The alert threshold, in percent of the budget.
    pub percent: u8,
    /// The addresses to tell: the owners and admins with a verified address.
    pub to: Vec<String>,
}

/// Account operations that generate secrets, write the audit log or send mail. The gateway and the
/// CLI share this one implementation. Rules and error codes are those of the
/// matching endpoints in `docs/specs/api.md`.
#[async_trait]
pub trait Accounts: Send + Sync + 'static {
    /// `POST /auth/waitlist`. Succeeds for known emails too, so nothing is revealed.
    async fn join_waitlist(
        &self,
        req: WaitlistRequest,
        meta: &RequestMeta,
    ) -> Result<(), AuthError>;

    /// Creates an email-locked, single-use invite and mails it. `already_decided` if not pending.
    async fn approve_waitlist(
        &self,
        caller: &Caller,
        id: WaitlistId,
        req: WaitlistDecisionRequest,
        meta: &RequestMeta,
    ) -> Result<WaitlistEntry, AuthError>;

    /// Denies an entry, using only `req.note`. Sends no mail.
    async fn deny_waitlist(
        &self,
        caller: &Caller,
        id: WaitlistId,
        req: WaitlistDecisionRequest,
        meta: &RequestMeta,
    ) -> Result<WaitlistEntry, AuthError>;

    /// Creates a key for `owner`; a [`Caller::User`] can only be its own owner. The result is the
    /// only place the key is ever shown. Users need a recent login or `current_password`.
    async fn create_api_key(
        &self,
        caller: &Caller,
        owner: UserId,
        req: CreateApiKeyRequest,
        meta: &RequestMeta,
    ) -> Result<CreatedApiKey, AuthError>;

    /// Idempotent. `Some(owner)` = the key must belong to this user, else `not_found`.
    async fn revoke_api_key(
        &self,
        caller: &Caller,
        owner: Option<UserId>,
        id: ApiKeyId,
        meta: &RequestMeta,
    ) -> Result<(), AuthError>;

    /// Members always get role `member` and the plan of `plans.invited`, whatever `req` says.
    async fn create_invite(
        &self,
        caller: &Caller,
        req: CreateInviteRequest,
        meta: &RequestMeta,
    ) -> Result<CreatedInvite, AuthError>;

    /// Idempotent. `Some(creator)` = the invite must be theirs, else `not_found`.
    async fn revoke_invite(
        &self,
        caller: &Caller,
        creator: Option<UserId>,
        id: InviteId,
        meta: &RequestMeta,
    ) -> Result<(), AuthError>;

    /// `POST /admin/users` and `manthan-server admin create-user`.
    async fn create_user(
        &self,
        caller: &Caller,
        req: CreateUserRequest,
        meta: &RequestMeta,
    ) -> Result<AdminUser, AuthError>;

    /// Changing role or status revokes the user's sessions. `invalid_state_change` for yourself or
    /// the last active admin.
    async fn update_user(
        &self,
        caller: &Caller,
        id: UserId,
        req: UpdateUserRequest,
        meta: &RequestMeta,
    ) -> Result<AdminUser, AuthError>;

    /// Soft delete; revokes sessions and keys. Same guards as [`Accounts::update_user`].
    async fn delete_user(
        &self,
        caller: &Caller,
        id: UserId,
        meta: &RequestMeta,
    ) -> Result<(), AuthError>;

    /// Revokes every session of a user; returns how many.
    async fn revoke_sessions(
        &self,
        caller: &Caller,
        id: UserId,
        meta: &RequestMeta,
    ) -> Result<u64, AuthError>;

    /// Mails a reset link to the user.
    async fn send_password_reset(
        &self,
        caller: &Caller,
        id: UserId,
        meta: &RequestMeta,
    ) -> Result<(), AuthError>;

    /// `GET /admin/email/status`: the mailer in use and how delivery went since the start.
    async fn email_status(&self, caller: &Caller) -> Result<EmailStatus, AuthError>;

    /// `POST /admin/email/test`: one mail now, without retries; whether it was accepted.
    /// `too_many_attempts` past flag `email.test.per_hour`. Audited `email.test`.
    async fn send_test_email(
        &self,
        caller: &Caller,
        req: EmailTestRequest,
        meta: &RequestMeta,
    ) -> Result<EmailTestResult, AuthError>;

    /// Checks that `who` signed in recently (`auth_time` within `auth.session.reauth_window`),
    /// or that `current_password` is theirs: the rule of sensitive account actions. Device
    /// sessions are refused. 403 `reauthentication_required`, `device_session_not_allowed`;
    /// 401 `invalid_credentials` for a wrong password (counted like a failed login).
    async fn confirm_recent_login(
        &self,
        who: &Principal,
        current_password: Option<String>,
        meta: &RequestMeta,
    ) -> Result<(), AuthError>;

    /// The person deletes their own account: soft delete, sessions and keys revoked, the
    /// credential caches told. The caller checks [`Self::confirm_recent_login`] first. 422
    /// `invalid_state_change` for the last active admin. Audited `user.delete` with the person
    /// as the actor and `{"self_service": true}`.
    async fn delete_own_account(
        &self,
        who: &Principal,
        meta: &RequestMeta,
    ) -> Result<(), AuthError>;

    /// The user object of `GET /v1/me`, with plan caps and today's usage.
    async fn user_view(&self, id: UserId) -> Result<User, AuthError>;

    /// The same user as admins see it, soft-deleted users included.
    async fn admin_user_view(&self, id: UserId) -> Result<AdminUser, AuthError>;

    /// Queues the budget alert mail to each address of `alert.to` and returns at once. Failures
    /// are only logged.
    fn mail_budget_alert(&self, alert: BudgetAlertMail);
}
