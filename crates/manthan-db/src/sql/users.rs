//! `users`, `credentials_password`, and the erasure of a user.

use async_trait::async_trait;
use manthan_protocol::time::UnixMillis;
use uuid::Uuid;

use super::{FromRow, Result, Row, SqlRepos, Tx, args, contains, in_tx, limit, page, text};
use crate::repo::{CredentialRepo, HealthRepo, RepoError, UserRepo};
use crate::rows::{
    NewUser, Page, PageReq, RedeemInvite, RevokeReason, UserFilter, UserPatch, UserRow,
};

impl FromRow for UserRow {
    fn from_row(r: &Row) -> Result<Self> {
        Ok(Self {
            id: r.get("id")?,
            email: r.get("email")?,
            email_normalized: r.get("email_normalized")?,
            display_name: r.get("display_name")?,
            role: r.parse("role")?,
            plan_id: r.get("plan_id")?,
            status: r.parse("status")?,
            signup_source: r.parse("signup_source")?,
            invited_by: r.get("invited_by")?,
            email_verified_at: r.get("email_verified_at")?,
            last_login_at: r.get("last_login_at")?,
            created_at: r.get("created_at")?,
            updated_at: r.get("updated_at")?,
            deleted_at: r.get("deleted_at")?,
        })
    }
}

const PUT_PASSWORD: &str =
    "INSERT INTO credentials_password (user_id, password_hash, created_at, updated_at)
    VALUES ($1, $2, $3, $3)
    ON CONFLICT (user_id) DO UPDATE
    SET password_hash = excluded.password_hash, updated_at = excluded.updated_at";

const REVOKE_KEYS: &str =
    "UPDATE api_keys SET revoked_at = $2 WHERE user_id = $1 AND revoked_at IS NULL";

/// `$3` = a family to keep, or NULL.
macro_rules! revoke_sessions {
    () => {
        "UPDATE sessions SET revoked_at = $2, revoked_reason = $4
    WHERE user_id = $1 AND revoked_at IS NULL AND ($3 IS NULL OR family_id <> $3)"
    };
}
pub(super) const REVOKE_SESSIONS: &str = revoke_sessions!();
/// The same, returning the rows, so the caller can count sessions (families), not tokens.
pub(super) const REVOKE_SESSIONS_RETURNING: &str = concat!(revoke_sessions!(), " RETURNING *");

/// Erasure. Each statement takes `$1` = the user, and the later ones may use `$2` = now.
const DELETE_CREDENTIALS: [&str; 12] = [
    "DELETE FROM credentials_password WHERE user_id = $1",
    "DELETE FROM sessions WHERE user_id = $1",
    "DELETE FROM email_tokens WHERE user_id = $1",
    "DELETE FROM device_codes WHERE user_id = $1",
    "DELETE FROM api_keys WHERE user_id = $1",
    // Other sign-in methods: linked provider accounts, passkeys, authenticator apps.
    "DELETE FROM user_identities WHERE user_id = $1",
    "DELETE FROM passkeys WHERE user_id = $1",
    "DELETE FROM user_totp WHERE user_id = $1",
    "DELETE FROM recovery_codes WHERE user_id = $1",
    "DELETE FROM auth_challenges WHERE user_id = $1",
    // What the chat remembered about the person, and their own instructions to it.
    "DELETE FROM memory_items WHERE user_id = $1",
    "DELETE FROM chat_settings WHERE user_id = $1",
];

const CLEAR_REDEMPTIONS: &str = "UPDATE invite_redemptions SET ip = '' WHERE user_id = $1";

const CLEAR_AUDIT: &str = "UPDATE audit_log SET ip = '', user_agent = '' WHERE actor_user_id = $1";

/// Reports the person filed lose who filed them and what they wrote; the report itself stays in
/// the admin's queue.
const FORGET_REPORTER: &str =
    "UPDATE abuse_reports SET reporter_id = NULL, details = '' WHERE reporter_id = $1";

/// A pending request is closed: nobody can be invited at a placeholder address.
const ANONYMISE_WAITLIST: &str = "UPDATE waitlist SET email = 'deleted-' || id,
        email_normalized = 'deleted-' || id, display_name = '', message = '', ip = '',
        decision_note = '',
        status = CASE WHEN status = 'pending' THEN 'denied' ELSE status END,
        decided_at = COALESCE(decided_at, $2)
    WHERE email_normalized = $1 AND created_at <= $3 AND NOT EXISTS (
        SELECT 1 FROM invite_redemptions r JOIN users u ON u.id = r.user_id
        WHERE r.invite_id = waitlist.invite_id AND u.id <> $4 AND u.deleted_at IS NULL)";

/// The lock becomes a placeholder, never NULL: an admin invite must have one, and any other invite
/// would turn into one that everybody can use. Revoked, so it cannot be redeemed at all.
const ANONYMISE_INVITES: &str = "UPDATE invites SET email_lock = 'deleted-' || id, note = '',
        revoked_at = COALESCE(revoked_at, $2)
    WHERE email_lock = $1 AND created_at <= $3 AND NOT EXISTS (
        SELECT 1 FROM invite_redemptions r JOIN users u ON u.id = r.user_id
        WHERE r.invite_id = invites.id AND u.id <> $4 AND u.deleted_at IS NULL)";

#[async_trait]
impl HealthRepo for SqlRepos {
    async fn ping(&self) -> Result<()> {
        self.execute("SELECT 1", args![]).await.map(drop)
    }
}

#[async_trait]
impl UserRepo for SqlRepos {
    async fn get(&self, id: Uuid) -> Result<UserRow> {
        self.one("SELECT * FROM users WHERE id = $1", args![id])
            .await
    }

    async fn get_by_email(&self, email_normalized: &str) -> Result<UserRow> {
        self.one(
            "SELECT * FROM users WHERE email_normalized = $1 AND deleted_at IS NULL",
            args![email_normalized],
        )
        .await
    }

    async fn list(&self, filter: UserFilter, req: PageReq) -> Result<Page<UserRow>> {
        // `lower()` folds only ASCII on SQLite. That is fine for searching names (the second
        // comparison still finds an exact spelling) and is never used to identify a user.
        let rows = self.all(
            r"SELECT * FROM users
            WHERE ($1 IS NULL OR id < $1)
              AND ($2 OR deleted_at IS NULL)
              AND ($3 IS NULL OR role = $3)
              AND ($4 IS NULL OR status = $4)
              AND ($5 IS NULL OR plan_id = $5)
              AND ($6 IS NULL OR email_normalized LIKE $6 ESCAPE '\'
                   OR lower(display_name) LIKE $6 ESCAPE '\' OR display_name LIKE $7 ESCAPE '\')
            ORDER BY id DESC LIMIT $8",
            args![
                req.after,
                filter.include_deleted,
                filter.role.as_ref().map(text),
                filter.status.as_ref().map(text),
                filter.plan_id,
                filter.q.as_ref().map(|q| contains(&q.to_lowercase())),
                filter.q.as_ref().map(|q| contains(q)),
                limit(req),
            ],
        );
        Ok(page(rows.await?, req))
    }

    async fn create(
        &self,
        new: NewUser,
        password_hash: Option<String>,
        invite: Option<RedeemInvite>,
    ) -> Result<UserRow> {
        let now = new.created_at;
        let mut tx = self.begin().await?;
        let user: UserRow = tx
            .one(
                "INSERT INTO users (id, email, email_normalized, display_name, role, plan_id, status,
                    signup_source, invited_by, email_verified_at, created_at, updated_at)
                VALUES ($1, $2, $3, $4, $5, $6, 'active', $7, $8, $9, $10, $10) RETURNING *",
                args![
                    new.id,
                    new.email,
                    new.email_normalized,
                    new.display_name,
                    text(&new.role),
                    new.plan_id,
                    text(&new.signup_source),
                    new.invited_by,
                    new.email_verified_at,
                    now,
                ],
            )
            .await?;
        if let Some(phc) = password_hash {
            tx.execute(PUT_PASSWORD, args![new.id, phc, now]).await?;
        }
        if let Some(redeem) = invite {
            // One conditional statement: checking first and writing later over-redeems.
            let redeemed = tx
                .execute(
                    "UPDATE invites SET uses_count = uses_count + 1
                    WHERE id = $1 AND revoked_at IS NULL AND expires_at > $2
                      AND uses_count < max_uses",
                    args![redeem.invite_id, now],
                )
                .await?;
            if redeemed == 0 {
                return Err(RepoError::Conflict("invite"));
            }
            tx.execute(
                "INSERT INTO invite_redemptions (id, invite_id, user_id, ip, redeemed_at)
                VALUES ($1, $2, $3, $4, $5)",
                args![
                    redeem.redemption_id,
                    redeem.invite_id,
                    new.id,
                    redeem.ip,
                    now
                ],
            )
            .await?;
        }
        tx.commit().await?;
        Ok(user)
    }

    async fn update(&self, id: Uuid, patch: UserPatch, now: UnixMillis) -> Result<UserRow> {
        let mut tx = self.begin().await?;
        if patch.removes_admin() {
            tx.keep_an_admin_without(id).await?;
        }
        let update = tx.one(
            "UPDATE users SET display_name = COALESCE($2, display_name), role = COALESCE($3, role),
                plan_id = COALESCE($4, plan_id), status = COALESCE($5, status),
                email_verified_at = CASE WHEN $6 THEN $7 ELSE email_verified_at END,
                updated_at = $8
            WHERE id = $1 AND deleted_at IS NULL RETURNING *",
            args![
                id,
                patch.display_name,
                patch.role.as_ref().map(text),
                patch.plan_id,
                patch.status.as_ref().map(text),
                patch.email_verified_at.is_some(),
                patch.email_verified_at.flatten(),
                now,
            ],
        );
        let user = update.await?;
        tx.commit().await?;
        Ok(user)
    }

    async fn anonymise(&self, id: Uuid, now: UnixMillis) -> Result<()> {
        in_tx!(self, tx => tx.anonymise_user(id, now))
    }

    async fn soft_delete(&self, id: Uuid, now: UnixMillis) -> Result<()> {
        let mut tx = self.begin().await?;
        tx.keep_an_admin_without(id).await?;
        let deleted = tx
            .execute(
                "UPDATE users SET deleted_at = $2, updated_at = $2
                WHERE id = $1 AND deleted_at IS NULL",
                args![id, now],
            )
            .await?;
        if deleted == 0 {
            return Err(RepoError::NotFound);
        }
        let reason = text(&RevokeReason::UserDisabled);
        tx.execute(REVOKE_SESSIONS, args![id, now, None::<Uuid>, reason])
            .await?;
        tx.execute(REVOKE_KEYS, args![id, now]).await?;
        tx.commit().await
    }

    async fn count_active_admins(&self) -> Result<u64> {
        self.number(
            "SELECT COUNT(*) AS n FROM users
            WHERE role = 'admin' AND status = 'active' AND deleted_at IS NULL",
            args![],
        )
        .await
    }

    async fn counts(&self, since: UnixMillis) -> Result<(u64, u64)> {
        let all = "SELECT COUNT(*) AS n FROM users WHERE deleted_at IS NULL";
        let active = "SELECT COUNT(*) AS n FROM users u WHERE deleted_at IS NULL
            AND (last_login_at >= $1 OR EXISTS
                (SELECT 1 FROM usage_events e WHERE e.user_id = u.id AND e.created_at >= $1))";
        let all = self.number(all, args![]).await?;
        Ok((all, self.number(active, args![since]).await?))
    }

    async fn touch_login(&self, id: Uuid, now: UnixMillis) -> Result<()> {
        let sql = "UPDATE users SET last_login_at = $2 WHERE id = $1";
        match self.execute(sql, args![id, now]).await? {
            0 => Err(RepoError::NotFound),
            _ => Ok(()),
        }
    }

    async fn theme(&self, id: Uuid) -> Result<Option<String>> {
        let sql = "SELECT theme FROM users WHERE id = $1 AND deleted_at IS NULL";
        let rows = self.rows(sql, args![id]).await?;
        rows.first().ok_or(RepoError::NotFound)?.get("theme")
    }

    async fn set_theme(&self, id: Uuid, theme: &str) -> Result<()> {
        let sql = "UPDATE users SET theme = $2 WHERE id = $1 AND deleted_at IS NULL";
        match self.execute(sql, args![id, theme]).await? {
            0 => Err(RepoError::NotFound),
            _ => Ok(()),
        }
    }
}

#[async_trait]
impl CredentialRepo for SqlRepos {
    async fn get_password_hash(&self, user_id: Uuid) -> Result<Option<String>> {
        let sql = "SELECT password_hash FROM credentials_password WHERE user_id = $1";
        let rows = self.rows(sql, args![user_id]).await?;
        rows.first().map(|r| r.get("password_hash")).transpose()
    }

    async fn set_password_hash(&self, user_id: Uuid, phc: &str, now: UnixMillis) -> Result<()> {
        let mut tx = self.begin().await?;
        tx.lock_live_user(user_id).await?;
        tx.execute(PUT_PASSWORD, args![user_id, phc, now]).await?;
        tx.commit().await
    }

    async fn replace_password_hash(
        &self,
        user_id: Uuid,
        old_phc: &str,
        new_phc: &str,
        now: UnixMillis,
    ) -> Result<bool> {
        let sql = "UPDATE credentials_password SET password_hash = $3, updated_at = $4
            WHERE user_id = $1 AND password_hash = $2
              AND EXISTS (SELECT 1 FROM users WHERE id = $1 AND deleted_at IS NULL)";
        let replaced = self.execute(sql, args![user_id, old_phc, new_phc, now]);
        Ok(replaced.await? > 0)
    }

    async fn change_password(
        &self,
        user_id: Uuid,
        phc: &str,
        keep_family: Option<Uuid>,
        revoke_api_keys: bool,
        now: UnixMillis,
    ) -> Result<()> {
        let mut tx = self.begin().await?;
        tx.lock_live_user(user_id).await?;
        tx.execute(PUT_PASSWORD, args![user_id, phc, now]).await?;
        let reason = text(&RevokeReason::PasswordChanged);
        tx.execute(REVOKE_SESSIONS, args![user_id, now, keep_family, reason])
            .await?;
        if revoke_api_keys {
            tx.execute(REVOKE_KEYS, args![user_id, now]).await?;
        }
        tx.commit().await
    }
}

/// Erasure, for the repository and for units of work.
impl Tx {
    pub(super) async fn anonymise_user(&mut self, id: Uuid, now: UnixMillis) -> Result<()> {
        self.keep_an_admin_without(id).await?; // and locks the user
        let user: UserRow = self
            .one("SELECT * FROM users WHERE id = $1", args![id])
            .await?;
        self.execute(
            "UPDATE users SET email = 'deleted-' || id, email_normalized = 'deleted-' || id,
                display_name = 'deleted-' || id, theme = NULL, deleted_at = COALESCE(deleted_at, $2),
                updated_at = $2
            WHERE id = $1",
            args![id, now],
        )
        .await?;
        for sql in
            DELETE_CREDENTIALS
                .into_iter()
                .chain([CLEAR_REDEMPTIONS, CLEAR_AUDIT, FORGET_REPORTER])
        {
            self.execute(sql, args![id]).await?;
        }
        // Rows from after the account was deleted, and rows of an account that took the address
        // over, are somebody else's.
        let until = user.deleted_at.unwrap_or(UnixMillis(i64::MAX));
        for sql in [ANONYMISE_WAITLIST, ANONYMISE_INVITES] {
            let address = user.email_normalized.as_str();
            self.execute(sql, args![address, now, until, id]).await?;
        }
        Ok(())
    }
}
