//! [`MemoryOrgs`]: the in-memory [`OrgRepo`] of [`MemoryDb`]. Organisations live in a
//! [`MemoryAppDb`]; the users and API keys they refer to live in the [`MemoryDb`], so adding a
//! member checks the user, and removing one (or deleting the org) revokes the keys that acted in
//! the org, as the SQL does.

use std::sync::Arc;

use async_trait::async_trait;
use manthan_protocol::time::UnixMillis;
use uuid::Uuid;

use super::{MemoryAppDb, MemoryDb};
use crate::repo::RepoError;
use crate::rows::{Page, PageReq};
#[allow(clippy::wildcard_imports)]
use crate::tenancy::*;

type Result<T> = std::result::Result<T, RepoError>;

/// See the module documentation.
pub struct MemoryOrgs {
    pub(super) db: Arc<MemoryDb>,
    pub(super) app: Arc<MemoryAppDb>,
}

impl MemoryOrgs {
    fn revoke_keys(&self, org_id: Uuid, user_id: Option<Uuid>, now: UnixMillis) {
        let _ = self.db.write(|s| {
            for k in s
                .api_keys
                .iter_mut()
                .filter(|k| k.org_id == Some(org_id) && user_id.is_none_or(|u| k.user_id == u))
            {
                k.revoked_at.get_or_insert(now);
            }
            Ok(())
        });
    }

    fn user_exists(&self, user_id: Uuid) -> Result<()> {
        self.db.read(|s| {
            if s.users.iter().any(|u| u.id == user_id) {
                Ok(())
            } else {
                Err(RepoError::ForeignKey("org_memberships.user_id".to_owned()))
            }
        })
    }
}

#[async_trait]
impl OrgRepo for MemoryOrgs {
    async fn create(&self, new: NewOrganization, owner: NewMembership) -> Result<OrganizationRow> {
        self.user_exists(owner.user_id)?;
        self.app.create(new, owner).await
    }
    async fn get(&self, org_id: Uuid) -> Result<OrganizationRow> {
        self.app.get(org_id).await
    }
    async fn get_by_slug(&self, slug: &str) -> Result<OrganizationRow> {
        self.app.get_by_slug(slug).await
    }
    async fn list(&self, page: PageReq) -> Result<Page<OrganizationRow>> {
        self.app.list(page).await
    }
    async fn list_for_user(&self, user_id: Uuid) -> Result<Vec<(OrganizationRow, OrgRole)>> {
        self.app.list_for_user(user_id).await
    }
    async fn update(
        &self,
        org_id: Uuid,
        patch: OrganizationPatch,
        now: UnixMillis,
    ) -> Result<OrganizationRow> {
        self.app.update(org_id, patch, now).await
    }
    async fn soft_delete(&self, org_id: Uuid, now: UnixMillis) -> Result<()> {
        self.app.soft_delete(org_id, now).await?;
        self.revoke_keys(org_id, None, now);
        Ok(())
    }
    async fn membership(&self, org_id: Uuid, user_id: Uuid) -> Result<MembershipRow> {
        self.app.membership(org_id, user_id).await
    }
    async fn members(&self, org_id: Uuid, page: PageReq) -> Result<Page<MembershipRow>> {
        self.app.members(org_id, page).await
    }
    async fn add_member(&self, new: NewMembership) -> Result<MembershipRow> {
        self.app.get(new.org_id).await?;
        self.user_exists(new.user_id)?;
        self.app.add_member(new).await
    }
    async fn set_role(
        &self,
        org_id: Uuid,
        user_id: Uuid,
        role: OrgRole,
        now: UnixMillis,
    ) -> Result<MembershipRow> {
        self.app.set_role(org_id, user_id, role, now).await
    }
    async fn remove_member(&self, org_id: Uuid, user_id: Uuid, now: UnixMillis) -> Result<()> {
        self.app.remove_member(org_id, user_id, now).await?;
        self.revoke_keys(org_id, Some(user_id), now);
        Ok(())
    }
    async fn set_member_external_id(
        &self,
        org_id: Uuid,
        user_id: Uuid,
        external_id: Option<String>,
        now: UnixMillis,
    ) -> Result<MembershipRow> {
        self.app
            .set_member_external_id(org_id, user_id, external_id, now)
            .await
    }
    async fn member_by_external_id(
        &self,
        org_id: Uuid,
        external_id: &str,
    ) -> Result<MembershipRow> {
        self.app.member_by_external_id(org_id, external_id).await
    }
    async fn count_owners(&self, org_id: Uuid) -> Result<u64> {
        self.app.count_owners(org_id).await
    }
    async fn count_members(&self, org_id: Uuid) -> Result<u64> {
        self.app.count_members(org_id).await
    }
    async fn create_team(&self, new: NewTeam) -> Result<TeamRow> {
        self.app.create_team(new).await
    }
    async fn get_team(&self, org_id: Uuid, team_id: Uuid) -> Result<TeamRow> {
        self.app.get_team(org_id, team_id).await
    }
    async fn teams(&self, org_id: Uuid) -> Result<Vec<TeamRow>> {
        self.app.teams(org_id).await
    }
    async fn update_team(
        &self,
        org_id: Uuid,
        team_id: Uuid,
        patch: TeamPatch,
        now: UnixMillis,
    ) -> Result<TeamRow> {
        self.app.update_team(org_id, team_id, patch, now).await
    }
    async fn delete_team(&self, org_id: Uuid, team_id: Uuid, now: UnixMillis) -> Result<()> {
        self.app.delete_team(org_id, team_id, now).await
    }
    async fn add_team_member(&self, member: TeamMemberRow) -> Result<()> {
        self.app.add_team_member(member).await
    }
    async fn remove_team_member(&self, org_id: Uuid, team_id: Uuid, user_id: Uuid) -> Result<()> {
        self.app.remove_team_member(org_id, team_id, user_id).await
    }
    async fn team_members(&self, org_id: Uuid, team_id: Uuid) -> Result<Vec<TeamMemberRow>> {
        self.app.team_members(org_id, team_id).await
    }
    async fn teams_of(&self, org_id: Uuid, user_id: Uuid) -> Result<Vec<TeamRow>> {
        self.app.teams_of(org_id, user_id).await
    }
    async fn create_scim_token(&self, new: NewScimToken) -> Result<ScimTokenRow> {
        self.app.create_scim_token(new).await
    }
    async fn scim_token_by_prefix(&self, prefix: &str) -> Result<ScimTokenRow> {
        self.app.scim_token_by_prefix(prefix).await
    }
    async fn scim_token_used(&self, token_id: Uuid, now: UnixMillis) -> Result<()> {
        self.app.scim_token_used(token_id, now).await
    }
    async fn scim_tokens(&self, org_id: Uuid) -> Result<Vec<ScimTokenRow>> {
        self.app.scim_tokens(org_id).await
    }
    async fn revoke_scim_token(&self, org_id: Uuid, token_id: Uuid, now: UnixMillis) -> Result<()> {
        self.app.revoke_scim_token(org_id, token_id, now).await
    }
}
