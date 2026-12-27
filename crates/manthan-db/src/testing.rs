//! In-memory repositories with the semantics of `migrations/` (0001 and later): conflicts,
//! partial uniqueness, soft delete, active-user joins, keyset paging and the atomic methods.
//!
//! Every write runs on a copy of the state that replaces the original only on success, so a failed
//! call changes nothing, like a rolled-back transaction. CHECK and foreign-key violations that a
//! caller could cause are [`RepoError::Constraint`] and [`RepoError::ForeignKey`], as from a real
//! engine.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, PoisonError};

use async_trait::async_trait;
use manthan_protocol::manthan::admin::{UsageBucket, WaitlistStatus};
use manthan_protocol::manthan::me::InviteStatus;
use manthan_protocol::manthan::{Priority, Role, TokenTotals, UserStatus};
use manthan_protocol::time::UnixMillis;
use serde_json::Value;
use uuid::Uuid;

mod memory_app;
mod memory_identity;
mod memory_orgs;
pub use memory_app::{MemoryAppDb, MemoryFileStore, MemoryLeader, MemoryLeases};
pub use memory_orgs::MemoryOrgs;

use crate::connectors::{ConnectorRepo, ConnectorRow};
use crate::pool::Pool;
use crate::reports::{
    AbuseReportRow, ReportDecision, ReportFilter, ReportRepo, ReportSubject, ReportTarget, cut,
};
use crate::{Database, DbError};
#[allow(clippy::wildcard_imports)]
use crate::{repo::*, rows::*};

/// Id of the seeded `free` plan.
pub const PLAN_FREE: Uuid = Uuid::from_u128(0x01a2_8b99_2800_7000_8000_0000_0000_0001);
/// Id of the seeded `member` plan.
pub const PLAN_MEMBER: Uuid = Uuid::from_u128(0x01a2_8b99_2800_7000_8000_0000_0000_0002);
/// Id of the seeded `admin` plan.
pub const PLAN_ADMIN: Uuid = Uuid::from_u128(0x01a2_8b99_2800_7000_8000_0000_0000_0003);

const SEEDED_AT: UnixMillis = UnixMillis(1_797_638_400_000);

/// All tables behind one lock. Implements every repository trait.
#[derive(Debug)]
pub struct MemoryDb(Mutex<State>);

impl Default for MemoryDb {
    fn default() -> Self {
        Self::new()
    }
}

impl MemoryDb {
    /// An empty database with the three built-in plans.
    pub fn new() -> Self {
        Self(Mutex::new(State {
            plans: seed_plans(),
            ..State::default()
        }))
    }

    /// A fresh database as the trait objects the rest of the code uses.
    pub fn repos() -> Repos {
        Arc::new(Self::new()).into_repos()
    }

    /// Every repository backed by this one database.
    pub fn into_repos(self: Arc<Self>) -> Repos {
        // One store for sign-in methods, orgs, files, chat and reports, so project files, org
        // rows, shares and reports see each other, and erasure reaches the reports.
        let app = self
            .read(|s| Ok(Arc::clone(&s.identity)))
            .unwrap_or_default();
        Repos {
            users: self.clone(),
            credentials: self.clone(),
            sessions: self.clone(),
            api_keys: self.clone(),
            invites: self.clone(),
            waitlist: self.clone(),
            plans: self.clone(),
            models: self.clone(),
            flags: self.clone(),
            usage: self.clone(),
            audit: self.clone(),
            email_tokens: self.clone(),
            device_codes: self.clone(),
            health: self.clone(),
            downloads: self.clone(),
            identity: Arc::new(memory_identity::MemoryIdentity(self.clone())),
            orgs: Arc::new(MemoryOrgs {
                db: self.clone(),
                app: app.clone(),
            }),
            files: app.clone(),
            chat: app.clone(),
            workers: app.clone(),
            responses: app,
            reports: Arc::new(MemoryReports(self.clone())),
            connectors: Arc::new(MemoryConnectors(self.clone())),
            atomic: Arc::new(MemoryAtomic(self)),
        }
    }

    fn read<T>(&self, f: impl FnOnce(&State) -> Result<T>) -> Result<T> {
        f(&self.0.lock().unwrap_or_else(PoisonError::into_inner))
    }

    fn write<T>(&self, f: impl FnOnce(&mut State) -> Result<T>) -> Result<T> {
        let mut state = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let mut next = state.clone();
        let out = f(&mut next)?;
        next.generation += 1;
        *state = next;
        Ok(out)
    }

    fn snapshot(&self) -> State {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

type Result<T> = std::result::Result<T, RepoError>;

#[derive(Clone, Debug, Default)]
struct State {
    plans: Vec<PlanRow>,
    users: Vec<UserRow>,
    passwords: BTreeMap<Uuid, String>,
    /// `users.theme`, the person's light, dark or system choice.
    themes: BTreeMap<Uuid, String>,
    sessions: Vec<SessionRow>,
    api_keys: Vec<ApiKeyRow>,
    invites: Vec<InviteRow>,
    redemptions: Vec<RedemptionRow>,
    waitlist: Vec<WaitlistRow>,
    models: Vec<ModelRow>,
    aliases: Vec<AliasRow>,
    overrides: Vec<FlagOverrideRow>,
    rules: Vec<FlagRuleRow>,
    usage: Vec<UsageEventRow>,
    /// `usage_rejections`, by row id.
    rejections: BTreeMap<Uuid, RejectionCount>,
    audit: Vec<AuditRow>,
    email_tokens: Vec<EmailTokenRow>,
    device_codes: Vec<DeviceCodeRow>,
    downloads: Vec<DownloadRow>,
    /// The sign-in method tables, which live in the other fake; shared by every copy.
    identity: Arc<MemoryAppDb>,
    /// Counts committed writes, so a unit of work sees whether others wrote meanwhile.
    generation: u64,
}

trait HasId: Clone {
    fn id(&self) -> Uuid;
}

macro_rules! has_id {
    ($($row:ty),+ $(,)?) => { $(impl HasId for $row { fn id(&self) -> Uuid { self.id } })+ };
}

has_id!(
    PlanRow,
    UserRow,
    SessionRow,
    ApiKeyRow,
    InviteRow,
    RedemptionRow,
    WaitlistRow,
    ModelRow,
    AliasRow,
    FlagOverrideRow,
    FlagRuleRow,
    UsageEventRow,
    AuditRow,
    EmailTokenRow,
    DeviceCodeRow,
    DownloadRow,
);

fn get<T: HasId>(rows: &[T], id: Uuid) -> Result<&T> {
    rows.iter()
        .find(|r| r.id() == id)
        .ok_or(RepoError::NotFound)
}

fn get_mut<T: HasId>(rows: &mut [T], id: Uuid) -> Result<&mut T> {
    rows.iter_mut()
        .find(|r| r.id() == id)
        .ok_or(RepoError::NotFound)
}

fn insert<T: HasId>(rows: &mut Vec<T>, row: T) -> Result<T> {
    check(get(rows, row.id()).is_err(), "duplicate id")?;
    rows.push(row.clone());
    Ok(row)
}

fn page<'a, T: HasId + 'a>(rows: impl Iterator<Item = &'a T>, req: PageReq) -> Page<T> {
    let mut items: Vec<T> = rows
        .filter(|r| req.after.is_none_or(|after| r.id() < after))
        .cloned()
        .collect();
    items.sort_by_key(|r| std::cmp::Reverse(r.id()));
    let limit = usize::try_from(req.limit).unwrap_or(usize::MAX);
    let has_more = items.len() > limit;
    items.truncate(limit);
    Page { items, has_more }
}

/// A CHECK constraint.
fn check(ok: bool, what: &str) -> Result<()> {
    if ok {
        Ok(())
    } else {
        Err(RepoError::Constraint(what.to_owned()))
    }
}

/// A foreign key: the row it names, if any, must exist.
fn refers<T: HasId>(rows: &[T], id: impl Into<Option<Uuid>>, what: &str) -> Result<()> {
    if id.into().is_none_or(|id| get(rows, id).is_ok()) {
        Ok(())
    } else {
        Err(RepoError::ForeignKey(what.to_owned()))
    }
}

fn unique(ok: bool, what: &'static str) -> Result<()> {
    if ok {
        Ok(())
    } else {
        Err(RepoError::Conflict(what))
    }
}

fn check_hash(hash: &str) -> Result<()> {
    let hex = |b: u8| b.is_ascii_digit() || (b'a'..=b'f').contains(&b);
    check(hash.len() == 64 && hash.bytes().all(hex), "sha-256 hex")
}

fn check_lower(text: &str, what: &str) -> Result<()> {
    check(
        !text.is_empty() && text.trim() == text && text == text.to_lowercase(),
        what,
    )
}

macro_rules! apply {
    ($row:ident, $patch:ident: $($field:ident),+ $(,)?) => {
        $(if let Some(value) = $patch.$field { $row.$field = value; })+
    };
}

fn seed_plans() -> Vec<PlanRow> {
    let plan =
        |id, name: &str, display: &str, description: &str, limits: (u32, u64, u32, u32, u32)| {
            PlanRow {
                tokens_per_month: 0,
                id,
                name: name.to_owned(),
                display_name: display.to_owned(),
                description: description.to_owned(),
                rpm: limits.0,
                tokens_per_day: limits.1,
                concurrent_streams: limits.2,
                max_context: limits.3,
                max_output_tokens: limits.4,
                allowed_models: vec!["*".to_owned()],
                priority_max: Priority::Interactive,
                builtin: true,
                created_at: SEEDED_AT,
                updated_at: SEEDED_AT,
                deleted_at: None,
            }
        };
    vec![
        plan(
            PLAN_FREE,
            "free",
            "Free",
            "Open sign-up default",
            (10, 50_000, 1, 8192, 1024),
        ),
        plan(
            PLAN_MEMBER,
            "member",
            "Member",
            "Invited users default",
            (30, 300_000, 2, 16_384, 4096),
        ),
        plan(
            PLAN_ADMIN,
            "admin",
            "Admin",
            "Operators",
            (120, 2_000_000, 4, 32_768, 8192),
        ),
    ]
}

impl State {
    fn live_user(&self, id: Uuid) -> Result<&UserRow> {
        get(&self.users, id).and_then(|u| match u.deleted_at {
            None => Ok(u),
            Some(_) => Err(RepoError::NotFound),
        })
    }

    /// The join every credential lookup makes: an active, non-deleted user.
    fn active_user(&self, id: Uuid) -> Result<()> {
        match self.live_user(id)?.status {
            UserStatus::Active => Ok(()),
            UserStatus::Disabled => Err(RepoError::NotFound),
        }
    }

    /// Refuses to take the active admin role from `id` if nobody else has it.
    fn keep_an_admin_without(&self, id: Uuid) -> Result<()> {
        let mut admins = self.users.iter().filter(|u| is_active_admin(u));
        let last = admins.next().is_some_and(|u| u.id == id) && admins.next().is_none();
        unique(!last, "last_admin")
    }

    fn live_plan(&self, id: Uuid) -> Result<&PlanRow> {
        self.plans
            .iter()
            .find(|p| p.id == id && p.deleted_at.is_none())
            .ok_or(RepoError::NotFound)
    }

    fn live_model(&self, name: &str) -> Option<&ModelRow> {
        self.models
            .iter()
            .find(|m| m.name == name && m.deleted_at.is_none())
    }

    fn revoke_sessions(
        &mut self,
        which: impl Fn(&SessionRow) -> bool,
        reason: RevokeReason,
        now: UnixMillis,
    ) -> u64 {
        let mut count = 0;
        for s in &mut self.sessions {
            if s.revoked_at.is_none() && which(s) {
                s.revoked_at = Some(now);
                s.revoked_reason = Some(reason);
                count += 1;
            }
        }
        count
    }

    fn count_active_keys(&self, user_id: Uuid, now: UnixMillis) -> u64 {
        count(&self.api_keys, |k| {
            k.user_id == user_id && k.revoked_at.is_none() && k.expires_at.is_none_or(|t| t > now)
        })
    }

    fn revoke_keys(&mut self, user_id: Uuid, now: UnixMillis) {
        for k in self.api_keys.iter_mut().filter(|k| k.user_id == user_id) {
            k.revoked_at.get_or_insert(now);
        }
    }

    fn insert_session(&mut self, new: NewSession) -> Result<SessionRow> {
        check_hash(&new.token_hash)?;
        refers(&self.users, new.user_id, "sessions.user_id")?;
        check(
            new.expires_at > new.created_at && new.family_expires_at > new.created_at,
            "session expiry",
        )?;
        match new.parent_id {
            None => check(new.family_id == new.id, "session family")?,
            Some(parent) => {
                check(parent != new.id, "session parent")?;
                let same_chain =
                    |p: &SessionRow| p.family_id == new.family_id && p.user_id == new.user_id;
                if !get(&self.sessions, parent).is_ok_and(same_chain) {
                    return Err(RepoError::ForeignKey("sessions.parent_id".to_owned()));
                }
                let childless = self.sessions.iter().all(|s| s.parent_id != Some(parent));
                unique(childless, "reused")?;
            }
        }
        let fresh = self.sessions.iter().all(|s| s.token_hash != new.token_hash);
        unique(fresh, "token_hash")?;
        insert(
            &mut self.sessions,
            SessionRow {
                id: new.id,
                family_id: new.family_id,
                user_id: new.user_id,
                token_hash: new.token_hash,
                parent_id: new.parent_id,
                client_kind: new.client_kind,
                user_agent: new.user_agent,
                ip: new.ip,
                auth_time: new.auth_time,
                created_at: new.created_at,
                expires_at: new.expires_at,
                family_expires_at: new.family_expires_at,
                last_used_at: None,
                rotated_at: None,
                revoked_at: None,
                revoked_reason: None,
            },
        )
    }

    fn insert_invite(&mut self, new: NewInvite) -> Result<InviteRow> {
        check_hash(&new.code_hash)?;
        refers(&self.plans, new.plan_id, "invites.plan_id")?;
        refers(&self.users, new.created_by, "invites.created_by")?;
        check(new.max_uses >= 1, "invites.max_uses")?;
        check(new.expires_at > new.created_at, "invite expiry")?;
        if let Some(email) = &new.email_lock {
            check_lower(email, "invites.email_lock")?;
        }
        check(
            new.role != Role::Admin || (new.email_lock.is_some() && new.max_uses == 1),
            "admin invites are email-locked and single-use",
        )?;
        let fresh = self.invites.iter().all(|i| i.code_hash != new.code_hash);
        unique(fresh, "code_hash")?;
        insert(
            &mut self.invites,
            InviteRow {
                id: new.id,
                code_hash: new.code_hash,
                code_hint: new.code_hint,
                created_by: new.created_by,
                role: new.role,
                plan_id: new.plan_id,
                max_uses: new.max_uses,
                uses_count: 0,
                email_lock: new.email_lock,
                note: new.note,
                source: new.source,
                created_at: new.created_at,
                expires_at: new.expires_at,
                revoked_at: None,
            },
        )
    }

    fn insert_model(&mut self, new: NewModel) -> Result<ModelRow> {
        check_lower(&new.name, "models.name")?;
        unique(self.live_model(&new.name).is_none(), "name")?;
        unique(self.aliases.iter().all(|a| a.alias != new.name), "alias")?;
        insert(&mut self.models, model_row(new))
    }

    fn put_alias(
        &mut self,
        alias: &str,
        model_id: Uuid,
        source: ModelSource,
        now: UnixMillis,
    ) -> Result<AliasRow> {
        check_lower(alias, "model_aliases.alias")?;
        unique(self.live_model(alias).is_none(), "name")?;
        if let Some(row) = self.aliases.iter_mut().find(|a| a.alias == alias) {
            row.model_id = model_id;
            row.source = source;
            row.updated_at = now;
            return Ok(row.clone());
        }
        insert(
            &mut self.aliases,
            AliasRow {
                id: Uuid::now_v7(),
                alias: alias.to_owned(),
                model_id,
                source,
                created_at: now,
                updated_at: now,
            },
        )
    }

    fn delete_model(&mut self, id: Uuid, now: UnixMillis) -> Result<()> {
        let model = get_mut(&mut self.models, id)?;
        if model.deleted_at.is_some() {
            return Err(RepoError::NotFound);
        }
        model.deleted_at = Some(now);
        model.updated_at = now;
        self.aliases.retain(|a| a.model_id != id);
        Ok(())
    }
}

fn model_row(new: NewModel) -> ModelRow {
    ModelRow {
        id: new.id,
        name: new.name,
        display_name: new.display_name,
        source: new.source,
        backend: new.backend,
        capabilities: new.capabilities,
        path: new.path,
        sha256: new.sha256,
        mmproj_path: new.mmproj_path,
        mmproj_sha256: new.mmproj_sha256,
        url: new.url,
        settings: new.settings,
        ctx_size: new.ctx_size,
        max_context: new.max_context,
        max_output_tokens: new.max_output_tokens,
        load_mode: new.load_mode,
        idle_unload_ms: new.idle_unload_ms,
        memory_estimate_mb: new.memory_estimate_mb,
        allowed_plans: new.allowed_plans,
        enabled: new.enabled,
        owned_by: new.owned_by,
        created_at: new.created_at,
        updated_at: new.created_at,
        deleted_at: None,
    }
}

#[async_trait]
impl HealthRepo for MemoryDb {
    async fn ping(&self) -> Result<()> {
        Ok(())
    }
}

#[async_trait]
impl UserRepo for MemoryDb {
    async fn get(&self, id: Uuid) -> Result<UserRow> {
        self.read(|s| get(&s.users, id).cloned())
    }

    async fn get_by_email(&self, email_normalized: &str) -> Result<UserRow> {
        self.read(|s| {
            s.users
                .iter()
                .find(|u| u.email_normalized == email_normalized && u.deleted_at.is_none())
                .cloned()
                .ok_or(RepoError::NotFound)
        })
    }

    async fn list(&self, filter: UserFilter, req: PageReq) -> Result<Page<UserRow>> {
        let q = filter.q.map(|q| q.to_lowercase());
        self.read(|s| {
            let matches = |u: &&UserRow| {
                (filter.include_deleted || u.deleted_at.is_none())
                    && filter.role.is_none_or(|r| u.role == r)
                    && filter.status.is_none_or(|x| u.status == x)
                    && filter.plan_id.is_none_or(|p| u.plan_id == p)
                    && q.as_ref().is_none_or(|q| {
                        u.email.to_lowercase().contains(q)
                            || u.display_name.to_lowercase().contains(q)
                    })
            };
            Ok(page(s.users.iter().filter(matches), req))
        })
    }

    async fn create(
        &self,
        new: NewUser,
        password_hash: Option<String>,
        invite: Option<RedeemInvite>,
    ) -> Result<UserRow> {
        self.write(|s| {
            check_lower(&new.email_normalized, "users.email_normalized")?;
            refers(&s.plans, new.plan_id, "users.plan_id")?;
            refers(&s.users, new.invited_by, "users.invited_by")?;
            let free = s
                .users
                .iter()
                .all(|u| u.deleted_at.is_some() || u.email_normalized != new.email_normalized);
            unique(free, "email")?;
            let now = new.created_at;
            let user = insert(
                &mut s.users,
                UserRow {
                    id: new.id,
                    email: new.email,
                    email_normalized: new.email_normalized,
                    display_name: new.display_name,
                    role: new.role,
                    plan_id: new.plan_id,
                    status: UserStatus::Active,
                    signup_source: new.signup_source,
                    invited_by: new.invited_by,
                    email_verified_at: new.email_verified_at,
                    last_login_at: None,
                    created_at: now,
                    updated_at: now,
                    deleted_at: None,
                },
            )?;
            if let Some(hash) = password_hash {
                s.passwords.insert(user.id, hash);
            }
            if let Some(redeem) = invite {
                let row = s
                    .invites
                    .iter_mut()
                    .find(|i| i.id == redeem.invite_id && i.status(now) == InviteStatus::Active)
                    .ok_or(RepoError::Conflict("invite"))?;
                row.uses_count += 1;
                insert(
                    &mut s.redemptions,
                    RedemptionRow {
                        id: redeem.redemption_id,
                        invite_id: redeem.invite_id,
                        user_id: user.id,
                        ip: redeem.ip,
                        redeemed_at: now,
                    },
                )?;
            }
            Ok(user)
        })
    }

    async fn update(&self, id: Uuid, patch: UserPatch, now: UnixMillis) -> Result<UserRow> {
        self.write(|s| {
            s.live_user(id)?;
            if patch.removes_admin() {
                s.keep_an_admin_without(id)?;
            }
            if let Some(plan) = patch.plan_id {
                refers(&s.plans, plan, "users.plan_id")?;
            }
            let row = get_mut(&mut s.users, id)?;
            apply!(row, patch: display_name, role, plan_id, status, email_verified_at);
            row.updated_at = now;
            Ok(row.clone())
        })
    }

    async fn anonymise(&self, id: Uuid, now: UnixMillis) -> Result<()> {
        self.write(|s| {
            s.keep_an_admin_without(id)?;
            let until = get(&s.users, id)?
                .deleted_at
                .unwrap_or(UnixMillis(i64::MAX));
            // Redeemed by an account that took the address over: no longer this person's.
            let taken_over: Vec<Uuid> = s
                .redemptions
                .iter()
                .filter(|r| r.user_id != id && s.live_user(r.user_id).is_ok())
                .map(|r| r.invite_id)
                .collect();
            let theirs = |created_at: UnixMillis, invite: Option<Uuid>| {
                created_at <= until && invite.is_none_or(|i| !taken_over.contains(&i))
            };
            let user = get_mut(&mut s.users, id)?;
            let alias = format!("deleted-{id}");
            user.email.clone_from(&alias);
            let address = std::mem::replace(&mut user.email_normalized, alias.clone());
            user.display_name = alias;
            user.deleted_at.get_or_insert(now);
            user.updated_at = now;
            s.passwords.remove(&id);
            s.themes.remove(&id);
            s.sessions.retain(|r| r.user_id != id);
            s.email_tokens.retain(|r| r.user_id != id);
            s.device_codes.retain(|r| r.user_id != Some(id));
            s.api_keys.retain(|r| r.user_id != id);
            // ON DELETE SET NULL from the deleted keys.
            for event in s.usage.iter_mut().filter(|e| e.user_id == id) {
                event.api_key_id = None;
            }
            for r in s.redemptions.iter_mut().filter(|r| r.user_id == id) {
                r.ip.clear();
            }
            for a in s.audit.iter_mut().filter(|a| a.actor.user_id() == Some(id)) {
                a.ip.clear();
                a.user_agent.clear();
            }
            s.identity.forget_reporter(id);
            s.identity.forget_user(id);
            for w in &mut s.waitlist {
                if w.email_normalized != address || !theirs(w.created_at, w.invite_id) {
                    continue;
                }
                w.email = format!("deleted-{}", w.id);
                w.email_normalized.clone_from(&w.email);
                w.display_name.clear();
                w.message.clear();
                w.ip.clear();
                w.decision_note.clear();
                if w.status == WaitlistStatus::Pending {
                    w.status = WaitlistStatus::Denied;
                }
                w.decided_at.get_or_insert(now);
            }
            for i in &mut s.invites {
                if i.email_lock.as_ref() == Some(&address) && theirs(i.created_at, Some(i.id)) {
                    i.email_lock = Some(format!("deleted-{}", i.id));
                    i.note.clear();
                    i.revoked_at.get_or_insert(now);
                }
            }
            Ok(())
        })
    }

    async fn soft_delete(&self, id: Uuid, now: UnixMillis) -> Result<()> {
        self.write(|s| {
            s.live_user(id)?;
            s.keep_an_admin_without(id)?;
            let user = get_mut(&mut s.users, id)?;
            user.deleted_at = Some(now);
            user.updated_at = now;
            s.revoke_sessions(|r| r.user_id == id, RevokeReason::UserDisabled, now);
            s.revoke_keys(id, now);
            Ok(())
        })
    }

    async fn count_active_admins(&self) -> Result<u64> {
        self.read(|s| Ok(count(&s.users, is_active_admin)))
    }

    async fn counts(&self, since: UnixMillis) -> Result<(u64, u64)> {
        self.read(|s| {
            let live = |u: &UserRow| u.deleted_at.is_none();
            let active = |u: &UserRow| {
                let used = |e: &UsageEventRow| e.user_id == u.id && e.created_at >= since;
                live(u) && (u.last_login_at.is_some_and(|t| t >= since) || s.usage.iter().any(used))
            };
            Ok((count(&s.users, live), count(&s.users, active)))
        })
    }

    async fn touch_login(&self, id: Uuid, now: UnixMillis) -> Result<()> {
        self.write(|s| {
            get_mut(&mut s.users, id)?.last_login_at = Some(now);
            Ok(())
        })
    }

    async fn theme(&self, id: Uuid) -> Result<Option<String>> {
        self.read(|s| {
            s.live_user(id)?;
            Ok(s.themes.get(&id).cloned())
        })
    }

    async fn set_theme(&self, id: Uuid, theme: &str) -> Result<()> {
        if !matches!(theme, "light" | "dark" | "system") {
            return Err(RepoError::Constraint("users.theme".to_owned()));
        }
        self.write(|s| {
            s.live_user(id)?;
            s.themes.insert(id, theme.to_owned());
            Ok(())
        })
    }
}

fn is_active_admin(u: &UserRow) -> bool {
    u.role == Role::Admin && u.status == UserStatus::Active && u.deleted_at.is_none()
}

fn count<T>(rows: &[T], matches: impl Fn(&T) -> bool) -> u64 {
    rows.iter().filter(|r| matches(r)).count() as u64
}

#[async_trait]
impl CredentialRepo for MemoryDb {
    async fn get_password_hash(&self, user_id: Uuid) -> Result<Option<String>> {
        self.read(|s| Ok(s.passwords.get(&user_id).cloned()))
    }

    async fn set_password_hash(&self, user_id: Uuid, phc: &str, _now: UnixMillis) -> Result<()> {
        self.write(|s| {
            s.live_user(user_id)?;
            s.passwords.insert(user_id, phc.to_owned());
            Ok(())
        })
    }

    async fn replace_password_hash(
        &self,
        user_id: Uuid,
        old_phc: &str,
        new_phc: &str,
        _now: UnixMillis,
    ) -> Result<bool> {
        self.write(|s| {
            let unchanged = s.live_user(user_id).is_ok()
                && s.passwords.get(&user_id).is_some_and(|phc| phc == old_phc);
            if unchanged {
                s.passwords.insert(user_id, new_phc.to_owned());
            }
            Ok(unchanged)
        })
    }

    async fn change_password(
        &self,
        user_id: Uuid,
        phc: &str,
        keep_family: Option<Uuid>,
        revoke_api_keys: bool,
        now: UnixMillis,
    ) -> Result<()> {
        self.write(|s| {
            s.live_user(user_id)?;
            s.passwords.insert(user_id, phc.to_owned());
            s.revoke_sessions(
                |r| r.user_id == user_id && Some(r.family_id) != keep_family,
                RevokeReason::PasswordChanged,
                now,
            );
            if revoke_api_keys {
                s.revoke_keys(user_id, now);
            }
            Ok(())
        })
    }
}

#[async_trait]
impl SessionRepo for MemoryDb {
    async fn create(&self, new: NewSession, verified_phc: Option<&str>) -> Result<SessionRow> {
        self.write(|s| {
            s.active_user(new.user_id)?;
            let stored = s.passwords.get(&new.user_id).map(String::as_str);
            let unchanged = verified_phc.is_none() || verified_phc == stored;
            unique(unchanged, "credentials_changed")?;
            s.insert_session(new)
        })
    }

    async fn find_by_hash(&self, token_hash: &str) -> Result<SessionRow> {
        self.read(|s| {
            let row = s.sessions.iter().find(|r| r.token_hash == token_hash);
            let row = row.ok_or(RepoError::NotFound)?;
            s.active_user(row.user_id)?;
            Ok(row.clone())
        })
    }

    async fn rotate(&self, old_id: Uuid, new: NewSession, now: UnixMillis) -> Result<SessionRow> {
        self.write(|s| {
            s.active_user(get(&s.sessions, old_id)?.user_id)?;
            let old = get_mut(&mut s.sessions, old_id)?;
            unique(
                old.rotated_at.is_none() && old.revoked_at.is_none(),
                "reused",
            )?;
            old.rotated_at = Some(now);
            old.last_used_at = Some(now);
            let child = NewSession {
                parent_id: Some(old_id),
                client_kind: old.client_kind,
                auth_time: old.auth_time,
                family_expires_at: old.family_expires_at,
                ..new
            };
            s.insert_session(child)
        })
    }

    async fn revoke_family(
        &self,
        family_id: Uuid,
        reason: RevokeReason,
        now: UnixMillis,
    ) -> Result<u64> {
        self.write(|s| Ok(s.revoke_sessions(|r| r.family_id == family_id, reason, now)))
    }

    async fn revoke_all_for_user(
        &self,
        user_id: Uuid,
        except_family: Option<Uuid>,
        reason: RevokeReason,
        now: UnixMillis,
    ) -> Result<u64> {
        self.write(|s| {
            let which = |r: &SessionRow| r.user_id == user_id && Some(r.family_id) != except_family;
            let families: BTreeSet<Uuid> = s
                .sessions
                .iter()
                .filter(|r| r.revoked_at.is_none() && which(r))
                .map(|r| r.family_id)
                .collect();
            s.revoke_sessions(which, reason, now);
            Ok(families.len() as u64)
        })
    }

    async fn families_of(&self, user_id: Uuid, limit: u32) -> Result<Vec<SessionRow>> {
        self.read(|s| {
            let mut rows: Vec<SessionRow> = s
                .sessions
                .iter()
                .filter(|r| r.user_id == user_id && r.id == r.family_id)
                .cloned()
                .collect();
            rows.sort_by_key(|r| std::cmp::Reverse((r.created_at, r.id)));
            rows.truncate(usize::try_from(limit).unwrap_or(usize::MAX));
            Ok(rows)
        })
    }

    async fn revoked_families_since(&self, since: UnixMillis) -> Result<Vec<Uuid>> {
        self.read(|s| {
            let revoked = s
                .sessions
                .iter()
                .filter(|r| r.revoked_at.is_some_and(|t| t >= since));
            let mut families: Vec<Uuid> = revoked.map(|r| r.family_id).collect();
            families.sort_unstable();
            families.dedup();
            Ok(families)
        })
    }

    async fn family(&self, family_id: Uuid) -> Result<(ClientKind, bool)> {
        self.read(|s| {
            let first = s.sessions.iter().find(|r| r.id == family_id);
            let first = first.ok_or(RepoError::NotFound)?;
            s.active_user(first.user_id)?;
            Ok((first.client_kind, first.revoked_at.is_some()))
        })
    }
}

#[async_trait]
impl ApiKeyRepo for MemoryDb {
    async fn create(&self, new: NewApiKey, guard: ApiKeyGuard) -> Result<ApiKeyRow> {
        self.write(|s| {
            s.active_user(new.user_id)?;
            let now = new.created_at;
            if let Some(family) = guard.session_family {
                let live = |r: &SessionRow| {
                    (r.family_id, r.user_id) == (family, new.user_id)
                        && r.revoked_at.is_none()
                        && r.rotated_at.is_none()
                        && r.expires_at > now
                        && r.family_expires_at > now
                };
                unique(s.sessions.iter().any(live), "session_revoked")?;
            }
            if let Some(max) = guard.max_active {
                unique(s.count_active_keys(new.user_id, now) < max, "key_limit")?;
            }
            check_hash(&new.key_hash)?;
            check(new.prefix.len() == 12, "api_keys.prefix")?;
            check(
                new.expires_at.is_none_or(|t| t > new.created_at),
                "key expiry",
            )?;
            unique(s.api_keys.iter().all(|k| k.prefix != new.prefix), "prefix")?;
            unique(
                s.api_keys.iter().all(|k| k.key_hash != new.key_hash),
                "key_hash",
            )?;
            insert(
                &mut s.api_keys,
                ApiKeyRow {
                    org_id: new.org_id,
                    id: new.id,
                    user_id: new.user_id,
                    name: new.name,
                    prefix: new.prefix,
                    key_hash: new.key_hash,
                    scopes: new.scopes,
                    priority: new.priority,
                    created_at: new.created_at,
                    expires_at: new.expires_at,
                    last_used_at: None,
                    last_used_ip: None,
                    revoked_at: None,
                },
            )
        })
    }

    async fn find_by_prefix(&self, prefix: &str) -> Result<ApiKeyRow> {
        self.read(|s| {
            let row = s.api_keys.iter().find(|k| k.prefix == prefix);
            let row = row.ok_or(RepoError::NotFound)?;
            s.active_user(row.user_id)?;
            Ok(row.clone())
        })
    }

    async fn list_for_user(&self, user_id: Uuid, req: PageReq) -> Result<Page<ApiKeyRow>> {
        self.read(|s| {
            Ok(page(
                s.api_keys.iter().filter(|k| k.user_id == user_id),
                req,
            ))
        })
    }

    async fn count_active(&self, user_id: Uuid, now: UnixMillis) -> Result<u64> {
        self.read(|s| Ok(s.count_active_keys(user_id, now)))
    }

    async fn revoke(&self, id: Uuid, user_id: Option<Uuid>, now: UnixMillis) -> Result<()> {
        self.write(|s| {
            let key = get_mut(&mut s.api_keys, id)?;
            if user_id.is_some_and(|u| u != key.user_id) {
                return Err(RepoError::NotFound);
            }
            key.revoked_at.get_or_insert(now);
            Ok(())
        })
    }

    async fn touch_last_used(&self, batch: Vec<(Uuid, UnixMillis, String)>) -> Result<()> {
        self.write(|s| {
            for (id, at, ip) in batch {
                // Like an UPDATE, a key deleted meanwhile matches no row.
                if let Ok(key) = get_mut(&mut s.api_keys, id) {
                    key.last_used_at = Some(at);
                    key.last_used_ip = Some(ip);
                }
            }
            Ok(())
        })
    }
}

#[async_trait]
impl InviteRepo for MemoryDb {
    async fn create(&self, new: NewInvite) -> Result<InviteRow> {
        self.write(|s| s.insert_invite(new))
    }

    async fn find_by_hash(&self, code_hash: &str) -> Result<InviteRow> {
        self.read(|s| {
            let row = s.invites.iter().find(|i| i.code_hash == code_hash);
            row.cloned().ok_or(RepoError::NotFound)
        })
    }

    async fn get(&self, id: Uuid) -> Result<InviteRow> {
        self.read(|s| get(&s.invites, id).cloned())
    }

    async fn list(&self, filter: InviteFilter, req: PageReq) -> Result<Page<InviteRow>> {
        self.read(|s| {
            let matches = |i: &&InviteRow| {
                filter.status.is_none_or(|x| i.status(filter.now) == x)
                    && filter.created_by.is_none_or(|u| i.created_by == Some(u))
            };
            Ok(page(s.invites.iter().filter(matches), req))
        })
    }

    async fn count_active_by_creator(&self, user_id: Uuid, now: UnixMillis) -> Result<u64> {
        self.read(|s| {
            Ok(count(&s.invites, |i| {
                i.created_by == Some(user_id) && i.status(now) == InviteStatus::Active
            }))
        })
    }

    async fn revoke(&self, id: Uuid, by: Option<Uuid>, now: UnixMillis) -> Result<()> {
        self.write(|s| {
            let invite = get_mut(&mut s.invites, id)?;
            if by.is_some() && invite.created_by != by {
                return Err(RepoError::NotFound);
            }
            invite.revoked_at.get_or_insert(now);
            Ok(())
        })
    }

    async fn redemptions(&self, id: Uuid) -> Result<Vec<RedemptionRow>> {
        self.read(|s| {
            let mut rows = s.redemptions.clone();
            rows.retain(|r| r.invite_id == id);
            rows.sort_by_key(|r| r.id);
            Ok(rows)
        })
    }

    async fn spend(&self, id: Uuid, now: UnixMillis) -> Result<()> {
        self.write(|s| {
            let row = (s.invites.iter_mut())
                .find(|i| i.id == id && i.status(now) == InviteStatus::Active);
            row.ok_or(RepoError::Conflict("invite"))?.uses_count += 1;
            Ok(())
        })
    }
}

#[async_trait]
impl WaitlistRepo for MemoryDb {
    async fn join(&self, new: NewWaitlistEntry) -> Result<WaitlistRow> {
        self.write(|s| {
            check_lower(&new.email_normalized, "waitlist.email_normalized")?;
            let pending = s.waitlist.iter().find(|w| {
                w.status == WaitlistStatus::Pending && w.email_normalized == new.email_normalized
            });
            if let Some(row) = pending {
                return Ok(row.clone());
            }
            insert(
                &mut s.waitlist,
                WaitlistRow {
                    id: new.id,
                    email: new.email,
                    email_normalized: new.email_normalized,
                    display_name: new.display_name,
                    message: new.message,
                    status: WaitlistStatus::Pending,
                    ip: new.ip,
                    created_at: new.created_at,
                    decided_at: None,
                    decided_by: None,
                    decision_note: String::new(),
                    invite_id: None,
                },
            )
        })
    }

    async fn list(
        &self,
        status: Option<WaitlistStatus>,
        req: PageReq,
    ) -> Result<Page<WaitlistRow>> {
        self.read(|s| {
            let rows = s.waitlist.iter();
            Ok(page(
                rows.filter(|w| status.is_none_or(|x| w.status == x)),
                req,
            ))
        })
    }

    async fn decide(
        &self,
        id: Uuid,
        decision: WaitlistDecision,
        now: UnixMillis,
    ) -> Result<WaitlistRow> {
        self.write(|s| {
            let pending = get(&s.waitlist, id)?.status == WaitlistStatus::Pending;
            unique(pending, "decided")?;
            let (status, by, note, invite_id) = match decision {
                WaitlistDecision::Approve { by, note, invite } => {
                    let invite = s.insert_invite(invite)?;
                    (WaitlistStatus::Approved, by, note, Some(invite.id))
                }
                WaitlistDecision::Deny { by, note } => (WaitlistStatus::Denied, by, note, None),
            };
            refers(&s.users, by, "waitlist.decided_by")?;
            let row = get_mut(&mut s.waitlist, id)?;
            row.status = status;
            row.decided_at = Some(now);
            row.decided_by = by;
            row.decision_note = note;
            row.invite_id = invite_id;
            Ok(row.clone())
        })
    }
}

#[async_trait]
impl PlanRepo for MemoryDb {
    async fn list(&self) -> Result<Vec<PlanRow>> {
        self.read(|s| {
            let mut rows = s.plans.clone();
            rows.retain(|p| p.deleted_at.is_none());
            rows.sort_by_key(|p| p.id);
            Ok(rows)
        })
    }

    async fn get(&self, id: Uuid) -> Result<PlanRow> {
        self.read(|s| get(&s.plans, id).cloned())
    }

    async fn get_by_name(&self, name: &str) -> Result<PlanRow> {
        self.read(|s| {
            let mut live = s.plans.iter().filter(|p| p.deleted_at.is_none());
            live.find(|p| p.name == name)
                .cloned()
                .ok_or(RepoError::NotFound)
        })
    }

    async fn create(&self, new: NewPlan) -> Result<PlanRow> {
        self.write(|s| {
            check_lower(&new.name, "plans.name")?;
            let taken = |p: &PlanRow| p.deleted_at.is_none() && p.name == new.name;
            unique(!s.plans.iter().any(taken), "name")?;
            insert(
                &mut s.plans,
                PlanRow {
                    tokens_per_month: new.tokens_per_month,
                    id: new.id,
                    name: new.name,
                    display_name: new.display_name,
                    description: new.description,
                    rpm: new.rpm,
                    tokens_per_day: new.tokens_per_day,
                    concurrent_streams: new.concurrent_streams,
                    max_context: new.max_context,
                    max_output_tokens: new.max_output_tokens,
                    allowed_models: new.allowed_models,
                    priority_max: new.priority_max,
                    builtin: false,
                    created_at: new.created_at,
                    updated_at: new.created_at,
                    deleted_at: None,
                },
            )
        })
    }

    async fn update(&self, id: Uuid, patch: PlanPatch, now: UnixMillis) -> Result<PlanRow> {
        self.write(|s| {
            s.live_plan(id)?;
            let row = get_mut(&mut s.plans, id)?;
            apply!(
                row, patch: display_name, description, rpm, tokens_per_day, concurrent_streams,
                max_context, max_output_tokens, allowed_models, priority_max, tokens_per_month,
            );
            row.updated_at = now;
            Ok(row.clone())
        })
    }

    async fn count_users(&self, id: Uuid) -> Result<u64> {
        self.read(|s| {
            Ok(count(&s.users, |u| {
                u.plan_id == id && u.deleted_at.is_none()
            }))
        })
    }

    async fn soft_delete(&self, id: Uuid, now: UnixMillis) -> Result<()> {
        self.write(|s| {
            unique(!s.live_plan(id)?.builtin, "builtin")?;
            let by_user = |u: &UserRow| u.plan_id == id && u.deleted_at.is_none();
            let by_invite =
                |i: &InviteRow| i.plan_id == id && i.status(now) == InviteStatus::Active;
            let in_use = s.users.iter().any(by_user) || s.invites.iter().any(by_invite);
            unique(!in_use, "in_use")?;
            let row = get_mut(&mut s.plans, id)?;
            row.deleted_at = Some(now);
            row.updated_at = now;
            Ok(())
        })
    }
}

#[async_trait]
impl ModelRepo for MemoryDb {
    async fn list(&self, include_deleted: bool) -> Result<Vec<ModelRow>> {
        self.read(|s| {
            let mut rows = s.models.clone();
            rows.retain(|m| include_deleted || m.deleted_at.is_none());
            rows.sort_by_key(|m| m.id);
            Ok(rows)
        })
    }

    async fn get(&self, id: Uuid) -> Result<ModelRow> {
        self.read(|s| get(&s.models, id).cloned())
    }

    async fn sync_config(
        &self,
        models: Vec<NewModel>,
        aliases: Vec<(String, String)>,
        now: UnixMillis,
    ) -> Result<()> {
        self.write(|s| {
            let gone: Vec<Uuid> = s
                .models
                .iter()
                .filter(|m| m.source == ModelSource::Config && m.deleted_at.is_none())
                .filter(|m| models.iter().all(|new| new.name != m.name))
                .map(|m| m.id)
                .collect();
            for id in gone {
                s.delete_model(id, now)?;
            }
            s.aliases.retain(|a| {
                a.source != ModelSource::Config
                    || aliases.iter().any(|(alias, _)| *alias == a.alias)
            });
            let config_names: Vec<&String> = models
                .iter()
                .map(|m| &m.name)
                .chain(aliases.iter().map(|(alias, _)| alias))
                .collect();
            s.aliases
                .retain(|a| a.source == ModelSource::Config || !config_names.contains(&&a.alias));
            for new in models {
                let new = NewModel {
                    source: ModelSource::Config,
                    ..new
                };
                let Some(id) = s.live_model(&new.name).map(|m| m.id) else {
                    s.insert_model(new)?;
                    continue;
                };
                let row = get_mut(&mut s.models, id)?;
                *row = ModelRow {
                    id,
                    created_at: row.created_at,
                    updated_at: now,
                    ..model_row(new)
                };
            }
            for (alias, model) in aliases {
                let id = s.live_model(&model).ok_or(RepoError::NotFound)?.id;
                if s.live_model(&alias).is_some() {
                    return Err(RepoError::AliasIsModel(alias));
                }
                s.put_alias(&alias, id, ModelSource::Config, now)?;
            }
            Ok(())
        })
    }

    async fn create(&self, new: NewModel) -> Result<ModelRow> {
        self.write(|s| s.insert_model(new))
    }

    async fn update(&self, id: Uuid, patch: ModelPatch, now: UnixMillis) -> Result<ModelRow> {
        self.write(|s| {
            let row = get_mut(&mut s.models, id)?;
            if row.deleted_at.is_some() {
                return Err(RepoError::NotFound);
            }
            apply!(
                row, patch: display_name, capabilities, path, sha256, mmproj_path, mmproj_sha256,
                settings, ctx_size, max_output_tokens, memory_estimate_mb, owned_by,
            );
            row.updated_at = now;
            Ok(row.clone())
        })
    }

    async fn soft_delete(&self, id: Uuid, now: UnixMillis) -> Result<()> {
        self.write(|s| s.delete_model(id, now))
    }

    async fn list_aliases(&self) -> Result<Vec<AliasRow>> {
        self.read(|s| {
            let mut rows = s.aliases.clone();
            rows.retain(|a| get(&s.models, a.model_id).is_ok_and(|m| m.deleted_at.is_none()));
            rows.sort_by_key(|a| a.id);
            Ok(rows)
        })
    }

    async fn set_alias(&self, alias: &str, model_id: Uuid, now: UnixMillis) -> Result<AliasRow> {
        self.write(|s| {
            if get(&s.models, model_id)?.deleted_at.is_some() {
                return Err(RepoError::NotFound);
            }
            s.put_alias(alias, model_id, ModelSource::Admin, now)
        })
    }

    async fn delete_alias(&self, alias: &str) -> Result<()> {
        self.write(|s| {
            let before = s.aliases.len();
            s.aliases.retain(|a| a.alias != alias);
            if s.aliases.len() == before {
                return Err(RepoError::NotFound);
            }
            Ok(())
        })
    }
}

const fn all_readable<T>(rows: Vec<T>) -> FlagRows<T> {
    FlagRows {
        rows,
        skipped: Vec::new(),
    }
}

#[async_trait]
impl FlagRepo for MemoryDb {
    async fn overrides(&self) -> Result<FlagRows<FlagOverrideRow>> {
        self.read(|s| Ok(all_readable(s.overrides.clone())))
    }

    async fn rules(&self) -> Result<FlagRows<FlagRuleRow>> {
        self.read(|s| {
            let mut rows = s.rules.clone();
            rows.sort_by_key(|r| (r.priority, r.id));
            Ok(all_readable(rows))
        })
    }

    async fn set_override(
        &self,
        key: &str,
        value: &Value,
        note: &str,
        by: Option<Uuid>,
        now: UnixMillis,
    ) -> Result<Option<Value>> {
        self.write(|s| {
            refers(&s.users, by, "flag_overrides.updated_by")?;
            if let Some(row) = s.overrides.iter_mut().find(|o| o.flag_key == key) {
                let old = std::mem::replace(&mut row.value, value.clone());
                note.clone_into(&mut row.note);
                row.updated_by = by;
                row.updated_at = now;
                return Ok(Some(old));
            }
            s.overrides.push(FlagOverrideRow {
                id: Uuid::now_v7(),
                flag_key: key.to_owned(),
                value: value.clone(),
                note: note.to_owned(),
                updated_by: by,
                created_at: now,
                updated_at: now,
            });
            Ok(None)
        })
    }

    async fn clear_override(&self, key: &str) -> Result<Option<Value>> {
        self.write(|s| {
            let index = s.overrides.iter().position(|o| o.flag_key == key);
            Ok(index.map(|i| s.overrides.remove(i).value))
        })
    }

    async fn create_rule(&self, new: NewFlagRule) -> Result<FlagRuleRow> {
        self.write(|s| {
            refers(&s.users, new.created_by, "flag_rules.created_by")?;
            insert(
                &mut s.rules,
                FlagRuleRow {
                    id: new.id,
                    flag_key: new.flag_key,
                    priority: new.priority,
                    condition: new.condition,
                    value: new.value,
                    enabled: new.enabled,
                    description: new.description,
                    created_by: new.created_by,
                    created_at: new.created_at,
                    updated_at: new.created_at,
                },
            )
        })
    }

    async fn update_rule(
        &self,
        id: Uuid,
        patch: FlagRulePatch,
        now: UnixMillis,
    ) -> Result<(FlagRuleRow, FlagRuleRow)> {
        self.write(|s| {
            let row = get_mut(&mut s.rules, id)?;
            let old = row.clone();
            apply!(row, patch: priority, condition, value, enabled, description);
            row.updated_at = now;
            Ok((old, row.clone()))
        })
    }

    async fn delete_rule(&self, id: Uuid) -> Result<FlagRuleRow> {
        self.write(|s| {
            let old = get(&s.rules, id)?.clone();
            s.rules.retain(|r| r.id != id);
            Ok(old)
        })
    }
}

impl UsageQuery {
    fn matches(&self, e: &UsageEventRow) -> bool {
        self.from <= e.created_at
            && e.created_at < self.to
            && self.user_id.is_none_or(|u| e.user_id == u)
            && self.model_name.as_ref().is_none_or(|m| e.model_name == *m)
            && self.status.is_none_or(|x| e.status == x)
            && self.org_id.is_none_or(|o| e.org_id == Some(o))
            && self.team_id.is_none_or(|t| e.team_id == Some(t))
    }

    /// A `usage_rejections` row this query counts (all of them are `rejected`).
    fn counts(&self, b: &RejectionBucket) -> bool {
        self.status.is_none_or(|x| x == UsageStatus::Rejected)
            && self.from <= b.minute
            && b.minute < self.to
            && self.user_id.is_none_or(|u| b.user_id == Some(u))
            && self.model_name.as_ref().is_none_or(|m| b.model_name == *m)
            && self.org_id.is_none_or(|o| b.org_id == Some(o))
            && self.team_id.is_none_or(|t| b.team_id == Some(t))
    }
}

fn text_of(id: Option<Uuid>) -> String {
    id.map(|k| k.to_string()).unwrap_or_default()
}

fn empty_bucket(bucket: String) -> UsageBucket {
    UsageBucket {
        bucket,
        requests: 0,
        prompt_tokens: 0,
        completion_tokens: 0,
        errors: 0,
        cancelled: 0,
        rejected: 0,
    }
}

#[async_trait]
impl UsageRepo for MemoryDb {
    async fn insert_batch(&self, events: Vec<NewUsageEvent>) -> Result<()> {
        self.write(|s| {
            for e in events {
                refers(&s.users, e.user_id, "usage_events.user_id")?;
                refers(&s.api_keys, e.api_key_id, "usage_events.api_key_id")?;
                refers(&s.models, e.model_id, "usage_events.model_id")?;
                insert(&mut s.usage, e)?;
            }
            Ok(())
        })
    }

    async fn add_rejections(&self, counts: Vec<RejectionCount>) -> Result<()> {
        self.write(|s| {
            for c in &counts {
                check(c.requests >= 1, "usage_rejections.requests")?;
                check(
                    c.bucket.minute.0 % MINUTE_MS == 0,
                    "usage_rejections.created_at",
                )?;
                refers(&s.users, c.bucket.user_id, "usage_rejections.user_id")?;
                refers(
                    &s.api_keys,
                    c.bucket.api_key_id,
                    "usage_rejections.api_key_id",
                )?;
            }
            for c in counts {
                s.rejections
                    .entry(c.bucket.id())
                    .and_modify(|row| row.requests += c.requests)
                    .or_insert(c);
            }
            Ok(())
        })
    }

    async fn tokens_since(&self, user_id: Uuid, since: UnixMillis) -> Result<TokenTotals> {
        self.read(|s| {
            let mut t = TokenTotals::default();
            let mine = |e: &&UsageEventRow| e.user_id == user_id && e.created_at >= since;
            for e in s.usage.iter().filter(mine) {
                t.prompt_tokens += u64::from(e.prompt_tokens);
                t.completion_tokens += u64::from(e.completion_tokens);
            }
            t.total_tokens = t.prompt_tokens + t.completion_tokens;
            Ok(t)
        })
    }

    async fn aggregate(&self, q: UsageQuery) -> Result<Vec<UsageBucket>> {
        self.read(|s| {
            let mut buckets = BTreeMap::new();
            for e in s.usage.iter().filter(|e| q.matches(e)) {
                let bucket = match q.group_by {
                    UsageGroupBy::Day => utc_date(e.created_at),
                    UsageGroupBy::User => e.user_id.to_string(),
                    UsageGroupBy::Model => e.model_name.clone(),
                    UsageGroupBy::ApiKey => text_of(e.api_key_id),
                    UsageGroupBy::Org => text_of(e.org_id),
                    UsageGroupBy::Team => text_of(e.team_id),
                };
                let b = buckets
                    .entry(bucket.clone())
                    .or_insert_with(|| empty_bucket(bucket));
                b.requests += 1;
                b.prompt_tokens += u64::from(e.prompt_tokens);
                b.completion_tokens += u64::from(e.completion_tokens);
                match e.status {
                    UsageStatus::Ok => {}
                    UsageStatus::Error => b.errors += 1,
                    UsageStatus::Cancelled => b.cancelled += 1,
                    UsageStatus::Rejected => b.rejected += 1,
                }
            }
            for c in s.rejections.values().filter(|c| q.counts(&c.bucket)) {
                let r = &c.bucket;
                let bucket = match q.group_by {
                    UsageGroupBy::Day => utc_date(r.minute),
                    UsageGroupBy::User => text_of(r.user_id),
                    UsageGroupBy::Model => r.model_name.clone(),
                    UsageGroupBy::ApiKey => text_of(r.api_key_id),
                    UsageGroupBy::Org => text_of(r.org_id),
                    UsageGroupBy::Team => text_of(r.team_id),
                };
                let b = buckets
                    .entry(bucket.clone())
                    .or_insert_with(|| empty_bucket(bucket));
                b.requests += c.requests;
                b.rejected += c.requests;
            }
            Ok(buckets.into_values().collect())
        })
    }

    async fn events(&self, q: UsageQuery, req: PageReq) -> Result<Page<UsageEventRow>> {
        self.read(|s| Ok(page(s.usage.iter().filter(|e| q.matches(e)), req)))
    }

    async fn totals_since(&self, since: UnixMillis) -> Result<(u64, u64)> {
        self.read(|s| {
            let recent = s.usage.iter().filter(|e| e.created_at >= since);
            let (requests, tokens) = recent.fold((0, 0), |(requests, tokens), e| {
                let used = u64::from(e.prompt_tokens) + u64::from(e.completion_tokens);
                (requests + 1, tokens + used)
            });
            let counted = s.rejections.values().filter(|c| c.bucket.minute >= since);
            Ok((requests + counted.map(|c| c.requests).sum::<u64>(), tokens))
        })
    }

    async fn delete_before(&self, before: UnixMillis) -> Result<u64> {
        self.write(|s| {
            let rows = s.usage.len() + s.rejections.len();
            s.usage.retain(|e| e.created_at >= before);
            s.rejections.retain(|_, c| c.bucket.minute >= before);
            Ok((rows - s.usage.len() - s.rejections.len()) as u64)
        })
    }
}

#[async_trait]
impl AuditRepo for MemoryDb {
    async fn insert(&self, row: NewAuditRow) -> Result<()> {
        self.write(|s| {
            check(row.details.is_object(), "audit_log.details")?;
            insert(&mut s.audit, row).map(drop)
        })
    }

    async fn list(&self, q: AuditQuery, req: PageReq) -> Result<Page<AuditRow>> {
        self.read(|s| {
            let matches = |a: &&AuditRow| {
                q.actor_user_id.is_none_or(|u| a.actor.user_id() == Some(u))
                    && q.action_prefix
                        .as_ref()
                        .is_none_or(|p| a.action.starts_with(p))
                    && q.target_kind.as_ref().is_none_or(|k| a.target_kind == *k)
                    && q.target_id.as_ref().is_none_or(|t| a.target_id == *t)
                    && q.from.is_none_or(|t| a.occurred_at >= t)
                    && q.to.is_none_or(|t| a.occurred_at < t)
            };
            Ok(page(s.audit.iter().filter(matches), req))
        })
    }

    async fn delete_before(&self, before: UnixMillis) -> Result<u64> {
        self.write(|s| {
            let rows = s.audit.len();
            s.audit.retain(|a| a.occurred_at >= before);
            Ok((rows - s.audit.len()) as u64)
        })
    }
}

#[async_trait]
impl EmailTokenRepo for MemoryDb {
    async fn issue(&self, new: NewEmailToken) -> Result<()> {
        self.write(|s| {
            check_hash(&new.token_hash)?;
            refers(&s.users, new.user_id, "email_tokens.user_id")?;
            check(new.expires_at > new.created_at, "email token expiry")?;
            let fresh = s
                .email_tokens
                .iter()
                .all(|t| t.token_hash != new.token_hash);
            unique(fresh, "token_hash")?;
            for t in &mut s.email_tokens {
                if t.user_id == new.user_id && t.purpose == new.purpose {
                    t.used_at.get_or_insert(new.created_at.max(t.created_at));
                }
            }
            insert(
                &mut s.email_tokens,
                EmailTokenRow {
                    id: new.id,
                    user_id: new.user_id,
                    purpose: new.purpose,
                    token_hash: new.token_hash,
                    email: new.email,
                    created_at: new.created_at,
                    expires_at: new.expires_at,
                    used_at: None,
                },
            )
            .map(drop)
        })
    }

    async fn consume(
        &self,
        token_hash: &str,
        purpose: EmailTokenPurpose,
        now: UnixMillis,
    ) -> Result<EmailTokenRow> {
        self.write(|s| {
            let usable = |t: &&EmailTokenRow| {
                t.token_hash == token_hash
                    && t.purpose == purpose
                    && t.used_at.is_none()
                    && t.expires_at > now
            };
            let row = s.email_tokens.iter().find(usable);
            let (id, user_id) = row.map(|t| (t.id, t.user_id)).ok_or(RepoError::NotFound)?;
            s.active_user(user_id)?;
            let row = get_mut(&mut s.email_tokens, id)?;
            row.used_at = Some(now);
            Ok(row.clone())
        })
    }
}

#[async_trait]
impl DeviceCodeRepo for MemoryDb {
    async fn create(&self, new: NewDeviceCode) -> Result<DeviceCodeRow> {
        self.write(|s| {
            check_hash(&new.device_code_hash)?;
            check(new.user_code.chars().count() == 8, "device_codes.user_code")?;
            check(new.interval_secs >= 1, "device_codes.interval_secs")?;
            check(new.expires_at > new.created_at, "device code expiry")?;
            let hash_free = |d: &DeviceCodeRow| d.device_code_hash != new.device_code_hash;
            unique(s.device_codes.iter().all(hash_free), "device_code_hash")?;
            let code_free = |d: &DeviceCodeRow| {
                d.status != DeviceStatus::Pending || d.user_code != new.user_code
            };
            unique(s.device_codes.iter().all(code_free), "user_code")?;
            insert(
                &mut s.device_codes,
                DeviceCodeRow {
                    id: new.id,
                    device_code_hash: new.device_code_hash,
                    user_code: new.user_code,
                    client_id: new.client_id,
                    scopes: new.scopes,
                    status: DeviceStatus::Pending,
                    user_id: None,
                    interval_secs: new.interval_secs,
                    ip: new.ip,
                    created_at: new.created_at,
                    expires_at: new.expires_at,
                    decided_at: None,
                    last_polled_at: None,
                    approved_family_id: None,
                },
            )
        })
    }

    async fn find_by_device_hash(&self, hash: &str) -> Result<DeviceCodeRow> {
        self.read(|s| {
            let row = s.device_codes.iter().find(|d| d.device_code_hash == hash);
            row.cloned().ok_or(RepoError::NotFound)
        })
    }

    async fn find_pending_by_user_code(
        &self,
        user_code: &str,
        now: UnixMillis,
    ) -> Result<DeviceCodeRow> {
        self.read(|s| {
            let mut pending = s.device_codes.iter().filter(|d| is_pending(d, now));
            pending
                .find(|d| d.user_code == user_code)
                .cloned()
                .ok_or(RepoError::NotFound)
        })
    }

    async fn decide(
        &self,
        id: Uuid,
        user_id: Uuid,
        approve: bool,
        family_id: Option<Uuid>,
        now: UnixMillis,
    ) -> Result<DeviceCodeRow> {
        self.write(|s| {
            refers(&s.users, user_id, "device_codes.user_id")?;
            let row = get_mut(&mut s.device_codes, id)?;
            unique(is_pending(row, now), "decided")?;
            row.status = if approve {
                DeviceStatus::Approved
            } else {
                DeviceStatus::Denied
            };
            row.user_id = Some(user_id);
            row.decided_at = Some(now);
            row.approved_family_id = family_id.filter(|_| approve);
            Ok(row.clone())
        })
    }

    async fn consume(&self, id: Uuid, now: UnixMillis) -> Result<DeviceCodeRow> {
        self.write(|s| {
            let row = get(&s.device_codes, id)?;
            let usable = row.status == DeviceStatus::Approved && row.expires_at > now;
            unique(usable, "consumed")?;
            let user = row.user_id.ok_or(RepoError::NotFound)?;
            // Same order as the SQL: a void approval is told apart before an inactive user.
            let (decided, family) = (row.decided_at, row.approved_family_id);
            let void = s.sessions.iter().any(|x| {
                x.user_id == user
                    && x.revoked_at.is_some_and(|t| {
                        decided.is_some_and(|d| t >= d) || Some(x.family_id) == family
                    })
            });
            unique(!void, "approval_revoked")?;
            s.active_user(user)?;
            let row = get_mut(&mut s.device_codes, id)?;
            row.status = DeviceStatus::Consumed;
            Ok(row.clone())
        })
    }

    async fn record_poll(
        &self,
        id: Uuid,
        now: UnixMillis,
        new_interval_secs: Option<u32>,
    ) -> Result<()> {
        self.write(|s| {
            let row = get_mut(&mut s.device_codes, id)?;
            row.last_polled_at = Some(now);
            row.interval_secs = new_interval_secs.unwrap_or(row.interval_secs);
            Ok(())
        })
    }

    async fn count_pending_for_ip(&self, ip: &str, now: UnixMillis) -> Result<u64> {
        self.read(|s| Ok(count(&s.device_codes, |d| d.ip == ip && is_pending(d, now))))
    }

    async fn expire_before(&self, now: UnixMillis) -> Result<u64> {
        self.write(|s| {
            let mut expired = 0;
            for d in &mut s.device_codes {
                if d.status == DeviceStatus::Pending && d.expires_at <= now {
                    d.status = DeviceStatus::Expired;
                    expired += 1;
                }
            }
            Ok(expired)
        })
    }
}

fn is_pending(d: &DeviceCodeRow, now: UnixMillis) -> bool {
    d.status == DeviceStatus::Pending && d.expires_at > now
}

/// Runs a statement on the real tables and returns how many rows it changed, for states that no
/// repository call can produce.
///
/// # Errors
/// As the database reports them.
pub async fn execute_sql(db: &Database, sql: &'static str) -> std::result::Result<u64, DbError> {
    Ok(match &db.pool {
        Pool::Sqlite(p) => sqlx::query(sql).execute(p).await?.rows_affected(),
        Pool::Postgres(p) => sqlx::query(sql).execute(p).await?.rows_affected(),
    })
}

#[async_trait]
impl DownloadRepo for MemoryDb {
    async fn create(&self, new: NewDownload) -> Result<DownloadRow> {
        self.write(|s| {
            let row = DownloadRow {
                id: new.id,
                source: new.source,
                repo: new.repo,
                revision: new.revision,
                files: new.files,
                model_name: new.model_name,
                request: new.request,
                status: DownloadStatus::Queued,
                bytes_total: new.bytes_total,
                bytes_done: 0,
                error_code: None,
                error_message: None,
                license: new.license,
                license_accepted: true,
                model_id: None,
                created_by: new.created_by,
                created_at: new.created_at,
                updated_at: new.created_at,
                finished_at: None,
                runner_id: None,
                lease_until: None,
            };
            // The partial unique index of migration 0003.
            if s.downloads
                .iter()
                .any(|r| !r.status.is_finished() && r.model_name == row.model_name)
            {
                return Err(RepoError::Conflict("model_name"));
            }
            insert(&mut s.downloads, row)
        })
    }

    async fn get(&self, id: Uuid) -> Result<DownloadRow> {
        self.read(|s| get(&s.downloads, id).cloned())
    }

    async fn list(
        &self,
        status: Option<DownloadStatus>,
        req: PageReq,
    ) -> Result<Page<DownloadRow>> {
        self.read(|s| {
            let rows = s
                .downloads
                .iter()
                .filter(|r| status.is_none_or(|st| r.status == st));
            Ok(page(rows, req))
        })
    }

    async fn unfinished(&self) -> Result<Vec<DownloadRow>> {
        self.read(|s| {
            let mut rows: Vec<_> = s
                .downloads
                .iter()
                .filter(|r| !r.status.is_finished())
                .cloned()
                .collect();
            rows.sort_by_key(|r| r.id);
            Ok(rows)
        })
    }

    async fn progress(&self, id: Uuid, bytes_done: u64, now: UnixMillis) -> Result<()> {
        self.write(|s| {
            let row = get_mut(&mut s.downloads, id)?;
            if !row.status.is_finished() {
                row.bytes_done = bytes_done;
                row.updated_at = now;
            }
            Ok(())
        })
    }

    async fn set_status(
        &self,
        id: Uuid,
        status: DownloadStatus,
        error: Option<(String, String)>,
        model_id: Option<Uuid>,
        now: UnixMillis,
    ) -> Result<DownloadRow> {
        self.write(|s| {
            let row = get_mut(&mut s.downloads, id)?;
            if row.status.is_finished() {
                return Err(RepoError::Conflict("finished"));
            }
            row.status = status;
            (row.error_code, row.error_message) = error.unzip();
            row.model_id = model_id.or(row.model_id);
            row.updated_at = now;
            row.finished_at = status.is_finished().then_some(now);
            Ok(row.clone())
        })
    }

    async fn cancel(
        &self,
        id: Uuid,
        error: (String, String),
        now: UnixMillis,
    ) -> Result<DownloadRow> {
        self.write(|s| {
            let row = get_mut(&mut s.downloads, id)?;
            match row.status {
                DownloadStatus::Registering => return Err(RepoError::Conflict("registering")),
                st if st.is_finished() => return Err(RepoError::Conflict("finished")),
                _ => {}
            }
            row.status = DownloadStatus::Cancelled;
            (row.error_code, row.error_message) = (Some(error.0), Some(error.1));
            row.updated_at = now;
            row.finished_at = Some(now);
            Ok(row.clone())
        })
    }

    async fn claim(
        &self,
        id: Uuid,
        runner: &str,
        lease_until: UnixMillis,
        now: UnixMillis,
    ) -> Result<bool> {
        self.write(|s| {
            let row = get_mut(&mut s.downloads, id)?;
            let free = row.runner_id.as_deref().is_none_or(|r| r == runner)
                || row.lease_until.is_none_or(|l| l < now);
            if row.status.is_finished() || !free {
                return Ok(false);
            }
            row.runner_id = Some(runner.to_owned());
            row.lease_until = Some(lease_until);
            Ok(true)
        })
    }

    async fn renew(&self, id: Uuid, runner: &str, lease_until: UnixMillis) -> Result<bool> {
        self.write(|s| {
            let row = get_mut(&mut s.downloads, id)?;
            if row.status.is_finished() || row.runner_id.as_deref() != Some(runner) {
                return Ok(false);
            }
            row.lease_until = Some(lease_until);
            Ok(true)
        })
    }

    async fn set_model_id(&self, id: Uuid, model_id: Uuid) -> Result<()> {
        self.write(|s| {
            get_mut(&mut s.downloads, id)?.model_id = Some(model_id);
            Ok(())
        })
    }
}

// --- units of work -------------------------------------------------------------------------------

type BoxFuture<T> = std::pin::Pin<Box<dyn std::future::Future<Output = Result<T>> + Send>>;

/// One write of a unit, run again on the newest state at commit when others wrote meanwhile.
type Replay = Box<dyn Fn(Arc<MemoryDb>) -> BoxFuture<()> + Send + Sync>;

/// A unit of work over a copy of the state. Each write runs on the copy at once (so later reads
/// and writes of the unit see it) and is kept; `commit` swaps the copy in, or replays the writes
/// on the newest state if another write committed since. Dropped, it changes nothing.
struct MemoryWork {
    db: Arc<MemoryDb>,
    staged: Arc<MemoryDb>,
    base: u64,
    writes: Vec<Replay>,
}

impl MemoryWork {
    async fn run<T: 'static>(
        &mut self,
        op: impl Fn(Arc<MemoryDb>) -> BoxFuture<T> + Send + Sync + Clone + 'static,
    ) -> Result<T> {
        let out = op(self.staged.clone()).await?;
        self.writes.push(Box::new(move |db| {
            let run = op(db);
            Box::pin(async move { run.await.map(drop) })
        }));
        Ok(out)
    }
}

/// What `Repos::reports` holds for a [`MemoryDb`]: the report tables are in the other fake,
/// users and the audit log here.
struct MemoryReports(Arc<MemoryDb>);

impl MemoryReports {
    fn app(&self) -> Arc<MemoryAppDb> {
        self.0
            .read(|s| Ok(Arc::clone(&s.identity)))
            .unwrap_or_default()
    }
}

#[async_trait]
impl ReportRepo for MemoryReports {
    async fn create(
        &self,
        row: AbuseReportRow,
        since: UnixMillis,
        max: u64,
    ) -> Result<AbuseReportRow> {
        self.app().report_create(row, since, max)
    }

    async fn get(&self, id: Uuid) -> Result<AbuseReportRow> {
        self.app().report_get(id)
    }

    async fn list(&self, filter: ReportFilter, req: PageReq) -> Result<Page<AbuseReportRow>> {
        self.app().report_list(filter, req)
    }

    async fn decide(&self, id: Uuid, decision: ReportDecision) -> Result<AbuseReportRow> {
        // Checked first, so a refused audit row changes nothing.
        let audit = decision.audit.clone();
        if !audit.details.is_object() {
            return Err(RepoError::Constraint("audit_log.details".into()));
        }
        let row = self.app().report_decide(id, &decision)?;
        AuditRepo::insert(&*self.0, audit).await?;
        Ok(row)
    }

    async fn count_by_reporter(&self, reporter: Uuid, since: UnixMillis) -> Result<u64> {
        self.app().report_count(reporter, since)
    }

    async fn subject(&self, kind: ReportTarget, id: Uuid) -> Result<ReportSubject> {
        if kind == ReportTarget::User {
            let user = self.0.read(|s| s.live_user(id).cloned())?;
            return Ok(ReportSubject {
                owner_id: Some(user.id),
                excerpt: cut(&user.display_name),
            });
        }
        self.app().report_subject(kind, id)
    }
}

/// What `Repos::connectors` holds for a [`MemoryDb`]: the rows are in the other fake, the audit
/// log here.
struct MemoryConnectors(Arc<MemoryDb>);

impl MemoryConnectors {
    fn app(&self) -> Arc<MemoryAppDb> {
        self.0
            .read(|s| Ok(Arc::clone(&s.identity)))
            .unwrap_or_default()
    }

    fn check(audit: &NewAuditRow) -> Result<()> {
        if audit.details.is_object() {
            Ok(())
        } else {
            Err(RepoError::Constraint("audit_log.details".into()))
        }
    }
}

#[async_trait]
impl ConnectorRepo for MemoryConnectors {
    async fn create(&self, row: ConnectorRow, audit: NewAuditRow) -> Result<ConnectorRow> {
        Self::check(&audit)?;
        let row = self.app().connector_put(row, true)?;
        AuditRepo::insert(&*self.0, audit).await?;
        Ok(row)
    }

    async fn get(&self, id: Uuid) -> Result<ConnectorRow> {
        self.app().connector_get(id)
    }

    async fn list(&self) -> Result<Vec<ConnectorRow>> {
        self.app().connector_list()
    }

    async fn update(&self, row: ConnectorRow, audit: NewAuditRow) -> Result<ConnectorRow> {
        Self::check(&audit)?;
        let row = self.app().connector_put(row, false)?;
        AuditRepo::insert(&*self.0, audit).await?;
        Ok(row)
    }

    async fn set_tools(&self, id: Uuid, tools: Value, now: UnixMillis) -> Result<ConnectorRow> {
        self.app().connector_tools(id, tools, now)
    }

    async fn delete(&self, id: Uuid, audit: NewAuditRow) -> Result<()> {
        Self::check(&audit)?;
        self.app().connector_delete(id)?;
        AuditRepo::insert(&*self.0, audit).await
    }
}

/// What `Repos::atomic` holds for a [`MemoryDb`].
struct MemoryAtomic(Arc<MemoryDb>);

#[async_trait]
impl AtomicRepo for MemoryAtomic {
    async fn begin(&self) -> Result<Box<dyn UnitOfWork>> {
        let state = self.0.snapshot();
        Ok(Box::new(MemoryWork {
            db: self.0.clone(),
            base: state.generation,
            staged: Arc::new(MemoryDb(Mutex::new(state))),
            writes: Vec::new(),
        }))
    }
}

/// Runs `$call` on the staged copy; the listed values are cloned for each run.
macro_rules! staged {
    ($self:ident, [$($v:ident),*], |$db:ident| $call:expr) => {
        $self
            .run(move |$db: Arc<MemoryDb>| {
                $(let $v = $v.clone();)*
                Box::pin(async move { $call.await })
            })
            .await
    };
}

#[async_trait]
impl UnitOfWork for MemoryWork {
    async fn create_plan(&mut self, new: NewPlan) -> Result<PlanRow> {
        staged!(self, [new], |db| PlanRepo::create(&*db, new))
    }

    async fn update_plan(
        &mut self,
        id: Uuid,
        patch: PlanPatch,
        now: UnixMillis,
    ) -> Result<PlanRow> {
        staged!(self, [patch], |db| PlanRepo::update(&*db, id, patch, now))
    }

    async fn delete_plan(&mut self, id: Uuid, now: UnixMillis) -> Result<()> {
        staged!(self, [], |db| PlanRepo::soft_delete(&*db, id, now))
    }

    async fn create_model(&mut self, new: NewModel) -> Result<ModelRow> {
        staged!(self, [new], |db| ModelRepo::create(&*db, new))
    }

    async fn update_model(
        &mut self,
        id: Uuid,
        patch: ModelPatch,
        now: UnixMillis,
    ) -> Result<ModelRow> {
        staged!(self, [patch], |db| ModelRepo::update(&*db, id, patch, now))
    }

    async fn delete_model(&mut self, id: Uuid, now: UnixMillis) -> Result<()> {
        staged!(self, [], |db| ModelRepo::soft_delete(&*db, id, now))
    }

    async fn set_alias(
        &mut self,
        alias: &str,
        model_id: Uuid,
        now: UnixMillis,
    ) -> Result<AliasRow> {
        let alias = alias.to_owned();
        staged!(self, [alias], |db| ModelRepo::set_alias(
            &*db, &alias, model_id, now
        ))
    }

    async fn delete_alias(&mut self, alias: &str) -> Result<()> {
        let alias = alias.to_owned();
        staged!(self, [alias], |db| ModelRepo::delete_alias(&*db, &alias))
    }

    async fn set_override(
        &mut self,
        key: &str,
        value: &Value,
        note: &str,
        by: Option<Uuid>,
        now: UnixMillis,
    ) -> Result<Option<Value>> {
        let (key, value, note) = (key.to_owned(), value.clone(), note.to_owned());
        staged!(self, [key, value, note], |db| FlagRepo::set_override(
            &*db, &key, &value, &note, by, now
        ))
    }

    async fn clear_override(&mut self, key: &str) -> Result<Option<Value>> {
        let key = key.to_owned();
        staged!(self, [key], |db| FlagRepo::clear_override(&*db, &key))
    }

    async fn create_rule(&mut self, new: NewFlagRule) -> Result<FlagRuleRow> {
        staged!(self, [new], |db| FlagRepo::create_rule(&*db, new))
    }

    async fn update_rule(
        &mut self,
        id: Uuid,
        patch: FlagRulePatch,
        now: UnixMillis,
    ) -> Result<(FlagRuleRow, FlagRuleRow)> {
        staged!(self, [patch], |db| FlagRepo::update_rule(
            &*db, id, patch, now
        ))
    }

    async fn delete_rule(&mut self, id: Uuid) -> Result<FlagRuleRow> {
        staged!(self, [], |db| FlagRepo::delete_rule(&*db, id))
    }

    async fn anonymise_user(&mut self, id: Uuid, now: UnixMillis) -> Result<()> {
        staged!(self, [], |db| UserRepo::anonymise(&*db, id, now))
    }

    async fn audit(&mut self, row: NewAuditRow) -> Result<()> {
        staged!(self, [row], |db| AuditRepo::insert(&*db, row))
    }

    async fn commit(self: Box<Self>) -> Result<()> {
        let mut base = self.base;
        let mut staged = self.staged.snapshot();
        loop {
            {
                let mut state = self.db.0.lock().unwrap_or_else(PoisonError::into_inner);
                if state.generation == base {
                    staged.generation = base + 1;
                    *state = staged;
                    return Ok(());
                }
            }
            // Somebody committed meanwhile: replay the writes on the newest state.
            let newest = self.db.snapshot();
            base = newest.generation;
            let replay = Arc::new(MemoryDb(Mutex::new(newest)));
            for write in &self.writes {
                write(replay.clone()).await?;
            }
            staged = replay.snapshot();
        }
    }
}
