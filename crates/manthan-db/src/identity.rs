//! Sign-in methods beyond the password (`docs/specs/server-v1.md` § Sign-in methods, ADR-0021):
//! identity providers, linked external identities, passkeys, TOTP, recovery codes and short-lived
//! sign-in challenges. Rows and [`IdentityRepo`].
//!
//! Secrets are never stored in clear: tokens and codes as SHA-256 hex, provider secrets and TOTP
//! keys as the output of the server's secret sealer (`*_sealed`).

#![allow(missing_docs)]

use async_trait::async_trait;
use manthan_protocol::time::UnixMillis;
use serde_json::Value;
use uuid::Uuid;

use crate::repo::RepoError;

text_enum! {
    /// `identity_providers.kind`: the protocol spoken.
    IdpKind { Oidc => "oidc", OAuth => "oauth", Saml => "saml", Ldap => "ldap" }
}
text_enum! {
    /// `identity_providers.preset`: known providers with built-in endpoints and claim mapping.
    IdpPreset {
        Google => "google", GitHub => "github", Microsoft => "microsoft", Apple => "apple",
        GitLab => "gitlab", Keycloak => "keycloak", Zitadel => "zitadel",
        Authentik => "authentik", Entra => "entra",
    }
}
text_enum! {
    /// `identity_providers.source`, like `models.source`.
    IdpSource { Config => "config", Admin => "admin" }
}
text_enum! {
    /// `auth_challenges.purpose`.
    ChallengePurpose {
        MagicLink => "magic_link", EmailCode => "email_code", Mfa => "mfa",
        PasskeyRegister => "passkey_register", PasskeyLogin => "passkey_login", Sso => "sso",
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct IdentityProviderRow {
    pub id: Uuid,
    pub slug: String,
    pub kind: IdpKind,
    pub preset: Option<IdpPreset>,
    pub display_name: String,
    pub org_id: Option<Uuid>,
    pub source: IdpSource,
    pub enabled: bool,
    /// Non-secret settings (server-v1.md § Provider settings).
    pub settings: Value,
    pub secret_sealed: Option<String>,
    pub jit_provisioning: bool,
    pub created_at: UnixMillis,
    pub updated_at: UnixMillis,
    pub deleted_at: Option<UnixMillis>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct NewIdentityProvider {
    pub id: Uuid,
    pub slug: String,
    pub kind: IdpKind,
    pub preset: Option<IdpPreset>,
    pub display_name: String,
    pub org_id: Option<Uuid>,
    pub source: IdpSource,
    pub enabled: bool,
    pub settings: Value,
    pub secret_sealed: Option<String>,
    pub jit_provisioning: bool,
    pub created_at: UnixMillis,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct IdentityProviderPatch {
    pub display_name: Option<String>,
    pub enabled: Option<bool>,
    pub settings: Option<Value>,
    pub secret_sealed: Option<Option<String>>,
    pub jit_provisioning: Option<bool>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UserIdentityRow {
    pub id: Uuid,
    pub user_id: Uuid,
    pub provider_id: Uuid,
    pub subject: String,
    pub email: String,
    pub email_verified: bool,
    pub groups: Vec<String>,
    pub created_at: UnixMillis,
    pub last_login_at: Option<UnixMillis>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PasskeyRow {
    pub id: Uuid,
    pub user_id: Uuid,
    pub credential_id: String,
    pub public_key: String,
    pub sign_count: u32,
    pub rp_id: String,
    pub name: String,
    pub aaguid: String,
    pub transports: Vec<String>,
    pub backup_eligible: bool,
    pub created_at: UnixMillis,
    pub last_used_at: Option<UnixMillis>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TotpRow {
    pub user_id: Uuid,
    pub secret_sealed: String,
    pub confirmed_at: Option<UnixMillis>,
    pub last_step: u64,
    pub created_at: UnixMillis,
    pub updated_at: UnixMillis,
}

#[derive(Clone, Debug, PartialEq)]
pub struct AuthChallengeRow {
    pub id: Uuid,
    pub purpose: ChallengePurpose,
    pub token_hash: String,
    pub user_id: Option<Uuid>,
    pub email_normalized: Option<String>,
    pub data: Value,
    pub attempts: u32,
    pub ip: String,
    pub created_at: UnixMillis,
    pub expires_at: UnixMillis,
    pub used_at: Option<UnixMillis>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct NewAuthChallenge {
    pub id: Uuid,
    pub purpose: ChallengePurpose,
    pub token_hash: String,
    pub user_id: Option<Uuid>,
    pub email_normalized: Option<String>,
    pub data: Value,
    pub ip: String,
    pub created_at: UnixMillis,
    pub expires_at: UnixMillis,
}

/// Providers, identities, passkeys, TOTP, recovery codes and challenges.
#[async_trait]
pub trait IdentityRepo: Send + Sync + 'static {
    /// `Conflict("slug")`.
    async fn create_provider(
        &self,
        new: NewIdentityProvider,
    ) -> Result<IdentityProviderRow, RepoError>;
    async fn provider(&self, id: Uuid) -> Result<IdentityProviderRow, RepoError>;
    async fn provider_by_slug(&self, slug: &str) -> Result<IdentityProviderRow, RepoError>;
    /// Live providers; `org_id = Some` limits to that org's own providers.
    async fn providers(&self, org_id: Option<Uuid>) -> Result<Vec<IdentityProviderRow>, RepoError>;
    /// `Conflict("read_only")` for `source = config` rows, except `enabled`.
    async fn update_provider(
        &self,
        id: Uuid,
        patch: IdentityProviderPatch,
        now: UnixMillis,
    ) -> Result<IdentityProviderRow, RepoError>;
    /// Soft delete; deletes the identities linked through it. `Conflict("read_only")` for config.
    async fn delete_provider(&self, id: Uuid, now: UnixMillis) -> Result<(), RepoError>;
    /// Upserts the `source = config` rows from `manthan.toml`; soft-deletes config rows that are
    /// gone. Returns the live config rows.
    async fn sync_config_providers(
        &self,
        rows: Vec<NewIdentityProvider>,
        now: UnixMillis,
    ) -> Result<Vec<IdentityProviderRow>, RepoError>;

    /// The identity for (provider, subject); `NotFound` unless its user is active and not deleted.
    async fn identity(
        &self,
        provider_id: Uuid,
        subject: &str,
    ) -> Result<UserIdentityRow, RepoError>;
    async fn identities_of(&self, user_id: Uuid) -> Result<Vec<UserIdentityRow>, RepoError>;
    /// `Conflict("identity")` if the subject is linked to anyone already.
    async fn link_identity(&self, row: UserIdentityRow) -> Result<UserIdentityRow, RepoError>;
    /// Records a sign-in: email, groups and `last_login_at`.
    async fn touch_identity(
        &self,
        id: Uuid,
        email: &str,
        email_verified: bool,
        groups: Vec<String>,
        now: UnixMillis,
    ) -> Result<(), RepoError>;
    /// Only the user's own identity. Refuses with `Conflict("last_method")` when it is the user's
    /// last way to sign in (no password, passkey or other identity).
    async fn unlink_identity(&self, user_id: Uuid, id: Uuid) -> Result<(), RepoError>;

    /// `Conflict("credential")` for a credential id that is registered already.
    async fn add_passkey(&self, row: PasskeyRow) -> Result<PasskeyRow, RepoError>;
    /// By WebAuthn credential id; `NotFound` unless the user is active.
    async fn passkey_by_credential(&self, credential_id: &str) -> Result<PasskeyRow, RepoError>;
    async fn passkeys_of(&self, user_id: Uuid) -> Result<Vec<PasskeyRow>, RepoError>;
    /// After a sign-in. `Conflict("sign_count")` when `sign_count` does not grow (a cloned key),
    /// unless both are 0 (authenticators that do not count).
    async fn use_passkey(
        &self,
        id: Uuid,
        sign_count: u32,
        now: UnixMillis,
    ) -> Result<(), RepoError>;
    async fn rename_passkey(&self, user_id: Uuid, id: Uuid, name: &str) -> Result<(), RepoError>;
    /// `Conflict("last_method")` as for `unlink_identity`.
    async fn delete_passkey(&self, user_id: Uuid, id: Uuid) -> Result<(), RepoError>;

    async fn totp(&self, user_id: Uuid) -> Result<TotpRow, RepoError>;
    /// Starts (or restarts) enrolment: replaces an unconfirmed row; `Conflict("confirmed")` if
    /// one is confirmed already.
    async fn put_pending_totp(
        &self,
        user_id: Uuid,
        secret_sealed: &str,
        now: UnixMillis,
    ) -> Result<(), RepoError>;
    /// Atomic: confirms the row, sets `last_step`, replaces every recovery code with these hashes.
    async fn confirm_totp(
        &self,
        user_id: Uuid,
        step: u64,
        recovery_code_hashes: Vec<String>,
        now: UnixMillis,
    ) -> Result<(), RepoError>;
    /// Accepts a code's step only if it is newer than `last_step` (one conditional UPDATE).
    /// `false` = replayed or older; not an error.
    async fn advance_totp_step(
        &self,
        user_id: Uuid,
        step: u64,
        now: UnixMillis,
    ) -> Result<bool, RepoError>;
    /// Removes TOTP and the recovery codes.
    async fn delete_totp(&self, user_id: Uuid) -> Result<(), RepoError>;
    /// Replaces every recovery code.
    async fn replace_recovery_codes(
        &self,
        user_id: Uuid,
        code_hashes: Vec<String>,
        now: UnixMillis,
    ) -> Result<(), RepoError>;
    /// Marks one unused code used. `false` = no such unused code.
    async fn use_recovery_code(
        &self,
        user_id: Uuid,
        code_hash: &str,
        now: UnixMillis,
    ) -> Result<bool, RepoError>;
    async fn unused_recovery_codes(&self, user_id: Uuid) -> Result<u32, RepoError>;

    async fn create_challenge(&self, new: NewAuthChallenge) -> Result<AuthChallengeRow, RepoError>;
    /// Atomic single use: marks the unexpired, unused challenge of this purpose and hash used and
    /// returns it. `NotFound` otherwise.
    async fn consume_challenge(
        &self,
        purpose: ChallengePurpose,
        token_hash: &str,
        now: UnixMillis,
    ) -> Result<AuthChallengeRow, RepoError>;
    /// A live (unused, unexpired) challenge by id, without using it up: the second sign-in step
    /// reads its challenge first, so that a wrong code only counts an attempt.
    async fn challenge(&self, id: Uuid, now: UnixMillis) -> Result<AuthChallengeRow, RepoError>;
    /// Replaces `data` of a live challenge (a second step that was set up while it was pending).
    async fn set_challenge_data(
        &self,
        id: Uuid,
        data: Value,
        now: UnixMillis,
    ) -> Result<(), RepoError>;
    /// Counts a wrong guess (email codes); returns the new count. At `max_attempts` the challenge
    /// is marked used.
    async fn fail_challenge(
        &self,
        id: Uuid,
        max_attempts: u32,
        now: UnixMillis,
    ) -> Result<u32, RepoError>;
    /// Unexpired, unused challenges of a purpose for one address (rate limits).
    async fn count_live_challenges(
        &self,
        purpose: ChallengePurpose,
        email_normalized: &str,
        now: UnixMillis,
    ) -> Result<u64, RepoError>;
    /// Deletes challenges that expired before `before`; returns how many.
    async fn purge_challenges(&self, before: UnixMillis) -> Result<u64, RepoError>;
}
