//! The sign-in methods beyond the password ([`crate::SignIn`]). Every flow keeps its state in an
//! `auth_challenges` row and ends in [`Inner::first_step_done`], which opens the session or asks
//! for the second step.

mod admin;
mod email_login;
mod external;
mod mfa;
mod passkeys;
mod traits;

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use manthan_config::Secret;
use manthan_db::{
    AuthChallengeRow, ChallengePurpose, IdpKind, IdpPreset, NewAuthChallenge, OrgRepo, RepoError,
};
use manthan_flags::{EvalContext, FlagsExt as _};
use manthan_protocol::error::ErrorCode;
use manthan_protocol::ids::ChallengeId;
use manthan_protocol::manthan::signin::{ProviderKind, ProviderPreset};
use manthan_protocol::time::UnixMillis;
use rand::Rng as _;
use serde_json::Value;
use uuid::Uuid;

use super::{Inner, ip_text};
use crate::identity::{SealError, SecretSealer};
use crate::secrets::sha256_hex;
use crate::signin::{ProviderFactory, SignInDeps};
use crate::{AuthError, RequestMeta};

/// The sign-in parts of [`Inner`].
pub(super) struct SignInState {
    sealer: Arc<dyn SecretSealer>,
    orgs: Option<Arc<dyn OrgRepo>>,
    providers: Arc<dyn ProviderFactory>,
    config_secrets: BTreeMap<String, Secret<String>>,
}

impl SignInState {
    pub(super) fn new(deps: SignInDeps) -> Self {
        Self {
            sealer: deps.sealer,
            orgs: deps.orgs,
            providers: deps.providers,
            config_secrets: deps.config_secrets,
        }
    }
}

/// A UUIDv7 (as every public id) whose 74 non-time bits are all random: challenge ids are
/// handed to clients and must not be guessable.
fn random_id() -> Uuid {
    let mut bytes = [0u8; 10];
    rand::rng().fill_bytes(&mut bytes);
    let millis = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX));
    uuid::Builder::from_unix_timestamp_millis(millis, &bytes).into_uuid()
}

/// `token_hash` of a challenge that is addressed by its id.
fn id_hash(id: Uuid) -> String {
    sha256_hex(&id.to_string())
}

/// `secrets.sealing_key` is missing: what needs it stays off.
#[allow(clippy::needless_pass_by_value)] // Used as `map_err(sealing_off)`.
fn sealing_off(error: SealError) -> AuthError {
    match error {
        SealError::NoKey => AuthError::new(ErrorCode::FeatureDisabled)
            .param("secrets.sealing_key")
            .message("This needs a secret sealing key in the server configuration."),
        SealError::Invalid => {
            tracing::error!("a sealed value does not open: wrong key or tampered row");
            ErrorCode::InternalError.into()
        }
    }
}

/// An unknown, used or expired challenge.
fn challenge_gone() -> AuthError {
    AuthError::new(ErrorCode::InvalidToken)
        .param("challenge_id")
        .message("This sign-in has expired or was already used. Start again.")
}

fn wrong_code(param: &'static str) -> AuthError {
    AuthError::new(ErrorCode::InvalidCredentials).param(param)
}

/// Wire kind of a stored kind.
pub(crate) const fn provider_kind(kind: IdpKind) -> ProviderKind {
    match kind {
        IdpKind::Oidc => ProviderKind::Oidc,
        IdpKind::OAuth => ProviderKind::Oauth,
        IdpKind::Saml => ProviderKind::Saml,
        IdpKind::Ldap => ProviderKind::Ldap,
    }
}

/// Stored kind of a wire kind.
pub(crate) const fn idp_kind(kind: ProviderKind) -> IdpKind {
    match kind {
        ProviderKind::Oidc => IdpKind::Oidc,
        ProviderKind::Oauth => IdpKind::OAuth,
        ProviderKind::Saml => IdpKind::Saml,
        ProviderKind::Ldap => IdpKind::Ldap,
    }
}

/// Wire preset of a stored preset.
pub(crate) const fn provider_preset(preset: IdpPreset) -> ProviderPreset {
    match preset {
        IdpPreset::Google => ProviderPreset::Google,
        IdpPreset::GitHub => ProviderPreset::Github,
        IdpPreset::Microsoft => ProviderPreset::Microsoft,
        IdpPreset::Apple => ProviderPreset::Apple,
        IdpPreset::GitLab => ProviderPreset::Gitlab,
        IdpPreset::Keycloak => ProviderPreset::Keycloak,
        IdpPreset::Zitadel => ProviderPreset::Zitadel,
        IdpPreset::Authentik => ProviderPreset::Authentik,
        IdpPreset::Entra => ProviderPreset::Entra,
    }
}

/// Stored preset of a wire preset.
pub(crate) const fn idp_preset(preset: ProviderPreset) -> IdpPreset {
    match preset {
        ProviderPreset::Google => IdpPreset::Google,
        ProviderPreset::Github => IdpPreset::GitHub,
        ProviderPreset::Microsoft => IdpPreset::Microsoft,
        ProviderPreset::Apple => IdpPreset::Apple,
        ProviderPreset::Gitlab => IdpPreset::GitLab,
        ProviderPreset::Keycloak => IdpPreset::Keycloak,
        ProviderPreset::Zitadel => IdpPreset::Zitadel,
        ProviderPreset::Authentik => IdpPreset::Authentik,
        ProviderPreset::Entra => IdpPreset::Entra,
    }
}

/// The flag that switches a provider's kind of sign-in on: the social presets, other OIDC
/// issuers, SAML, LDAP.
pub(crate) const fn method_flag(kind: IdpKind, preset: Option<IdpPreset>) -> &'static str {
    match (kind, preset) {
        (IdpKind::Ldap, _) => "auth.providers.ldap.enabled",
        (IdpKind::Saml, _) => "auth.providers.saml.enabled",
        (IdpKind::OAuth, _)
        | (
            IdpKind::Oidc,
            Some(
                IdpPreset::Google
                | IdpPreset::GitHub
                | IdpPreset::Microsoft
                | IdpPreset::Apple
                | IdpPreset::GitLab,
            ),
        ) => "auth.providers.social.enabled",
        (IdpKind::Oidc, _) => "auth.providers.oidc.enabled",
    }
}

impl Inner {
    fn sealer(&self) -> &dyn SecretSealer {
        &*self.signin.sealer
    }

    /// Whether the flag of `method_flag` is on.
    fn method_enabled(&self, flag: &str) -> bool {
        let cx = EvalContext::default();
        match flag {
            "auth.providers.ldap.enabled" => self.flags.auth_providers_ldap_enabled(&cx),
            "auth.providers.saml.enabled" => self.flags.auth_providers_saml_enabled(&cx),
            "auth.providers.social.enabled" => self.flags.auth_providers_social_enabled(&cx),
            "auth.providers.oidc.enabled" => self.flags.auth_providers_oidc_enabled(&cx),
            _ => false,
        }
    }

    /// Stores a challenge. `token_hash` defaults to the hash of its id.
    #[allow(clippy::too_many_arguments)]
    async fn new_challenge(
        &self,
        id: Uuid,
        purpose: ChallengePurpose,
        token_hash: Option<String>,
        user_id: Option<Uuid>,
        email: Option<String>,
        data: Value,
        ttl: Duration,
        meta: &RequestMeta,
    ) -> Result<AuthChallengeRow, AuthError> {
        let now = self.now();
        let new = NewAuthChallenge {
            id,
            purpose,
            token_hash: token_hash.unwrap_or_else(|| id_hash(id)),
            user_id,
            email_normalized: email,
            data,
            ip: ip_text(meta),
            created_at: now,
            expires_at: now.saturating_add(ttl),
        };
        Ok(self.repos.identity.create_challenge(new).await?)
    }

    /// A live challenge of `purpose`, by id.
    async fn live_challenge(
        &self,
        id: ChallengeId,
        purpose: ChallengePurpose,
    ) -> Result<AuthChallengeRow, AuthError> {
        match self.repos.identity.challenge(id.uuid(), self.now()).await {
            Ok(row) if row.purpose == purpose => Ok(row),
            Ok(_) | Err(RepoError::NotFound) => Err(challenge_gone()),
            Err(other) => Err(other.into()),
        }
    }

    /// Uses up a challenge that is addressed by its id.
    async fn consume_by_id(
        &self,
        id: Uuid,
        purpose: ChallengePurpose,
    ) -> Result<AuthChallengeRow, AuthError> {
        let consumed = self
            .repos
            .identity
            .consume_challenge(purpose, &id_hash(id), self.now())
            .await;
        match consumed {
            Err(RepoError::NotFound) => Err(challenge_gone()),
            other => Ok(other?),
        }
    }

    /// Counts a wrong answer; at `max` the challenge is used up.
    async fn wrong_answer(&self, id: Uuid, max: u32) -> Result<(), AuthError> {
        match self
            .repos
            .identity
            .fail_challenge(id, max, self.now())
            .await
        {
            Ok(_) | Err(RepoError::NotFound) => Ok(()),
            Err(other) => Err(other.into()),
        }
    }

    fn unix_secs(&self) -> u64 {
        u64::try_from(self.now().as_secs()).unwrap_or(0)
    }
}

/// `expires_at` of a challenge, in Unix seconds.
fn expires_secs(at: UnixMillis) -> i64 {
    at.as_secs()
}
