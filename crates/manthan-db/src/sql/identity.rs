//! Sign-in methods beyond the password: identity providers, linked identities, passkeys, TOTP,
//! recovery codes and sign-in challenges ([`IdentityRepo`]).

use async_trait::async_trait;
use manthan_protocol::time::UnixMillis;
use serde_json::Value;
use uuid::Uuid;

use super::{FromRow, Result, Row, SqlRepos, Tx, args, in_tx, json};
use crate::identity::{
    AuthChallengeRow, ChallengePurpose, IdentityProviderPatch, IdentityProviderRow, IdentityRepo,
    IdpPreset, IdpSource, NewAuthChallenge, NewIdentityProvider, PasskeyRow, TotpRow,
    UserIdentityRow,
};
use crate::repo::RepoError;

impl FromRow for IdentityProviderRow {
    fn from_row(r: &Row) -> Result<Self> {
        Ok(Self {
            id: r.get("id")?,
            slug: r.get("slug")?,
            kind: r.parse("kind")?,
            preset: r.parse_opt("preset")?,
            display_name: r.get("display_name")?,
            org_id: r.get("org_id")?,
            source: r.parse("source")?,
            enabled: r.get("enabled")?,
            settings: r.json("settings")?,
            secret_sealed: r.get("secret_sealed")?,
            jit_provisioning: r.get("jit_provisioning")?,
            created_at: r.get("created_at")?,
            updated_at: r.get("updated_at")?,
            deleted_at: r.get("deleted_at")?,
        })
    }
}

impl FromRow for UserIdentityRow {
    fn from_row(r: &Row) -> Result<Self> {
        Ok(Self {
            id: r.get("id")?,
            user_id: r.get("user_id")?,
            provider_id: r.get("provider_id")?,
            subject: r.get("subject")?,
            email: r.get("email")?,
            email_verified: r.get("email_verified")?,
            groups: r.json("groups")?,
            created_at: r.get("created_at")?,
            last_login_at: r.get("last_login_at")?,
        })
    }
}

impl FromRow for PasskeyRow {
    fn from_row(r: &Row) -> Result<Self> {
        Ok(Self {
            id: r.get("id")?,
            user_id: r.get("user_id")?,
            credential_id: r.get("credential_id")?,
            public_key: r.get("public_key")?,
            sign_count: r.get("sign_count")?,
            rp_id: r.get("rp_id")?,
            name: r.get("name")?,
            aaguid: r.get("aaguid")?,
            transports: r.json("transports")?,
            backup_eligible: r.get("backup_eligible")?,
            created_at: r.get("created_at")?,
            last_used_at: r.get("last_used_at")?,
        })
    }
}

impl FromRow for TotpRow {
    fn from_row(r: &Row) -> Result<Self> {
        Ok(Self {
            user_id: r.get("user_id")?,
            secret_sealed: r.get("secret_sealed")?,
            confirmed_at: r.get("confirmed_at")?,
            last_step: r.get("last_step")?,
            created_at: r.get("created_at")?,
            updated_at: r.get("updated_at")?,
        })
    }
}

impl FromRow for AuthChallengeRow {
    fn from_row(r: &Row) -> Result<Self> {
        Ok(Self {
            id: r.get("id")?,
            purpose: r.parse("purpose")?,
            token_hash: r.get("token_hash")?,
            user_id: r.get("user_id")?,
            email_normalized: r.get("email_normalized")?,
            data: r.json("data")?,
            attempts: r.get("attempts")?,
            ip: r.get("ip")?,
            created_at: r.get("created_at")?,
            expires_at: r.get("expires_at")?,
            used_at: r.get("used_at")?,
        })
    }
}

/// Ways to sign in that a user has besides the one about to be removed: a password, a passkey or
/// a linked identity of a live provider. TOTP is a second step, not a way in.
const OTHER_METHODS: &str = "SELECT
        (SELECT COUNT(*) FROM credentials_password WHERE user_id = $1)
      + (SELECT COUNT(*) FROM passkeys WHERE user_id = $1)
      + (SELECT COUNT(*) FROM user_identities i JOIN identity_providers p ON p.id = i.provider_id
           WHERE i.user_id = $1 AND p.deleted_at IS NULL) AS n";

const LIVE_PROVIDER: &str = "SELECT * FROM identity_providers WHERE id = $1 AND deleted_at IS NULL";

const INSERT_PROVIDER: &str = "INSERT INTO identity_providers (id, slug, kind, preset,
        display_name, org_id, source, enabled, settings, secret_sealed, jit_provisioning,
        created_at, updated_at)
    VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $12) RETURNING *";

fn provider_args(new: &NewIdentityProvider) -> Result<Vec<super::Arg>> {
    Ok(args![
        new.id,
        new.slug.as_str(),
        new.kind.as_str(),
        new.preset.map(IdpPreset::as_str),
        new.display_name.as_str(),
        new.org_id,
        new.source.as_str(),
        new.enabled,
        json(&new.settings)?,
        new.secret_sealed.clone(),
        new.jit_provisioning,
        new.created_at,
    ])
}

/// Slug conflicts among live providers. The partial unique index covers it on both engines, but
/// SQLite names only the column, so the check is explicit.
async fn slug_taken(tx: &mut Tx, slug: &str) -> Result<Option<IdentityProviderRow>> {
    tx.opt(
        "SELECT * FROM identity_providers WHERE slug = $1 AND deleted_at IS NULL",
        args![slug],
    )
    .await
}

impl Tx {
    /// Refuses with `Conflict("last_method")` when the method about to be removed is the user's
    /// only way to sign in.
    async fn keep_a_method(&mut self, user_id: Uuid) -> Result<()> {
        self.lock_user(user_id).await?;
        if self.number(OTHER_METHODS, args![user_id]).await? <= 1 {
            return Err(RepoError::Conflict("last_method"));
        }
        Ok(())
    }
}

#[async_trait]
impl IdentityRepo for SqlRepos {
    async fn create_provider(&self, new: NewIdentityProvider) -> Result<IdentityProviderRow> {
        let mut tx = self.begin().await?;
        if slug_taken(&mut tx, &new.slug).await?.is_some() {
            return Err(RepoError::Conflict("slug"));
        }
        let row = tx.one(INSERT_PROVIDER, provider_args(&new)?).await?;
        tx.commit().await?;
        Ok(row)
    }

    async fn provider(&self, id: Uuid) -> Result<IdentityProviderRow> {
        self.one(LIVE_PROVIDER, args![id]).await
    }

    async fn provider_by_slug(&self, slug: &str) -> Result<IdentityProviderRow> {
        let sql = "SELECT * FROM identity_providers WHERE slug = $1 AND deleted_at IS NULL";
        self.one(sql, args![slug]).await
    }

    async fn providers(&self, org_id: Option<Uuid>) -> Result<Vec<IdentityProviderRow>> {
        let sql = "SELECT * FROM identity_providers WHERE deleted_at IS NULL
            AND ($1 IS NULL OR org_id = $1) ORDER BY created_at, slug";
        self.all(sql, args![org_id]).await
    }

    async fn update_provider(
        &self,
        id: Uuid,
        patch: IdentityProviderPatch,
        now: UnixMillis,
    ) -> Result<IdentityProviderRow> {
        let mut tx = self.begin().await?;
        let row: IdentityProviderRow = tx.one(LIVE_PROVIDER, args![id]).await?;
        let only_enabled = patch.display_name.is_none()
            && patch.settings.is_none()
            && patch.secret_sealed.is_none()
            && patch.jit_provisioning.is_none();
        if row.source == IdpSource::Config && !only_enabled {
            return Err(RepoError::Conflict("read_only"));
        }
        let settings = patch.settings.as_ref().map(json).transpose()?;
        let (set_secret, secret) = match patch.secret_sealed {
            Some(secret) => (true, secret),
            None => (false, None),
        };
        let sql = "UPDATE identity_providers SET
                display_name = COALESCE($2, display_name),
                enabled = COALESCE($3, enabled),
                settings = COALESCE($4, settings),
                secret_sealed = CASE WHEN $5 THEN $6 ELSE secret_sealed END,
                jit_provisioning = COALESCE($7, jit_provisioning),
                updated_at = $8
            WHERE id = $1 RETURNING *";
        let row = tx
            .one(
                sql,
                args![
                    id,
                    patch.display_name,
                    patch.enabled,
                    settings,
                    set_secret,
                    secret,
                    patch.jit_provisioning,
                    now,
                ],
            )
            .await?;
        tx.commit().await?;
        Ok(row)
    }

    async fn delete_provider(&self, id: Uuid, now: UnixMillis) -> Result<()> {
        let mut tx = self.begin().await?;
        let row: IdentityProviderRow = tx.one(LIVE_PROVIDER, args![id]).await?;
        if row.source == IdpSource::Config {
            return Err(RepoError::Conflict("read_only"));
        }
        let sql = "UPDATE identity_providers SET deleted_at = $2, updated_at = $2, enabled = FALSE
            WHERE id = $1";
        tx.execute(sql, args![id, now]).await?;
        tx.execute(
            "DELETE FROM user_identities WHERE provider_id = $1",
            args![id],
        )
        .await?;
        tx.commit().await
    }

    async fn sync_config_providers(
        &self,
        rows: Vec<NewIdentityProvider>,
        now: UnixMillis,
    ) -> Result<Vec<IdentityProviderRow>> {
        let mut tx = self.begin().await?;
        let live: Vec<IdentityProviderRow> = tx
            .all(
                "SELECT * FROM identity_providers WHERE source = 'config' AND deleted_at IS NULL",
                args![],
            )
            .await?;
        for gone in live
            .iter()
            .filter(|p| rows.iter().all(|r| r.slug != p.slug))
        {
            let sql = "UPDATE identity_providers SET deleted_at = $2, updated_at = $2,
                enabled = FALSE WHERE id = $1";
            tx.execute(sql, args![gone.id, now]).await?;
            tx.execute(
                "DELETE FROM user_identities WHERE provider_id = $1",
                args![gone.id],
            )
            .await?;
        }
        let mut out = Vec::with_capacity(rows.len());
        for new in rows {
            match slug_taken(&mut tx, &new.slug).await? {
                Some(p) if p.source == IdpSource::Admin => {
                    return Err(RepoError::Conflict("slug"));
                }
                // `enabled` and the id stay: an admin may have switched it.
                Some(p) => {
                    let sql = "UPDATE identity_providers SET kind = $2, preset = $3,
                            display_name = $4, org_id = $5, settings = $6,
                            jit_provisioning = $7, updated_at = $8
                        WHERE id = $1 RETURNING *";
                    let row = tx
                        .one(
                            sql,
                            args![
                                p.id,
                                new.kind.as_str(),
                                new.preset.map(IdpPreset::as_str),
                                new.display_name.as_str(),
                                new.org_id,
                                json(&new.settings)?,
                                new.jit_provisioning,
                                now,
                            ],
                        )
                        .await?;
                    out.push(row);
                }
                None => out.push(tx.one(INSERT_PROVIDER, provider_args(&new)?).await?),
            }
        }
        tx.commit().await?;
        Ok(out)
    }

    async fn identity(&self, provider_id: Uuid, subject: &str) -> Result<UserIdentityRow> {
        let sql = "SELECT i.* FROM user_identities i JOIN users u ON u.id = i.user_id
            WHERE i.provider_id = $1 AND i.subject = $2
              AND u.deleted_at IS NULL AND u.status = 'active'";
        self.one(sql, args![provider_id, subject]).await
    }

    async fn identities_of(&self, user_id: Uuid) -> Result<Vec<UserIdentityRow>> {
        let sql = "SELECT i.* FROM user_identities i
            JOIN identity_providers p ON p.id = i.provider_id
            WHERE i.user_id = $1 AND p.deleted_at IS NULL ORDER BY i.created_at, i.id";
        self.all(sql, args![user_id]).await
    }

    async fn link_identity(&self, row: UserIdentityRow) -> Result<UserIdentityRow> {
        let mut tx = self.begin().await?;
        let live = tx.opt::<IdentityProviderRow>(LIVE_PROVIDER, args![row.provider_id]);
        if live.await?.is_none() {
            return Err(RepoError::ForeignKey("provider_id".into()));
        }
        let taken = "SELECT COUNT(*) AS n FROM user_identities
            WHERE provider_id = $1 AND subject = $2";
        if tx
            .number(taken, args![row.provider_id, row.subject.as_str()])
            .await?
            > 0
        {
            return Err(RepoError::Conflict("identity"));
        }
        let sql = "INSERT INTO user_identities (id, user_id, provider_id, subject, email,
                email_verified, groups, created_at, last_login_at)
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9) RETURNING *";
        let out = tx
            .one(
                sql,
                args![
                    row.id,
                    row.user_id,
                    row.provider_id,
                    row.subject.as_str(),
                    row.email.as_str(),
                    row.email_verified,
                    json(&row.groups)?,
                    row.created_at,
                    row.last_login_at,
                ],
            )
            .await?;
        tx.commit().await?;
        Ok(out)
    }

    async fn touch_identity(
        &self,
        id: Uuid,
        email: &str,
        email_verified: bool,
        groups: Vec<String>,
        now: UnixMillis,
    ) -> Result<()> {
        let sql = "UPDATE user_identities SET email = $2, email_verified = $3, groups = $4,
            last_login_at = $5 WHERE id = $1";
        let n = self
            .execute(sql, args![id, email, email_verified, json(&groups)?, now])
            .await?;
        if n == 0 {
            return Err(RepoError::NotFound);
        }
        Ok(())
    }

    async fn unlink_identity(&self, user_id: Uuid, id: Uuid) -> Result<()> {
        in_tx!(self, tx => async {
            let own = "SELECT COUNT(*) AS n FROM user_identities WHERE id = $1 AND user_id = $2";
            if tx.number(own, args![id, user_id]).await? == 0 {
                return Err(RepoError::NotFound);
            }
            tx.keep_a_method(user_id).await?;
            tx.execute("DELETE FROM user_identities WHERE id = $1", args![id]).await?;
            Ok(())
        })
    }

    async fn add_passkey(&self, row: PasskeyRow) -> Result<PasskeyRow> {
        let mut tx = self.begin().await?;
        let taken = "SELECT COUNT(*) AS n FROM passkeys WHERE credential_id = $1";
        if tx.number(taken, args![row.credential_id.as_str()]).await? > 0 {
            return Err(RepoError::Conflict("credential"));
        }
        let sql = "INSERT INTO passkeys (id, user_id, credential_id, public_key, sign_count,
                rp_id, name, aaguid, transports, backup_eligible, created_at, last_used_at)
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12) RETURNING *";
        let out = tx
            .one(
                sql,
                args![
                    row.id,
                    row.user_id,
                    row.credential_id.as_str(),
                    row.public_key.as_str(),
                    row.sign_count,
                    row.rp_id.as_str(),
                    row.name.as_str(),
                    row.aaguid.as_str(),
                    json(&row.transports)?,
                    row.backup_eligible,
                    row.created_at,
                    row.last_used_at,
                ],
            )
            .await?;
        tx.commit().await?;
        Ok(out)
    }

    async fn passkey_by_credential(&self, credential_id: &str) -> Result<PasskeyRow> {
        let sql = "SELECT p.* FROM passkeys p JOIN users u ON u.id = p.user_id
            WHERE p.credential_id = $1 AND u.deleted_at IS NULL AND u.status = 'active'";
        self.one(sql, args![credential_id]).await
    }

    async fn passkeys_of(&self, user_id: Uuid) -> Result<Vec<PasskeyRow>> {
        let sql = "SELECT * FROM passkeys WHERE user_id = $1 ORDER BY created_at, id";
        self.all(sql, args![user_id]).await
    }

    async fn use_passkey(&self, id: Uuid, sign_count: u32, now: UnixMillis) -> Result<()> {
        // One conditional statement, so two parallel sign-ins cannot both pass the counter.
        let sql = "UPDATE passkeys SET sign_count = $2, last_used_at = $3
            WHERE id = $1 AND (sign_count < $2 OR ($2 = 0 AND sign_count = 0))";
        if self.execute(sql, args![id, sign_count, now]).await? == 1 {
            return Ok(());
        }
        let exists = "SELECT COUNT(*) AS n FROM passkeys WHERE id = $1";
        match self.number(exists, args![id]).await? {
            0 => Err(RepoError::NotFound),
            _ => Err(RepoError::Conflict("sign_count")),
        }
    }

    async fn rename_passkey(&self, user_id: Uuid, id: Uuid, name: &str) -> Result<()> {
        let sql = "UPDATE passkeys SET name = $3 WHERE id = $1 AND user_id = $2";
        match self.execute(sql, args![id, user_id, name]).await? {
            0 => Err(RepoError::NotFound),
            _ => Ok(()),
        }
    }

    async fn delete_passkey(&self, user_id: Uuid, id: Uuid) -> Result<()> {
        in_tx!(self, tx => async {
            let own = "SELECT COUNT(*) AS n FROM passkeys WHERE id = $1 AND user_id = $2";
            if tx.number(own, args![id, user_id]).await? == 0 {
                return Err(RepoError::NotFound);
            }
            tx.keep_a_method(user_id).await?;
            tx.execute("DELETE FROM passkeys WHERE id = $1", args![id]).await?;
            Ok(())
        })
    }

    async fn totp(&self, user_id: Uuid) -> Result<TotpRow> {
        self.one("SELECT * FROM user_totp WHERE user_id = $1", args![user_id])
            .await
    }

    async fn put_pending_totp(
        &self,
        user_id: Uuid,
        secret_sealed: &str,
        now: UnixMillis,
    ) -> Result<()> {
        in_tx!(self, tx => async {
            tx.lock_user(user_id).await?;
            let row: Option<TotpRow> = tx
                .opt("SELECT * FROM user_totp WHERE user_id = $1", args![user_id])
                .await?;
            if row.as_ref().is_some_and(|t| t.confirmed_at.is_some()) {
                return Err(RepoError::Conflict("confirmed"));
            }
            tx.execute("DELETE FROM user_totp WHERE user_id = $1", args![user_id]).await?;
            let sql = "INSERT INTO user_totp (user_id, secret_sealed, confirmed_at, last_step,
                    created_at, updated_at) VALUES ($1, $2, NULL, 0, $3, $3)";
            tx.execute(sql, args![user_id, secret_sealed, now]).await?;
            Ok(())
        })
    }

    async fn confirm_totp(
        &self,
        user_id: Uuid,
        step: u64,
        recovery_code_hashes: Vec<String>,
        now: UnixMillis,
    ) -> Result<()> {
        in_tx!(self, tx => async {
            let sql = "UPDATE user_totp SET confirmed_at = $2, last_step = $3, updated_at = $2
                WHERE user_id = $1 AND confirmed_at IS NULL";
            if tx.execute(sql, args![user_id, now, step]).await? == 0 {
                let exists = "SELECT COUNT(*) AS n FROM user_totp WHERE user_id = $1";
                return match tx.number(exists, args![user_id]).await? {
                    0 => Err(RepoError::NotFound),
                    _ => Err(RepoError::Conflict("confirmed")),
                };
            }
            replace_codes(&mut tx, user_id, recovery_code_hashes, now).await
        })
    }

    async fn advance_totp_step(&self, user_id: Uuid, step: u64, now: UnixMillis) -> Result<bool> {
        let sql = "UPDATE user_totp SET last_step = $2, updated_at = $3
            WHERE user_id = $1 AND last_step < $2";
        if self.execute(sql, args![user_id, step, now]).await? == 1 {
            return Ok(true);
        }
        let exists = "SELECT COUNT(*) AS n FROM user_totp WHERE user_id = $1";
        match self.number(exists, args![user_id]).await? {
            0 => Err(RepoError::NotFound),
            _ => Ok(false),
        }
    }

    async fn delete_totp(&self, user_id: Uuid) -> Result<()> {
        in_tx!(self, tx => async {
            tx.execute("DELETE FROM user_totp WHERE user_id = $1", args![user_id]).await?;
            tx.execute("DELETE FROM recovery_codes WHERE user_id = $1", args![user_id]).await?;
            Ok(())
        })
    }

    async fn replace_recovery_codes(
        &self,
        user_id: Uuid,
        code_hashes: Vec<String>,
        now: UnixMillis,
    ) -> Result<()> {
        in_tx!(self, tx => replace_codes(&mut tx, user_id, code_hashes, now))
    }

    async fn use_recovery_code(
        &self,
        user_id: Uuid,
        code_hash: &str,
        now: UnixMillis,
    ) -> Result<bool> {
        let sql = "UPDATE recovery_codes SET used_at = $3
            WHERE user_id = $1 AND code_hash = $2 AND used_at IS NULL";
        Ok(self.execute(sql, args![user_id, code_hash, now]).await? == 1)
    }

    async fn unused_recovery_codes(&self, user_id: Uuid) -> Result<u32> {
        let sql = "SELECT COUNT(*) AS n FROM recovery_codes WHERE user_id = $1 AND used_at IS NULL";
        let n = self.number(sql, args![user_id]).await?;
        Ok(u32::try_from(n).unwrap_or(u32::MAX))
    }

    async fn create_challenge(&self, new: NewAuthChallenge) -> Result<AuthChallengeRow> {
        let sql = "INSERT INTO auth_challenges (id, purpose, token_hash, user_id,
                email_normalized, data, attempts, ip, created_at, expires_at)
            VALUES ($1, $2, $3, $4, $5, $6, 0, $7, $8, $9) RETURNING *";
        self.one(
            sql,
            args![
                new.id,
                new.purpose.as_str(),
                new.token_hash,
                new.user_id,
                new.email_normalized,
                json(&new.data)?,
                new.ip,
                new.created_at,
                new.expires_at,
            ],
        )
        .await
    }

    async fn consume_challenge(
        &self,
        purpose: ChallengePurpose,
        token_hash: &str,
        now: UnixMillis,
    ) -> Result<AuthChallengeRow> {
        let sql = "UPDATE auth_challenges SET used_at = $3
            WHERE purpose = $1 AND token_hash = $2 AND used_at IS NULL AND expires_at > $3
            RETURNING *";
        self.one(sql, args![purpose.as_str(), token_hash, now])
            .await
    }

    async fn challenge(&self, id: Uuid, now: UnixMillis) -> Result<AuthChallengeRow> {
        let sql = "SELECT * FROM auth_challenges
            WHERE id = $1 AND used_at IS NULL AND expires_at > $2";
        self.one(sql, args![id, now]).await
    }

    async fn set_challenge_data(&self, id: Uuid, data: Value, now: UnixMillis) -> Result<()> {
        let sql = "UPDATE auth_challenges SET data = $2
            WHERE id = $1 AND used_at IS NULL AND expires_at > $3";
        match self.execute(sql, args![id, json(&data)?, now]).await? {
            0 => Err(RepoError::NotFound),
            _ => Ok(()),
        }
    }

    async fn fail_challenge(&self, id: Uuid, max_attempts: u32, now: UnixMillis) -> Result<u32> {
        let sql = "UPDATE auth_challenges SET attempts = attempts + 1,
                used_at = CASE WHEN attempts + 1 >= $2 THEN COALESCE(used_at, $3) ELSE used_at END
            WHERE id = $1 AND attempts < 1000 RETURNING *";
        let row: AuthChallengeRow = self.one(sql, args![id, max_attempts, now]).await?;
        Ok(row.attempts)
    }

    async fn count_live_challenges(
        &self,
        purpose: ChallengePurpose,
        email_normalized: &str,
        now: UnixMillis,
    ) -> Result<u64> {
        let sql = "SELECT COUNT(*) AS n FROM auth_challenges
            WHERE purpose = $1 AND email_normalized = $2 AND used_at IS NULL AND expires_at > $3";
        self.number(sql, args![purpose.as_str(), email_normalized, now])
            .await
    }

    async fn purge_challenges(&self, before: UnixMillis) -> Result<u64> {
        self.execute(
            "DELETE FROM auth_challenges WHERE expires_at < $1",
            args![before],
        )
        .await
    }
}

async fn replace_codes(
    tx: &mut Tx,
    user_id: Uuid,
    hashes: Vec<String>,
    now: UnixMillis,
) -> Result<()> {
    tx.execute(
        "DELETE FROM recovery_codes WHERE user_id = $1",
        args![user_id],
    )
    .await?;
    for hash in hashes {
        let sql = "INSERT INTO recovery_codes (id, user_id, code_hash, created_at, used_at)
            VALUES ($1, $2, $3, $4, NULL)";
        tx.execute(sql, args![Uuid::now_v7(), user_id, hash, now])
            .await?;
    }
    Ok(())
}
