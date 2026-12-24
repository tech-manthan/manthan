//! Password policy, reset, change and email verification.

use std::sync::Arc;
use std::time::Duration;

use manthan_config::Secret;
use manthan_db::{Actor, EmailTokenPurpose, NewEmailToken, Outcome, UserPatch, UserRow};
use manthan_flags::{EvalContext, FlagsExt as _};
use manthan_protocol::error::ErrorCode;
use manthan_protocol::ids::UserId;
use manthan_protocol::manthan::UserStatus;
use manthan_protocol::manthan::auth::{ChangePasswordRequest, ResetPasswordRequest};
use serde_json::json;
use uuid::Uuid;

use super::{DAY, Inner, ip_subject, optional, require_own_session, require_session};
use crate::outbox::Producer;
use crate::secrets::{new_token, sha256_hex};
use crate::text::Email;
use crate::{AuthError, Principal, RequestMeta, breached};

// api.md fixes the resend limits and asks for forgot limits without numbers; none has a flag.
const RESEND_PER_MINUTE: u32 = 1;
const RESEND_PER_DAY: u32 = 5;
const FORGOT_PER_IP: u32 = 20;
const FORGOT_PER_EMAIL: u32 = 5;
const HOUR: Duration = Duration::from_hours(1);
const MINUTE: Duration = Duration::from_mins(1);

impl Inner {
    /// The rules for a new password (ADR-0008). Runs before any hashing.
    pub(super) fn check_new_password(
        &self,
        password: &str,
        param: &'static str,
    ) -> Result<(), AuthError> {
        let cx = EvalContext::default();
        let short = password.chars().count() < self.flags.auth_password_min_length(&cx) as usize;
        let refused = short
            || self.is_too_long(password)
            || (self.flags.auth_password_breached_check(&cx) && breached::is_common(password));
        if refused {
            return Err(AuthError::new(ErrorCode::PasswordPolicy).param(param));
        }
        Ok(())
    }

    /// Stores a new single-use token and returns its link.
    pub(super) async fn email_link(
        &self,
        user: &UserRow,
        purpose: EmailTokenPurpose,
    ) -> Result<String, AuthError> {
        let cx = EvalContext::default();
        let (ttl, page) = match purpose {
            EmailTokenPurpose::VerifyEmail => (
                self.flags.auth_email_verification_token_ttl(&cx),
                "/verify-email",
            ),
            EmailTokenPurpose::PasswordReset => (
                self.flags.auth_password_reset_token_ttl(&cx),
                "/reset-password",
            ),
        };
        let now = self.now();
        let token = new_token();
        let row = NewEmailToken {
            id: Uuid::now_v7(),
            user_id: user.id,
            purpose,
            token_hash: sha256_hex(token.expose()),
            email: user.email_normalized.clone(),
            created_at: now,
            expires_at: now.saturating_add(ttl.max(MINUTE)),
        };
        self.repos.email_tokens.issue(row).await?;
        Ok(self.link(&format!("{page}#token={}", token.expose())))
    }

    async fn use_email_token(
        &self,
        token: &Secret<String>,
        purpose: EmailTokenPurpose,
    ) -> Result<Uuid, AuthError> {
        let invalid = || AuthError::new(ErrorCode::InvalidToken).param("token");
        let hash = sha256_hex(token.expose());
        let tokens = &self.repos.email_tokens;
        let row = optional(tokens.consume(&hash, purpose, self.now()).await)?;
        let row = row.ok_or_else(invalid)?;
        // The token proves control of the address it was sent to, not of a later one.
        if self.repos.users.get(row.user_id).await?.email_normalized != row.email {
            return Err(invalid());
        }
        Ok(row.user_id)
    }

    async fn mark_verified(&self, id: Uuid) -> Result<(), AuthError> {
        if self.repos.users.get(id).await?.email_verified_at.is_none() {
            let now = self.now();
            let patch = UserPatch {
                email_verified_at: Some(Some(now)),
                ..UserPatch::default()
            };
            self.repos.users.update(id, patch, now).await?;
        }
        self.forget_credentials(id);
        Ok(())
    }

    pub(super) async fn verify_email(
        &self,
        token: &Secret<String>,
        meta: &RequestMeta,
    ) -> Result<(), AuthError> {
        let id = self.use_email_token(token, EmailTokenPurpose::VerifyEmail);
        let id = id.await?;
        self.mark_verified(id).await?;
        self.record(
            meta,
            Actor::User(id),
            "user.email_verified",
            ("user", &UserId::from_uuid(id)),
            Outcome::Success,
            json!({}),
        )
        .await
    }

    pub(super) async fn resend_verification(&self, who: &Principal) -> Result<(), AuthError> {
        require_session(who)?;
        let row = self.repos.users.get(who.user.id).await?;
        if row.email_verified_at.is_some() {
            return Ok(());
        }
        let subject = row.id.to_string();
        self.attempt("resend_minute", subject.clone(), RESEND_PER_MINUTE, MINUTE)?;
        self.attempt("resend_day", subject, RESEND_PER_DAY, DAY)?;
        self.mail_verification(&row).await
    }

    pub(super) async fn mail_verification(&self, row: &UserRow) -> Result<(), AuthError> {
        let link = self.email_link(row, EmailTokenPurpose::VerifyEmail).await?;
        self.outbox.send(self.letters().verify(&row.email, &link));
        Ok(())
    }

    /// Everything that depends on the account happens in the background, so neither the answer nor
    /// its timing tells whether it exists.
    pub(super) fn forgot_password(
        self: &Arc<Self>,
        email: &str,
        meta: &RequestMeta,
    ) -> Result<(), AuthError> {
        self.password_login_enabled()?;
        self.attempt("forgot_ip", ip_subject(meta), FORGOT_PER_IP, HOUR)?;
        let Ok(email) = Email::parse(email) else {
            return Ok(());
        };
        let subject = sha256_hex(&email.normalized);
        self.attempt("forgot_email", subject, FORGOT_PER_EMAIL, HOUR)?;
        let inner = Arc::clone(self);
        self.outbox.spawn_for(Producer::Anonymous, async move {
            match inner.mail_reset_link(&email.normalized).await {
                Err(e) if e.code != ErrorCode::NotFound => {
                    tracing::warn!(error = %e, "could not create a password reset link");
                }
                _ => {}
            }
        });
        Ok(())
    }

    async fn mail_reset_link(&self, email: &str) -> Result<(), AuthError> {
        let row = self.repos.users.get_by_email(email).await?;
        if row.status == UserStatus::Active {
            let link = self.email_link(&row, EmailTokenPurpose::PasswordReset);
            let message = self.letters().reset(&row.email, &link.await?);
            self.outbox.deliver(message).await;
        }
        Ok(())
    }

    /// The token is spent before the password is hashed, so that requests with made-up tokens
    /// cost no hashing.
    pub(super) async fn reset_password(
        &self,
        req: ResetPasswordRequest,
        meta: &RequestMeta,
    ) -> Result<(), AuthError> {
        self.password_login_enabled()?;
        self.check_new_password(&req.new_password, "new_password")?;
        let token = Secret::new(req.token);
        let id = self.use_email_token(&token, EmailTokenPurpose::PasswordReset);
        let id = id.await?;
        let phc = self.hasher.hash(Secret::new(req.new_password)).await?;

        let _user = self.user_locks.lock(id).await;
        let now = self.now();
        let credentials = &self.repos.credentials;
        credentials
            .change_password(id, &phc, None, true, now)
            .await?;
        self.credentials_revoked(id, now).await?;
        self.mark_verified(id).await?;
        self.record(
            meta,
            Actor::User(id),
            "user.password_reset",
            ("user", &UserId::from_uuid(id)),
            Outcome::Success,
            json!({"api_keys_revoked": true}),
        )
        .await
    }

    pub(super) async fn change_password(
        &self,
        who: &Principal,
        req: ChangePasswordRequest,
        meta: &RequestMeta,
    ) -> Result<(), AuthError> {
        self.password_login_enabled()?;
        let session = require_own_session(who)?;
        self.check_new_password(&req.new_password, "new_password")?;
        let id = who.user.id;
        let current = Secret::new(req.current_password);
        let checked = self.check_current_password(id, current, meta).await?;
        let phc = self.hasher.hash(Secret::new(req.new_password)).await?;

        let _user = self.user_locks.lock(id).await;
        self.still_valid(who).await?;
        let credentials = &self.repos.credentials;
        if credentials.get_password_hash(id).await?.as_ref() != Some(&checked) {
            let error = AuthError::new(ErrorCode::InvalidCredentials);
            return Err(error.param("current_password"));
        }
        let now = self.now();
        credentials
            .change_password(id, &phc, Some(session.family), req.revoke_api_keys, now)
            .await?;
        self.credentials_revoked(id, now).await?;
        self.record(
            meta,
            who.actor(),
            "user.password_changed",
            ("user", &UserId::from_uuid(id)),
            Outcome::Success,
            json!({"api_keys_revoked": req.revoke_api_keys}),
        )
        .await
    }
}
