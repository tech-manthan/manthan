//! Organisations, teams, members, usage and SCIM tokens: `/v1/orgs*` and `/admin/orgs`
//! (`docs/specs/server-v1.md` § Organisations).

use serde::{Deserialize, Serialize};

use super::common::TokenTotals;
use crate::ids::{OrgId, PlanId, ScimTokenId, TeamId, UserId};

wire_enum! {
    /// A member's role in an organisation.
    pub enum OrgRole {
        /// Everything, including owners and deleting the org.
        Owner,
        /// Members, teams, settings, SSO and usage.
        Admin,
        /// Uses the org's models and plan.
        Member,
        /// Reads the org.
        Viewer,
    }
}

wire_enum! {
    /// How someone became a member.
    pub enum MembershipSource {
        /// Added by an org admin.
        Manual,
        /// Accepted an invite.
        Invite,
        /// Company sign-in with group mapping.
        Sso,
        /// Provisioned over SCIM.
        Scim,
    }
}

/// An organisation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Organization {
    /// `org_…`.
    pub id: OrgId,
    /// Always `organization`.
    pub object: String,
    /// Lowercase slug, unique.
    pub slug: String,
    /// Display name.
    pub name: String,
    /// Plan for members acting in the org; `null` = each member's own plan.
    #[serde(default)]
    pub plan_id: Option<PlanId>,
    /// Members must use a second sign-in step.
    pub require_mfa: bool,
    /// Monthly token budget; 0 = none.
    pub budget_tokens_per_month: u64,
    /// Owners are emailed at this percentage of the budget.
    pub budget_alert_percent: u8,
    /// The caller's role; absent in admin listings.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<OrgRole>,
    /// Members.
    pub members_count: u64,
    /// Unix seconds.
    pub created_at: i64,
    /// Unix seconds.
    pub updated_at: i64,
}

/// `POST /v1/orgs`. The caller becomes the owner; admins may name another owner.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct CreateOrganization {
    /// `[a-z0-9-]`, 2–40 characters.
    pub slug: String,
    /// 1–80 characters.
    pub name: String,
    /// Server admins only: the first owner's email.
    #[serde(default)]
    pub owner_email: Option<String>,
}

/// `PATCH /v1/orgs/{org_id}`: fields to change.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct UpdateOrganization {
    /// New slug.
    #[serde(default)]
    pub slug: Option<String>,
    /// New name.
    #[serde(default)]
    pub name: Option<String>,
    /// Server admins only.
    #[serde(default)]
    pub plan_id: Option<PlanId>,
    /// Require a second step.
    #[serde(default)]
    pub require_mfa: Option<bool>,
    /// 0 = none.
    #[serde(default)]
    pub budget_tokens_per_month: Option<u64>,
    /// 1–100.
    #[serde(default)]
    pub budget_alert_percent: Option<u8>,
}

/// A member of an organisation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct OrgMember {
    /// `usr_…`.
    pub user_id: UserId,
    /// Always `org_member`.
    pub object: String,
    /// Email.
    pub email: String,
    /// Display name.
    pub display_name: String,
    /// Role.
    pub role: OrgRole,
    /// How they joined.
    pub source: MembershipSource,
    /// Unix seconds.
    pub joined_at: i64,
}

/// `POST /v1/orgs/{org_id}/members`: an existing account by email.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct AddOrgMember {
    /// The account's email.
    pub email: String,
    /// Role; default `member`.
    #[serde(default)]
    pub role: Option<OrgRole>,
}

/// `PATCH /v1/orgs/{org_id}/members/{user_id}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct UpdateOrgMember {
    /// New role.
    pub role: OrgRole,
}

/// A team inside an organisation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Team {
    /// `team_…`.
    pub id: TeamId,
    /// Always `team`.
    pub object: String,
    /// Owning org.
    pub org_id: OrgId,
    /// Slug, unique in the org.
    pub slug: String,
    /// Name.
    pub name: String,
    /// Description.
    pub description: String,
    /// Members.
    pub members_count: u64,
    /// Set when managed over SCIM.
    #[serde(default)]
    pub external_id: Option<String>,
    /// Unix seconds.
    pub created_at: i64,
}

/// `POST /v1/orgs/{org_id}/teams`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct CreateTeam {
    /// Slug.
    pub slug: String,
    /// Name.
    pub name: String,
    /// Description.
    #[serde(default)]
    pub description: Option<String>,
}

/// `PATCH /v1/orgs/{org_id}/teams/{team_id}`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct UpdateTeam {
    /// Slug.
    #[serde(default)]
    pub slug: Option<String>,
    /// Name.
    #[serde(default)]
    pub name: Option<String>,
    /// Description.
    #[serde(default)]
    pub description: Option<String>,
}

/// A member of a team.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct TeamMember {
    /// `usr_…`.
    pub user_id: UserId,
    /// Always `team_member`.
    pub object: String,
    /// Email.
    pub email: String,
    /// Display name.
    pub display_name: String,
    /// `manual` or `scim`.
    pub source: MembershipSource,
    /// Unix seconds.
    pub added_at: i64,
}

/// `POST /v1/orgs/{org_id}/teams/{team_id}/members`: an org member.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct AddTeamMember {
    /// Must already be in the org.
    pub user_id: UserId,
}

/// One team's share of [`OrgUsage`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct TeamUsage {
    /// `null` = requests in the org that named no team.
    #[serde(default)]
    pub team_id: Option<TeamId>,
    /// Tokens.
    pub totals: TokenTotals,
    /// Requests.
    pub requests: u64,
}

/// `GET /v1/orgs/{org_id}/usage?from=&to=` (default: this UTC month).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct OrgUsage {
    /// Always `org_usage`.
    pub object: String,
    /// Org.
    pub org_id: OrgId,
    /// Unix seconds, inclusive.
    pub from: i64,
    /// Unix seconds, exclusive.
    pub to: i64,
    /// Tokens.
    pub totals: TokenTotals,
    /// Requests.
    pub requests: u64,
    /// The budget, 0 = none.
    pub budget_tokens_per_month: u64,
    /// Per team.
    pub by_team: Vec<TeamUsage>,
}

/// A SCIM token (the secret is shown once, at creation).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ScimToken {
    /// `sct_…`.
    pub id: ScimTokenId,
    /// Always `scim_token`.
    pub object: String,
    /// Name.
    pub name: String,
    /// First 12 characters, to recognise it.
    pub prefix: String,
    /// Unix seconds.
    pub created_at: i64,
    /// Unix seconds.
    #[serde(default)]
    pub last_used_at: Option<i64>,
}

/// `POST /v1/orgs/{org_id}/scim-tokens`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct CreateScimToken {
    /// Name, e.g. the directory's.
    pub name: String,
}

/// 201 from `POST /v1/orgs/{org_id}/scim-tokens`.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct CreatedScimToken {
    /// `mk_scim_…`, shown only now.
    pub token: String,
    /// The record.
    pub scim_token: ScimToken,
}
redacted_debug!(CreatedScimToken { scim_token } secret { token });
