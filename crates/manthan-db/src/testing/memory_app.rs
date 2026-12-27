//! In-memory fakes of the organisation, sign-in method, chat, file, worker and report
//! repositories, a file store and a leader election that tests steer by hand.
//!
//! Like [`super::MemoryDb`], every write runs on a copy of the state that replaces the original
//! only on success. Users are not stored here: every user id counts as an active user unless a
//! test calls [`MemoryAppDb::deactivate_user`].

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use futures::StreamExt as _;
use manthan_protocol::time::{Clock, UnixMillis};
use serde_json::Value;
use sha2::{Digest as _, Sha256};
use uuid::Uuid;

#[allow(clippy::wildcard_imports)]
use crate::{
    chat::*, cluster::*, connectors::*, files::*, identity::*, repo::RepoError, reports::*,
    rows::Page, rows::PageReq, tenancy::*,
};

type Result<T> = std::result::Result<T, RepoError>;

#[derive(Clone, Debug, Default)]
struct State {
    inactive_users: BTreeSet<Uuid>,
    users_with_password: BTreeSet<Uuid>,
    orgs: Vec<OrganizationRow>,
    members: Vec<MembershipRow>,
    teams: Vec<TeamRow>,
    team_members: Vec<TeamMemberRow>,
    scim_tokens: Vec<ScimTokenRow>,
    providers: Vec<IdentityProviderRow>,
    identities: Vec<UserIdentityRow>,
    passkeys: Vec<PasskeyRow>,
    totp: BTreeMap<Uuid, TotpRow>,
    /// (user, hash) → used_at.
    recovery: BTreeMap<(Uuid, String), Option<UnixMillis>>,
    challenges: Vec<AuthChallengeRow>,
    projects: Vec<ProjectRow>,
    project_files: BTreeSet<(Uuid, Uuid)>,
    conversations: Vec<ConversationRow>,
    messages: Vec<MessageRow>,
    artifacts: Vec<ArtifactRow>,
    shares: Vec<ShareLinkRow>,
    memory: Vec<MemoryItemRow>,
    settings: BTreeMap<Uuid, ChatSettingsRow>,
    responses: Vec<StoredResponseRow>,
    files: Vec<FileRow>,
    workers: Vec<WorkerRow>,
    reports: Vec<AbuseReportRow>,
    connectors: Vec<ConnectorRow>,
}

/// One in-memory database for every repository trait of this module.
#[derive(Debug, Default)]
pub struct MemoryAppDb(Mutex<State>);

impl MemoryAppDb {
    /// An empty database.
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    /// Makes credential lookups for this user fail, as for a disabled or deleted user.
    pub fn deactivate_user(&self, user_id: Uuid) {
        self.write(|s| {
            s.inactive_users.insert(user_id);
            Ok(())
        })
        .unwrap_or(());
    }

    /// Says the user has a password, which counts as a sign-in method for `last_method`.
    pub fn set_has_password(&self, user_id: Uuid, has: bool) {
        self.write(|s| {
            if has {
                s.users_with_password.insert(user_id);
            } else {
                s.users_with_password.remove(&user_id);
            }
            Ok(())
        })
        .unwrap_or(());
    }

    /// Replaces what this fake knows about users: who may not sign in, and who has a password.
    pub(crate) fn sync_users(&self, inactive: BTreeSet<Uuid>, with_password: BTreeSet<Uuid>) {
        let mut state = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        state.inactive_users = inactive;
        state.users_with_password = with_password;
    }

    fn read<T>(&self, f: impl FnOnce(&State) -> Result<T>) -> Result<T> {
        f(&self.0.lock().unwrap_or_else(PoisonError::into_inner))
    }

    fn write<T>(&self, f: impl FnOnce(&mut State) -> Result<T>) -> Result<T> {
        let mut state = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let mut next = state.clone();
        let out = f(&mut next)?;
        *state = next;
        Ok(out)
    }
}

/// Newest first by id, `id < after`, `limit` items.
fn page<T: Clone>(mut items: Vec<T>, id: impl Fn(&T) -> Uuid, req: PageReq) -> Page<T> {
    items.sort_by_key(|t| std::cmp::Reverse(id(t)));
    let items: Vec<T> = items
        .into_iter()
        .filter(|t| req.after.is_none_or(|a| id(t) < a))
        .collect();
    let limit = req.limit as usize;
    let has_more = items.len() > limit;
    Page {
        items: items.into_iter().take(limit).collect(),
        has_more,
    }
}

fn found<T>(item: Option<T>) -> Result<T> {
    item.ok_or(RepoError::NotFound)
}

impl State {
    fn live_org(&self, id: Uuid) -> Result<&OrganizationRow> {
        found(
            self.orgs
                .iter()
                .find(|o| o.id == id && o.deleted_at.is_none()),
        )
    }

    fn owners(&self, org_id: Uuid) -> usize {
        self.members
            .iter()
            .filter(|m| m.org_id == org_id && m.role == OrgRole::Owner)
            .count()
    }

    fn live_team(&self, org_id: Uuid, team_id: Uuid) -> Result<&TeamRow> {
        found(
            self.teams
                .iter()
                .find(|t| t.id == team_id && t.org_id == org_id && t.deleted_at.is_none()),
        )
    }

    /// Ways to sign in other than the one being removed.
    fn methods(&self, user_id: Uuid) -> usize {
        usize::from(self.users_with_password.contains(&user_id))
            + self
                .passkeys
                .iter()
                .filter(|p| p.user_id == user_id)
                .count()
            + self
                .identities
                .iter()
                .filter(|i| i.user_id == user_id)
                .count()
    }

    fn own_conversation(&self, user_id: Uuid, id: Uuid) -> Result<&ConversationRow> {
        found(
            self.conversations
                .iter()
                .find(|c| c.id == id && c.user_id == user_id),
        )
    }

    fn read_conversation(&self, reader: Reader, id: Uuid) -> Result<&ConversationRow> {
        found(
            self.conversations
                .iter()
                .find(|c| c.id == id && reader.sees(c.user_id, c.org_id)),
        )
    }

    fn remove_conversations(&mut self, ids: &BTreeSet<Uuid>) {
        self.conversations.retain(|c| !ids.contains(&c.id));
        self.messages.retain(|m| !ids.contains(&m.conversation_id));
        self.artifacts.retain(|a| !ids.contains(&a.conversation_id));
        self.shares.retain(|s| !ids.contains(&s.conversation_id));
        for m in &mut self.memory {
            if m.conversation_id.is_some_and(|c| ids.contains(&c)) {
                m.conversation_id = None;
            }
        }
    }
}

// --- organisations -------------------------------------------------------------------------------

#[async_trait]
impl OrgRepo for MemoryAppDb {
    async fn create(&self, new: NewOrganization, owner: NewMembership) -> Result<OrganizationRow> {
        self.write(|s| {
            let slug_taken = s
                .orgs
                .iter()
                .any(|o| o.slug == new.slug && o.deleted_at.is_none());
            if slug_taken {
                return Err(RepoError::Conflict("slug"));
            }
            let row = OrganizationRow {
                id: new.id,
                slug: new.slug,
                display_name: new.display_name,
                plan_id: new.plan_id,
                require_mfa: false,
                budget_tokens_per_month: None,
                budget_alert_percent: 80,
                budget_alerted_at: None,
                settings: Value::Object(serde_json::Map::new()),
                created_by: new.created_by,
                created_at: new.created_at,
                updated_at: new.created_at,
                deleted_at: None,
            };
            s.orgs.push(row.clone());
            s.members.push(MembershipRow {
                id: owner.id,
                org_id: row.id,
                user_id: owner.user_id,
                role: OrgRole::Owner,
                source: owner.source,
                external_id: None,
                created_at: owner.created_at,
                updated_at: owner.created_at,
            });
            Ok(row)
        })
    }

    async fn get(&self, org_id: Uuid) -> Result<OrganizationRow> {
        self.read(|s| s.live_org(org_id).cloned())
    }

    async fn get_by_slug(&self, slug: &str) -> Result<OrganizationRow> {
        self.read(|s| {
            found(
                s.orgs
                    .iter()
                    .find(|o| o.slug == slug && o.deleted_at.is_none())
                    .cloned(),
            )
        })
    }

    async fn list(&self, req: PageReq) -> Result<Page<OrganizationRow>> {
        self.read(|s| {
            let live = s.orgs.iter().filter(|o| o.deleted_at.is_none()).cloned();
            Ok(page(live.collect(), |o| o.id, req))
        })
    }

    async fn list_for_user(&self, user_id: Uuid) -> Result<Vec<(OrganizationRow, OrgRole)>> {
        self.read(|s| {
            let mut out: Vec<_> = s
                .members
                .iter()
                .filter(|m| m.user_id == user_id)
                .filter_map(|m| s.live_org(m.org_id).ok().map(|o| (o.clone(), m.role)))
                .collect();
            out.sort_by_key(|(o, _)| o.id);
            Ok(out)
        })
    }

    async fn update(
        &self,
        org_id: Uuid,
        patch: OrganizationPatch,
        now: UnixMillis,
    ) -> Result<OrganizationRow> {
        self.write(|s| {
            s.live_org(org_id)?;
            if let Some(slug) = &patch.slug {
                let taken = s
                    .orgs
                    .iter()
                    .any(|o| o.id != org_id && o.slug == *slug && o.deleted_at.is_none());
                if taken {
                    return Err(RepoError::Conflict("slug"));
                }
            }
            let o = s
                .orgs
                .iter_mut()
                .find(|o| o.id == org_id)
                .ok_or(RepoError::NotFound)?;
            if let Some(v) = patch.slug {
                o.slug = v;
            }
            if let Some(v) = patch.display_name {
                o.display_name = v;
            }
            if let Some(v) = patch.plan_id {
                o.plan_id = v;
            }
            if let Some(v) = patch.require_mfa {
                o.require_mfa = v;
            }
            if let Some(v) = patch.budget_tokens_per_month {
                o.budget_tokens_per_month = v;
            }
            if let Some(v) = patch.budget_alert_percent {
                if !(1..=100).contains(&v) {
                    return Err(RepoError::Constraint("budget_alert_percent".into()));
                }
                o.budget_alert_percent = v;
            }
            if let Some(v) = patch.budget_alerted_at {
                o.budget_alerted_at = v;
            }
            if let Some(v) = patch.settings {
                o.settings = v;
            }
            o.updated_at = now;
            Ok(o.clone())
        })
    }

    async fn soft_delete(&self, org_id: Uuid, now: UnixMillis) -> Result<()> {
        self.write(|s| {
            s.live_org(org_id)?;
            for o in s.orgs.iter_mut().filter(|o| o.id == org_id) {
                o.deleted_at = Some(now);
            }
            for t in s.scim_tokens.iter_mut().filter(|t| t.org_id == org_id) {
                t.revoked_at.get_or_insert(now);
            }
            Ok(())
        })
    }

    async fn membership(&self, org_id: Uuid, user_id: Uuid) -> Result<MembershipRow> {
        self.read(|s| {
            s.live_org(org_id)?;
            found(
                s.members
                    .iter()
                    .find(|m| m.org_id == org_id && m.user_id == user_id)
                    .cloned(),
            )
        })
    }

    async fn members(&self, org_id: Uuid, req: PageReq) -> Result<Page<MembershipRow>> {
        self.read(|s| {
            s.live_org(org_id)?;
            let rows = s.members.iter().filter(|m| m.org_id == org_id).cloned();
            Ok(page(rows.collect(), |m| m.id, req))
        })
    }

    async fn add_member(&self, new: NewMembership) -> Result<MembershipRow> {
        self.write(|s| {
            s.live_org(new.org_id)?;
            let taken = s
                .members
                .iter()
                .any(|m| m.org_id == new.org_id && m.user_id == new.user_id);
            if taken {
                return Err(RepoError::Conflict("member"));
            }
            let row = MembershipRow {
                id: new.id,
                org_id: new.org_id,
                user_id: new.user_id,
                role: new.role,
                source: new.source,
                external_id: None,
                created_at: new.created_at,
                updated_at: new.created_at,
            };
            s.members.push(row.clone());
            Ok(row)
        })
    }

    async fn set_role(
        &self,
        org_id: Uuid,
        user_id: Uuid,
        role: OrgRole,
        now: UnixMillis,
    ) -> Result<MembershipRow> {
        self.write(|s| {
            s.live_org(org_id)?;
            let owners = s.owners(org_id);
            let m = s
                .members
                .iter_mut()
                .find(|m| m.org_id == org_id && m.user_id == user_id)
                .ok_or(RepoError::NotFound)?;
            if m.role == OrgRole::Owner && role != OrgRole::Owner && owners <= 1 {
                return Err(RepoError::Conflict("last_owner"));
            }
            m.role = role;
            m.updated_at = now;
            Ok(m.clone())
        })
    }

    async fn remove_member(&self, org_id: Uuid, user_id: Uuid, _now: UnixMillis) -> Result<()> {
        self.write(|s| {
            s.live_org(org_id)?;
            let owners = s.owners(org_id);
            let m = found(
                s.members
                    .iter()
                    .find(|m| m.org_id == org_id && m.user_id == user_id),
            )?;
            if m.role == OrgRole::Owner && owners <= 1 {
                return Err(RepoError::Conflict("last_owner"));
            }
            s.members
                .retain(|m| !(m.org_id == org_id && m.user_id == user_id));
            s.team_members
                .retain(|m| !(m.org_id == org_id && m.user_id == user_id));
            Ok(())
        })
    }

    async fn set_member_external_id(
        &self,
        org_id: Uuid,
        user_id: Uuid,
        external_id: Option<String>,
        now: UnixMillis,
    ) -> Result<MembershipRow> {
        self.write(|s| {
            s.live_org(org_id)?;
            if let Some(ext) = &external_id {
                let taken = s.members.iter().any(|m| {
                    m.org_id == org_id
                        && m.user_id != user_id
                        && m.external_id.as_ref() == Some(ext)
                });
                if taken {
                    return Err(RepoError::Conflict("external_id"));
                }
            }
            let m = s
                .members
                .iter_mut()
                .find(|m| m.org_id == org_id && m.user_id == user_id)
                .ok_or(RepoError::NotFound)?;
            m.external_id = external_id;
            m.updated_at = now;
            Ok(m.clone())
        })
    }

    async fn member_by_external_id(
        &self,
        org_id: Uuid,
        external_id: &str,
    ) -> Result<MembershipRow> {
        self.read(|s| {
            s.live_org(org_id)?;
            found(
                s.members
                    .iter()
                    .find(|m| m.org_id == org_id && m.external_id.as_deref() == Some(external_id))
                    .cloned(),
            )
        })
    }

    async fn count_owners(&self, org_id: Uuid) -> Result<u64> {
        self.read(|s| Ok(s.owners(org_id) as u64))
    }

    async fn count_members(&self, org_id: Uuid) -> Result<u64> {
        self.read(|s| Ok(s.members.iter().filter(|m| m.org_id == org_id).count() as u64))
    }

    async fn create_team(&self, new: NewTeam) -> Result<TeamRow> {
        self.write(|s| {
            s.live_org(new.org_id)?;
            let taken = s
                .teams
                .iter()
                .any(|t| t.org_id == new.org_id && t.slug == new.slug && t.deleted_at.is_none());
            if taken {
                return Err(RepoError::Conflict("slug"));
            }
            let row = TeamRow {
                id: new.id,
                org_id: new.org_id,
                slug: new.slug,
                display_name: new.display_name,
                description: new.description,
                external_id: new.external_id,
                created_at: new.created_at,
                updated_at: new.created_at,
                deleted_at: None,
            };
            s.teams.push(row.clone());
            Ok(row)
        })
    }

    async fn get_team(&self, org_id: Uuid, team_id: Uuid) -> Result<TeamRow> {
        self.read(|s| s.live_team(org_id, team_id).cloned())
    }

    async fn teams(&self, org_id: Uuid) -> Result<Vec<TeamRow>> {
        self.read(|s| {
            s.live_org(org_id)?;
            let rows = s
                .teams
                .iter()
                .filter(|t| t.org_id == org_id && t.deleted_at.is_none());
            Ok(rows.cloned().collect())
        })
    }

    async fn update_team(
        &self,
        org_id: Uuid,
        team_id: Uuid,
        patch: TeamPatch,
        now: UnixMillis,
    ) -> Result<TeamRow> {
        self.write(|s| {
            s.live_team(org_id, team_id)?;
            if let Some(slug) = &patch.slug {
                let taken = s.teams.iter().any(|t| {
                    t.org_id == org_id
                        && t.id != team_id
                        && t.slug == *slug
                        && t.deleted_at.is_none()
                });
                if taken {
                    return Err(RepoError::Conflict("slug"));
                }
            }
            let t = s
                .teams
                .iter_mut()
                .find(|t| t.id == team_id)
                .ok_or(RepoError::NotFound)?;
            if let Some(v) = patch.slug {
                t.slug = v;
            }
            if let Some(v) = patch.display_name {
                t.display_name = v;
            }
            if let Some(v) = patch.description {
                t.description = v;
            }
            if let Some(v) = patch.external_id {
                t.external_id = v;
            }
            t.updated_at = now;
            Ok(t.clone())
        })
    }

    async fn delete_team(&self, org_id: Uuid, team_id: Uuid, now: UnixMillis) -> Result<()> {
        self.write(|s| {
            s.live_team(org_id, team_id)?;
            for t in s.teams.iter_mut().filter(|t| t.id == team_id) {
                t.deleted_at = Some(now);
            }
            s.team_members.retain(|m| m.team_id != team_id);
            Ok(())
        })
    }

    async fn add_team_member(&self, member: TeamMemberRow) -> Result<()> {
        self.write(|s| {
            s.live_team(member.org_id, member.team_id)?;
            let in_org = s
                .members
                .iter()
                .any(|m| m.org_id == member.org_id && m.user_id == member.user_id);
            if !in_org {
                return Err(RepoError::Conflict("not_a_member"));
            }
            let dup = s
                .team_members
                .iter()
                .any(|m| m.team_id == member.team_id && m.user_id == member.user_id);
            if !dup {
                s.team_members.push(member);
            }
            Ok(())
        })
    }

    async fn remove_team_member(&self, org_id: Uuid, team_id: Uuid, user_id: Uuid) -> Result<()> {
        self.write(|s| {
            s.live_team(org_id, team_id)?;
            let before = s.team_members.len();
            s.team_members
                .retain(|m| !(m.team_id == team_id && m.user_id == user_id));
            if before == s.team_members.len() {
                return Err(RepoError::NotFound);
            }
            Ok(())
        })
    }

    async fn team_members(&self, org_id: Uuid, team_id: Uuid) -> Result<Vec<TeamMemberRow>> {
        self.read(|s| {
            s.live_team(org_id, team_id)?;
            Ok(s.team_members
                .iter()
                .filter(|m| m.team_id == team_id)
                .cloned()
                .collect())
        })
    }

    async fn teams_of(&self, org_id: Uuid, user_id: Uuid) -> Result<Vec<TeamRow>> {
        self.read(|s| {
            let ids: BTreeSet<Uuid> = s
                .team_members
                .iter()
                .filter(|m| m.org_id == org_id && m.user_id == user_id)
                .map(|m| m.team_id)
                .collect();
            let rows = s
                .teams
                .iter()
                .filter(|t| ids.contains(&t.id) && t.deleted_at.is_none());
            Ok(rows.cloned().collect())
        })
    }

    async fn create_scim_token(&self, new: NewScimToken) -> Result<ScimTokenRow> {
        self.write(|s| {
            s.live_org(new.org_id)?;
            let taken = s
                .scim_tokens
                .iter()
                .any(|t| t.prefix == new.prefix || t.token_hash == new.token_hash);
            if taken {
                return Err(RepoError::Conflict("token"));
            }
            let row = ScimTokenRow {
                id: new.id,
                org_id: new.org_id,
                name: new.name,
                prefix: new.prefix,
                token_hash: new.token_hash,
                created_by: new.created_by,
                created_at: new.created_at,
                last_used_at: None,
                revoked_at: None,
            };
            s.scim_tokens.push(row.clone());
            Ok(row)
        })
    }

    async fn scim_token_by_prefix(&self, prefix: &str) -> Result<ScimTokenRow> {
        self.read(|s| {
            let t = found(
                s.scim_tokens
                    .iter()
                    .find(|t| t.prefix == prefix && t.revoked_at.is_none()),
            )?;
            s.live_org(t.org_id)?;
            Ok(t.clone())
        })
    }

    async fn scim_token_used(&self, token_id: Uuid, now: UnixMillis) -> Result<()> {
        self.write(|s| {
            for t in s.scim_tokens.iter_mut().filter(|t| t.id == token_id) {
                t.last_used_at = Some(now);
            }
            Ok(())
        })
    }

    async fn scim_tokens(&self, org_id: Uuid) -> Result<Vec<ScimTokenRow>> {
        self.read(|s| {
            Ok(s.scim_tokens
                .iter()
                .filter(|t| t.org_id == org_id)
                .cloned()
                .collect())
        })
    }

    async fn revoke_scim_token(&self, org_id: Uuid, token_id: Uuid, now: UnixMillis) -> Result<()> {
        self.write(|s| {
            let t = s
                .scim_tokens
                .iter_mut()
                .find(|t| t.id == token_id && t.org_id == org_id)
                .ok_or(RepoError::NotFound)?;
            t.revoked_at.get_or_insert(now);
            Ok(())
        })
    }
}

// --- sign-in methods -----------------------------------------------------------------------------

fn provider_row(new: NewIdentityProvider) -> IdentityProviderRow {
    IdentityProviderRow {
        id: new.id,
        slug: new.slug,
        kind: new.kind,
        preset: new.preset,
        display_name: new.display_name,
        org_id: new.org_id,
        source: new.source,
        enabled: new.enabled,
        settings: new.settings,
        secret_sealed: new.secret_sealed,
        jit_provisioning: new.jit_provisioning,
        created_at: new.created_at,
        updated_at: new.created_at,
        deleted_at: None,
    }
}

#[async_trait]
impl IdentityRepo for MemoryAppDb {
    async fn create_provider(&self, new: NewIdentityProvider) -> Result<IdentityProviderRow> {
        self.write(|s| {
            let taken = s
                .providers
                .iter()
                .any(|p| p.slug == new.slug && p.deleted_at.is_none());
            if taken {
                return Err(RepoError::Conflict("slug"));
            }
            let row = provider_row(new);
            s.providers.push(row.clone());
            Ok(row)
        })
    }

    async fn provider(&self, id: Uuid) -> Result<IdentityProviderRow> {
        self.read(|s| {
            found(
                s.providers
                    .iter()
                    .find(|p| p.id == id && p.deleted_at.is_none())
                    .cloned(),
            )
        })
    }

    async fn provider_by_slug(&self, slug: &str) -> Result<IdentityProviderRow> {
        self.read(|s| {
            found(
                s.providers
                    .iter()
                    .find(|p| p.slug == slug && p.deleted_at.is_none())
                    .cloned(),
            )
        })
    }

    async fn providers(&self, org_id: Option<Uuid>) -> Result<Vec<IdentityProviderRow>> {
        self.read(|s| {
            let rows = s
                .providers
                .iter()
                .filter(|p| p.deleted_at.is_none() && (org_id.is_none() || p.org_id == org_id));
            Ok(rows.cloned().collect())
        })
    }

    async fn update_provider(
        &self,
        id: Uuid,
        patch: IdentityProviderPatch,
        now: UnixMillis,
    ) -> Result<IdentityProviderRow> {
        self.write(|s| {
            let p = s
                .providers
                .iter_mut()
                .find(|p| p.id == id && p.deleted_at.is_none())
                .ok_or(RepoError::NotFound)?;
            let only_enabled = patch.display_name.is_none()
                && patch.settings.is_none()
                && patch.secret_sealed.is_none()
                && patch.jit_provisioning.is_none();
            if p.source == IdpSource::Config && !only_enabled {
                return Err(RepoError::Conflict("read_only"));
            }
            if let Some(v) = patch.display_name {
                p.display_name = v;
            }
            if let Some(v) = patch.enabled {
                p.enabled = v;
            }
            if let Some(v) = patch.settings {
                p.settings = v;
            }
            if let Some(v) = patch.secret_sealed {
                p.secret_sealed = v;
            }
            if let Some(v) = patch.jit_provisioning {
                p.jit_provisioning = v;
            }
            p.updated_at = now;
            Ok(p.clone())
        })
    }

    async fn delete_provider(&self, id: Uuid, now: UnixMillis) -> Result<()> {
        self.write(|s| {
            let p = s
                .providers
                .iter_mut()
                .find(|p| p.id == id && p.deleted_at.is_none())
                .ok_or(RepoError::NotFound)?;
            if p.source == IdpSource::Config {
                return Err(RepoError::Conflict("read_only"));
            }
            p.deleted_at = Some(now);
            s.identities.retain(|i| i.provider_id != id);
            Ok(())
        })
    }

    async fn sync_config_providers(
        &self,
        rows: Vec<NewIdentityProvider>,
        now: UnixMillis,
    ) -> Result<Vec<IdentityProviderRow>> {
        self.write(|s| {
            let slugs: BTreeSet<String> = rows.iter().map(|r| r.slug.clone()).collect();
            for p in s.providers.iter_mut().filter(|p| {
                p.source == IdpSource::Config && p.deleted_at.is_none() && !slugs.contains(&p.slug)
            }) {
                p.deleted_at = Some(now);
            }
            for new in rows {
                let existing = s
                    .providers
                    .iter_mut()
                    .find(|p| p.slug == new.slug && p.deleted_at.is_none());
                match existing {
                    Some(p) if p.source == IdpSource::Admin => {
                        return Err(RepoError::Conflict("slug"));
                    }
                    Some(p) => {
                        let id = p.id;
                        let created = p.created_at;
                        let enabled = p.enabled;
                        *p = provider_row(new);
                        p.id = id;
                        p.created_at = created;
                        p.enabled = enabled;
                        p.updated_at = now;
                    }
                    None => s.providers.push(provider_row(new)),
                }
            }
            Ok(s.providers
                .iter()
                .filter(|p| p.source == IdpSource::Config && p.deleted_at.is_none())
                .cloned()
                .collect())
        })
    }

    async fn identity(&self, provider_id: Uuid, subject: &str) -> Result<UserIdentityRow> {
        self.read(|s| {
            let i = found(
                s.identities
                    .iter()
                    .find(|i| i.provider_id == provider_id && i.subject == subject),
            )?;
            if s.inactive_users.contains(&i.user_id) {
                return Err(RepoError::NotFound);
            }
            Ok(i.clone())
        })
    }

    async fn identities_of(&self, user_id: Uuid) -> Result<Vec<UserIdentityRow>> {
        self.read(|s| {
            Ok(s.identities
                .iter()
                .filter(|i| i.user_id == user_id)
                .cloned()
                .collect())
        })
    }

    async fn link_identity(&self, row: UserIdentityRow) -> Result<UserIdentityRow> {
        self.write(|s| {
            let live = s
                .providers
                .iter()
                .any(|p| p.id == row.provider_id && p.deleted_at.is_none());
            if !live {
                return Err(RepoError::ForeignKey("provider_id".into()));
            }
            let taken = s
                .identities
                .iter()
                .any(|i| i.provider_id == row.provider_id && i.subject == row.subject);
            if taken {
                return Err(RepoError::Conflict("identity"));
            }
            s.identities.push(row.clone());
            Ok(row)
        })
    }

    async fn touch_identity(
        &self,
        id: Uuid,
        email: &str,
        email_verified: bool,
        groups: Vec<String>,
        now: UnixMillis,
    ) -> Result<()> {
        self.write(|s| {
            let i = s
                .identities
                .iter_mut()
                .find(|i| i.id == id)
                .ok_or(RepoError::NotFound)?;
            email.clone_into(&mut i.email);
            i.email_verified = email_verified;
            i.groups = groups;
            i.last_login_at = Some(now);
            Ok(())
        })
    }

    async fn unlink_identity(&self, user_id: Uuid, id: Uuid) -> Result<()> {
        self.write(|s| {
            found(
                s.identities
                    .iter()
                    .find(|i| i.id == id && i.user_id == user_id),
            )?;
            if s.methods(user_id) <= 1 {
                return Err(RepoError::Conflict("last_method"));
            }
            s.identities.retain(|i| i.id != id);
            Ok(())
        })
    }

    async fn add_passkey(&self, row: PasskeyRow) -> Result<PasskeyRow> {
        self.write(|s| {
            if s.passkeys
                .iter()
                .any(|p| p.credential_id == row.credential_id)
            {
                return Err(RepoError::Conflict("credential"));
            }
            s.passkeys.push(row.clone());
            Ok(row)
        })
    }

    async fn passkey_by_credential(&self, credential_id: &str) -> Result<PasskeyRow> {
        self.read(|s| {
            let p = found(s.passkeys.iter().find(|p| p.credential_id == credential_id))?;
            if s.inactive_users.contains(&p.user_id) {
                return Err(RepoError::NotFound);
            }
            Ok(p.clone())
        })
    }

    async fn passkeys_of(&self, user_id: Uuid) -> Result<Vec<PasskeyRow>> {
        self.read(|s| {
            Ok(s.passkeys
                .iter()
                .filter(|p| p.user_id == user_id)
                .cloned()
                .collect())
        })
    }

    async fn use_passkey(&self, id: Uuid, sign_count: u32, now: UnixMillis) -> Result<()> {
        self.write(|s| {
            let p = s
                .passkeys
                .iter_mut()
                .find(|p| p.id == id)
                .ok_or(RepoError::NotFound)?;
            let counts = sign_count != 0 || p.sign_count != 0;
            if counts && sign_count <= p.sign_count {
                return Err(RepoError::Conflict("sign_count"));
            }
            p.sign_count = sign_count;
            p.last_used_at = Some(now);
            Ok(())
        })
    }

    async fn rename_passkey(&self, user_id: Uuid, id: Uuid, name: &str) -> Result<()> {
        self.write(|s| {
            let p = s
                .passkeys
                .iter_mut()
                .find(|p| p.id == id && p.user_id == user_id)
                .ok_or(RepoError::NotFound)?;
            name.clone_into(&mut p.name);
            Ok(())
        })
    }

    async fn delete_passkey(&self, user_id: Uuid, id: Uuid) -> Result<()> {
        self.write(|s| {
            found(
                s.passkeys
                    .iter()
                    .find(|p| p.id == id && p.user_id == user_id),
            )?;
            if s.methods(user_id) <= 1 {
                return Err(RepoError::Conflict("last_method"));
            }
            s.passkeys.retain(|p| p.id != id);
            Ok(())
        })
    }

    async fn totp(&self, user_id: Uuid) -> Result<TotpRow> {
        self.read(|s| found(s.totp.get(&user_id).cloned()))
    }

    async fn put_pending_totp(
        &self,
        user_id: Uuid,
        secret_sealed: &str,
        now: UnixMillis,
    ) -> Result<()> {
        self.write(|s| {
            if s.totp
                .get(&user_id)
                .is_some_and(|t| t.confirmed_at.is_some())
            {
                return Err(RepoError::Conflict("confirmed"));
            }
            s.totp.insert(
                user_id,
                TotpRow {
                    user_id,
                    secret_sealed: secret_sealed.to_owned(),
                    confirmed_at: None,
                    last_step: 0,
                    created_at: now,
                    updated_at: now,
                },
            );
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
        self.write(|s| {
            let t = s.totp.get_mut(&user_id).ok_or(RepoError::NotFound)?;
            if t.confirmed_at.is_some() {
                return Err(RepoError::Conflict("confirmed"));
            }
            t.confirmed_at = Some(now);
            t.last_step = step;
            t.updated_at = now;
            s.recovery.retain(|(u, _), _| *u != user_id);
            for hash in recovery_code_hashes {
                s.recovery.insert((user_id, hash), None);
            }
            Ok(())
        })
    }

    async fn advance_totp_step(&self, user_id: Uuid, step: u64, now: UnixMillis) -> Result<bool> {
        self.write(|s| {
            let t = s.totp.get_mut(&user_id).ok_or(RepoError::NotFound)?;
            if step <= t.last_step {
                return Ok(false);
            }
            t.last_step = step;
            t.updated_at = now;
            Ok(true)
        })
    }

    async fn delete_totp(&self, user_id: Uuid) -> Result<()> {
        self.write(|s| {
            s.totp.remove(&user_id);
            s.recovery.retain(|(u, _), _| *u != user_id);
            Ok(())
        })
    }

    async fn replace_recovery_codes(
        &self,
        user_id: Uuid,
        code_hashes: Vec<String>,
        _now: UnixMillis,
    ) -> Result<()> {
        self.write(|s| {
            s.recovery.retain(|(u, _), _| *u != user_id);
            for hash in code_hashes {
                s.recovery.insert((user_id, hash), None);
            }
            Ok(())
        })
    }

    async fn use_recovery_code(
        &self,
        user_id: Uuid,
        code_hash: &str,
        now: UnixMillis,
    ) -> Result<bool> {
        self.write(
            |s| match s.recovery.get_mut(&(user_id, code_hash.to_owned())) {
                Some(used @ None) => {
                    *used = Some(now);
                    Ok(true)
                }
                _ => Ok(false),
            },
        )
    }

    async fn unused_recovery_codes(&self, user_id: Uuid) -> Result<u32> {
        self.read(|s| {
            let n = s
                .recovery
                .iter()
                .filter(|((u, _), used)| *u == user_id && used.is_none())
                .count();
            Ok(u32::try_from(n).unwrap_or(u32::MAX))
        })
    }

    async fn create_challenge(&self, new: NewAuthChallenge) -> Result<AuthChallengeRow> {
        self.write(|s| {
            if s.challenges.iter().any(|c| c.token_hash == new.token_hash) {
                return Err(RepoError::Conflict("token_hash"));
            }
            if new.expires_at <= new.created_at {
                return Err(RepoError::Constraint("expires_at".into()));
            }
            let row = AuthChallengeRow {
                id: new.id,
                purpose: new.purpose,
                token_hash: new.token_hash,
                user_id: new.user_id,
                email_normalized: new.email_normalized,
                data: new.data,
                attempts: 0,
                ip: new.ip,
                created_at: new.created_at,
                expires_at: new.expires_at,
                used_at: None,
            };
            s.challenges.push(row.clone());
            Ok(row)
        })
    }

    async fn consume_challenge(
        &self,
        purpose: ChallengePurpose,
        token_hash: &str,
        now: UnixMillis,
    ) -> Result<AuthChallengeRow> {
        self.write(|s| {
            let c = s
                .challenges
                .iter_mut()
                .find(|c| {
                    c.purpose == purpose
                        && c.token_hash == token_hash
                        && c.used_at.is_none()
                        && c.expires_at > now
                })
                .ok_or(RepoError::NotFound)?;
            c.used_at = Some(now);
            Ok(c.clone())
        })
    }

    async fn challenge(&self, id: Uuid, now: UnixMillis) -> Result<AuthChallengeRow> {
        self.read(|s| {
            let live = s
                .challenges
                .iter()
                .find(|c| c.id == id && c.used_at.is_none() && c.expires_at > now);
            found(live.cloned())
        })
    }

    async fn set_challenge_data(&self, id: Uuid, data: Value, now: UnixMillis) -> Result<()> {
        self.write(|s| {
            let c = s
                .challenges
                .iter_mut()
                .find(|c| c.id == id && c.used_at.is_none() && c.expires_at > now)
                .ok_or(RepoError::NotFound)?;
            c.data = data;
            Ok(())
        })
    }

    async fn fail_challenge(&self, id: Uuid, max_attempts: u32, now: UnixMillis) -> Result<u32> {
        self.write(|s| {
            let c = s
                .challenges
                .iter_mut()
                .find(|c| c.id == id)
                .ok_or(RepoError::NotFound)?;
            c.attempts = c.attempts.saturating_add(1);
            if c.attempts >= max_attempts {
                c.used_at.get_or_insert(now);
            }
            Ok(c.attempts)
        })
    }

    async fn count_live_challenges(
        &self,
        purpose: ChallengePurpose,
        email_normalized: &str,
        now: UnixMillis,
    ) -> Result<u64> {
        self.read(|s| {
            let n = s.challenges.iter().filter(|c| {
                c.purpose == purpose
                    && c.email_normalized.as_deref() == Some(email_normalized)
                    && c.used_at.is_none()
                    && c.expires_at > now
            });
            Ok(n.count() as u64)
        })
    }

    async fn purge_challenges(&self, before: UnixMillis) -> Result<u64> {
        self.write(|s| {
            let n = s.challenges.len();
            s.challenges.retain(|c| c.expires_at >= before);
            Ok((n - s.challenges.len()) as u64)
        })
    }
}

// --- chat ----------------------------------------------------------------------------------------

#[async_trait]
impl ConversationRepo for MemoryAppDb {
    async fn create_project(&self, row: ProjectRow) -> Result<ProjectRow> {
        self.write(|s| {
            s.projects.push(row.clone());
            Ok(row)
        })
    }

    async fn project(&self, reader: Reader, id: Uuid) -> Result<ProjectRow> {
        self.read(|s| {
            found(
                s.projects
                    .iter()
                    .find(|p| p.id == id && reader.sees(p.user_id, p.org_id))
                    .cloned(),
            )
        })
    }

    async fn projects(
        &self,
        reader: Reader,
        org_id: Option<Uuid>,
        archived: bool,
    ) -> Result<Vec<ProjectRow>> {
        self.read(|s| {
            let mut rows: Vec<_> = s
                .projects
                .iter()
                .filter(|p| reader.sees(p.user_id, p.org_id))
                .filter(|p| matches!(reader, Reader::Org(_)) || p.org_id == org_id)
                .filter(|p| p.archived_at.is_some() == archived)
                .cloned()
                .collect();
            rows.sort_by_key(|p| std::cmp::Reverse(p.id));
            Ok(rows)
        })
    }

    async fn update_project(
        &self,
        user_id: Uuid,
        id: Uuid,
        patch: ProjectPatch,
        now: UnixMillis,
    ) -> Result<ProjectRow> {
        self.write(|s| {
            let p = s
                .projects
                .iter_mut()
                .find(|p| p.id == id && p.user_id == user_id)
                .ok_or(RepoError::NotFound)?;
            if let Some(v) = patch.name {
                p.name = v;
            }
            if let Some(v) = patch.instructions {
                p.instructions = v;
            }
            if let Some(v) = patch.archived_at {
                p.archived_at = v;
            }
            p.updated_at = now;
            Ok(p.clone())
        })
    }

    async fn delete_project(&self, user_id: Uuid, id: Uuid) -> Result<()> {
        self.write(|s| {
            found(
                s.projects
                    .iter()
                    .find(|p| p.id == id && p.user_id == user_id),
            )?;
            s.projects.retain(|p| p.id != id);
            s.project_files.retain(|(p, _)| *p != id);
            for c in s
                .conversations
                .iter_mut()
                .filter(|c| c.project_id == Some(id))
            {
                c.project_id = None;
            }
            Ok(())
        })
    }

    async fn add_project_file(
        &self,
        user_id: Uuid,
        project_id: Uuid,
        file_id: Uuid,
        _now: UnixMillis,
    ) -> Result<()> {
        self.write(|s| {
            found(
                s.projects
                    .iter()
                    .find(|p| p.id == project_id && p.user_id == user_id),
            )?;
            found(
                s.files
                    .iter()
                    .find(|f| f.id == file_id && f.user_id == user_id),
            )?;
            s.project_files.insert((project_id, file_id));
            Ok(())
        })
    }

    async fn remove_project_file(
        &self,
        user_id: Uuid,
        project_id: Uuid,
        file_id: Uuid,
    ) -> Result<()> {
        self.write(|s| {
            found(
                s.projects
                    .iter()
                    .find(|p| p.id == project_id && p.user_id == user_id),
            )?;
            if !s.project_files.remove(&(project_id, file_id)) {
                return Err(RepoError::NotFound);
            }
            Ok(())
        })
    }

    async fn project_files(&self, reader: Reader, project_id: Uuid) -> Result<Vec<Uuid>> {
        self.read(|s| {
            found(
                s.projects
                    .iter()
                    .find(|p| p.id == project_id && reader.sees(p.user_id, p.org_id)),
            )?;
            Ok(s.project_files
                .iter()
                .filter(|(p, _)| *p == project_id)
                .map(|(_, f)| *f)
                .collect())
        })
    }

    async fn create_conversation(&self, row: ConversationRow) -> Result<ConversationRow> {
        self.write(|s| {
            if let Some(project) = row.project_id {
                found(
                    s.projects
                        .iter()
                        .find(|p| p.id == project && p.user_id == row.user_id),
                )
                .map_err(|_| RepoError::ForeignKey("project_id".into()))?;
            }
            s.conversations.push(row.clone());
            Ok(row)
        })
    }

    async fn conversation(&self, reader: Reader, id: Uuid) -> Result<ConversationRow> {
        self.read(|s| s.read_conversation(reader, id).cloned())
    }

    async fn list(
        &self,
        reader: Reader,
        filter: ConversationFilter,
        req: PageReq,
    ) -> Result<Page<ConversationRow>> {
        self.read(|s| {
            // Matched against the stored JSON, as the SQL does: the query is spelled as JSON
            // spells text.
            let q = filter
                .q
                .as_deref()
                .map(str::trim)
                .filter(|q| !q.is_empty())
                .map(|q| {
                    let quoted = serde_json::to_string(&q.to_lowercase()).unwrap_or_default();
                    quoted[1..quoted.len() - 1].to_owned()
                });
            let text_of = |c: &ConversationRow| {
                let mut text = c.title.to_lowercase();
                for m in s.messages.iter().filter(|m| m.conversation_id == c.id) {
                    text.push(' ');
                    text.push_str(&m.content.to_string().to_lowercase());
                }
                text
            };
            let mut rows: Vec<_> = s
                .conversations
                .iter()
                .filter(|c| reader.sees(c.user_id, c.org_id))
                .filter(|c| matches!(reader, Reader::Org(_)) || c.org_id == filter.org_id)
                .filter(|c| c.archived_at.is_some() == filter.archived)
                .filter(|c| !filter.pinned_only || c.pinned)
                .filter(|c| filter.project_id.is_none() || c.project_id == filter.project_id)
                .filter(|c| q.as_ref().is_none_or(|q| text_of(c).contains(q.as_str())))
                .cloned()
                .collect();
            rows.sort_by_key(|c| {
                (
                    std::cmp::Reverse(c.pinned),
                    std::cmp::Reverse(c.updated_at),
                    std::cmp::Reverse(c.id),
                )
            });
            let start = req
                .after
                .and_then(|a| rows.iter().position(|c| c.id == a))
                .map_or(0, |i| i + 1);
            let rest: Vec<_> = rows.into_iter().skip(start).collect();
            let limit = req.limit as usize;
            Ok(Page {
                has_more: rest.len() > limit,
                items: rest.into_iter().take(limit).collect(),
            })
        })
    }

    async fn update_conversation(
        &self,
        user_id: Uuid,
        id: Uuid,
        patch: ConversationPatch,
        now: UnixMillis,
    ) -> Result<ConversationRow> {
        self.write(|s| {
            s.own_conversation(user_id, id)?;
            if let Some(leaf) = patch.current_leaf_id {
                let ok = s
                    .messages
                    .iter()
                    .any(|m| m.id == leaf && m.conversation_id == id);
                if !ok {
                    return Err(RepoError::ForeignKey("current_leaf_id".into()));
                }
            }
            if let Some(Some(project)) = patch.project_id {
                let ok = s
                    .projects
                    .iter()
                    .any(|p| p.id == project && p.user_id == user_id);
                if !ok {
                    return Err(RepoError::ForeignKey("project_id".into()));
                }
            }
            let c = s
                .conversations
                .iter_mut()
                .find(|c| c.id == id)
                .ok_or(RepoError::NotFound)?;
            if let Some(v) = patch.title {
                c.title = v;
            }
            if let Some(v) = patch.model {
                c.model = v;
            }
            if let Some(v) = patch.instructions {
                c.instructions = v;
            }
            if let Some(v) = patch.pinned {
                c.pinned = v;
            }
            if let Some(v) = patch.archived_at {
                c.archived_at = v;
            }
            if let Some(v) = patch.project_id {
                c.project_id = v;
            }
            if let Some(v) = patch.current_leaf_id {
                c.current_leaf_id = Some(v);
            }
            c.updated_at = now;
            Ok(c.clone())
        })
    }

    async fn delete_conversation(&self, user_id: Uuid, id: Uuid) -> Result<()> {
        self.write(|s| {
            s.own_conversation(user_id, id)?;
            s.remove_conversations(&BTreeSet::from([id]));
            Ok(())
        })
    }

    async fn delete_personal_conversations(&self, user_id: Uuid) -> Result<u64> {
        self.write(|s| {
            let ids: BTreeSet<Uuid> = s
                .conversations
                .iter()
                .filter(|c| c.user_id == user_id && c.org_id.is_none())
                .map(|c| c.id)
                .collect();
            s.remove_conversations(&ids);
            Ok(ids.len() as u64)
        })
    }

    async fn delete_older_than(&self, before: UnixMillis) -> Result<u64> {
        self.write(|s| {
            let ids: BTreeSet<Uuid> = s
                .conversations
                .iter()
                .filter(|c| c.updated_at < before)
                .map(|c| c.id)
                .collect();
            s.remove_conversations(&ids);
            Ok(ids.len() as u64)
        })
    }

    async fn append_message(&self, user_id: Uuid, row: MessageRow) -> Result<MessageRow> {
        self.write(|s| {
            s.own_conversation(user_id, row.conversation_id)?;
            if let Some(parent) = row.parent_id {
                let ok = s
                    .messages
                    .iter()
                    .any(|m| m.id == parent && m.conversation_id == row.conversation_id);
                if !ok {
                    return Err(RepoError::ForeignKey("parent_id".into()));
                }
            }
            let c = s
                .conversations
                .iter_mut()
                .find(|c| c.id == row.conversation_id)
                .ok_or(RepoError::NotFound)?;
            c.current_leaf_id = Some(row.id);
            c.updated_at = row.created_at;
            s.messages.push(row.clone());
            Ok(row)
        })
    }

    async fn finish_message(
        &self,
        user_id: Uuid,
        id: Uuid,
        finish: MessageFinish,
    ) -> Result<MessageRow> {
        self.write(|s| {
            let conversation = found(s.messages.iter().find(|m| m.id == id))?.conversation_id;
            s.own_conversation(user_id, conversation)?;
            let m = s
                .messages
                .iter_mut()
                .find(|m| m.id == id)
                .ok_or(RepoError::NotFound)?;
            if m.status != MessageStatus::Streaming {
                return Err(RepoError::Conflict("finished"));
            }
            m.content = finish.content;
            m.status = finish.status;
            m.error_code = finish.error_code;
            m.prompt_tokens = finish.prompt_tokens;
            m.completion_tokens = finish.completion_tokens;
            m.finish_reason = finish.finish_reason;
            Ok(m.clone())
        })
    }

    async fn messages(&self, reader: Reader, conversation_id: Uuid) -> Result<Vec<MessageRow>> {
        self.read(|s| {
            s.read_conversation(reader, conversation_id)?;
            let mut rows: Vec<_> = s
                .messages
                .iter()
                .filter(|m| m.conversation_id == conversation_id)
                .cloned()
                .collect();
            rows.sort_by_key(|m| m.id);
            Ok(rows)
        })
    }

    async fn stop_stale_streams(&self, before: UnixMillis) -> Result<u64> {
        self.write(|s| {
            let mut n = 0;
            for m in s
                .messages
                .iter_mut()
                .filter(|m| m.status == MessageStatus::Streaming && m.created_at < before)
            {
                m.status = MessageStatus::Error;
                m.error_code = Some("shutting_down".to_owned());
                n += 1;
            }
            Ok(n)
        })
    }

    async fn add_artifact(&self, user_id: Uuid, row: ArtifactRow) -> Result<ArtifactRow> {
        self.write(|s| {
            s.own_conversation(user_id, row.conversation_id)?;
            let in_conversation = s
                .messages
                .iter()
                .any(|m| m.id == row.message_id && m.conversation_id == row.conversation_id);
            if !in_conversation {
                return Err(RepoError::ForeignKey("message_id".into()));
            }
            let latest = s
                .artifacts
                .iter()
                .filter(|a| {
                    a.conversation_id == row.conversation_id && a.artifact_key == row.artifact_key
                })
                .map(|a| a.version)
                .max()
                .unwrap_or(0);
            if row.version != latest + 1 {
                return Err(RepoError::Conflict("version"));
            }
            s.artifacts.push(row.clone());
            Ok(row)
        })
    }

    async fn artifacts(&self, reader: Reader, conversation_id: Uuid) -> Result<Vec<ArtifactRow>> {
        self.read(|s| {
            s.read_conversation(reader, conversation_id)?;
            Ok(s.artifacts
                .iter()
                .filter(|a| a.conversation_id == conversation_id)
                .cloned()
                .collect())
        })
    }

    async fn create_share(&self, row: ShareLinkRow) -> Result<ShareLinkRow> {
        self.write(|s| {
            s.own_conversation(row.created_by, row.conversation_id)?;
            if (row.visibility == ShareVisibility::Org) != row.org_id.is_some() {
                return Err(RepoError::Constraint("org_id".into()));
            }
            let in_conversation = s
                .messages
                .iter()
                .any(|m| m.id == row.upto_message_id && m.conversation_id == row.conversation_id);
            if !in_conversation {
                return Err(RepoError::ForeignKey("upto_message_id".into()));
            }
            if s.shares.iter().any(|x| x.token_hash == row.token_hash) {
                return Err(RepoError::Conflict("token_hash"));
            }
            s.shares.push(row.clone());
            Ok(row)
        })
    }

    async fn shares(&self, user_id: Uuid, conversation_id: Uuid) -> Result<Vec<ShareLinkRow>> {
        self.read(|s| {
            s.own_conversation(user_id, conversation_id)?;
            Ok(s.shares
                .iter()
                .filter(|x| x.conversation_id == conversation_id)
                .cloned()
                .collect())
        })
    }

    async fn revoke_share(&self, user_id: Uuid, id: Uuid, now: UnixMillis) -> Result<()> {
        self.write(|s| {
            let share = s
                .shares
                .iter_mut()
                .find(|x| x.id == id && x.created_by == user_id)
                .ok_or(RepoError::NotFound)?;
            share.revoked_at.get_or_insert(now);
            Ok(())
        })
    }

    async fn shared(
        &self,
        token_hash: &str,
        now: UnixMillis,
    ) -> Result<(ShareLinkRow, ConversationRow, Vec<MessageRow>)> {
        self.read(|s| {
            let share = found(s.shares.iter().find(|x| {
                x.token_hash == token_hash
                    && x.revoked_at.is_none()
                    && x.expires_at.is_none_or(|e| e > now)
            }))?;
            let conversation = found(
                s.conversations
                    .iter()
                    .find(|c| c.id == share.conversation_id),
            )?;
            let by_id: HashMap<Uuid, &MessageRow> = s
                .messages
                .iter()
                .filter(|m| m.conversation_id == conversation.id)
                .map(|m| (m.id, m))
                .collect();
            let mut path = Vec::new();
            let mut next = Some(share.upto_message_id);
            while let Some(id) = next {
                let m = found(by_id.get(&id))?;
                path.push((*m).clone());
                next = m.parent_id;
            }
            path.reverse();
            Ok((share.clone(), conversation.clone(), path))
        })
    }

    async fn add_memory(&self, row: MemoryItemRow) -> Result<MemoryItemRow> {
        self.write(|s| {
            s.memory.push(row.clone());
            Ok(row)
        })
    }

    async fn memory(&self, user_id: Uuid) -> Result<Vec<MemoryItemRow>> {
        self.read(|s| {
            Ok(s.memory
                .iter()
                .filter(|m| m.user_id == user_id)
                .cloned()
                .collect())
        })
    }

    async fn delete_memory(&self, user_id: Uuid, id: Uuid) -> Result<()> {
        self.write(|s| {
            found(s.memory.iter().find(|m| m.id == id && m.user_id == user_id))?;
            s.memory.retain(|m| m.id != id);
            Ok(())
        })
    }

    async fn clear_memory(&self, user_id: Uuid) -> Result<u64> {
        self.write(|s| {
            let n = s.memory.len();
            s.memory.retain(|m| m.user_id != user_id);
            Ok((n - s.memory.len()) as u64)
        })
    }

    async fn settings(&self, user_id: Uuid, now: UnixMillis) -> Result<ChatSettingsRow> {
        self.read(|s| {
            Ok(s.settings
                .get(&user_id)
                .cloned()
                .unwrap_or(ChatSettingsRow {
                    user_id,
                    custom_instructions: String::new(),
                    memory_enabled: false,
                    settings: Value::Object(serde_json::Map::new()),
                    updated_at: now,
                }))
        })
    }

    async fn put_settings(&self, row: ChatSettingsRow) -> Result<ChatSettingsRow> {
        self.write(|s| {
            s.settings.insert(row.user_id, row.clone());
            Ok(row)
        })
    }
}

#[async_trait]
impl ResponseRepo for MemoryAppDb {
    async fn put(&self, row: StoredResponseRow) -> Result<StoredResponseRow> {
        self.write(|s| {
            if let Some(previous) = row.previous_id {
                found(
                    s.responses
                        .iter()
                        .find(|r| r.id == previous && r.user_id == row.user_id),
                )?;
            }
            s.responses.retain(|r| r.id != row.id);
            s.responses.push(row.clone());
            Ok(row)
        })
    }

    async fn get(&self, user_id: Uuid, id: Uuid, now: UnixMillis) -> Result<StoredResponseRow> {
        self.read(|s| {
            found(
                s.responses
                    .iter()
                    .find(|r| r.id == id && r.user_id == user_id && r.expires_at > now)
                    .cloned(),
            )
        })
    }

    async fn delete(&self, user_id: Uuid, id: Uuid) -> Result<()> {
        self.write(|s| {
            found(
                s.responses
                    .iter()
                    .find(|r| r.id == id && r.user_id == user_id),
            )?;
            s.responses.retain(|r| r.id != id);
            for r in s.responses.iter_mut().filter(|r| r.previous_id == Some(id)) {
                r.previous_id = None;
            }
            Ok(())
        })
    }

    async fn purge_expired(&self, now: UnixMillis) -> Result<u64> {
        self.write(|s| {
            let n = s.responses.len();
            s.responses.retain(|r| r.expires_at > now);
            Ok((n - s.responses.len()) as u64)
        })
    }
}

// --- files, workers, reports ---------------------------------------------------------------------

#[async_trait]
impl FileRepo for MemoryAppDb {
    async fn create(&self, row: FileRow) -> Result<FileRow> {
        self.write(|s| {
            if s.files.iter().any(|f| f.storage_key == row.storage_key) {
                return Err(RepoError::Conflict("storage_key"));
            }
            s.files.push(row.clone());
            Ok(row)
        })
    }

    async fn get(&self, user_id: Uuid, id: Uuid) -> Result<FileRow> {
        self.read(|s| {
            found(
                s.files
                    .iter()
                    .find(|f| f.id == id && f.user_id == user_id)
                    .cloned(),
            )
        })
    }

    async fn list(
        &self,
        user_id: Uuid,
        purpose: Option<FilePurpose>,
        req: PageReq,
    ) -> Result<Page<FileRow>> {
        self.read(|s| {
            let rows = s
                .files
                .iter()
                .filter(|f| f.user_id == user_id && purpose.is_none_or(|p| f.purpose == p))
                .cloned();
            Ok(page(rows.collect(), |f| f.id, req))
        })
    }

    async fn set_status(&self, id: Uuid, status: FileStatus) -> Result<()> {
        self.write(|s| {
            let f = s
                .files
                .iter_mut()
                .find(|f| f.id == id)
                .ok_or(RepoError::NotFound)?;
            f.status = status;
            Ok(())
        })
    }

    async fn delete(&self, user_id: Uuid, id: Uuid) -> Result<FileRow> {
        self.write(|s| {
            let row = found(s.files.iter().find(|f| f.id == id && f.user_id == user_id))?.clone();
            s.files.retain(|f| f.id != id);
            s.project_files.retain(|(_, f)| *f != id);
            Ok(row)
        })
    }

    async fn bytes_used(&self, user_id: Uuid) -> Result<u64> {
        self.read(|s| {
            Ok(s.files
                .iter()
                .filter(|f| f.user_id == user_id)
                .map(|f| f.bytes)
                .sum())
        })
    }

    async fn expired(&self, now: UnixMillis, limit: u32) -> Result<Vec<FileRow>> {
        self.read(|s| {
            let mut rows: Vec<_> = s
                .files
                .iter()
                .filter(|f| f.expires_at.is_some_and(|e| e <= now))
                .cloned()
                .collect();
            rows.sort_by_key(|f| f.expires_at);
            rows.truncate(limit as usize);
            Ok(rows)
        })
    }

    async fn org_get(&self, org_id: Uuid, id: Uuid) -> Result<FileRow> {
        self.read(|s| {
            found(
                s.files
                    .iter()
                    .find(|f| f.id == id && f.org_id == Some(org_id))
                    .cloned(),
            )
        })
    }

    async fn org_list(
        &self,
        org_id: Uuid,
        purpose: Option<FilePurpose>,
        req: PageReq,
    ) -> Result<Page<FileRow>> {
        self.read(|s| {
            let rows = s
                .files
                .iter()
                .filter(|f| f.org_id == Some(org_id) && purpose.is_none_or(|p| f.purpose == p))
                .cloned();
            Ok(page(rows.collect(), |f| f.id, req))
        })
    }
}

#[async_trait]
impl WorkerRepo for MemoryAppDb {
    async fn register(&self, row: WorkerRow) -> Result<WorkerRow> {
        self.write(|s| {
            let clash = s
                .workers
                .iter()
                .any(|w| w.token_hash == row.token_hash && w.name != row.name);
            if clash {
                return Err(RepoError::Conflict("token"));
            }
            s.workers.retain(|w| w.name != row.name);
            s.workers.push(row.clone());
            Ok(row)
        })
    }

    async fn by_token(&self, token_hash: &str) -> Result<WorkerRow> {
        self.read(|s| {
            found(
                s.workers
                    .iter()
                    .find(|w| w.token_hash == token_hash)
                    .cloned(),
            )
        })
    }

    async fn heartbeat(
        &self,
        id: Uuid,
        status: WorkerStatus,
        models: Vec<String>,
        capacity: Value,
        now: UnixMillis,
    ) -> Result<WorkerRow> {
        self.write(|s| {
            let w = s
                .workers
                .iter_mut()
                .find(|w| w.id == id)
                .ok_or(RepoError::NotFound)?;
            w.status = status;
            w.models = models;
            w.capacity = capacity;
            w.last_heartbeat_at = now;
            Ok(w.clone())
        })
    }

    async fn list(&self) -> Result<Vec<WorkerRow>> {
        self.read(|s| {
            let mut rows = s.workers.clone();
            rows.sort_by(|a, b| a.name.cmp(&b.name));
            Ok(rows)
        })
    }

    async fn remove(&self, id: Uuid) -> Result<()> {
        self.write(|s| {
            found(s.workers.iter().find(|w| w.id == id))?;
            s.workers.retain(|w| w.id != id);
            Ok(())
        })
    }

    async fn mark_silent_down(&self, before: UnixMillis) -> Result<u64> {
        self.write(|s| {
            let mut n = 0;
            for w in s
                .workers
                .iter_mut()
                .filter(|w| w.status != WorkerStatus::Down && w.last_heartbeat_at < before)
            {
                w.status = WorkerStatus::Down;
                n += 1;
            }
            Ok(n)
        })
    }
}

/// The report tables of [`super::MemoryReports`], which adds users and the audit log.
impl MemoryAppDb {
    pub(crate) fn report_create(
        &self,
        row: AbuseReportRow,
        since: UnixMillis,
        max: u64,
    ) -> Result<AbuseReportRow> {
        self.write(|s| {
            if let Some(reporter) = row.reporter_id {
                let n = s
                    .reports
                    .iter()
                    .filter(|r| r.reporter_id == Some(reporter) && r.created_at >= since)
                    .count();
                if n as u64 >= max {
                    return Err(RepoError::Conflict("daily_limit"));
                }
            }
            s.reports.push(row.clone());
            Ok(row)
        })
    }

    pub(crate) fn report_get(&self, id: Uuid) -> Result<AbuseReportRow> {
        self.read(|s| found(s.reports.iter().find(|r| r.id == id).cloned()))
    }

    pub(crate) fn report_list(
        &self,
        filter: ReportFilter,
        req: PageReq,
    ) -> Result<Page<AbuseReportRow>> {
        self.read(|s| {
            let rows = s
                .reports
                .iter()
                .filter(|r| filter.status.is_none_or(|st| r.status == st))
                .filter(|r| filter.kind.is_none_or(|k| r.target_kind == k))
                .cloned();
            Ok(page(rows.collect(), |r| r.id, req))
        })
    }

    pub(crate) fn report_decide(&self, id: Uuid, d: &ReportDecision) -> Result<AbuseReportRow> {
        self.write(|s| {
            if d.status == ReportStatus::Open {
                return Err(RepoError::Constraint("abuse_reports.status".into()));
            }
            let r = s
                .reports
                .iter_mut()
                .find(|r| r.id == id)
                .ok_or(RepoError::NotFound)?;
            if r.status != ReportStatus::Open {
                return Err(RepoError::Conflict("already_decided"));
            }
            r.status = d.status;
            r.action = d.action;
            r.resolved_by = Some(d.by);
            d.note.clone_into(&mut r.resolution_note);
            r.resolved_at = Some(d.now);
            let row = r.clone();
            if let Some(share) = d
                .revoke_share
                .filter(|_| d.action == ReportAction::RevokeShare)
                && let Some(link) = s.shares.iter_mut().find(|l| l.id == share)
            {
                link.revoked_at.get_or_insert(d.now);
            }
            Ok(row)
        })
    }

    pub(crate) fn report_count(&self, reporter: Uuid, since: UnixMillis) -> Result<u64> {
        self.read(|s| {
            let n = s
                .reports
                .iter()
                .filter(|r| r.reporter_id == Some(reporter) && r.created_at >= since);
            Ok(n.count() as u64)
        })
    }

    /// Owner and excerpt of a chat, message or share link.
    pub(crate) fn report_subject(&self, kind: ReportTarget, id: Uuid) -> Result<ReportSubject> {
        self.read(|s| {
            let conversation = |cid: Uuid| s.conversations.iter().find(|c| c.id == cid);
            let (owner, excerpt) = match kind {
                ReportTarget::User => return Err(RepoError::NotFound),
                ReportTarget::Conversation => {
                    let c = found(conversation(id))?;
                    (c.user_id, cut(&c.title))
                }
                ReportTarget::Message => {
                    let m = found(s.messages.iter().find(|m| m.id == id))?;
                    let c = found(conversation(m.conversation_id))?;
                    (c.user_id, message_excerpt(&m.content))
                }
                ReportTarget::ShareLink => {
                    let l = found(s.shares.iter().find(|l| l.id == id))?;
                    let c = found(conversation(l.conversation_id))?;
                    (l.created_by, cut(&c.title))
                }
            };
            Ok(ReportSubject {
                owner_id: Some(owner),
                excerpt,
            })
        })
    }

    /// Erasure of an account: its other sign-in methods, chat memory and chat settings go.
    pub(crate) fn forget_user(&self, user: Uuid) {
        self.write(|s| {
            s.identities.retain(|r| r.user_id != user);
            s.passkeys.retain(|r| r.user_id != user);
            s.totp.remove(&user);
            s.recovery.retain(|(u, _), _| *u != user);
            s.challenges.retain(|r| r.user_id != Some(user));
            s.memory.retain(|r| r.user_id != user);
            s.settings.remove(&user);
            Ok(())
        })
        .unwrap_or(());
    }

    /// Erasure of a reporter: the reports stay, without who filed them and what they wrote.
    pub(crate) fn forget_reporter(&self, reporter: Uuid) {
        self.write(|s| {
            for r in s
                .reports
                .iter_mut()
                .filter(|r| r.reporter_id == Some(reporter))
            {
                r.reporter_id = None;
                r.details.clear();
            }
            Ok(())
        })
        .unwrap_or(());
    }
}

// --- file store and leader election --------------------------------------------------------------

/// A [`FileStore`] in memory.
#[derive(Debug, Default)]
pub struct MemoryFileStore(Mutex<BTreeMap<String, bytes::Bytes>>);

impl MemoryFileStore {
    /// Stored keys, sorted.
    pub fn keys(&self) -> Vec<String> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .keys()
            .cloned()
            .collect()
    }
}

#[async_trait]
impl FileStore for MemoryFileStore {
    async fn put(
        &self,
        key: &str,
        mut body: ByteStream,
        max_bytes: u64,
    ) -> std::result::Result<StoredBlob, FileStoreError> {
        let mut all = Vec::new();
        while let Some(chunk) = body.next().await {
            all.extend_from_slice(&chunk?);
            if all.len() as u64 > max_bytes {
                return Err(FileStoreError::TooLarge { limit: max_bytes });
            }
        }
        let sha256 = Sha256::digest(&all)
            .iter()
            .fold(String::new(), |mut hex, b| {
                use std::fmt::Write as _;
                let _ = write!(hex, "{b:02x}");
                hex
            });
        let blob = StoredBlob {
            bytes: all.len() as u64,
            sha256,
        };
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(key.to_owned(), all.into());
        Ok(blob)
    }

    async fn get(&self, key: &str) -> std::result::Result<ByteStream, FileStoreError> {
        let data = self
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(key)
            .cloned()
            .ok_or(FileStoreError::NotFound)?;
        Ok(Box::pin(futures::stream::once(async move { Ok(data) })))
    }

    async fn delete(&self, key: &str) -> std::result::Result<(), FileStoreError> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(key);
        Ok(())
    }

    async fn check(&self) -> std::result::Result<(), FileStoreError> {
        Ok(())
    }
}

/// A lease table in memory, shared by several [`MemoryLeader`]s to play several replicas.
#[derive(Default)]
pub struct MemoryLeases {
    leases: Mutex<HashMap<String, (String, UnixMillis, u64)>>,
}

impl std::fmt::Debug for MemoryLeases {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MemoryLeases").finish_non_exhaustive()
    }
}

/// One replica's [`LeaderElection`] over [`MemoryLeases`], with the semantics of the
/// `leader_leases` table: take a free or expired lease, keep your own.
pub struct MemoryLeader {
    holder: String,
    leases: Arc<MemoryLeases>,
    clock: Arc<dyn Clock>,
}

impl std::fmt::Debug for MemoryLeader {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MemoryLeader")
            .field("holder", &self.holder)
            .finish_non_exhaustive()
    }
}

impl MemoryLeader {
    /// A replica called `holder`.
    pub fn new(holder: &str, leases: Arc<MemoryLeases>, clock: Arc<dyn Clock>) -> Self {
        Self {
            holder: holder.to_owned(),
            leases,
            clock,
        }
    }

    fn take(&self, job: &str, ttl: Duration, renew_only: bool) -> Leadership {
        let now = self.clock.now();
        let mut leases = self
            .leases
            .leases
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let current = leases.get(job).cloned();
        let ours = current.as_ref().is_some_and(|(h, ..)| *h == self.holder);
        let free = current.as_ref().is_none_or(|(_, until, _)| *until <= now);
        if ours && current.as_ref().is_some_and(|(_, until, _)| *until > now)
            || (!renew_only && (free || ours))
        {
            let until = now.saturating_add(ttl);
            let last = current.as_ref().map_or(0, |(.., term)| *term);
            let term = if ours { last.max(1) } else { last + 1 };
            leases.insert(job.to_owned(), (self.holder.clone(), until, term));
            Leadership::Leader { until, term }
        } else {
            Leadership::Follower {
                holder: current
                    .filter(|(_, until, _)| *until > now)
                    .map(|(h, ..)| h),
            }
        }
    }
}

#[async_trait]
impl LeaderElection for MemoryLeader {
    fn holder(&self) -> &str {
        &self.holder
    }

    async fn acquire(&self, job: &str, ttl: Duration) -> Result<Leadership> {
        Ok(self.take(job, ttl, false))
    }

    async fn renew(&self, job: &str, ttl: Duration) -> Result<Leadership> {
        Ok(self.take(job, ttl, true))
    }

    async fn release(&self, job: &str) -> Result<()> {
        let mut leases = self
            .leases
            .leases
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(lease) = leases.get_mut(job).filter(|(h, ..)| *h == self.holder) {
            // The row stays, like in the table, so the next holder gets a higher term.
            lease.1 = UnixMillis(0);
        }
        Ok(())
    }
}

// --- MCP connectors ------------------------------------------------------------------------------

impl MemoryAppDb {
    pub(crate) fn connector_put(&self, row: ConnectorRow, new: bool) -> Result<ConnectorRow> {
        self.write(|s| {
            if !row.settings.is_object() || !row.tools.is_array() {
                return Err(RepoError::Constraint("mcp_connectors.settings".into()));
            }
            if s.connectors
                .iter()
                .any(|c| c.name == row.name && c.id != row.id)
            {
                return Err(RepoError::Conflict("connector_name"));
            }
            if new {
                s.connectors.push(row.clone());
                return Ok(row);
            }
            let slot = s.connectors.iter_mut().find(|c| c.id == row.id);
            let slot = found(slot)?;
            let kept = (slot.created_by, slot.created_at);
            *slot = ConnectorRow {
                created_by: kept.0,
                created_at: kept.1,
                ..row
            };
            Ok(slot.clone())
        })
    }

    pub(crate) fn connector_get(&self, id: Uuid) -> Result<ConnectorRow> {
        self.read(|s| found(s.connectors.iter().find(|c| c.id == id).cloned()))
    }

    pub(crate) fn connector_list(&self) -> Result<Vec<ConnectorRow>> {
        self.read(|s| {
            let mut all = s.connectors.clone();
            all.sort_by(|a, b| a.name.cmp(&b.name));
            Ok(all)
        })
    }

    pub(crate) fn connector_tools(
        &self,
        id: Uuid,
        tools: Value,
        now: UnixMillis,
    ) -> Result<ConnectorRow> {
        self.write(|s| {
            let slot = found(s.connectors.iter_mut().find(|c| c.id == id))?;
            slot.tools = tools;
            slot.tools_checked_at = Some(now);
            Ok(slot.clone())
        })
    }

    pub(crate) fn connector_delete(&self, id: Uuid) -> Result<()> {
        self.write(|s| {
            let before = s.connectors.len();
            s.connectors.retain(|c| c.id != id);
            if s.connectors.len() == before {
                Err(RepoError::NotFound)
            } else {
                Ok(())
            }
        })
    }
}
