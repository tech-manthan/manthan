//! Sign-up and the waitlist (api.md `POST /auth/signup`, `POST /auth/waitlist`).

use std::sync::Arc;

use manthan_config::Secret;
use manthan_db::{
    Actor, InviteRow, InviteSource, NewUser, NewWaitlistEntry, Outcome, PlanRow, RedeemInvite,
    RepoError, UserRow,
};
use manthan_flags::{EvalContext, FlagsExt as _};
use manthan_protocol::error::ErrorCode;
use manthan_protocol::ids::{InviteId, UserId, WaitlistId};
use manthan_protocol::manthan::auth::{SignupRequest, WaitlistRequest};
use manthan_protocol::manthan::me::InviteStatus;
use manthan_protocol::manthan::{Role, SignupMode, SignupSource, UserStatus};
use serde_json::json;
use uuid::Uuid;

use super::login::client_kind;
use super::{Account, DAY, Inner, MAX_DISPLAY_NAME, ip_subject, ip_text, optional};
use crate::bounded::lock;
use crate::outbox::Producer;
use crate::secrets::sha256_hex;
use crate::text::{Email, free_text};
use crate::{AuthError, RequestMeta, SignupOutcome};

const MAX_WAITLIST_MESSAGE: usize = 1000;
/// "Someone tried to sign up with this address" mails per address per day.
const NOTICES_PER_EMAIL: u32 = 3;

/// What a new account gets. Never taken from the request body (T-SIGN-04).
struct Grant {
    role: Role,
    plan: PlanRow,
    source: SignupSource,
    invite: Option<InviteRow>,
}

fn closed() -> AuthError {
    ErrorCode::SignupClosed.into()
}

fn invite_invalid(message: &'static str) -> AuthError {
    AuthError::new(ErrorCode::InviteInvalid)
        .param("invite_code")
        .message(message)
}

impl Inner {
    /// The plan that a flag names.
    pub(super) async fn flagged_plan(
        &self,
        flag: &'static str,
        name: &str,
    ) -> Result<PlanRow, AuthError> {
        let plan = optional(self.repos.plans.get_by_name(name).await)?;
        plan.ok_or_else(|| {
            tracing::error!(flag, name, "the flag names a plan that does not exist");
            ErrorCode::InternalError.into()
        })
    }

    /// The abuse checks that sign-up and the waitlist share, including one counter per IP.
    async fn may_join(
        &self,
        email: &Email,
        captcha_token: Option<&str>,
        meta: &RequestMeta,
    ) -> Result<(), AuthError> {
        let cx = EvalContext::default();
        let max = self.flags.auth_signup_per_ip_limit(&cx);
        if max > 0 {
            let window = self.flags.auth_signup_per_ip_window(&cx);
            self.attempt("signup_ip", ip_subject(meta), max, window)?;
        }
        self.check_captcha(captcha_token, meta).await?;
        let listed = |list: Vec<String>| list.iter().any(|d| d == email.domain());
        let allow = self.flags.auth_signup_email_domains_allow(&cx);
        if (!allow.is_empty() && !listed(allow))
            || listed(self.flags.auth_signup_email_domains_deny(&cx))
        {
            return Err(AuthError::new(ErrorCode::EmailDomainNotAllowed).param("email"));
        }
        Ok(())
    }

    async fn check_invite(&self, code: &str, email: &Email) -> Result<Grant, AuthError> {
        let found = self.repos.invites.find_by_hash(&sha256_hex(code)).await;
        // Only somebody who holds a real code learns why it does not work (T-SIGN-02).
        let invite =
            optional(found)?.ok_or_else(|| invite_invalid("This invite link is not valid."))?;
        match invite.status(self.now()) {
            InviteStatus::Active => {}
            InviteStatus::Expired => return Err(invite_invalid("This invite has expired.")),
            InviteStatus::UsedUp => {
                return Err(invite_invalid("This invite has already been used up."));
            }
            InviteStatus::Revoked => return Err(invite_invalid("This invite was revoked.")),
        }
        if invite
            .email_lock
            .as_ref()
            .is_some_and(|lock| *lock != email.normalized)
        {
            return Err(invite_invalid("This invite is for a different email."));
        }
        // Somebody who is not an admin any more cannot make one with an old invite (T-SIGN-04).
        if let (Role::Admin, Some(creator)) = (invite.role, invite.created_by) {
            let creator = optional(self.repos.users.get(creator).await)?;
            let still_admin = creator.is_some_and(|c| {
                c.role == Role::Admin && c.status == UserStatus::Active && c.deleted_at.is_none()
            });
            if !still_admin {
                return Err(invite_invalid("This invite was revoked."));
            }
        }
        Ok(Grant {
            role: invite.role,
            plan: self.repos.plans.get(invite.plan_id).await?,
            source: match invite.source {
                InviteSource::Waitlist => SignupSource::Waitlist,
                _ => SignupSource::Invite,
            },
            invite: Some(invite),
        })
    }

    pub(super) async fn signup(
        self: &Arc<Self>,
        req: SignupRequest,
        meta: &RequestMeta,
    ) -> Result<SignupOutcome, AuthError> {
        self.password_login_enabled()?;
        let email = Email::parse(&req.email)?;
        let display_name = req.display_name.as_deref().unwrap_or_default();
        let display_name = free_text(display_name, MAX_DISPLAY_NAME, "display_name")?;
        self.check_new_password(&req.password, "password")?;
        self.may_join(&email, req.captcha_token.as_deref(), meta)
            .await?;

        let cx = EvalContext::default();
        let mode = self.flags.auth_signup_mode(&cx);
        if mode == SignupMode::Closed {
            return Err(closed());
        }
        let mut code = req.invite_code.as_deref().map(str::trim);
        code = code.filter(|c| !c.is_empty());
        if code.is_some() && !self.flags.auth_invites_enabled(&cx) {
            if mode != SignupMode::Open {
                return Err(ErrorCode::InvitesDisabled.into());
            }
            code = None;
        }
        let grant = match (code, mode) {
            (Some(code), _) => self.check_invite(code, &email).await?,
            (None, SignupMode::Open) => {
                let name = self.flags.plans_open_signup(&cx);
                Grant {
                    role: Role::Member,
                    plan: self.flagged_plan("plans.open_signup", &name).await?,
                    source: SignupSource::Open,
                    invite: None,
                }
            }
            (None, SignupMode::Approval) => {
                self.queue_waitlist_entry(email, display_name, String::new(), meta);
                return Ok(SignupOutcome::Waitlisted);
            }
            (None, SignupMode::InviteOnly | SignupMode::Closed) => return Err(closed()),
        };
        self.create_account(req, &email, display_name, grant, meta)
            .await
    }

    async fn create_account(
        self: &Arc<Self>,
        req: SignupRequest,
        email: &Email,
        display_name: String,
        grant: Grant,
        meta: &RequestMeta,
    ) -> Result<SignupOutcome, AuthError> {
        let hide = self
            .flags
            .auth_signup_hide_existing_accounts(&EvalContext::default());
        let taken = || AuthError::new(ErrorCode::EmailTaken).param("email");
        let existing = optional(self.repos.users.get_by_email(&email.normalized).await)?;
        if existing.is_some() && !hide {
            return Err(taken()); // Saves a hash; the unique index decides.
        }
        // Hashed for a taken address too, so that the answer takes as long.
        let phc = self.hasher.hash(Secret::new(req.password)).await?;
        if let Some(owner) = existing {
            return self.signup_taken(owner, &grant, meta).await;
        }
        let now = self.now();
        let id = Uuid::now_v7();
        let new = NewUser {
            id,
            email: email.shown.clone(),
            email_normalized: email.normalized.clone(),
            display_name,
            role: grant.role,
            plan_id: grant.plan.id,
            signup_source: grant.source,
            invited_by: grant.invite.as_ref().and_then(|i| i.created_by),
            // An email lock proves nothing: the link may have leaked (T-SIGN-05).
            email_verified_at: None,
            created_at: now,
        };
        let redeem = grant.invite.as_ref().map(|i| RedeemInvite {
            invite_id: i.id,
            redemption_id: Uuid::now_v7(),
            ip: ip_text(meta),
        });

        let _user = self.user_locks.lock(id).await;
        let row = match self
            .repos
            .users
            .create(new, Some(phc.clone()), redeem)
            .await
        {
            Err(RepoError::Conflict("email")) if hide => {
                let owner = self.repos.users.get_by_email(&email.normalized).await?;
                return self.signup_taken(owner, &grant, meta).await;
            }
            Err(RepoError::Conflict("email")) => return Err(taken()),
            // Used up, revoked or expired since we looked.
            Err(RepoError::Conflict("invite")) => {
                return Err(invite_invalid("This invite is no longer valid."));
            }
            other => other?,
        };
        self.signup_recorded(&row, grant.invite.as_ref(), meta)
            .await?;
        let required = self
            .flags
            .auth_email_verification_required(&EvalContext::default());
        // Admins need a verified address whatever the flag says. With hidden accounts
        // everybody does: the mail is the only way in.
        if (required || hide || row.role == Role::Admin)
            && let Err(error) = self.mail_verification(&row).await
        {
            tracing::warn!(%error, "could not create a verification link; the user can resend it");
        }
        if hide {
            return Ok(SignupOutcome::CheckEmail);
        }

        self.repos.users.touch_login(id, now).await?;
        let known = (sha256_hex(&email.normalized), ip_subject(meta));
        lock(&self.known_ips).insert(known, now, now.0);
        let mut account = Account {
            row,
            plan: grant.plan,
        };
        account.row.last_login_at = Some(now);
        let kind = client_kind(req.token_delivery);
        let tokens = self
            .open_session(&account, kind, now, meta, now, Some(&phc))
            .await?;
        Ok(SignupOutcome::Created(tokens))
    }

    /// A sign-up for an address that has an account, while `auth.signup.hide_existing_accounts`
    /// is on: the account stays as it is, and the answer is the one a new address gets. An invite
    /// is spent as a real sign-up would spend it, so that its use count does not tell either.
    async fn signup_taken(
        self: &Arc<Self>,
        owner: UserRow,
        grant: &Grant,
        meta: &RequestMeta,
    ) -> Result<SignupOutcome, AuthError> {
        if let Some(invite) = &grant.invite {
            match self.repos.invites.spend(invite.id, self.now()).await {
                Err(RepoError::Conflict("invite")) => {
                    return Err(invite_invalid("This invite is no longer valid."));
                }
                other => other?,
            }
        }
        let invite = grant.invite.as_ref().map(|i| InviteId::from_uuid(i.id));
        self.record(
            meta,
            Actor::Anonymous,
            "user.signup_existing",
            ("user", &UserId::from_uuid(owner.id)),
            Outcome::Failure,
            json!({"source": grant.source, "invite_id": invite}),
        )
        .await?;
        self.queue_signup_notice(owner);
        Ok(SignupOutcome::CheckEmail)
    }

    /// Tells the owner, in the background and at most [`NOTICES_PER_EMAIL`] times a day, so that
    /// sign-up cannot be used to flood somebody's inbox.
    fn queue_signup_notice(self: &Arc<Self>, owner: UserRow) {
        let inner = Arc::clone(self);
        self.outbox.spawn_for(Producer::Anonymous, async move {
            if owner.status != UserStatus::Active {
                return;
            }
            let subject = sha256_hex(&owner.email_normalized);
            if inner
                .attempt("signup_notice", subject, NOTICES_PER_EMAIL, DAY)
                .is_err()
            {
                tracing::debug!("sign-up notice skipped: the address had enough today");
                return;
            }
            let (sign_in, forgot) = (inner.link("/login"), inner.link("/forgot-password"));
            let message = inner
                .letters()
                .signup_existing(&owner.email, &sign_in, &forgot);
            inner.outbox.deliver(message).await;
        });
    }

    async fn signup_recorded(
        self: &Arc<Self>,
        row: &UserRow,
        invite: Option<&InviteRow>,
        meta: &RequestMeta,
    ) -> Result<(), AuthError> {
        let (actor, user) = (Actor::User(row.id), UserId::from_uuid(row.id));
        crate::counters::signup(crate::counters::SignupMethod::Source(row.signup_source));
        self.record(
            meta,
            actor.clone(),
            "user.signup",
            ("user", &user),
            Outcome::Success,
            json!({"source": row.signup_source, "role": row.role}),
        )
        .await?;
        if let Some(invite) = invite {
            self.record(
                meta,
                actor.clone(),
                "invite.redeem",
                ("invite", &InviteId::from_uuid(invite.id)),
                Outcome::Success,
                json!({"user_id": user}),
            )
            .await?;
        }
        if row.role == Role::Admin {
            self.admin_created(actor, row, "invite", meta).await?;
        }
        Ok(())
    }

    pub(super) async fn join_waitlist(
        self: &Arc<Self>,
        req: WaitlistRequest,
        meta: &RequestMeta,
    ) -> Result<(), AuthError> {
        let cx = EvalContext::default();
        let open = match self.flags.auth_signup_mode(&cx) {
            SignupMode::Approval => true,
            SignupMode::Open => false,
            SignupMode::InviteOnly | SignupMode::Closed => self.flags.auth_waitlist_enabled(&cx),
        };
        if !open {
            return Err(AuthError::disabled("auth.waitlist.enabled"));
        }
        let email = Email::parse(&req.email)?;
        let text = |t: Option<String>, max, param| free_text(&t.unwrap_or_default(), max, param);
        let display_name = text(req.display_name, MAX_DISPLAY_NAME, "display_name")?;
        let message = text(req.message, MAX_WAITLIST_MESSAGE, "message")?;
        self.may_join(&email, req.captcha_token.as_deref(), meta)
            .await?;
        self.queue_waitlist_entry(email, display_name, message, meta);
        Ok(())
    }

    /// In the background, so that neither the answer nor its timing tells whether the address has
    /// an account or is already waiting.
    fn queue_waitlist_entry(
        self: &Arc<Self>,
        email: Email,
        display_name: String,
        message: String,
        meta: &RequestMeta,
    ) {
        let new = NewWaitlistEntry {
            id: Uuid::now_v7(),
            email: email.shown,
            email_normalized: email.normalized,
            display_name,
            message,
            ip: ip_text(meta),
            created_at: self.now(),
        };
        let (inner, meta) = (Arc::clone(self), meta.clone());
        self.outbox.spawn_for(Producer::Anonymous, async move {
            if let Err(error) = inner.add_waitlist_entry(new, &meta).await {
                tracing::warn!(%error, "could not store a waitlist entry");
            }
        });
    }

    async fn add_waitlist_entry(
        &self,
        new: NewWaitlistEntry,
        meta: &RequestMeta,
    ) -> Result<(), AuthError> {
        let account = self.repos.users.get_by_email(&new.email_normalized).await;
        if optional(account)?.is_some() {
            return Ok(());
        }
        let id = new.id;
        if self.repos.waitlist.join(new).await?.id != id {
            return Ok(()); // Already waiting.
        }
        self.record(
            meta,
            Actor::Anonymous,
            "waitlist.join",
            ("waitlist", &WaitlistId::from_uuid(id)),
            Outcome::Success,
            json!({}),
        )
        .await
    }
}
