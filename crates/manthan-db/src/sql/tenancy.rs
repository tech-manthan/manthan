//! Organisations, memberships, teams and SCIM tokens (`docs/specs/server-v1.md` § Organisations).
//!
//! Every read inside an org names the org and joins the live `organizations` row, so a deleted
//! org and the rows of another org are `NotFound`. Writes that check the last owner first lock the
//! org row, so two removals cannot both see "another owner is left".

use async_trait::async_trait;
use manthan_protocol::time::UnixMillis;
use uuid::Uuid;

use super::{FromRow, Result, Row, SqlRepos, Tx, args, json, limit, page, text};
use crate::repo::RepoError;
use crate::rows::{Page, PageReq};
use crate::tenancy::{
    MembershipRow, NewMembership, NewOrganization, NewScimToken, NewTeam, OrgRepo, OrgRole,
    OrganizationPatch, OrganizationRow, ScimTokenRow, TeamMemberRow, TeamPatch, TeamRow,
};

impl FromRow for OrganizationRow {
    fn from_row(r: &Row) -> Result<Self> {
        let percent: u32 = r.get("budget_alert_percent")?;
        Ok(Self {
            id: r.get("id")?,
            slug: r.get("slug")?,
            display_name: r.get("display_name")?,
            plan_id: r.get("plan_id")?,
            require_mfa: r.get("require_mfa")?,
            budget_tokens_per_month: r.get("budget_tokens_per_month")?,
            budget_alert_percent: u8::try_from(percent).unwrap_or(100),
            budget_alerted_at: r.get("budget_alerted_at")?,
            settings: r.json("settings")?,
            created_by: r.get("created_by")?,
            created_at: r.get("created_at")?,
            updated_at: r.get("updated_at")?,
            deleted_at: r.get("deleted_at")?,
        })
    }
}

impl FromRow for MembershipRow {
    fn from_row(r: &Row) -> Result<Self> {
        Ok(Self {
            id: r.get("id")?,
            org_id: r.get("org_id")?,
            user_id: r.get("user_id")?,
            role: r.parse("role")?,
            source: r.parse("source")?,
            external_id: r.get("external_id")?,
            created_at: r.get("created_at")?,
            updated_at: r.get("updated_at")?,
        })
    }
}

impl FromRow for TeamRow {
    fn from_row(r: &Row) -> Result<Self> {
        Ok(Self {
            id: r.get("id")?,
            org_id: r.get("org_id")?,
            slug: r.get("slug")?,
            display_name: r.get("display_name")?,
            description: r.get("description")?,
            external_id: r.get("external_id")?,
            created_at: r.get("created_at")?,
            updated_at: r.get("updated_at")?,
            deleted_at: r.get("deleted_at")?,
        })
    }
}

impl FromRow for TeamMemberRow {
    fn from_row(r: &Row) -> Result<Self> {
        Ok(Self {
            team_id: r.get("team_id")?,
            org_id: r.get("org_id")?,
            user_id: r.get("user_id")?,
            source: r.parse("source")?,
            created_at: r.get("created_at")?,
        })
    }
}

impl FromRow for ScimTokenRow {
    fn from_row(r: &Row) -> Result<Self> {
        Ok(Self {
            id: r.get("id")?,
            org_id: r.get("org_id")?,
            name: r.get("name")?,
            prefix: r.get("prefix")?,
            token_hash: r.get("token_hash")?,
            created_by: r.get("created_by")?,
            created_at: r.get("created_at")?,
            last_used_at: r.get("last_used_at")?,
            revoked_at: r.get("revoked_at")?,
        })
    }
}

impl FromRow for (OrganizationRow, OrgRole) {
    fn from_row(r: &Row) -> Result<Self> {
        Ok((OrganizationRow::from_row(r)?, r.parse("member_role")?))
    }
}

const LIVE_TEAM: &str = "SELECT t.* FROM teams t JOIN organizations o ON o.id = t.org_id
    WHERE t.org_id = $1 AND t.id = $2 AND t.deleted_at IS NULL AND o.deleted_at IS NULL";

const MEMBERSHIP: &str = "SELECT m.* FROM org_memberships m
    JOIN organizations o ON o.id = m.org_id
    WHERE m.org_id = $1 AND m.user_id = $2 AND o.deleted_at IS NULL";

impl Tx {
    /// Queues writes to one org until commit, and checks that it is live.
    async fn lock_live_org(&mut self, org_id: Uuid) -> Result<()> {
        let sql = "UPDATE organizations SET updated_at = updated_at
            WHERE id = $1 AND deleted_at IS NULL";
        match self.execute(sql, args![org_id]).await? {
            0 => Err(RepoError::NotFound),
            _ => Ok(()),
        }
    }

    async fn owners(&mut self, org_id: Uuid) -> Result<u64> {
        let sql = "SELECT COUNT(*) AS n FROM org_memberships WHERE org_id = $1 AND role = 'owner'";
        self.number(sql, args![org_id]).await
    }
}

#[async_trait]
impl OrgRepo for SqlRepos {
    async fn create(&self, new: NewOrganization, owner: NewMembership) -> Result<OrganizationRow> {
        let mut tx = self.begin().await?;
        let org: OrganizationRow = tx
            .one(
                "INSERT INTO organizations (id, slug, display_name, plan_id, created_by, created_at,
                    updated_at)
                VALUES ($1, $2, $3, $4, $5, $6, $6) RETURNING *",
                args![
                    new.id,
                    new.slug,
                    new.display_name,
                    new.plan_id,
                    new.created_by,
                    new.created_at
                ],
            )
            .await?;
        tx.execute(
            "INSERT INTO org_memberships (id, org_id, user_id, role, source, created_at, updated_at)
            VALUES ($1, $2, $3, 'owner', $4, $5, $5)",
            args![
                owner.id,
                org.id,
                owner.user_id,
                text(&owner.source),
                owner.created_at
            ],
        )
        .await?;
        tx.commit().await?;
        Ok(org)
    }

    async fn get(&self, org_id: Uuid) -> Result<OrganizationRow> {
        let sql = "SELECT * FROM organizations WHERE id = $1 AND deleted_at IS NULL";
        self.one(sql, args![org_id]).await
    }

    async fn get_by_slug(&self, slug: &str) -> Result<OrganizationRow> {
        let sql = "SELECT * FROM organizations WHERE slug = $1 AND deleted_at IS NULL";
        self.one(sql, args![slug]).await
    }

    async fn list(&self, req: PageReq) -> Result<Page<OrganizationRow>> {
        let sql = "SELECT * FROM organizations WHERE deleted_at IS NULL
            AND ($1 IS NULL OR id < $1) ORDER BY id DESC LIMIT $2";
        Ok(page(
            self.all(sql, args![req.after, limit(req)]).await?,
            req,
        ))
    }

    async fn list_for_user(&self, user_id: Uuid) -> Result<Vec<(OrganizationRow, OrgRole)>> {
        let sql = "SELECT o.*, m.role AS member_role FROM organizations o
            JOIN org_memberships m ON m.org_id = o.id
            WHERE m.user_id = $1 AND o.deleted_at IS NULL ORDER BY o.id";
        self.all(sql, args![user_id]).await
    }

    async fn update(
        &self,
        org_id: Uuid,
        patch: OrganizationPatch,
        now: UnixMillis,
    ) -> Result<OrganizationRow> {
        let settings = patch.settings.as_ref().map(json).transpose()?;
        self.one(
            "UPDATE organizations SET slug = COALESCE($2, slug),
                display_name = COALESCE($3, display_name),
                plan_id = CASE WHEN $4 THEN $5 ELSE plan_id END,
                require_mfa = COALESCE($6, require_mfa),
                budget_tokens_per_month = CASE WHEN $7 THEN $8 ELSE budget_tokens_per_month END,
                budget_alert_percent = COALESCE($9, budget_alert_percent),
                budget_alerted_at = CASE WHEN $10 THEN $11 ELSE budget_alerted_at END,
                settings = COALESCE($12, settings), updated_at = $13
            WHERE id = $1 AND deleted_at IS NULL RETURNING *",
            args![
                org_id,
                patch.slug,
                patch.display_name,
                patch.plan_id.is_some(),
                patch.plan_id.flatten(),
                patch.require_mfa,
                patch.budget_tokens_per_month.is_some(),
                patch.budget_tokens_per_month.flatten(),
                patch.budget_alert_percent.map(u32::from),
                patch.budget_alerted_at.is_some(),
                patch.budget_alerted_at.flatten(),
                settings,
                now,
            ],
        )
        .await
    }

    async fn soft_delete(&self, org_id: Uuid, now: UnixMillis) -> Result<()> {
        let mut tx = self.begin().await?;
        tx.lock_live_org(org_id).await?;
        let steps: [&'static str; 3] = [
            "UPDATE organizations SET deleted_at = $2, updated_at = $2 WHERE id = $1",
            "UPDATE scim_tokens SET revoked_at = $2 WHERE org_id = $1 AND revoked_at IS NULL",
            "UPDATE api_keys SET revoked_at = $2 WHERE org_id = $1 AND revoked_at IS NULL",
        ];
        for sql in steps {
            tx.execute(sql, args![org_id, now]).await?;
        }
        tx.commit().await
    }

    async fn membership(&self, org_id: Uuid, user_id: Uuid) -> Result<MembershipRow> {
        self.one(MEMBERSHIP, args![org_id, user_id]).await
    }

    async fn members(&self, org_id: Uuid, req: PageReq) -> Result<Page<MembershipRow>> {
        self.get(org_id).await?;
        let sql = "SELECT * FROM org_memberships WHERE org_id = $1
            AND ($2 IS NULL OR id < $2) ORDER BY id DESC LIMIT $3";
        let rows = self.all(sql, args![org_id, req.after, limit(req)]).await?;
        Ok(page(rows, req))
    }

    async fn add_member(&self, new: NewMembership) -> Result<MembershipRow> {
        let mut tx = self.begin().await?;
        tx.lock_live_org(new.org_id).await?;
        let row = tx
            .one(
                "INSERT INTO org_memberships (id, org_id, user_id, role, source, created_at,
                    updated_at)
                VALUES ($1, $2, $3, $4, $5, $6, $6) RETURNING *",
                args![
                    new.id,
                    new.org_id,
                    new.user_id,
                    text(&new.role),
                    text(&new.source),
                    new.created_at
                ],
            )
            .await?;
        tx.commit().await?;
        Ok(row)
    }

    async fn set_role(
        &self,
        org_id: Uuid,
        user_id: Uuid,
        role: OrgRole,
        now: UnixMillis,
    ) -> Result<MembershipRow> {
        let mut tx = self.begin().await?;
        tx.lock_live_org(org_id).await?;
        let current: MembershipRow = tx.one(MEMBERSHIP, args![org_id, user_id]).await?;
        if current.role == OrgRole::Owner && role != OrgRole::Owner && tx.owners(org_id).await? <= 1
        {
            return Err(RepoError::Conflict("last_owner"));
        }
        let row = tx
            .one(
                "UPDATE org_memberships SET role = $3, updated_at = $4
                WHERE org_id = $1 AND user_id = $2 RETURNING *",
                args![org_id, user_id, text(&role), now],
            )
            .await?;
        tx.commit().await?;
        Ok(row)
    }

    async fn remove_member(&self, org_id: Uuid, user_id: Uuid, now: UnixMillis) -> Result<()> {
        let mut tx = self.begin().await?;
        tx.lock_live_org(org_id).await?;
        let current: MembershipRow = tx.one(MEMBERSHIP, args![org_id, user_id]).await?;
        if current.role == OrgRole::Owner && tx.owners(org_id).await? <= 1 {
            return Err(RepoError::Conflict("last_owner"));
        }
        let sql = "DELETE FROM team_memberships WHERE org_id = $1 AND user_id = $2";
        tx.execute(sql, args![org_id, user_id]).await?;
        let sql = "DELETE FROM org_memberships WHERE org_id = $1 AND user_id = $2";
        tx.execute(sql, args![org_id, user_id]).await?;
        let sql = "UPDATE api_keys SET revoked_at = $3
            WHERE org_id = $1 AND user_id = $2 AND revoked_at IS NULL";
        tx.execute(sql, args![org_id, user_id, now]).await?;
        tx.commit().await
    }

    async fn set_member_external_id(
        &self,
        org_id: Uuid,
        user_id: Uuid,
        external_id: Option<String>,
        now: UnixMillis,
    ) -> Result<MembershipRow> {
        let mut tx = self.begin().await?;
        tx.lock_live_org(org_id).await?;
        let row = tx
            .one(
                "UPDATE org_memberships SET external_id = $3, updated_at = $4
                WHERE org_id = $1 AND user_id = $2 RETURNING *",
                args![org_id, user_id, external_id, now],
            )
            .await?;
        tx.commit().await?;
        Ok(row)
    }

    async fn member_by_external_id(
        &self,
        org_id: Uuid,
        external_id: &str,
    ) -> Result<MembershipRow> {
        let sql = "SELECT m.* FROM org_memberships m JOIN organizations o ON o.id = m.org_id
            WHERE m.org_id = $1 AND m.external_id = $2 AND o.deleted_at IS NULL";
        self.one(sql, args![org_id, external_id]).await
    }

    async fn count_owners(&self, org_id: Uuid) -> Result<u64> {
        let sql = "SELECT COUNT(*) AS n FROM org_memberships WHERE org_id = $1 AND role = 'owner'";
        self.number(sql, args![org_id]).await
    }

    async fn count_members(&self, org_id: Uuid) -> Result<u64> {
        let sql = "SELECT COUNT(*) AS n FROM org_memberships WHERE org_id = $1";
        self.number(sql, args![org_id]).await
    }

    async fn create_team(&self, new: NewTeam) -> Result<TeamRow> {
        let mut tx = self.begin().await?;
        tx.lock_live_org(new.org_id).await?;
        let row = tx
            .one(
                "INSERT INTO teams (id, org_id, slug, display_name, description, external_id,
                    created_at, updated_at)
                VALUES ($1, $2, $3, $4, $5, $6, $7, $7) RETURNING *",
                args![
                    new.id,
                    new.org_id,
                    new.slug,
                    new.display_name,
                    new.description,
                    new.external_id,
                    new.created_at
                ],
            )
            .await?;
        tx.commit().await?;
        Ok(row)
    }

    async fn get_team(&self, org_id: Uuid, team_id: Uuid) -> Result<TeamRow> {
        self.one(LIVE_TEAM, args![org_id, team_id]).await
    }

    async fn teams(&self, org_id: Uuid) -> Result<Vec<TeamRow>> {
        self.get(org_id).await?;
        let sql = "SELECT * FROM teams WHERE org_id = $1 AND deleted_at IS NULL ORDER BY id";
        self.all(sql, args![org_id]).await
    }

    async fn update_team(
        &self,
        org_id: Uuid,
        team_id: Uuid,
        patch: TeamPatch,
        now: UnixMillis,
    ) -> Result<TeamRow> {
        self.get_team(org_id, team_id).await?;
        self.one(
            "UPDATE teams SET slug = COALESCE($3, slug), display_name = COALESCE($4, display_name),
                description = COALESCE($5, description),
                external_id = CASE WHEN $6 THEN $7 ELSE external_id END, updated_at = $8
            WHERE org_id = $1 AND id = $2 AND deleted_at IS NULL RETURNING *",
            args![
                org_id,
                team_id,
                patch.slug,
                patch.display_name,
                patch.description,
                patch.external_id.is_some(),
                patch.external_id.flatten(),
                now
            ],
        )
        .await
    }

    async fn delete_team(&self, org_id: Uuid, team_id: Uuid, now: UnixMillis) -> Result<()> {
        let mut tx = self.begin().await?;
        let sql = "UPDATE teams SET deleted_at = $3, updated_at = $3
            WHERE org_id = $1 AND id = $2 AND deleted_at IS NULL
            AND EXISTS (SELECT 1 FROM organizations o WHERE o.id = $1 AND o.deleted_at IS NULL)";
        if tx.execute(sql, args![org_id, team_id, now]).await? == 0 {
            return Err(RepoError::NotFound);
        }
        let sql = "DELETE FROM team_memberships WHERE org_id = $1 AND team_id = $2";
        tx.execute(sql, args![org_id, team_id]).await?;
        tx.commit().await
    }

    async fn add_team_member(&self, member: TeamMemberRow) -> Result<()> {
        let mut tx = self.begin().await?;
        tx.lock_live_org(member.org_id).await?;
        tx.one::<TeamRow>(LIVE_TEAM, args![member.org_id, member.team_id])
            .await?;
        let in_org = tx
            .opt::<MembershipRow>(MEMBERSHIP, args![member.org_id, member.user_id])
            .await?;
        if in_org.is_none() {
            return Err(RepoError::Conflict("not_a_member"));
        }
        tx.execute(
            "INSERT INTO team_memberships (team_id, org_id, user_id, source, created_at)
            VALUES ($1, $2, $3, $4, $5) ON CONFLICT DO NOTHING",
            args![
                member.team_id,
                member.org_id,
                member.user_id,
                text(&member.source),
                member.created_at
            ],
        )
        .await?;
        tx.commit().await
    }

    async fn remove_team_member(&self, org_id: Uuid, team_id: Uuid, user_id: Uuid) -> Result<()> {
        self.get_team(org_id, team_id).await?;
        let sql =
            "DELETE FROM team_memberships WHERE org_id = $1 AND team_id = $2 AND user_id = $3";
        match self.execute(sql, args![org_id, team_id, user_id]).await? {
            0 => Err(RepoError::NotFound),
            _ => Ok(()),
        }
    }

    async fn team_members(&self, org_id: Uuid, team_id: Uuid) -> Result<Vec<TeamMemberRow>> {
        self.get_team(org_id, team_id).await?;
        let sql = "SELECT * FROM team_memberships WHERE org_id = $1 AND team_id = $2
            ORDER BY created_at, user_id";
        self.all(sql, args![org_id, team_id]).await
    }

    async fn teams_of(&self, org_id: Uuid, user_id: Uuid) -> Result<Vec<TeamRow>> {
        let sql = "SELECT t.* FROM teams t
            JOIN team_memberships tm ON tm.team_id = t.id AND tm.org_id = t.org_id
            JOIN organizations o ON o.id = t.org_id
            WHERE t.org_id = $1 AND tm.user_id = $2 AND t.deleted_at IS NULL
                AND o.deleted_at IS NULL
            ORDER BY t.id";
        self.all(sql, args![org_id, user_id]).await
    }

    async fn create_scim_token(&self, new: NewScimToken) -> Result<ScimTokenRow> {
        let mut tx = self.begin().await?;
        tx.lock_live_org(new.org_id).await?;
        let row = tx
            .one(
                "INSERT INTO scim_tokens (id, org_id, name, prefix, token_hash, created_by,
                    created_at)
                VALUES ($1, $2, $3, $4, $5, $6, $7) RETURNING *",
                args![
                    new.id,
                    new.org_id,
                    new.name,
                    new.prefix,
                    new.token_hash,
                    new.created_by,
                    new.created_at
                ],
            )
            .await?;
        tx.commit().await?;
        Ok(row)
    }

    async fn scim_token_by_prefix(&self, prefix: &str) -> Result<ScimTokenRow> {
        let sql = "SELECT t.* FROM scim_tokens t JOIN organizations o ON o.id = t.org_id
            WHERE t.prefix = $1 AND t.revoked_at IS NULL AND o.deleted_at IS NULL";
        self.one(sql, args![prefix]).await
    }

    async fn scim_token_used(&self, token_id: Uuid, now: UnixMillis) -> Result<()> {
        let sql = "UPDATE scim_tokens SET last_used_at = $2 WHERE id = $1";
        self.execute(sql, args![token_id, now]).await?;
        Ok(())
    }

    async fn scim_tokens(&self, org_id: Uuid) -> Result<Vec<ScimTokenRow>> {
        let sql = "SELECT * FROM scim_tokens WHERE org_id = $1 ORDER BY id DESC";
        self.all(sql, args![org_id]).await
    }

    async fn revoke_scim_token(&self, org_id: Uuid, token_id: Uuid, now: UnixMillis) -> Result<()> {
        let sql = "UPDATE scim_tokens SET revoked_at = COALESCE(revoked_at, $3)
            WHERE org_id = $1 AND id = $2";
        match self.execute(sql, args![org_id, token_id, now]).await? {
            0 => Err(RepoError::NotFound),
            _ => Ok(()),
        }
    }
}
