//! Credentials other than passwords: `sessions`, `api_keys`, `email_tokens`, `device_codes`. Every
//! lookup that accepts one requires an active, non-deleted user.

use async_trait::async_trait;
use manthan_protocol::time::UnixMillis;
use uuid::Uuid;

use super::users::REVOKE_SESSIONS_RETURNING;
use super::{FromRow, Result, Row, SqlRepos, Tx, args, json, limit, page, text};
use crate::repo::{ApiKeyRepo, DeviceCodeRepo, EmailTokenRepo, RepoError, SessionRepo};
use crate::rows::{
    ApiKeyGuard, ApiKeyRow, ClientKind, DeviceCodeRow, DeviceStatus, EmailTokenPurpose,
    EmailTokenRow, NewApiKey, NewDeviceCode, NewEmailToken, NewSession, Page, PageReq,
    RevokeReason, SessionRow,
};

impl FromRow for SessionRow {
    fn from_row(r: &Row) -> Result<Self> {
        Ok(Self {
            id: r.get("id")?,
            family_id: r.get("family_id")?,
            user_id: r.get("user_id")?,
            token_hash: r.get("token_hash")?,
            parent_id: r.get("parent_id")?,
            client_kind: r.parse("client_kind")?,
            user_agent: r.get("user_agent")?,
            ip: r.get("ip")?,
            auth_time: r.get("auth_time")?,
            created_at: r.get("created_at")?,
            expires_at: r.get("expires_at")?,
            family_expires_at: r.get("family_expires_at")?,
            last_used_at: r.get("last_used_at")?,
            rotated_at: r.get("rotated_at")?,
            revoked_at: r.get("revoked_at")?,
            revoked_reason: r.parse_opt("revoked_reason")?,
        })
    }
}

impl FromRow for ApiKeyRow {
    fn from_row(r: &Row) -> Result<Self> {
        Ok(Self {
            id: r.get("id")?,
            user_id: r.get("user_id")?,
            name: r.get("name")?,
            prefix: r.get("prefix")?,
            key_hash: r.get("key_hash")?,
            scopes: r.json("scopes")?,
            priority: r.parse("priority")?,
            created_at: r.get("created_at")?,
            expires_at: r.get("expires_at")?,
            last_used_at: r.get("last_used_at")?,
            last_used_ip: r.get("last_used_ip")?,
            revoked_at: r.get("revoked_at")?,
            org_id: r.get("org_id")?,
        })
    }
}

impl FromRow for EmailTokenRow {
    fn from_row(r: &Row) -> Result<Self> {
        Ok(Self {
            id: r.get("id")?,
            user_id: r.get("user_id")?,
            purpose: r.parse("purpose")?,
            token_hash: r.get("token_hash")?,
            email: r.get("email")?,
            created_at: r.get("created_at")?,
            expires_at: r.get("expires_at")?,
            used_at: r.get("used_at")?,
        })
    }
}

impl FromRow for DeviceCodeRow {
    fn from_row(r: &Row) -> Result<Self> {
        Ok(Self {
            id: r.get("id")?,
            device_code_hash: r.get("device_code_hash")?,
            user_code: r.get("user_code")?,
            client_id: r.get("client_id")?,
            scopes: r.json("scopes")?,
            status: r.parse("status")?,
            user_id: r.get("user_id")?,
            interval_secs: r.get("interval_secs")?,
            ip: r.get("ip")?,
            created_at: r.get("created_at")?,
            expires_at: r.get("expires_at")?,
            decided_at: r.get("decided_at")?,
            last_polled_at: r.get("last_polled_at")?,
            approved_family_id: r.get("approved_family_id")?,
        })
    }
}

async fn insert_session(tx: &mut Tx, new: NewSession) -> Result<SessionRow> {
    tx.one(
        "INSERT INTO sessions (id, family_id, user_id, token_hash, parent_id, client_kind,
            user_agent, ip, auth_time, created_at, expires_at, family_expires_at)
        VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12) RETURNING *",
        args![
            new.id,
            new.family_id,
            new.user_id,
            new.token_hash,
            new.parent_id,
            text(&new.client_kind),
            new.user_agent,
            new.ip,
            new.auth_time,
            new.created_at,
            new.expires_at,
            new.family_expires_at,
        ],
    )
    .await
}

#[async_trait]
impl SessionRepo for SqlRepos {
    async fn create(&self, new: NewSession, verified_phc: Option<&str>) -> Result<SessionRow> {
        let mut tx = self.begin().await?;
        tx.lock_active_user(new.user_id).await?;
        if let Some(phc) = verified_phc {
            let sql = "SELECT COUNT(*) AS n FROM credentials_password
                WHERE user_id = $1 AND password_hash = $2";
            if tx.number(sql, args![new.user_id, phc]).await? == 0 {
                return Err(RepoError::Conflict("credentials_changed"));
            }
        }
        let row = insert_session(&mut tx, new).await?;
        tx.commit().await?;
        Ok(row)
    }

    async fn find_by_hash(&self, token_hash: &str) -> Result<SessionRow> {
        self.one(
            "SELECT s.* FROM sessions s JOIN users u ON u.id = s.user_id
            WHERE s.token_hash = $1 AND u.deleted_at IS NULL AND u.status = 'active'",
            args![token_hash],
        )
        .await
    }

    async fn rotate(&self, old_id: Uuid, new: NewSession, now: UnixMillis) -> Result<SessionRow> {
        const GET: &str = "SELECT * FROM sessions WHERE id = $1";
        let mut tx = self.begin().await?;
        let old: SessionRow = tx.one(GET, args![old_id]).await?;
        tx.lock_active_user(old.user_id).await?;
        let rotated = tx
            .execute(
                "UPDATE sessions SET rotated_at = $2, last_used_at = $2
                WHERE id = $1 AND rotated_at IS NULL AND revoked_at IS NULL",
                args![old_id, now],
            )
            .await?;
        if rotated == 0 {
            return Err(RepoError::Conflict("reused"));
        }
        let child = NewSession {
            parent_id: Some(old_id),
            client_kind: old.client_kind,
            auth_time: old.auth_time,
            family_expires_at: old.family_expires_at,
            ..new
        };
        let child = insert_session(&mut tx, child).await?;
        tx.commit().await?;
        Ok(child)
    }

    async fn revoke_family(
        &self,
        family_id: Uuid,
        reason: RevokeReason,
        now: UnixMillis,
    ) -> Result<u64> {
        let mut tx = self.begin().await?;
        // The family's first row has the family's id.
        let first = "SELECT * FROM sessions WHERE id = $1";
        let Some(first) = tx.opt::<SessionRow>(first, args![family_id]).await? else {
            return Ok(0);
        };
        tx.lock_user(first.user_id).await?;
        let revoked = tx
            .execute(
                "UPDATE sessions SET revoked_at = $2, revoked_reason = $3
                WHERE family_id = $1 AND revoked_at IS NULL",
                args![family_id, now, text(&reason)],
            )
            .await?;
        tx.commit().await?;
        Ok(revoked)
    }

    async fn revoke_all_for_user(
        &self,
        user_id: Uuid,
        except_family: Option<Uuid>,
        reason: RevokeReason,
        now: UnixMillis,
    ) -> Result<u64> {
        let mut tx = self.begin().await?;
        tx.lock_user(user_id).await?;
        let args = args![user_id, now, except_family, text(&reason)];
        let rows: Vec<SessionRow> = tx.all(REVOKE_SESSIONS_RETURNING, args).await?;
        tx.commit().await?;
        let families: std::collections::BTreeSet<Uuid> = rows.iter().map(|r| r.family_id).collect();
        Ok(families.len() as u64)
    }

    async fn revoked_families_since(&self, since: UnixMillis) -> Result<Vec<Uuid>> {
        let sql =
            "SELECT DISTINCT family_id FROM sessions WHERE revoked_at >= $1 ORDER BY family_id";
        let rows = self.rows(sql, args![since]).await?;
        rows.iter().map(|r| r.get("family_id")).collect()
    }

    async fn family(&self, family_id: Uuid) -> Result<(ClientKind, bool)> {
        // The family's first row has the family's id; a revocation marks every row.
        let sql = "SELECT s.client_kind, s.revoked_at FROM sessions s
            JOIN users u ON u.id = s.user_id
            WHERE s.id = $1 AND u.status = 'active' AND u.deleted_at IS NULL";
        let rows = self.rows(sql, args![family_id]).await?;
        let row = rows.first().ok_or(RepoError::NotFound)?;
        let revoked: Option<UnixMillis> = row.get("revoked_at")?;
        Ok((row.parse("client_kind")?, revoked.is_some()))
    }

    async fn families_of(&self, user_id: Uuid, limit: u32) -> Result<Vec<SessionRow>> {
        let sql = "SELECT * FROM sessions WHERE user_id = $1 AND id = family_id
            ORDER BY created_at DESC, id DESC LIMIT $2";
        self.all(sql, args![user_id, i64::from(limit)]).await
    }
}

const COUNT_ACTIVE_KEYS: &str = "SELECT COUNT(*) AS n FROM api_keys
    WHERE user_id = $1 AND revoked_at IS NULL AND (expires_at IS NULL OR expires_at > $2)";

#[async_trait]
impl ApiKeyRepo for SqlRepos {
    async fn create(&self, new: NewApiKey, guard: ApiKeyGuard) -> Result<ApiKeyRow> {
        let mut tx = self.begin().await?;
        tx.lock_active_user(new.user_id).await?;
        if let Some(family) = guard.session_family {
            let sql = "SELECT COUNT(*) AS n FROM sessions WHERE family_id = $1 AND user_id = $2
                AND revoked_at IS NULL AND rotated_at IS NULL
                AND expires_at > $3 AND family_expires_at > $3";
            let args = args![family, new.user_id, new.created_at];
            if tx.number(sql, args).await? == 0 {
                return Err(RepoError::Conflict("session_revoked"));
            }
        }
        if let Some(max) = guard.max_active {
            let args = args![new.user_id, new.created_at];
            if tx.number(COUNT_ACTIVE_KEYS, args).await? >= max {
                return Err(RepoError::Conflict("key_limit"));
            }
        }
        let insert = tx.one(
            "INSERT INTO api_keys (id, user_id, name, prefix, key_hash, scopes, priority, created_at,
                expires_at, org_id)
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10) RETURNING *",
            args![
                new.id,
                new.user_id,
                new.name,
                new.prefix,
                new.key_hash,
                json(&new.scopes)?,
                text(&new.priority),
                new.created_at,
                new.expires_at,
                new.org_id,
            ],
        );
        let row = insert.await?;
        tx.commit().await?;
        Ok(row)
    }

    async fn find_by_prefix(&self, prefix: &str) -> Result<ApiKeyRow> {
        self.one(
            "SELECT k.* FROM api_keys k JOIN users u ON u.id = k.user_id
            WHERE k.prefix = $1 AND u.deleted_at IS NULL AND u.status = 'active'",
            args![prefix],
        )
        .await
    }

    async fn list_for_user(&self, user_id: Uuid, req: PageReq) -> Result<Page<ApiKeyRow>> {
        let rows = self.all(
            "SELECT * FROM api_keys WHERE user_id = $1 AND ($2 IS NULL OR id < $2)
            ORDER BY id DESC LIMIT $3",
            args![user_id, req.after, limit(req)],
        );
        Ok(page(rows.await?, req))
    }

    async fn count_active(&self, user_id: Uuid, now: UnixMillis) -> Result<u64> {
        self.number(COUNT_ACTIVE_KEYS, args![user_id, now]).await
    }

    async fn revoke(&self, id: Uuid, user_id: Option<Uuid>, now: UnixMillis) -> Result<()> {
        let sql = "UPDATE api_keys SET revoked_at = COALESCE(revoked_at, $3)
            WHERE id = $1 AND ($2 IS NULL OR user_id = $2)";
        match self.execute(sql, args![id, user_id, now]).await? {
            0 => Err(RepoError::NotFound),
            _ => Ok(()),
        }
    }

    async fn touch_last_used(&self, mut batch: Vec<(Uuid, UnixMillis, String)>) -> Result<()> {
        // The same order everywhere, so two gateways cannot deadlock on Postgres.
        batch.sort_by_key(|(id, at, _)| (*id, *at));
        let mut tx = self.begin().await?;
        for (id, at, ip) in batch {
            let sql = "UPDATE api_keys SET last_used_at = $2, last_used_ip = $3 WHERE id = $1";
            tx.execute(sql, args![id, at, ip]).await?;
        }
        tx.commit().await
    }
}

#[async_trait]
impl EmailTokenRepo for SqlRepos {
    async fn issue(&self, new: NewEmailToken) -> Result<()> {
        let mut tx = self.begin().await?;
        tx.lock_user(new.user_id).await?; // or two at once would both stay valid
        tx.execute(
            "UPDATE email_tokens SET used_at = CASE WHEN created_at > $3 THEN created_at ELSE $3 END
            WHERE user_id = $1 AND purpose = $2 AND used_at IS NULL",
            args![new.user_id, text(&new.purpose), new.created_at],
        )
        .await?;
        tx.execute(
            "INSERT INTO email_tokens (id, user_id, purpose, token_hash, email, created_at, expires_at)
            VALUES ($1, $2, $3, $4, $5, $6, $7)",
            args![
                new.id,
                new.user_id,
                text(&new.purpose),
                new.token_hash,
                new.email,
                new.created_at,
                new.expires_at,
            ],
        )
        .await?;
        tx.commit().await
    }

    async fn consume(
        &self,
        token_hash: &str,
        purpose: EmailTokenPurpose,
        now: UnixMillis,
    ) -> Result<EmailTokenRow> {
        self.one(
            "UPDATE email_tokens SET used_at = $3
            WHERE token_hash = $1 AND purpose = $2 AND used_at IS NULL AND expires_at > $3
              AND EXISTS (SELECT 1 FROM users u WHERE u.id = email_tokens.user_id
                          AND u.deleted_at IS NULL AND u.status = 'active')
            RETURNING *",
            args![token_hash, text(&purpose), now],
        )
        .await
    }
}

const GET_DEVICE_CODE: &str = "SELECT * FROM device_codes WHERE id = $1";

/// True for a code whose approval is void: the approving family was revoked, or a session of the
/// user was revoked at or after the approval (a password reset, "sign out everywhere").
macro_rules! approval_revoked {
    () => {
        "SELECT 1 FROM sessions s
        WHERE s.user_id = device_codes.user_id AND s.revoked_at IS NOT NULL
          AND (s.revoked_at >= device_codes.decided_at
               OR s.family_id = device_codes.approved_family_id)"
    };
}

#[async_trait]
impl DeviceCodeRepo for SqlRepos {
    async fn create(&self, new: NewDeviceCode) -> Result<DeviceCodeRow> {
        self.one(
            "INSERT INTO device_codes (id, device_code_hash, user_code, client_id, scopes, status,
                interval_secs, ip, created_at, expires_at)
            VALUES ($1, $2, $3, $4, $5, 'pending', $6, $7, $8, $9) RETURNING *",
            args![
                new.id,
                new.device_code_hash,
                new.user_code,
                new.client_id,
                json(&new.scopes)?,
                new.interval_secs,
                new.ip,
                new.created_at,
                new.expires_at,
            ],
        )
        .await
    }

    async fn find_by_device_hash(&self, hash: &str) -> Result<DeviceCodeRow> {
        let sql = "SELECT * FROM device_codes WHERE device_code_hash = $1";
        self.one(sql, args![hash]).await
    }

    async fn find_pending_by_user_code(
        &self,
        user_code: &str,
        now: UnixMillis,
    ) -> Result<DeviceCodeRow> {
        self.one(
            "SELECT * FROM device_codes
            WHERE user_code = $1 AND status = 'pending' AND expires_at > $2",
            args![user_code, now],
        )
        .await
    }

    async fn decide(
        &self,
        id: Uuid,
        user_id: Uuid,
        approve: bool,
        family_id: Option<Uuid>,
        now: UnixMillis,
    ) -> Result<DeviceCodeRow> {
        let status = if approve {
            DeviceStatus::Approved
        } else {
            DeviceStatus::Denied
        };
        let decided = self.opt(
            "UPDATE device_codes
            SET status = $2, user_id = $3, decided_at = $4, approved_family_id = $5
            WHERE id = $1 AND status = 'pending' AND expires_at > $4 RETURNING *",
            args![
                id,
                text(&status),
                user_id,
                now,
                family_id.filter(|_| approve)
            ],
        );
        if let Some(row) = decided.await? {
            return Ok(row);
        }
        self.one::<DeviceCodeRow>(GET_DEVICE_CODE, args![id])
            .await?;
        Err(RepoError::Conflict("decided"))
    }

    async fn consume(&self, id: Uuid, now: UnixMillis) -> Result<DeviceCodeRow> {
        let consumed = self.opt(
            concat!(
                "UPDATE device_codes SET status = 'consumed'
                WHERE id = $1 AND status = 'approved' AND expires_at > $2
                  AND EXISTS (SELECT 1 FROM users u WHERE u.id = device_codes.user_id
                              AND u.deleted_at IS NULL AND u.status = 'active')
                  AND NOT EXISTS (",
                approval_revoked!(),
                ") RETURNING *"
            ),
            args![id, now],
        );
        if let Some(row) = consumed.await? {
            return Ok(row);
        }
        let row: DeviceCodeRow = self.one(GET_DEVICE_CODE, args![id]).await?;
        if row.status == DeviceStatus::Approved && row.expires_at > now {
            let sql = concat!(
                "SELECT COUNT(*) AS n FROM device_codes WHERE id = $1 AND EXISTS (",
                approval_revoked!(),
                ")"
            );
            if self.number(sql, args![id]).await? > 0 {
                return Err(RepoError::Conflict("approval_revoked"));
            }
            return Err(RepoError::NotFound); // the user is not active
        }
        Err(RepoError::Conflict("consumed"))
    }

    async fn record_poll(
        &self,
        id: Uuid,
        now: UnixMillis,
        new_interval_secs: Option<u32>,
    ) -> Result<()> {
        let sql = "UPDATE device_codes
            SET last_polled_at = $2, interval_secs = COALESCE($3, interval_secs) WHERE id = $1";
        match self.execute(sql, args![id, now, new_interval_secs]).await? {
            0 => Err(RepoError::NotFound),
            _ => Ok(()),
        }
    }

    async fn count_pending_for_ip(&self, ip: &str, now: UnixMillis) -> Result<u64> {
        self.number(
            "SELECT COUNT(*) AS n FROM device_codes
            WHERE ip = $1 AND status = 'pending' AND expires_at > $2",
            args![ip, now],
        )
        .await
    }

    async fn expire_before(&self, now: UnixMillis) -> Result<u64> {
        let sql = "UPDATE device_codes SET status = 'expired'
            WHERE status = 'pending' AND expires_at <= $1";
        self.execute(sql, args![now]).await
    }
}
