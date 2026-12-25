//! [`IdentityRepo`] over [`MemoryDb`]: the sign-in method tables are a [`MemoryAppDb`], told
//! before each call which users are inactive and which have a password.

use std::collections::BTreeSet;
use std::sync::Arc;

use async_trait::async_trait;
use manthan_protocol::manthan::UserStatus;
use manthan_protocol::time::UnixMillis;
use serde_json::Value;
use uuid::Uuid;

use super::{MemoryAppDb, MemoryDb};
#[allow(clippy::wildcard_imports)]
use crate::identity::*;
use crate::repo::RepoError;

type Result<T> = std::result::Result<T, RepoError>;

pub(super) struct MemoryIdentity(pub(super) Arc<MemoryDb>);

impl MemoryIdentity {
    fn app(&self) -> Arc<MemoryAppDb> {
        let (app, inactive, with_password) = self
            .0
            .read(|s| {
                let inactive: BTreeSet<Uuid> = s
                    .users
                    .iter()
                    .filter(|u| u.deleted_at.is_some() || u.status != UserStatus::Active)
                    .map(|u| u.id)
                    .collect();
                let with_password = s.passwords.keys().copied().collect();
                Ok((Arc::clone(&s.identity), inactive, with_password))
            })
            .unwrap_or_default();
        app.sync_users(inactive, with_password);
        app
    }
}

#[async_trait]
impl IdentityRepo for MemoryIdentity {
    async fn create_provider(&self, new: NewIdentityProvider) -> Result<IdentityProviderRow> {
        self.app().create_provider(new).await
    }

    async fn provider(&self, id: Uuid) -> Result<IdentityProviderRow> {
        self.app().provider(id).await
    }

    async fn provider_by_slug(&self, slug: &str) -> Result<IdentityProviderRow> {
        self.app().provider_by_slug(slug).await
    }

    async fn providers(&self, org_id: Option<Uuid>) -> Result<Vec<IdentityProviderRow>> {
        self.app().providers(org_id).await
    }

    async fn update_provider(
        &self,
        id: Uuid,
        patch: IdentityProviderPatch,
        now: UnixMillis,
    ) -> Result<IdentityProviderRow> {
        self.app().update_provider(id, patch, now).await
    }

    async fn delete_provider(&self, id: Uuid, now: UnixMillis) -> Result<()> {
        self.app().delete_provider(id, now).await
    }

    async fn sync_config_providers(
        &self,
        rows: Vec<NewIdentityProvider>,
        now: UnixMillis,
    ) -> Result<Vec<IdentityProviderRow>> {
        self.app().sync_config_providers(rows, now).await
    }

    async fn identity(&self, provider_id: Uuid, subject: &str) -> Result<UserIdentityRow> {
        self.app().identity(provider_id, subject).await
    }

    async fn identities_of(&self, user_id: Uuid) -> Result<Vec<UserIdentityRow>> {
        self.app().identities_of(user_id).await
    }

    async fn link_identity(&self, row: UserIdentityRow) -> Result<UserIdentityRow> {
        self.app().link_identity(row).await
    }

    async fn touch_identity(
        &self,
        id: Uuid,
        email: &str,
        email_verified: bool,
        groups: Vec<String>,
        now: UnixMillis,
    ) -> Result<()> {
        self.app()
            .touch_identity(id, email, email_verified, groups, now)
            .await
    }

    async fn unlink_identity(&self, user_id: Uuid, id: Uuid) -> Result<()> {
        self.app().unlink_identity(user_id, id).await
    }

    async fn add_passkey(&self, row: PasskeyRow) -> Result<PasskeyRow> {
        self.app().add_passkey(row).await
    }

    async fn passkey_by_credential(&self, credential_id: &str) -> Result<PasskeyRow> {
        self.app().passkey_by_credential(credential_id).await
    }

    async fn passkeys_of(&self, user_id: Uuid) -> Result<Vec<PasskeyRow>> {
        self.app().passkeys_of(user_id).await
    }

    async fn use_passkey(&self, id: Uuid, sign_count: u32, now: UnixMillis) -> Result<()> {
        self.app().use_passkey(id, sign_count, now).await
    }

    async fn rename_passkey(&self, user_id: Uuid, id: Uuid, name: &str) -> Result<()> {
        self.app().rename_passkey(user_id, id, name).await
    }

    async fn delete_passkey(&self, user_id: Uuid, id: Uuid) -> Result<()> {
        self.app().delete_passkey(user_id, id).await
    }

    async fn totp(&self, user_id: Uuid) -> Result<TotpRow> {
        self.app().totp(user_id).await
    }

    async fn put_pending_totp(
        &self,
        user_id: Uuid,
        secret_sealed: &str,
        now: UnixMillis,
    ) -> Result<()> {
        self.app()
            .put_pending_totp(user_id, secret_sealed, now)
            .await
    }

    async fn confirm_totp(
        &self,
        user_id: Uuid,
        step: u64,
        recovery_code_hashes: Vec<String>,
        now: UnixMillis,
    ) -> Result<()> {
        self.app()
            .confirm_totp(user_id, step, recovery_code_hashes, now)
            .await
    }

    async fn advance_totp_step(&self, user_id: Uuid, step: u64, now: UnixMillis) -> Result<bool> {
        self.app().advance_totp_step(user_id, step, now).await
    }

    async fn delete_totp(&self, user_id: Uuid) -> Result<()> {
        self.app().delete_totp(user_id).await
    }

    async fn replace_recovery_codes(
        &self,
        user_id: Uuid,
        code_hashes: Vec<String>,
        now: UnixMillis,
    ) -> Result<()> {
        self.app()
            .replace_recovery_codes(user_id, code_hashes, now)
            .await
    }

    async fn use_recovery_code(
        &self,
        user_id: Uuid,
        code_hash: &str,
        now: UnixMillis,
    ) -> Result<bool> {
        self.app().use_recovery_code(user_id, code_hash, now).await
    }

    async fn unused_recovery_codes(&self, user_id: Uuid) -> Result<u32> {
        self.app().unused_recovery_codes(user_id).await
    }

    async fn create_challenge(&self, new: NewAuthChallenge) -> Result<AuthChallengeRow> {
        self.app().create_challenge(new).await
    }

    async fn consume_challenge(
        &self,
        purpose: ChallengePurpose,
        token_hash: &str,
        now: UnixMillis,
    ) -> Result<AuthChallengeRow> {
        self.app().consume_challenge(purpose, token_hash, now).await
    }

    async fn challenge(&self, id: Uuid, now: UnixMillis) -> Result<AuthChallengeRow> {
        self.app().challenge(id, now).await
    }

    async fn set_challenge_data(&self, id: Uuid, data: Value, now: UnixMillis) -> Result<()> {
        self.app().set_challenge_data(id, data, now).await
    }

    async fn fail_challenge(&self, id: Uuid, max_attempts: u32, now: UnixMillis) -> Result<u32> {
        self.app().fail_challenge(id, max_attempts, now).await
    }

    async fn count_live_challenges(
        &self,
        purpose: ChallengePurpose,
        email_normalized: &str,
        now: UnixMillis,
    ) -> Result<u64> {
        self.app()
            .count_live_challenges(purpose, email_normalized, now)
            .await
    }

    async fn purge_challenges(&self, before: UnixMillis) -> Result<u64> {
        self.app().purge_challenges(before).await
    }
}
