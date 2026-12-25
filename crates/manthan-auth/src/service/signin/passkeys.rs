//! Passkeys (WebAuthn): register, sign in (alone or as the second step), list, rename, remove.
//! The relying party is the host of `public_url`; passkeys made for an earlier host are shown as
//! outdated and refused at sign-in.

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use manthan_db::{Actor, ChallengePurpose, Outcome, PasskeyRow, RepoError};
use manthan_flags::{EvalContext, FlagsExt as _};
use manthan_protocol::error::ErrorCode;
use manthan_protocol::ids::{ChallengeId, PasskeyId};
use manthan_protocol::manthan::signin::{
    Passkey, PasskeyLoginFinish, PasskeyLoginStart, PasskeyOptions, PasskeyRegisterFinish,
    RenamePasskey,
};
use rand::Rng as _;
use serde_json::json;
use uuid::Uuid;

use super::super::login::client_kind;
use super::super::{Inner, require_own_session};
use super::{challenge_gone, random_id};
use crate::signin::SignedIn;
use crate::text::free_text;
use crate::webauthn::{self, KnownCredential, RelyingParty, StoredCredential};
use crate::{AuthError, Principal, RequestMeta};

const MAX_PASSKEY_NAME: usize = 64;
const MAX_PASSKEYS: usize = 20;

fn new_challenge_bytes() -> [u8; 32] {
    let mut bytes = [0u8; 32];
    rand::rng().fill_bytes(&mut bytes);
    bytes
}

fn passkey_refused(message: &'static str) -> AuthError {
    AuthError::new(ErrorCode::InvalidCredentials)
        .param("credential")
        .message(message)
}

impl Inner {
    /// The host of `public_url`.
    pub(super) fn relying_party_id(&self) -> Option<String> {
        self.settings.public_url.host_str().map(str::to_owned)
    }

    fn relying_party(&self) -> Result<RelyingParty, AuthError> {
        RelyingParty::from_url(
            &self.settings.public_url,
            &self.settings.mail.brand.product_name,
        )
        .ok_or_else(|| ErrorCode::InternalError.into())
    }

    fn passkeys_on(&self) -> Result<(), AuthError> {
        if self
            .flags
            .auth_providers_passkey_enabled(&EvalContext::default())
        {
            Ok(())
        } else {
            Err(AuthError::disabled("auth.providers.passkey.enabled"))
        }
    }

    fn passkey_view(&self, row: &PasskeyRow) -> Passkey {
        Passkey {
            id: PasskeyId::from_uuid(row.id),
            object: "passkey".to_owned(),
            name: row.name.clone(),
            backup_eligible: row.backup_eligible,
            transports: row.transports.clone(),
            created_at: row.created_at.as_secs(),
            last_used_at: row
                .last_used_at
                .map(manthan_protocol::time::UnixMillis::as_secs),
            outdated: Some(&row.rp_id) != self.relying_party_id().as_ref(),
        }
    }

    /// This host's passkeys of `user`, to exclude or allow.
    async fn known_credentials(&self, user: Uuid) -> Result<Vec<KnownCredential>, AuthError> {
        let rp = self.relying_party_id();
        let rows = self.repos.identity.passkeys_of(user).await?;
        Ok(rows
            .into_iter()
            .filter(|r| Some(&r.rp_id) == rp.as_ref())
            .map(|r| KnownCredential {
                id: r.credential_id,
                transports: r.transports,
            })
            .collect())
    }

    fn challenge_ttl(&self) -> std::time::Duration {
        self.flags.auth_mfa_challenge_ttl(&EvalContext::default())
    }

    pub(in crate::service) async fn passkey_register_start(
        &self,
        who: &Principal,
        meta: &RequestMeta,
    ) -> Result<PasskeyOptions, AuthError> {
        self.passkeys_on()?;
        require_own_session(who)?;
        let user = who.user.id;
        let account = self.live_account(user).await?;
        let exclude = self.known_credentials(user).await?;
        if self.repos.identity.passkeys_of(user).await?.len() >= MAX_PASSKEYS {
            return Err(AuthError::new(ErrorCode::InvalidStateChange)
                .message("This account has the most passkeys allowed. Remove one first."));
        }
        let challenge = new_challenge_bytes();
        let id = random_id();
        let data = json!({"challenge": URL_SAFE_NO_PAD.encode(challenge)});
        let ttl = self.challenge_ttl();
        self.new_challenge(
            id,
            ChallengePurpose::PasskeyRegister,
            None,
            Some(user),
            None,
            data,
            ttl,
            meta,
        )
        .await?;
        let options = webauthn::creation_options(
            &self.relying_party()?,
            &challenge,
            user.as_bytes(),
            &account.row.email,
            &account.row.display_name,
            &exclude,
        );
        Ok(PasskeyOptions {
            challenge_id: ChallengeId::from_uuid(id),
            public_key: options,
        })
    }

    pub(in crate::service) async fn passkey_register_finish(
        &self,
        who: &Principal,
        req: PasskeyRegisterFinish,
        meta: &RequestMeta,
    ) -> Result<Passkey, AuthError> {
        self.passkeys_on()?;
        require_own_session(who)?;
        let user = who.user.id;
        let name = free_text(
            req.name.as_deref().unwrap_or_default(),
            MAX_PASSKEY_NAME,
            "name",
        )?;
        let name = if name.is_empty() {
            "Passkey".to_owned()
        } else {
            name
        };
        let row = self
            .live_challenge(req.challenge_id, ChallengePurpose::PasskeyRegister)
            .await?;
        if row.user_id != Some(user) {
            return Err(challenge_gone());
        }
        let row = self
            .consume_by_id(row.id, ChallengePurpose::PasskeyRegister)
            .await?;
        let challenge = row.data["challenge"]
            .as_str()
            .and_then(|c| URL_SAFE_NO_PAD.decode(c).ok())
            .ok_or_else(challenge_gone)?;
        let rp = self.relying_party()?;
        let new = webauthn::verify_registration(&req.credential, &challenge, &rp).map_err(|e| {
            tracing::info!(check = e.0, "a passkey registration failed");
            AuthError::new(ErrorCode::InvalidBody)
                .param("credential")
                .message("The passkey could not be checked. Try again.")
        })?;
        let now = self.now();
        let passkey = PasskeyRow {
            id: Uuid::now_v7(),
            user_id: user,
            credential_id: new.credential_id,
            public_key: new.public_key,
            sign_count: new.sign_count,
            rp_id: rp.id,
            name,
            aaguid: new.aaguid,
            transports: new.transports,
            backup_eligible: new.backup_eligible,
            created_at: now,
            last_used_at: None,
        };
        let saved = match self.repos.identity.add_passkey(passkey).await {
            Err(RepoError::Conflict(_)) => {
                return Err(AuthError::new(ErrorCode::AlreadyExists).param("credential"));
            }
            other => other?,
        };
        self.record(
            meta,
            Actor::User(user),
            "auth.passkey.add",
            ("passkey", &PasskeyId::from_uuid(saved.id)),
            Outcome::Success,
            json!({"backup_eligible": saved.backup_eligible}),
        )
        .await?;
        Ok(self.passkey_view(&saved))
    }

    pub(in crate::service) async fn passkey_login_start(
        &self,
        req: PasskeyLoginStart,
        meta: &RequestMeta,
    ) -> Result<PasskeyOptions, AuthError> {
        self.passkeys_on()?;
        // The email is not used to pick credentials: that would tell who has an account. The
        // browser offers its discoverable passkeys instead.
        let (user, mfa) = match req.mfa_challenge_id {
            Some(id) => {
                let row = self.live_challenge(id, ChallengePurpose::Mfa).await?;
                let user = row.user_id.ok_or_else(challenge_gone)?;
                (Some(user), Some(row.id))
            }
            None => (None, None),
        };
        let allow = match user {
            Some(user) => self.known_credentials(user).await?,
            None => Vec::new(),
        };
        let challenge = new_challenge_bytes();
        let id = random_id();
        let data = json!({
            "challenge": URL_SAFE_NO_PAD.encode(challenge),
            "mfa": mfa.map(|m| m.to_string()),
        });
        let ttl = self.challenge_ttl();
        self.new_challenge(
            id,
            ChallengePurpose::PasskeyLogin,
            None,
            user,
            None,
            data,
            ttl,
            meta,
        )
        .await?;
        Ok(PasskeyOptions {
            challenge_id: ChallengeId::from_uuid(id),
            public_key: webauthn::request_options(&self.relying_party()?, &challenge, &allow),
        })
    }

    pub(in crate::service) async fn passkey_login_finish(
        &self,
        req: PasskeyLoginFinish,
        meta: &RequestMeta,
    ) -> Result<SignedIn, AuthError> {
        self.passkeys_on()?;
        let row = self
            .consume_by_id(req.challenge_id.uuid(), ChallengePurpose::PasskeyLogin)
            .await?;
        let challenge = row.data["challenge"]
            .as_str()
            .and_then(|c| URL_SAFE_NO_PAD.decode(c).ok())
            .ok_or_else(challenge_gone)?;
        let refused = || passkey_refused("This passkey cannot sign in here.");
        let credential_id = webauthn::assertion_credential_id(&req.credential)
            .map_err(|_| passkey_refused("The passkey answer is not readable."))?;
        let stored = match self
            .repos
            .identity
            .passkey_by_credential(&credential_id)
            .await
        {
            Err(RepoError::NotFound) => return Err(refused()),
            other => other?,
        };
        if row.user_id.is_some_and(|u| u != stored.user_id) {
            return Err(refused());
        }
        let rp = self.relying_party()?;
        if stored.rp_id != rp.id {
            return Err(passkey_refused(
                "This passkey was made for another address of this server. Sign in another way \
                 and add a new passkey.",
            ));
        }
        let key = StoredCredential {
            public_key: &stored.public_key,
            sign_count: stored.sign_count,
        };
        let assertion = webauthn::verify_assertion(&req.credential, &challenge, &rp, &key)
            .map_err(|e| {
                tracing::info!(check = e.0, "a passkey sign-in failed");
                refused()
            })?;
        if assertion
            .user_handle
            .as_deref()
            .is_some_and(|h| h != stored.user_id.as_bytes())
        {
            return Err(refused());
        }
        match self
            .repos
            .identity
            .use_passkey(stored.id, assertion.sign_count, self.now())
            .await
        {
            Err(RepoError::Conflict(_)) => {
                tracing::warn!("a passkey's sign counter went backwards: it may be cloned");
                return Err(refused());
            }
            other => other?,
        }
        if let Some(mfa) = row.data["mfa"]
            .as_str()
            .and_then(|m| m.parse::<Uuid>().ok())
        {
            return self.finish_second_step(mfa, req.token_delivery, meta).await;
        }
        let _user = self.user_locks.lock(stored.user_id).await;
        let account = self.account(stored.user_id).await?;
        if !account.is_active() {
            return Err(refused());
        }
        let kind = client_kind(req.token_delivery);
        self.first_step_done(account, kind, "passkey", true, None, meta)
            .await
    }

    pub(in crate::service) async fn passkeys(
        &self,
        who: &Principal,
    ) -> Result<Vec<Passkey>, AuthError> {
        require_own_session(who)?;
        let rows = self.repos.identity.passkeys_of(who.user.id).await?;
        Ok(rows.iter().map(|r| self.passkey_view(r)).collect())
    }

    pub(in crate::service) async fn rename_passkey(
        &self,
        who: &Principal,
        id: PasskeyId,
        req: RenamePasskey,
    ) -> Result<Passkey, AuthError> {
        require_own_session(who)?;
        let name = free_text(&req.name, MAX_PASSKEY_NAME, "name")?;
        if name.is_empty() {
            return Err(AuthError::new(ErrorCode::InvalidBody).param("name"));
        }
        let user = who.user.id;
        self.repos
            .identity
            .rename_passkey(user, id.uuid(), &name)
            .await?;
        let rows = self.repos.identity.passkeys_of(user).await?;
        let row = rows
            .iter()
            .find(|r| r.id == id.uuid())
            .ok_or(ErrorCode::NotFound)?;
        Ok(self.passkey_view(row))
    }

    pub(in crate::service) async fn delete_passkey(
        &self,
        who: &Principal,
        id: PasskeyId,
        meta: &RequestMeta,
    ) -> Result<(), AuthError> {
        require_own_session(who)?;
        let user = who.user.id;
        match self.repos.identity.delete_passkey(user, id.uuid()).await {
            Err(RepoError::Conflict(_)) => return Err(ErrorCode::LastSignInMethod.into()),
            other => other?,
        }
        self.record(
            meta,
            Actor::User(user),
            "auth.passkey.remove",
            ("passkey", &id),
            Outcome::Success,
            json!({}),
        )
        .await
    }
}
