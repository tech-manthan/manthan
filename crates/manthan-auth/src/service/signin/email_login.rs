//! Sign-in by email: a one-time link or a six-digit code. The start always answers the same,
//! whether or not the address has an account.

use std::time::Duration;

use manthan_db::{ChallengePurpose, RepoError};
use manthan_flags::{EvalContext, FlagsExt as _};
use manthan_protocol::error::ErrorCode;
use manthan_protocol::ids::ChallengeId;
use manthan_protocol::manthan::signin::{
    EmailLoginFinish, EmailLoginMethod, EmailLoginStart, EmailLoginStarted,
};
use rand::RngExt as _;
use serde_json::json;

use super::super::login::client_kind;
use super::super::{Inner, ip_subject, optional};
use super::{challenge_gone, random_id, wrong_code};
use crate::secrets::{new_token, sha256_hex};
use crate::signin::SignedIn;
use crate::text::Email;
use crate::{AuthError, RequestMeta};

/// Starts per client address and hour, over all addresses.
const STARTS_PER_IP_PER_HOUR: u32 = 30;
const HOUR: Duration = Duration::from_hours(1);

fn code_hash(challenge: uuid::Uuid, code: &str) -> String {
    sha256_hex(&format!("{challenge}:{code}"))
}

impl Inner {
    fn email_method_on(&self, method: EmailLoginMethod) -> Result<(), AuthError> {
        let cx = EvalContext::default();
        match method {
            EmailLoginMethod::Link if self.flags.auth_providers_magic_link_enabled(&cx) => Ok(()),
            EmailLoginMethod::Code if self.flags.auth_providers_email_code_enabled(&cx) => Ok(()),
            EmailLoginMethod::Link => Err(AuthError::disabled("auth.providers.magic_link.enabled")),
            EmailLoginMethod::Code => Err(AuthError::disabled("auth.providers.email_code.enabled")),
        }
    }

    pub(in crate::service) async fn email_login_start(
        &self,
        req: EmailLoginStart,
        meta: &RequestMeta,
    ) -> Result<EmailLoginStarted, AuthError> {
        self.email_method_on(req.method)?;
        let email = Email::parse(&req.email)?;
        let cx = EvalContext::default();
        self.attempt(
            "email_login_ip",
            ip_subject(meta),
            STARTS_PER_IP_PER_HOUR,
            HOUR,
        )?;
        let per_address = self
            .flags
            .auth_providers_email_login_per_address_per_hour(&cx);
        self.attempt(
            "email_login_address",
            sha256_hex(&email.normalized),
            per_address.max(1),
            HOUR,
        )?;
        self.check_captcha(req.captcha_token.as_deref(), meta)
            .await?;

        let row = optional(self.repos.users.get_by_email(&email.normalized).await)?;
        let account = match row {
            Some(row) => Some(self.account(row.id).await?).filter(super::super::Account::is_active),
            None => None,
        };
        let ttl = self.flags.auth_providers_email_login_ttl(&cx);
        let minutes = (ttl.as_secs() / 60).max(1);
        let id = random_id();
        let user = account.as_ref().map(|a| a.row.id);
        let normalized = Some(email.normalized.clone());
        let started = match req.method {
            EmailLoginMethod::Link => {
                let token = new_token();
                let hash = sha256_hex(token.expose());
                let purpose = ChallengePurpose::MagicLink;
                // Only real accounts get a row and a mail; the answer is the same.
                if let Some(account) = &account {
                    self.new_challenge(
                        id,
                        purpose,
                        Some(hash),
                        user,
                        normalized,
                        json!({}),
                        ttl,
                        meta,
                    )
                    .await?;
                    let link = self.link(&format!("/login/email#token={}", token.expose()));
                    let mail = self
                        .letters()
                        .sign_in_link(&account.row.email, &link, minutes);
                    self.outbox.send(mail);
                }
                EmailLoginStarted {
                    status: "sent".to_owned(),
                    challenge_id: None,
                }
            }
            EmailLoginMethod::Code => {
                let code = format!("{:06}", rand::rng().random_range(0..1_000_000u32));
                let hash = code_hash(id, &code);
                // Unknown addresses get a challenge too, so that the answer looks the same; it
                // can never be finished.
                self.new_challenge(
                    id,
                    ChallengePurpose::EmailCode,
                    Some(hash),
                    user,
                    normalized,
                    json!({}),
                    ttl,
                    meta,
                )
                .await?;
                if let Some(account) = &account {
                    let mail = self
                        .letters()
                        .sign_in_code(&account.row.email, &code, minutes);
                    self.outbox.send(mail);
                }
                EmailLoginStarted {
                    status: "sent".to_owned(),
                    challenge_id: Some(ChallengeId::from_uuid(id)),
                }
            }
        };
        Ok(started)
    }

    pub(in crate::service) async fn email_login_finish(
        &self,
        req: EmailLoginFinish,
        meta: &RequestMeta,
    ) -> Result<SignedIn, AuthError> {
        let now = self.now();
        let (row, method) = match (&req.token, req.challenge_id, &req.code) {
            (Some(token), _, _) => {
                self.email_method_on(EmailLoginMethod::Link)?;
                let consumed = self
                    .repos
                    .identity
                    .consume_challenge(ChallengePurpose::MagicLink, &sha256_hex(token), now)
                    .await;
                match consumed {
                    Err(RepoError::NotFound) => {
                        return Err(AuthError::new(ErrorCode::InvalidToken).param("token"));
                    }
                    other => (other?, "magic_link"),
                }
            }
            (None, Some(id), Some(code)) => {
                self.email_method_on(EmailLoginMethod::Code)?;
                let live = self.live_challenge(id, ChallengePurpose::EmailCode).await?;
                let hash = code_hash(live.id, code.trim());
                let consumed = self
                    .repos
                    .identity
                    .consume_challenge(ChallengePurpose::EmailCode, &hash, now)
                    .await;
                match consumed {
                    Err(RepoError::NotFound) => {
                        let max = self
                            .flags
                            .auth_providers_email_code_max_attempts(&EvalContext::default());
                        self.wrong_answer(live.id, max.max(1)).await?;
                        return Err(wrong_code("code"));
                    }
                    other => (other?, "email_code"),
                }
            }
            _ => {
                return Err(AuthError::new(ErrorCode::InvalidBody)
                    .message("Send the token from the link, or the challenge id and the code."));
            }
        };
        let Some(user) = row.user_id else {
            return Err(if method == "email_code" {
                wrong_code("code")
            } else {
                challenge_gone()
            });
        };
        let _lock = self.user_locks.lock(user).await;
        let account = self.account(user).await?;
        if !account.is_active() {
            return Err(ErrorCode::InvalidCredentials.into());
        }
        let kind = client_kind(req.token_delivery);
        self.first_step_done(account, kind, method, false, None, meta)
            .await
    }
}
