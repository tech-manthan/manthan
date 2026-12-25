//! What admins manage: `invites`, `waitlist`, `plans`, flag overrides and rules, `audit_log`.

use async_trait::async_trait;
use manthan_protocol::manthan::admin::WaitlistStatus;
use manthan_protocol::manthan::flags::RuleMatch;
use manthan_protocol::time::UnixMillis;
use serde_json::Value;
use uuid::Uuid;

use super::{FromRow, Result, Row, SqlRepos, Tx, args, in_tx, json, limit, page, text};
use crate::repo::{AuditRepo, FlagRepo, InviteRepo, PlanRepo, RepoError, WaitlistRepo};
use crate::rows::{
    Actor, AuditQuery, AuditRow, FlagOverrideRow, FlagRows, FlagRulePatch, FlagRuleRow,
    InviteFilter, InviteRow, NewAuditRow, NewFlagRule, NewInvite, NewPlan, NewWaitlistEntry, Page,
    PageReq, PlanPatch, PlanRow, RedemptionRow, SkippedRow, WaitlistDecision, WaitlistRow,
};

// --- invites and waitlist ------------------------------------------------------------------------

impl FromRow for InviteRow {
    fn from_row(r: &Row) -> Result<Self> {
        Ok(Self {
            id: r.get("id")?,
            code_hash: r.get("code_hash")?,
            code_hint: r.get("code_hint")?,
            created_by: r.get("created_by")?,
            role: r.parse("role")?,
            plan_id: r.get("plan_id")?,
            max_uses: r.get("max_uses")?,
            uses_count: r.get("uses_count")?,
            email_lock: r.get("email_lock")?,
            note: r.get("note")?,
            source: r.parse("source")?,
            created_at: r.get("created_at")?,
            expires_at: r.get("expires_at")?,
            revoked_at: r.get("revoked_at")?,
        })
    }
}

impl FromRow for RedemptionRow {
    fn from_row(r: &Row) -> Result<Self> {
        Ok(Self {
            id: r.get("id")?,
            invite_id: r.get("invite_id")?,
            user_id: r.get("user_id")?,
            ip: r.get("ip")?,
            redeemed_at: r.get("redeemed_at")?,
        })
    }
}

impl FromRow for WaitlistRow {
    fn from_row(r: &Row) -> Result<Self> {
        Ok(Self {
            id: r.get("id")?,
            email: r.get("email")?,
            email_normalized: r.get("email_normalized")?,
            display_name: r.get("display_name")?,
            message: r.get("message")?,
            status: r.parse("status")?,
            ip: r.get("ip")?,
            created_at: r.get("created_at")?,
            decided_at: r.get("decided_at")?,
            decided_by: r.get("decided_by")?,
            decision_note: r.get("decision_note")?,
            invite_id: r.get("invite_id")?,
        })
    }
}

async fn insert_invite(tx: &mut Tx, new: NewInvite) -> Result<InviteRow> {
    tx.one(
        "INSERT INTO invites (id, code_hash, code_hint, created_by, role, plan_id, max_uses,
            email_lock, note, source, created_at, expires_at)
        VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12) RETURNING *",
        args![
            new.id,
            new.code_hash,
            new.code_hint,
            new.created_by,
            text(&new.role),
            new.plan_id,
            new.max_uses,
            new.email_lock,
            new.note,
            text(&new.source),
            new.created_at,
            new.expires_at,
        ],
    )
    .await
}

#[async_trait]
impl InviteRepo for SqlRepos {
    async fn create(&self, new: NewInvite) -> Result<InviteRow> {
        let mut tx = self.begin().await?;
        let row = insert_invite(&mut tx, new).await?;
        tx.commit().await?;
        Ok(row)
    }

    async fn find_by_hash(&self, code_hash: &str) -> Result<InviteRow> {
        self.one(
            "SELECT * FROM invites WHERE code_hash = $1",
            args![code_hash],
        )
        .await
    }

    async fn get(&self, id: Uuid) -> Result<InviteRow> {
        self.one("SELECT * FROM invites WHERE id = $1", args![id])
            .await
    }

    async fn list(&self, filter: InviteFilter, req: PageReq) -> Result<Page<InviteRow>> {
        // The CASE is `InviteRow::status`.
        let rows = self.all(
            "SELECT * FROM invites
            WHERE ($1 IS NULL OR id < $1) AND ($2 IS NULL OR created_by = $2)
              AND ($3 IS NULL OR $3 = CASE WHEN revoked_at IS NOT NULL THEN 'revoked'
                                           WHEN uses_count >= max_uses THEN 'used_up'
                                           WHEN expires_at <= $4 THEN 'expired'
                                           ELSE 'active' END)
            ORDER BY id DESC LIMIT $5",
            args![
                req.after,
                filter.created_by,
                filter.status.as_ref().map(text),
                filter.now,
                limit(req),
            ],
        );
        Ok(page(rows.await?, req))
    }

    async fn count_active_by_creator(&self, user_id: Uuid, now: UnixMillis) -> Result<u64> {
        self.number(
            "SELECT COUNT(*) AS n FROM invites WHERE created_by = $1 AND revoked_at IS NULL
              AND uses_count < max_uses AND expires_at > $2",
            args![user_id, now],
        )
        .await
    }

    async fn revoke(&self, id: Uuid, by: Option<Uuid>, now: UnixMillis) -> Result<()> {
        let sql = "UPDATE invites SET revoked_at = COALESCE(revoked_at, $3)
            WHERE id = $1 AND ($2 IS NULL OR created_by = $2)";
        match self.execute(sql, args![id, by, now]).await? {
            0 => Err(RepoError::NotFound),
            _ => Ok(()),
        }
    }

    async fn redemptions(&self, id: Uuid) -> Result<Vec<RedemptionRow>> {
        let sql = "SELECT * FROM invite_redemptions WHERE invite_id = $1 ORDER BY id";
        self.all(sql, args![id]).await
    }

    async fn spend(&self, id: Uuid, now: UnixMillis) -> Result<()> {
        // One conditional statement, like the redemption in `UserRepo::create`.
        let sql = "UPDATE invites SET uses_count = uses_count + 1
            WHERE id = $1 AND revoked_at IS NULL AND expires_at > $2 AND uses_count < max_uses";
        match self.execute(sql, args![id, now]).await? {
            0 => Err(RepoError::Conflict("invite")),
            _ => Ok(()),
        }
    }
}

#[async_trait]
impl WaitlistRepo for SqlRepos {
    async fn join(&self, new: NewWaitlistEntry) -> Result<WaitlistRow> {
        let mut tx = self.begin().await?;
        // The no-op update makes the existing row come back, and cannot miss it the way
        // `DO NOTHING` followed by a SELECT could.
        let row: WaitlistRow = tx
            .one(
                "INSERT INTO waitlist (id, email, email_normalized, display_name, message, status, ip,
                    created_at)
                VALUES ($1, $2, $3, $4, $5, 'pending', $6, $7)
                ON CONFLICT (email_normalized) WHERE status = 'pending'
                DO UPDATE SET status = waitlist.status
                RETURNING *",
                args![
                    new.id,
                    new.email,
                    new.email_normalized,
                    new.display_name,
                    new.message,
                    new.ip,
                    new.created_at,
                ],
            )
            .await?;
        tx.commit().await?;
        Ok(row)
    }

    async fn list(
        &self,
        status: Option<WaitlistStatus>,
        req: PageReq,
    ) -> Result<Page<WaitlistRow>> {
        let rows = self.all(
            "SELECT * FROM waitlist WHERE ($1 IS NULL OR id < $1) AND ($2 IS NULL OR status = $2)
            ORDER BY id DESC LIMIT $3",
            args![req.after, status.as_ref().map(text), limit(req)],
        );
        Ok(page(rows.await?, req))
    }

    async fn decide(
        &self,
        id: Uuid,
        decision: WaitlistDecision,
        now: UnixMillis,
    ) -> Result<WaitlistRow> {
        let (status, by, note, invite) = match decision {
            WaitlistDecision::Approve { by, note, invite } => {
                (WaitlistStatus::Approved, by, note, Some(invite))
            }
            WaitlistDecision::Deny { by, note } => (WaitlistStatus::Denied, by, note, None),
        };
        let mut tx = self.begin().await?;
        // Claim the entry first; the invite follows only if this decision won.
        let claimed = tx.opt::<WaitlistRow>(
            "UPDATE waitlist SET status = $2, decided_at = $3, decided_by = $4, decision_note = $5
            WHERE id = $1 AND status = 'pending' RETURNING *",
            args![id, text(&status), now, by, note],
        );
        let Some(mut row) = claimed.await? else {
            let get = "SELECT * FROM waitlist WHERE id = $1";
            tx.one::<WaitlistRow>(get, args![id]).await?;
            return Err(RepoError::Conflict("decided"));
        };
        if let Some(invite) = invite {
            let invite = insert_invite(&mut tx, invite).await?;
            let sql = "UPDATE waitlist SET invite_id = $2 WHERE id = $1";
            tx.execute(sql, args![id, invite.id]).await?;
            row.invite_id = Some(invite.id);
        }
        tx.commit().await?;
        Ok(row)
    }
}

// --- plans ---------------------------------------------------------------------------------------

impl FromRow for PlanRow {
    fn from_row(r: &Row) -> Result<Self> {
        Ok(Self {
            id: r.get("id")?,
            name: r.get("name")?,
            display_name: r.get("display_name")?,
            description: r.get("description")?,
            rpm: r.get("rpm")?,
            tokens_per_day: r.get("tokens_per_day")?,
            concurrent_streams: r.get("concurrent_streams")?,
            max_context: r.get("max_context")?,
            max_output_tokens: r.get("max_output_tokens")?,
            allowed_models: r.json("allowed_models")?,
            priority_max: r.parse("priority_max")?,
            tokens_per_month: r.get("tokens_per_month")?,
            builtin: r.get("builtin")?,
            created_at: r.get("created_at")?,
            updated_at: r.get("updated_at")?,
            deleted_at: r.get("deleted_at")?,
        })
    }
}

#[async_trait]
impl PlanRepo for SqlRepos {
    async fn list(&self) -> Result<Vec<PlanRow>> {
        self.all(
            "SELECT * FROM plans WHERE deleted_at IS NULL ORDER BY id",
            args![],
        )
        .await
    }

    async fn get(&self, id: Uuid) -> Result<PlanRow> {
        self.one("SELECT * FROM plans WHERE id = $1", args![id])
            .await
    }

    async fn get_by_name(&self, name: &str) -> Result<PlanRow> {
        let sql = "SELECT * FROM plans WHERE name = $1 AND deleted_at IS NULL";
        self.one(sql, args![name]).await
    }

    async fn create(&self, new: NewPlan) -> Result<PlanRow> {
        in_tx!(self, tx => tx.create_plan(new))
    }

    async fn update(&self, id: Uuid, patch: PlanPatch, now: UnixMillis) -> Result<PlanRow> {
        in_tx!(self, tx => tx.update_plan(id, patch, now))
    }

    async fn count_users(&self, id: Uuid) -> Result<u64> {
        let sql = "SELECT COUNT(*) AS n FROM users WHERE plan_id = $1 AND deleted_at IS NULL";
        self.number(sql, args![id]).await
    }

    async fn soft_delete(&self, id: Uuid, now: UnixMillis) -> Result<()> {
        in_tx!(self, tx => tx.delete_plan(id, now))
    }
}

/// Plan writes, for the repository and for units of work.
impl Tx {
    pub(super) async fn create_plan(&mut self, new: NewPlan) -> Result<PlanRow> {
        self.one(
            "INSERT INTO plans (id, name, display_name, description, rpm, tokens_per_day,
                concurrent_streams, max_context, max_output_tokens, allowed_models, priority_max,
                builtin, created_at, updated_at, tokens_per_month)
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, FALSE, $12, $12, $13) RETURNING *",
            args![
                new.id,
                new.name,
                new.display_name,
                new.description,
                new.rpm,
                new.tokens_per_day,
                new.concurrent_streams,
                new.max_context,
                new.max_output_tokens,
                json(&new.allowed_models)?,
                text(&new.priority_max),
                new.created_at,
                new.tokens_per_month,
            ],
        )
        .await
    }

    pub(super) async fn update_plan(
        &mut self,
        id: Uuid,
        patch: PlanPatch,
        now: UnixMillis,
    ) -> Result<PlanRow> {
        self.one(
            "UPDATE plans SET display_name = COALESCE($2, display_name),
                description = COALESCE($3, description), rpm = COALESCE($4, rpm),
                tokens_per_day = COALESCE($5, tokens_per_day),
                concurrent_streams = COALESCE($6, concurrent_streams),
                max_context = COALESCE($7, max_context),
                max_output_tokens = COALESCE($8, max_output_tokens),
                allowed_models = COALESCE($9, allowed_models),
                priority_max = COALESCE($10, priority_max), updated_at = $11,
                tokens_per_month = COALESCE($12, tokens_per_month)
            WHERE id = $1 AND deleted_at IS NULL RETURNING *",
            args![
                id,
                patch.display_name,
                patch.description,
                patch.rpm,
                patch.tokens_per_day,
                patch.concurrent_streams,
                patch.max_context,
                patch.max_output_tokens,
                patch.allowed_models.as_ref().map(json).transpose()?,
                patch.priority_max.as_ref().map(text),
                now,
                patch.tokens_per_month,
            ],
        )
        .await
    }

    pub(super) async fn delete_plan(&mut self, id: Uuid, now: UnixMillis) -> Result<()> {
        let deleted = self.execute(
            "UPDATE plans SET deleted_at = $2, updated_at = $2
            WHERE id = $1 AND deleted_at IS NULL AND builtin = FALSE
              AND NOT EXISTS (SELECT 1 FROM users WHERE plan_id = $1 AND deleted_at IS NULL)
              AND NOT EXISTS (SELECT 1 FROM invites WHERE plan_id = $1 AND revoked_at IS NULL
                              AND uses_count < max_uses AND expires_at > $2)",
            args![id, now],
        );
        if deleted.await? > 0 {
            return Ok(());
        }
        let live = "SELECT * FROM plans WHERE id = $1 AND deleted_at IS NULL";
        let plan: PlanRow = self.one(live, args![id]).await?;
        Err(RepoError::Conflict(if plan.builtin {
            "builtin"
        } else {
            "in_use"
        }))
    }
}

// --- flags ---------------------------------------------------------------------------------------

impl FromRow for FlagOverrideRow {
    fn from_row(r: &Row) -> Result<Self> {
        Ok(Self {
            id: r.get("id")?,
            flag_key: r.get("flag_key")?,
            value: r.json("value_json")?,
            note: r.get("note")?,
            updated_by: r.get("updated_by")?,
            created_at: r.get("created_at")?,
            updated_at: r.get("updated_at")?,
        })
    }
}

impl FromRow for FlagRuleRow {
    fn from_row(r: &Row) -> Result<Self> {
        rule_with(r, r.json("match_json")?, r.json("value_json")?)
    }
}

fn rule_with(r: &Row, condition: RuleMatch, value: Value) -> Result<FlagRuleRow> {
    Ok(FlagRuleRow {
        id: r.get("id")?,
        flag_key: r.get("flag_key")?,
        priority: r.get("priority")?,
        condition,
        value,
        enabled: r.get("enabled")?,
        description: r.get("description")?,
        created_by: r.get("created_by")?,
        created_at: r.get("created_at")?,
        updated_at: r.get("updated_at")?,
    })
}

/// The value of an override that is being replaced or deleted. An unreadable one must not prevent
/// that, or the row could never be repaired.
fn replaced_value(old: &Row) -> Value {
    old.json("value_json").unwrap_or_default()
}

/// Like [`replaced_value`], for a rule.
fn replaced_rule(old: Option<&Row>) -> Result<FlagRuleRow> {
    let old = old.ok_or(RepoError::NotFound)?;
    let condition = old.json("match_json").unwrap_or_default();
    rule_with(old, condition, replaced_value(old))
}

fn decodable<T: FromRow>(table: &'static str, rows: &[Row]) -> FlagRows<T> {
    let mut out = FlagRows {
        rows: Vec::new(),
        skipped: Vec::new(),
    };
    for row in rows {
        match T::from_row(row) {
            Ok(decoded) => out.rows.push(decoded),
            Err(error) => out.skipped.push(SkippedRow {
                table,
                id: row.get("id").unwrap_or_default(),
                flag_key: row.get("flag_key").unwrap_or_default(),
                reason: error.to_string(),
            }),
        }
    }
    out
}

#[async_trait]
impl FlagRepo for SqlRepos {
    async fn overrides(&self) -> Result<FlagRows<FlagOverrideRow>> {
        let sql = "SELECT * FROM flag_overrides ORDER BY id";
        Ok(decodable("flag_overrides", &self.rows(sql, args![]).await?))
    }

    async fn rules(&self) -> Result<FlagRows<FlagRuleRow>> {
        let sql = "SELECT * FROM flag_rules ORDER BY priority, id";
        Ok(decodable("flag_rules", &self.rows(sql, args![]).await?))
    }

    async fn set_override(
        &self,
        key: &str,
        value: &Value,
        note: &str,
        by: Option<Uuid>,
        now: UnixMillis,
    ) -> Result<Option<Value>> {
        in_tx!(self, tx => tx.set_override(key, value, note, by, now))
    }

    async fn clear_override(&self, key: &str) -> Result<Option<Value>> {
        in_tx!(self, tx => tx.clear_override(key))
    }

    async fn create_rule(&self, new: NewFlagRule) -> Result<FlagRuleRow> {
        in_tx!(self, tx => tx.create_rule(new))
    }

    async fn update_rule(
        &self,
        id: Uuid,
        patch: FlagRulePatch,
        now: UnixMillis,
    ) -> Result<(FlagRuleRow, FlagRuleRow)> {
        in_tx!(self, tx => tx.update_rule(id, patch, now))
    }

    async fn delete_rule(&self, id: Uuid) -> Result<FlagRuleRow> {
        in_tx!(self, tx => tx.delete_rule(id))
    }
}

/// Flag writes, for the repository and for units of work.
impl Tx {
    pub(super) async fn set_override(
        &mut self,
        key: &str,
        value: &Value,
        note: &str,
        by: Option<Uuid>,
        now: UnixMillis,
    ) -> Result<Option<Value>> {
        // The no-op update locks the row, so the old value is the one really replaced.
        let lock =
            "UPDATE flag_overrides SET updated_at = updated_at WHERE flag_key = $1 RETURNING *";
        let old = self.rows(lock, args![key]).await?;
        self.execute(
            "INSERT INTO flag_overrides (id, flag_key, value_json, note, updated_by, created_at,
                updated_at)
            VALUES ($1, $2, $3, $4, $5, $6, $6)
            ON CONFLICT (flag_key) DO UPDATE SET value_json = excluded.value_json,
                note = excluded.note, updated_by = excluded.updated_by,
                updated_at = excluded.updated_at",
            args![Uuid::now_v7(), key, json(value)?, note, by, now],
        )
        .await?;
        Ok(old.first().map(replaced_value))
    }

    pub(super) async fn clear_override(&mut self, key: &str) -> Result<Option<Value>> {
        let sql = "DELETE FROM flag_overrides WHERE flag_key = $1 RETURNING *";
        let old = self.rows(sql, args![key]).await?;
        Ok(old.first().map(replaced_value))
    }

    pub(super) async fn create_rule(&mut self, new: NewFlagRule) -> Result<FlagRuleRow> {
        self.one(
            "INSERT INTO flag_rules (id, flag_key, priority, match_json, value_json, enabled,
                description, created_by, created_at, updated_at)
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $9) RETURNING *",
            args![
                new.id,
                new.flag_key,
                new.priority,
                json(&new.condition)?,
                json(&new.value)?,
                new.enabled,
                new.description,
                new.created_by,
                new.created_at,
            ],
        )
        .await
    }

    pub(super) async fn update_rule(
        &mut self,
        id: Uuid,
        patch: FlagRulePatch,
        now: UnixMillis,
    ) -> Result<(FlagRuleRow, FlagRuleRow)> {
        let lock = "UPDATE flag_rules SET updated_at = updated_at WHERE id = $1 RETURNING *";
        let old = replaced_rule(self.rows(lock, args![id]).await?.first())?;
        let new: FlagRuleRow = self
            .one(
                "UPDATE flag_rules SET priority = COALESCE($2, priority),
                    match_json = COALESCE($3, match_json), value_json = COALESCE($4, value_json),
                    enabled = COALESCE($5, enabled), description = COALESCE($6, description),
                    updated_at = $7
                WHERE id = $1 RETURNING *",
                args![
                    id,
                    patch.priority,
                    patch.condition.as_ref().map(json).transpose()?,
                    patch.value.as_ref().map(json).transpose()?,
                    patch.enabled,
                    patch.description,
                    now,
                ],
            )
            .await?;
        Ok((old, new))
    }

    pub(super) async fn delete_rule(&mut self, id: Uuid) -> Result<FlagRuleRow> {
        let sql = "DELETE FROM flag_rules WHERE id = $1 RETURNING *";
        replaced_rule(self.rows(sql, args![id]).await?.first())
    }
}

// --- audit ---------------------------------------------------------------------------------------

impl FromRow for AuditRow {
    fn from_row(r: &Row) -> Result<Self> {
        let user = || r.get::<Uuid>("actor_user_id");
        let kind: String = r.get("actor_kind")?;
        let actor = match kind.as_str() {
            "user" => Actor::User(user()?),
            "api_key" => Actor::ApiKey {
                user_id: user()?,
                api_key_id: r.get("actor_api_key_id")?,
            },
            "system" => Actor::System,
            "cli" => Actor::Cli,
            "anonymous" => Actor::Anonymous,
            _ => return Err(RepoError::Database(format!("column actor_kind: {kind}"))),
        };
        Ok(Self {
            id: r.get("id")?,
            occurred_at: r.get("occurred_at")?,
            actor,
            action: r.get("action")?,
            target_kind: r.get("target_kind")?,
            target_id: r.get("target_id")?,
            outcome: r.parse("outcome")?,
            ip: r.get("ip")?,
            user_agent: r.get("user_agent")?,
            request_id: r.get("request_id")?,
            details: r.json("details")?,
        })
    }
}

#[async_trait]
impl AuditRepo for SqlRepos {
    async fn insert(&self, row: NewAuditRow) -> Result<()> {
        in_tx!(self, tx => tx.insert_audit(row))
    }

    async fn list(&self, q: AuditQuery, req: PageReq) -> Result<Page<AuditRow>> {
        // `substr`, not `LIKE`: SQLite's LIKE ignores ASCII case.
        let rows = self.all(
            "SELECT * FROM audit_log
            WHERE ($1 IS NULL OR id < $1) AND ($2 IS NULL OR actor_user_id = $2)
              AND ($3 IS NULL OR substr(action, 1, length($3)) = $3)
              AND ($4 IS NULL OR target_kind = $4) AND ($5 IS NULL OR target_id = $5)
              AND ($6 IS NULL OR occurred_at >= $6) AND ($7 IS NULL OR occurred_at < $7)
            ORDER BY id DESC LIMIT $8",
            args![
                req.after,
                q.actor_user_id,
                q.action_prefix,
                q.target_kind,
                q.target_id,
                q.from,
                q.to,
                limit(req),
            ],
        );
        Ok(page(rows.await?, req))
    }

    async fn delete_before(&self, before: UnixMillis) -> Result<u64> {
        self.execute(
            "DELETE FROM audit_log WHERE occurred_at < $1",
            args![before],
        )
        .await
    }
}

/// The audit insert, for the repository and for units of work.
impl Tx {
    pub(super) async fn insert_audit(&mut self, row: NewAuditRow) -> Result<()> {
        let api_key_id = match row.actor {
            Actor::ApiKey { api_key_id, .. } => Some(api_key_id),
            _ => None,
        };
        self.execute(
            "INSERT INTO audit_log (id, occurred_at, actor_kind, actor_user_id, actor_api_key_id,
                action, target_kind, target_id, outcome, ip, user_agent, request_id, details)
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13)",
            args![
                row.id,
                row.occurred_at,
                row.actor.kind(),
                row.actor.user_id(),
                api_key_id,
                row.action,
                row.target_kind,
                row.target_id,
                text(&row.outcome),
                row.ip,
                row.user_agent,
                row.request_id,
                json(&row.details)?,
            ],
        )
        .await
        .map(drop)
    }
}
