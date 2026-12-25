//! The second step: when it is due, the authenticator app (TOTP) and its recovery codes.

use manthan_config::Secret;
use manthan_db::{Actor, ChallengePurpose, ClientKind, Outcome, RepoError};
use manthan_flags::{EvalContext, FlagsExt as _};
use manthan_protocol::error::ErrorCode;
use manthan_protocol::ids::{ChallengeId, UserId};
use manthan_protocol::manthan::auth::TokenDelivery;
use manthan_protocol::manthan::signin::{
    MfaMethod, MfaRequired, MfaVerifyRequest, RecoveryCodes, TotpCodeRequest, TotpDisableRequest,
    TotpSetup, TotpSetupRequest,
};
use manthan_protocol::time::UnixMillis;
use serde_json::{Value, json};
use uuid::Uuid;

use super::super::login::client_kind;
use super::super::{Account, Inner, require_own_session};
use super::{challenge_gone, expires_secs, random_id, sealing_off, wrong_code};
use crate::signin::SignedIn;
use crate::{AuthError, Principal, RequestMeta, totp};

/// Wrong codes before a pending sign-in is used up.
const MFA_MAX_ATTEMPTS: u32 = 5;
/// TOTP parameters, as in the `otpauth://` URI.
const DIGITS: u8 = 6;
const PERIOD: u32 = 30;

/// What a pending second step remembers.
struct Pending {
    user: Uuid,
    method: String,
    phc: Option<String>,
    setup: bool,
    satisfied: bool,
    auth_time: UnixMillis,
}

impl Pending {
    fn from(data: &Value, user: Option<Uuid>) -> Option<Self> {
        Some(Self {
            user: user?,
            method: data["method"].as_str().unwrap_or("password").to_owned(),
            phc: data["phc"].as_str().map(str::to_owned),
            setup: data["setup"].as_bool().unwrap_or(false),
            satisfied: data["satisfied"].as_bool().unwrap_or(false),
            auth_time: UnixMillis(data["auth_time"].as_i64().unwrap_or(0)),
        })
    }
}

fn totp_context(user: Uuid) -> String {
    format!("totp:{user}")
}

impl Inner {
    fn totp_enabled(&self) -> bool {
        self.flags.auth_mfa_totp_enabled(&EvalContext::default())
    }

    /// `auth.mfa.required` for this account, or the rule of one of its organisations.
    async fn mfa_required(&self, account: &Account) -> Result<bool, AuthError> {
        if self.flags.auth_mfa_required(&account.context()) {
            return Ok(true);
        }
        let Some(orgs) = &self.signin.orgs else {
            return Ok(false);
        };
        let mine = orgs.list_for_user(account.row.id).await?;
        Ok(mine.iter().any(|(org, _)| org.require_mfa))
    }

    /// A confirmed authenticator app, while the flag is on.
    async fn has_totp(&self, user: Uuid) -> Result<bool, AuthError> {
        if !self.totp_enabled() {
            return Ok(false);
        }
        match self.repos.identity.totp(user).await {
            Ok(row) => Ok(row.confirmed_at.is_some()),
            Err(RepoError::NotFound) => Ok(false),
            Err(other) => Err(other.into()),
        }
    }

    /// Passkeys that can be the second step: the flag is on and they belong to this host.
    async fn usable_passkeys(&self, user: Uuid) -> Result<usize, AuthError> {
        if !self
            .flags
            .auth_providers_passkey_enabled(&EvalContext::default())
        {
            return Ok(0);
        }
        let rp = self.relying_party_id();
        let keys = self.repos.identity.passkeys_of(user).await?;
        Ok(keys
            .iter()
            .filter(|k| Some(&k.rp_id) == rp.as_ref())
            .count())
    }

    /// The end of every first step: tokens, or a pending second step. `method` names the step
    /// for the audit log (`password`, `passkey`, `magic_link`, `email_code`, `sso`, `ldap`).
    /// `strong` is a passkey sign-in, which is already two factors.
    pub(in crate::service) async fn first_step_done(
        &self,
        account: Account,
        kind: ClientKind,
        method: &str,
        strong: bool,
        verified_phc: Option<String>,
        meta: &RequestMeta,
    ) -> Result<SignedIn, AuthError> {
        let id = account.row.id;
        let now = self.now();
        if !strong {
            let totp = self.has_totp(id).await?;
            let passkeys = self.usable_passkeys(id).await?;
            let required = self.mfa_required(&account).await?;
            if totp || passkeys > 0 || required {
                return self
                    .second_step_due(&account, method, totp, passkeys > 0, verified_phc, meta)
                    .await
                    .map(SignedIn::SecondStep);
            }
        }
        self.signed_in(account, kind, method, now, verified_phc.as_deref(), meta)
            .await
            .map(SignedIn::Tokens)
    }

    /// Opens the session and audits the sign-in.
    pub(in crate::service) async fn signed_in(
        &self,
        mut account: Account,
        kind: ClientKind,
        method: &str,
        auth_time: UnixMillis,
        verified_phc: Option<&str>,
        meta: &RequestMeta,
    ) -> Result<crate::IssuedTokens, AuthError> {
        let id = account.row.id;
        let now = self.now();
        self.repos.users.touch_login(id, now).await?;
        account.row.last_login_at = Some(now);
        let issued = self
            .open_session(&account, kind, auth_time, meta, now, verified_phc)
            .await?;
        self.record(
            meta,
            Actor::User(id),
            "auth.login.success",
            ("user", &UserId::from_uuid(id)),
            Outcome::Success,
            json!({"client": kind.as_str(), "method": method}),
        )
        .await?;
        Ok(issued)
    }

    async fn second_step_due(
        &self,
        account: &Account,
        method: &str,
        totp: bool,
        passkey: bool,
        verified_phc: Option<String>,
        meta: &RequestMeta,
    ) -> Result<MfaRequired, AuthError> {
        let setup = !totp && !passkey;
        if setup && !self.totp_enabled() {
            // Required, but the only way to set it up is off: nobody gets in.
            tracing::warn!("a second step is required but auth.mfa.totp.enabled is off");
            return Err(AuthError::disabled("auth.mfa.totp.enabled"));
        }
        let mut methods = Vec::new();
        if totp || setup {
            methods.push(MfaMethod::Totp);
        }
        if totp {
            methods.push(MfaMethod::RecoveryCode);
        }
        if passkey {
            methods.push(MfaMethod::Passkey);
        }
        let ttl = self.flags.auth_mfa_challenge_ttl(&EvalContext::default());
        let data = json!({
            "method": method,
            "phc": verified_phc,
            "setup": setup,
            "satisfied": false,
            "auth_time": self.now().0,
        });
        let id = random_id();
        let row = self
            .new_challenge(
                id,
                ChallengePurpose::Mfa,
                None,
                Some(account.row.id),
                None,
                data,
                ttl,
                meta,
            )
            .await?;
        Ok(MfaRequired {
            status: "mfa_required".to_owned(),
            challenge_id: ChallengeId::from_uuid(id),
            methods,
            expires_at: expires_secs(row.expires_at),
            setup_required: setup,
        })
    }

    /// Finishes a pending sign-in whose second step was just passed.
    pub(in crate::service) async fn finish_second_step(
        &self,
        challenge: Uuid,
        delivery: TokenDelivery,
        meta: &RequestMeta,
    ) -> Result<SignedIn, AuthError> {
        let row = self.consume_by_id(challenge, ChallengePurpose::Mfa).await?;
        let pending = Pending::from(&row.data, row.user_id).ok_or_else(challenge_gone)?;
        let _user = self.user_locks.lock(pending.user).await;
        let account = self.account(pending.user).await?;
        if !account.is_active() {
            return Err(ErrorCode::InvalidCredentials.into());
        }
        let method = format!("{}+mfa", pending.method);
        let issued = self
            .signed_in(
                account,
                client_kind(delivery),
                &method,
                pending.auth_time,
                pending.phc.as_deref(),
                meta,
            )
            .await?;
        Ok(SignedIn::Tokens(issued))
    }

    pub(in crate::service) async fn mfa_verify(
        &self,
        req: MfaVerifyRequest,
        meta: &RequestMeta,
    ) -> Result<SignedIn, AuthError> {
        let row = self
            .live_challenge(req.challenge_id, ChallengePurpose::Mfa)
            .await?;
        let pending = Pending::from(&row.data, row.user_id).ok_or_else(challenge_gone)?;
        if pending.satisfied {
            return self
                .finish_second_step(row.id, req.token_delivery, meta)
                .await;
        }
        if pending.setup {
            // Set up first (`/auth/totp/setup` and `/auth/totp/enable` with this challenge).
            return Err(AuthError::new(ErrorCode::InvalidStateChange)
                .param("challenge_id")
                .message("Set up two-step sign-in first."));
        }
        let user = pending.user;
        let passed = match (req.code.as_deref(), req.recovery_code.as_deref()) {
            (Some(code), _) if self.has_totp(user).await? => self.check_totp(user, code).await?,
            (None, Some(code)) if self.has_totp(user).await? => {
                let hash = totp::recovery_code_hash(code);
                let ok = self
                    .repos
                    .identity
                    .use_recovery_code(user, &hash, self.now())
                    .await?;
                if ok {
                    self.record(
                        meta,
                        Actor::User(user),
                        "auth.mfa.recovery_code.use",
                        ("user", &UserId::from_uuid(user)),
                        Outcome::Success,
                        json!({}),
                    )
                    .await?;
                }
                ok
            }
            _ => false,
        };
        if !passed {
            self.wrong_answer(row.id, MFA_MAX_ATTEMPTS).await?;
            self.record(
                meta,
                Actor::User(user),
                "auth.mfa.failure",
                ("user", &UserId::from_uuid(user)),
                Outcome::Failure,
                json!({}),
            )
            .await?;
            let param = if req.code.is_some() {
                "code"
            } else {
                "recovery_code"
            };
            return Err(wrong_code(param));
        }
        self.finish_second_step(row.id, req.token_delivery, meta)
            .await
    }

    /// Checks a code against the confirmed secret and moves `last_step` past it, so that it
    /// cannot be used again.
    async fn check_totp(&self, user: Uuid, code: &str) -> Result<bool, AuthError> {
        let row = match self.repos.identity.totp(user).await {
            Ok(row) => row,
            Err(RepoError::NotFound) => return Ok(false),
            Err(other) => return Err(other.into()),
        };
        let secret = self
            .sealer()
            .open(&row.secret_sealed, &totp_context(user))
            .map_err(sealing_off)?;
        let Some(step) = totp::verify(secret.expose(), code, self.unix_secs()) else {
            return Ok(false);
        };
        if row.confirmed_at.is_none() {
            return Ok(false);
        }
        Ok(self
            .repos
            .identity
            .advance_totp_step(user, step, self.now())
            .await?)
    }

    /// The account that sets up an authenticator: the caller, or the account of a pending sign-in
    /// that must set one up first.
    async fn setup_user(
        &self,
        who: Option<&Principal>,
        challenge: Option<ChallengeId>,
    ) -> Result<(Uuid, Option<Uuid>), AuthError> {
        if let Some(who) = who {
            require_own_session(who)?;
            return Ok((who.user.id, None));
        }
        let Some(id) = challenge else {
            return Err(ErrorCode::MissingCredentials.into());
        };
        let row = self.live_challenge(id, ChallengePurpose::Mfa).await?;
        let pending = Pending::from(&row.data, row.user_id).ok_or_else(challenge_gone)?;
        if !pending.setup || pending.satisfied {
            return Err(challenge_gone());
        }
        Ok((pending.user, Some(row.id)))
    }

    pub(in crate::service) async fn totp_setup(
        &self,
        who: Option<&Principal>,
        req: TotpSetupRequest,
    ) -> Result<TotpSetup, AuthError> {
        if !self.totp_enabled() {
            return Err(AuthError::disabled("auth.mfa.totp.enabled"));
        }
        let (user, _) = self.setup_user(who, req.challenge_id).await?;
        if self.has_totp(user).await? {
            return Err(AuthError::new(ErrorCode::AlreadyExists)
                .message("An authenticator app is already set up. Turn it off first."));
        }
        let account = self.live_account(user).await?;
        let secret = totp::new_secret();
        let sealed = self
            .sealer()
            .seal(secret.expose(), &totp_context(user))
            .map_err(sealing_off)?;
        self.repos
            .identity
            .put_pending_totp(user, &sealed, self.now())
            .await?;
        let base32 = totp::base32_encode(secret.expose());
        let issuer = &self.settings.mail.brand.product_name;
        Ok(TotpSetup {
            otpauth_uri: totp::otpauth_uri(issuer, &account.row.email, &base32),
            secret: base32,
            digits: DIGITS,
            period: PERIOD,
        })
    }

    fn new_recovery_codes(&self) -> (Vec<String>, Vec<String>) {
        let n = self.flags.auth_mfa_recovery_codes(&EvalContext::default());
        let codes: Vec<String> = (0..n.clamp(1, 50))
            .map(|_| totp::new_recovery_code().into_inner())
            .collect();
        let hashes = codes.iter().map(|c| totp::recovery_code_hash(c)).collect();
        (codes, hashes)
    }

    pub(in crate::service) async fn totp_enable(
        &self,
        who: Option<&Principal>,
        req: TotpCodeRequest,
        meta: &RequestMeta,
    ) -> Result<RecoveryCodes, AuthError> {
        if !self.totp_enabled() {
            return Err(AuthError::disabled("auth.mfa.totp.enabled"));
        }
        let (user, challenge) = self.setup_user(who, req.challenge_id).await?;
        let row = match self.repos.identity.totp(user).await {
            Ok(row) if row.confirmed_at.is_none() => row,
            Ok(_) => return Err(ErrorCode::AlreadyExists.into()),
            Err(RepoError::NotFound) => {
                return Err(AuthError::new(ErrorCode::InvalidStateChange)
                    .message("Start the set-up first."));
            }
            Err(other) => return Err(other.into()),
        };
        let secret = self
            .sealer()
            .open(&row.secret_sealed, &totp_context(user))
            .map_err(sealing_off)?;
        let Some(step) = totp::verify(secret.expose(), &req.code, self.unix_secs()) else {
            if let Some(id) = challenge {
                self.wrong_answer(id, MFA_MAX_ATTEMPTS).await?;
            }
            return Err(wrong_code("code"));
        };
        let (codes, hashes) = self.new_recovery_codes();
        self.repos
            .identity
            .confirm_totp(user, step, hashes, self.now())
            .await?;
        if let Some(id) = challenge {
            let live = self.repos.identity.challenge(id, self.now()).await?;
            let mut data = live.data;
            data["satisfied"] = Value::Bool(true);
            self.repos
                .identity
                .set_challenge_data(id, data, self.now())
                .await?;
        }
        self.record(
            meta,
            Actor::User(user),
            "auth.mfa.totp.enable",
            ("user", &UserId::from_uuid(user)),
            Outcome::Success,
            json!({}),
        )
        .await?;
        Ok(RecoveryCodes { codes })
    }

    pub(in crate::service) async fn totp_disable(
        &self,
        who: &Principal,
        req: TotpDisableRequest,
        meta: &RequestMeta,
    ) -> Result<(), AuthError> {
        require_own_session(who)?;
        let user = who.user.id;
        let account = self.live_account(user).await?;
        let passed = match (req.code.as_deref(), req.current_password) {
            (Some(code), _) => self.check_totp(user, code).await?,
            (None, Some(password)) => {
                self.check_current_password(user, Secret::new(password), meta)
                    .await?;
                true
            }
            (None, None) => false,
        };
        if !passed {
            return Err(wrong_code("code"));
        }
        if self.mfa_required(&account).await? && self.usable_passkeys(user).await? == 0 {
            return Err(AuthError::new(ErrorCode::InvalidStateChange)
                .message("Two-step sign-in is required for this account."));
        }
        match self.repos.identity.delete_totp(user).await {
            Ok(()) | Err(RepoError::NotFound) => {}
            Err(other) => return Err(other.into()),
        }
        self.record(
            meta,
            Actor::User(user),
            "auth.mfa.totp.disable",
            ("user", &UserId::from_uuid(user)),
            Outcome::Success,
            json!({}),
        )
        .await
    }

    pub(in crate::service) async fn regenerate_recovery_codes(
        &self,
        who: &Principal,
        req: TotpCodeRequest,
        meta: &RequestMeta,
    ) -> Result<RecoveryCodes, AuthError> {
        require_own_session(who)?;
        let user = who.user.id;
        if !self.has_totp(user).await? || !self.check_totp(user, &req.code).await? {
            return Err(wrong_code("code"));
        }
        let (codes, hashes) = self.new_recovery_codes();
        self.repos
            .identity
            .replace_recovery_codes(user, hashes, self.now())
            .await?;
        self.record(
            meta,
            Actor::User(user),
            "auth.mfa.recovery_codes.regenerate",
            ("user", &UserId::from_uuid(user)),
            Outcome::Success,
            json!({}),
        )
        .await?;
        Ok(RecoveryCodes { codes })
    }
}
