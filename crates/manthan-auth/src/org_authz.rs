//! What each organisation role may do (`docs/specs/server-v1.md` § Roles). The table here is
//! the contract; handlers ask [`org_allows`] and never compare roles themselves.
//!
//! Server admins (`users.role = admin`) operate the instance: they may read and repair any org
//! through `/admin/*`, but inside `/v1/orgs/*` they have only the role of their own membership.

use manthan_db::OrgRole;

/// Something a member does inside one organisation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum OrgAction {
    /// See the org, its members and teams.
    Read,
    /// Use the org's models and plan (chat, API keys acting in the org).
    UseModels,
    /// Create API keys that act in the org.
    CreateKeys,
    /// See the org's usage dashboards.
    ViewUsage,
    /// Rename, change plan, budget, MFA requirement.
    Manage,
    /// Add, remove and change members up to admin; manage teams.
    ManageMembers,
    /// Make or remove owners.
    ManageOwners,
    /// The org's own SSO providers and SCIM tokens.
    ManageSso,
    /// Delete the org.
    Delete,
    /// Open and export the chats, projects and files made in the org, including those of
    /// people who left it. Every such read is written to the audit log.
    ReadOrgContent,
}

/// The role table. Viewers read; members use; admins manage people and settings and may read
/// what members made in the org; owners also manage owners and may delete the org.
#[must_use]
pub const fn org_allows(role: OrgRole, action: OrgAction) -> bool {
    use OrgAction as A;
    let needed = match action {
        A::Read => OrgRole::Viewer,
        A::UseModels | A::CreateKeys => OrgRole::Member,
        A::ViewUsage | A::Manage | A::ManageMembers | A::ManageSso | A::ReadOrgContent => {
            OrgRole::Admin
        }
        A::ManageOwners | A::Delete => OrgRole::Owner,
    };
    role.at_least(needed)
}

/// May `actor` give `target_role` to someone, or change someone who has `current`? Admins may not
/// touch owners or create them; nobody may raise anyone above themselves.
#[must_use]
pub const fn may_assign(actor: OrgRole, current: Option<OrgRole>, target_role: OrgRole) -> bool {
    let touches_owner =
        matches!(target_role, OrgRole::Owner) || matches!(current, Some(OrgRole::Owner));
    if touches_owner {
        return org_allows(actor, OrgAction::ManageOwners);
    }
    org_allows(actor, OrgAction::ManageMembers) && actor.at_least(target_role)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_role_table() {
        use OrgAction as A;
        use OrgRole as R;
        let all = [
            A::Read,
            A::UseModels,
            A::CreateKeys,
            A::ViewUsage,
            A::Manage,
            A::ManageMembers,
            A::ManageOwners,
            A::ManageSso,
            A::Delete,
            A::ReadOrgContent,
        ];
        let count = |role| all.iter().filter(|a| org_allows(role, **a)).count();
        assert_eq!(
            [
                count(R::Viewer),
                count(R::Member),
                count(R::Admin),
                count(R::Owner)
            ],
            [1, 3, 8, 10]
        );
        assert!(may_assign(R::Admin, Some(R::Member), R::Admin));
        assert!(!may_assign(R::Admin, Some(R::Owner), R::Member));
        assert!(!may_assign(R::Admin, None, R::Owner));
        assert!(may_assign(R::Owner, Some(R::Admin), R::Owner));
        assert!(!may_assign(R::Member, None, R::Viewer));
        assert!(!org_allows(R::Member, A::ReadOrgContent));
        assert!(org_allows(R::Admin, A::ReadOrgContent));
    }
}
