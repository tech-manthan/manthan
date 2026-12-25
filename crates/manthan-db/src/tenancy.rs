//! Organisations, teams, memberships and SCIM tokens (`docs/specs/server-v1.md` § Organisations,
//! ADR-0020): rows and [`OrgRepo`].
//!
//! Isolation is part of the contract: every method that reads or changes something inside an
//! organisation takes the `org_id`, and a team, membership or token of another organisation is
//! `NotFound`, never returned.

#![allow(missing_docs)]

use async_trait::async_trait;
use manthan_protocol::time::UnixMillis;
use serde_json::Value;
use uuid::Uuid;

use crate::repo::RepoError;
use crate::rows::{Page, PageReq};

text_enum! {
    /// `org_memberships.role`. Ordered from most to least powerful.
    OrgRole { Owner => "owner", Admin => "admin", Member => "member", Viewer => "viewer" }
}
text_enum! {
    /// `org_memberships.source`.
    MembershipSource { Manual => "manual", Invite => "invite", Sso => "sso", Scim => "scim" }
}
text_enum! {
    /// `team_memberships.source`.
    TeamMembershipSource { Manual => "manual", Sso => "sso", Scim => "scim" }
}

impl OrgRole {
    /// Rank for comparisons: owner 3, admin 2, member 1, viewer 0.
    pub const fn rank(self) -> u8 {
        match self {
            Self::Owner => 3,
            Self::Admin => 2,
            Self::Member => 1,
            Self::Viewer => 0,
        }
    }

    /// `true` if this role is at least `other`.
    pub const fn at_least(self, other: Self) -> bool {
        self.rank() >= other.rank()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct OrganizationRow {
    pub id: Uuid,
    pub slug: String,
    pub display_name: String,
    pub plan_id: Option<Uuid>,
    pub require_mfa: bool,
    pub budget_tokens_per_month: Option<u64>,
    pub budget_alert_percent: u8,
    pub budget_alerted_at: Option<UnixMillis>,
    pub settings: Value,
    pub created_by: Option<Uuid>,
    pub created_at: UnixMillis,
    pub updated_at: UnixMillis,
    pub deleted_at: Option<UnixMillis>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct NewOrganization {
    pub id: Uuid,
    pub slug: String,
    pub display_name: String,
    pub plan_id: Option<Uuid>,
    pub created_by: Option<Uuid>,
    pub created_at: UnixMillis,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct OrganizationPatch {
    /// `Conflict("slug")` when another live org has it.
    pub slug: Option<String>,
    pub display_name: Option<String>,
    pub plan_id: Option<Option<Uuid>>,
    pub require_mfa: Option<bool>,
    pub budget_tokens_per_month: Option<Option<u64>>,
    pub budget_alert_percent: Option<u8>,
    pub budget_alerted_at: Option<Option<UnixMillis>>,
    pub settings: Option<Value>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MembershipRow {
    pub id: Uuid,
    pub org_id: Uuid,
    pub user_id: Uuid,
    pub role: OrgRole,
    pub source: MembershipSource,
    /// The directory's id of the person (SCIM `externalId`), when provisioned.
    pub external_id: Option<String>,
    pub created_at: UnixMillis,
    pub updated_at: UnixMillis,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewMembership {
    pub id: Uuid,
    pub org_id: Uuid,
    pub user_id: Uuid,
    pub role: OrgRole,
    pub source: MembershipSource,
    pub created_at: UnixMillis,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TeamRow {
    pub id: Uuid,
    pub org_id: Uuid,
    pub slug: String,
    pub display_name: String,
    pub description: String,
    pub external_id: Option<String>,
    pub created_at: UnixMillis,
    pub updated_at: UnixMillis,
    pub deleted_at: Option<UnixMillis>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewTeam {
    pub id: Uuid,
    pub org_id: Uuid,
    pub slug: String,
    pub display_name: String,
    pub description: String,
    pub external_id: Option<String>,
    pub created_at: UnixMillis,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TeamPatch {
    /// `Conflict("slug")` within the org.
    pub slug: Option<String>,
    pub display_name: Option<String>,
    pub description: Option<String>,
    pub external_id: Option<Option<String>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TeamMemberRow {
    pub team_id: Uuid,
    pub org_id: Uuid,
    pub user_id: Uuid,
    pub source: TeamMembershipSource,
    pub created_at: UnixMillis,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScimTokenRow {
    pub id: Uuid,
    pub org_id: Uuid,
    pub name: String,
    pub prefix: String,
    pub token_hash: String,
    pub created_by: Option<Uuid>,
    pub created_at: UnixMillis,
    pub last_used_at: Option<UnixMillis>,
    pub revoked_at: Option<UnixMillis>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewScimToken {
    pub id: Uuid,
    pub org_id: Uuid,
    pub name: String,
    pub prefix: String,
    pub token_hash: String,
    pub created_by: Option<Uuid>,
    pub created_at: UnixMillis,
}

/// Organisations, memberships, teams and SCIM tokens. Lookups skip soft-deleted orgs and teams.
#[async_trait]
pub trait OrgRepo: Send + Sync + 'static {
    /// Atomic: the org and its first membership (`creator` as owner). `Conflict("slug")`.
    async fn create(
        &self,
        new: NewOrganization,
        owner: NewMembership,
    ) -> Result<OrganizationRow, RepoError>;
    async fn get(&self, org_id: Uuid) -> Result<OrganizationRow, RepoError>;
    async fn get_by_slug(&self, slug: &str) -> Result<OrganizationRow, RepoError>;
    /// Every live org, newest first (server admins).
    async fn list(&self, page: PageReq) -> Result<Page<OrganizationRow>, RepoError>;
    /// The live orgs `user_id` belongs to, with the role there.
    async fn list_for_user(
        &self,
        user_id: Uuid,
    ) -> Result<Vec<(OrganizationRow, OrgRole)>, RepoError>;
    async fn update(
        &self,
        org_id: Uuid,
        patch: OrganizationPatch,
        now: UnixMillis,
    ) -> Result<OrganizationRow, RepoError>;
    /// Soft delete; revokes the org's SCIM tokens and API keys in the same transaction.
    async fn soft_delete(&self, org_id: Uuid, now: UnixMillis) -> Result<(), RepoError>;

    /// The membership of `user_id` in `org_id`; `NotFound` if none (or the org is deleted).
    async fn membership(&self, org_id: Uuid, user_id: Uuid) -> Result<MembershipRow, RepoError>;
    async fn members(&self, org_id: Uuid, page: PageReq) -> Result<Page<MembershipRow>, RepoError>;
    /// `Conflict("member")` if already a member; `ForeignKey` for an unknown user.
    async fn add_member(&self, new: NewMembership) -> Result<MembershipRow, RepoError>;
    /// Refuses with `Conflict("last_owner")` to leave the org without an owner; the check and
    /// the write are one transaction.
    async fn set_role(
        &self,
        org_id: Uuid,
        user_id: Uuid,
        role: OrgRole,
        now: UnixMillis,
    ) -> Result<MembershipRow, RepoError>;
    /// Also removes the user from the org's teams and revokes their API keys that act in the
    /// org, in the same transaction. `Conflict("last_owner")`.
    async fn remove_member(
        &self,
        org_id: Uuid,
        user_id: Uuid,
        now: UnixMillis,
    ) -> Result<(), RepoError>;
    /// Sets or clears the directory id of a membership (SCIM `externalId`).
    async fn set_member_external_id(
        &self,
        org_id: Uuid,
        user_id: Uuid,
        external_id: Option<String>,
        now: UnixMillis,
    ) -> Result<MembershipRow, RepoError>;
    /// The membership with this directory id inside `org_id`.
    async fn member_by_external_id(
        &self,
        org_id: Uuid,
        external_id: &str,
    ) -> Result<MembershipRow, RepoError>;
    async fn count_owners(&self, org_id: Uuid) -> Result<u64, RepoError>;
    async fn count_members(&self, org_id: Uuid) -> Result<u64, RepoError>;

    /// `Conflict("slug")` within the org.
    async fn create_team(&self, new: NewTeam) -> Result<TeamRow, RepoError>;
    async fn get_team(&self, org_id: Uuid, team_id: Uuid) -> Result<TeamRow, RepoError>;
    async fn teams(&self, org_id: Uuid) -> Result<Vec<TeamRow>, RepoError>;
    async fn update_team(
        &self,
        org_id: Uuid,
        team_id: Uuid,
        patch: TeamPatch,
        now: UnixMillis,
    ) -> Result<TeamRow, RepoError>;
    /// Soft delete; removes its memberships.
    async fn delete_team(
        &self,
        org_id: Uuid,
        team_id: Uuid,
        now: UnixMillis,
    ) -> Result<(), RepoError>;
    /// The user must already be a member of the org (`Conflict("not_a_member")`).
    async fn add_team_member(&self, member: TeamMemberRow) -> Result<(), RepoError>;
    async fn remove_team_member(
        &self,
        org_id: Uuid,
        team_id: Uuid,
        user_id: Uuid,
    ) -> Result<(), RepoError>;
    async fn team_members(
        &self,
        org_id: Uuid,
        team_id: Uuid,
    ) -> Result<Vec<TeamMemberRow>, RepoError>;
    /// The teams of one user inside one org.
    async fn teams_of(&self, org_id: Uuid, user_id: Uuid) -> Result<Vec<TeamRow>, RepoError>;

    async fn create_scim_token(&self, new: NewScimToken) -> Result<ScimTokenRow, RepoError>;
    /// Unrevoked token of a live org, by its lookup prefix.
    async fn scim_token_by_prefix(&self, prefix: &str) -> Result<ScimTokenRow, RepoError>;
    /// Records a successful use of the token.
    async fn scim_token_used(&self, token_id: Uuid, now: UnixMillis) -> Result<(), RepoError>;
    async fn scim_tokens(&self, org_id: Uuid) -> Result<Vec<ScimTokenRow>, RepoError>;
    async fn revoke_scim_token(
        &self,
        org_id: Uuid,
        token_id: Uuid,
        now: UnixMillis,
    ) -> Result<(), RepoError>;
}
