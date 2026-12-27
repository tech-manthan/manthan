//! Repository traits (`docs/specs/interfaces.md` § Repositories).
//!
//! Operations that must be atomic are single methods. The one exception is [`UnitOfWork`]: admin
//! writes and their audit row on one transaction, handed out by [`AtomicRepo`].

// The traits are one-line CRUD operations named after the table; comments mark the exceptions.
#![allow(missing_docs)]

use std::sync::Arc;

use async_trait::async_trait;
use manthan_protocol::manthan::TokenTotals;
use manthan_protocol::manthan::admin::{UsageBucket, WaitlistStatus};
use manthan_protocol::time::UnixMillis;
use serde_json::Value;
use uuid::Uuid;

#[allow(clippy::wildcard_imports)]
use crate::rows::*;

/// Why a repository call failed.
#[derive(thiserror::Error, Debug, Clone, PartialEq, Eq)]
pub enum RepoError {
    #[error("not found")]
    NotFound,
    /// Unique violation or failed precondition: `"email"`, `"name"`, `"last_admin"`, ... Each method
    /// names its own.
    #[error("conflict: {0}")]
    Conflict(&'static str),
    /// An alias in the config is also the name of a model that an admin made.
    #[error("the configured alias `{0}` is the name of a model made in the admin UI; rename one")]
    AliasIsModel(String),
    /// The row refers to something that does not exist (any more).
    #[error("foreign key: {0}")]
    ForeignKey(String),
    /// The database refuses the row itself, so trying again cannot help: a CHECK, NOT NULL or other
    /// constraint, or a value the column cannot hold.
    #[error("constraint: {0}")]
    Constraint(String),
    /// Anything else: unreachable, locked, read-only, full, or a stored value that does not decode.
    #[error("database: {0}")]
    Database(String),
}

#[async_trait]
pub trait HealthRepo: Send + Sync + 'static {
    /// `SELECT 1`, for `/readyz` and `doctor`.
    async fn ping(&self) -> Result<(), RepoError>;
}

#[async_trait]
pub trait UserRepo: Send + Sync + 'static {
    async fn get(&self, id: Uuid) -> Result<UserRow, RepoError>;
    async fn get_by_email(&self, email_normalized: &str) -> Result<UserRow, RepoError>; // non-deleted only
    async fn list(&self, filter: UserFilter, page: PageReq) -> Result<Page<UserRow>, RepoError>;
    /// Atomic: insert user + password + (if Some) redeem the invite and insert the redemption.
    /// Invite no longer valid → Conflict("invite"); email exists → Conflict("email").
    async fn create(
        &self,
        new: NewUser,
        password_hash: Option<String>,
        invite: Option<RedeemInvite>,
    ) -> Result<UserRow, RepoError>;
    /// Like [`Self::soft_delete`] and [`Self::anonymise`], refuses with `Conflict("last_admin")` to
    /// leave the server without an active admin. The check and the write are one transaction, and
    /// such changes are serialised, so two admins cannot demote each other.
    async fn update(
        &self,
        id: Uuid,
        patch: UserPatch,
        now: UnixMillis,
    ) -> Result<UserRow, RepoError>;
    /// Erasure (db-schema.md § users): keeps usage and redemptions, removes personal data. One
    /// transaction; also works on a user that is already soft-deleted. `Conflict("last_admin")`.
    async fn anonymise(&self, id: Uuid, now: UnixMillis) -> Result<(), RepoError>;
    /// Soft delete + revoke all sessions and keys, atomically. `Conflict("last_admin")`.
    async fn soft_delete(&self, id: Uuid, now: UnixMillis) -> Result<(), RepoError>;
    async fn count_active_admins(&self) -> Result<u64, RepoError>;
    /// `(all non-deleted users, those with last_login_at or usage since `since`)` for the dashboard.
    async fn counts(&self, since: UnixMillis) -> Result<(u64, u64), RepoError>;
    async fn touch_login(&self, id: Uuid, now: UnixMillis) -> Result<(), RepoError>;
    /// The person's own light, dark or system choice (`users.theme`), or `None` when they never
    /// chose. `NotFound` for a deleted or unknown user.
    async fn theme(&self, id: Uuid) -> Result<Option<String>, RepoError>;
    /// Saves the choice (`light`, `dark` or `system`; anything else is `Constraint`). `NotFound` for
    /// a deleted or unknown user.
    async fn set_theme(&self, id: Uuid, theme: &str) -> Result<(), RepoError>;
}

#[async_trait]
pub trait CredentialRepo: Send + Sync + 'static {
    async fn get_password_hash(&self, user_id: Uuid) -> Result<Option<String>, RepoError>;
    /// Creates or replaces the hash. `NotFound` for a deleted or unknown user.
    async fn set_password_hash(
        &self,
        user_id: Uuid,
        phc: &str,
        now: UnixMillis,
    ) -> Result<(), RepoError>;
    /// Rehash with new parameters: replaces the hash only if it is still `old_phc`. `false` = it
    /// changed meanwhile (or the user is deleted) and nothing was written; that is not an error.
    async fn replace_password_hash(
        &self,
        user_id: Uuid,
        old_phc: &str,
        new_phc: &str,
        now: UnixMillis,
    ) -> Result<bool, RepoError>;
    /// Atomic: new hash + revoke sessions (except one family) + revoke API keys if asked.
    async fn change_password(
        &self,
        user_id: Uuid,
        phc: &str,
        keep_family: Option<Uuid>,
        revoke_api_keys: bool,
        now: UnixMillis,
    ) -> Result<(), RepoError>;
}

#[async_trait]
pub trait SessionRepo: Send + Sync + 'static {
    /// `NotFound` unless the user is active. `verified_phc` is the hash the password was checked
    /// against: if it is no longer the stored one → `Conflict("credentials_changed")`, so a login that
    /// overlaps a password change gets no session. `None` when no password was checked.
    async fn create(
        &self,
        new: NewSession,
        verified_phc: Option<&str>,
    ) -> Result<SessionRow, RepoError>;
    /// Only for an active, non-deleted user, else `NotFound`. Rotated and revoked rows are returned
    /// (the caller detects reuse).
    async fn find_by_hash(&self, token_hash: &str) -> Result<SessionRow, RepoError>;
    /// Atomic rotate: marks `old` rotated and inserts `new` only if `old` was not yet rotated/revoked.
    /// Already rotated → Conflict("reused") (caller then revokes the family). `client_kind`,
    /// `auth_time` and `family_expires_at` are copied from `old`, whatever `new` says. `NotFound`
    /// unless the user is active.
    async fn rotate(
        &self,
        old_id: Uuid,
        new: NewSession,
        now: UnixMillis,
    ) -> Result<SessionRow, RepoError>;
    async fn revoke_family(
        &self,
        family_id: Uuid,
        reason: RevokeReason,
        now: UnixMillis,
    ) -> Result<u64, RepoError>;
    /// Revokes every live token of the user (but `except_family`'s) and returns the number of
    /// sessions, i.e. families: the rotated tokens of one session count once.
    async fn revoke_all_for_user(
        &self,
        user_id: Uuid,
        except_family: Option<Uuid>,
        reason: RevokeReason,
        now: UnixMillis,
    ) -> Result<u64, RepoError>;
    /// Family ids revoked since `since`, to keep the in-memory access-token revocation set fresh.
    async fn revoked_families_since(&self, since: UnixMillis) -> Result<Vec<Uuid>, RepoError>;
    /// The client kind of a family and whether it is revoked, from its first row, for a replica
    /// that sees an access token another replica issued. `NotFound` for an unknown family or a
    /// user who is not active. The default finds nothing, so a store without it makes such a
    /// client refresh.
    async fn family(&self, family_id: Uuid) -> Result<(ClientKind, bool), RepoError> {
        let _ = family_id;
        Err(RepoError::NotFound)
    }
    /// The first row of each session family of the user (where it signed in from, the client
    /// kind, when it ends, whether it was revoked), newest first, at most `limit`. The default
    /// finds none.
    async fn families_of(&self, user_id: Uuid, limit: u32) -> Result<Vec<SessionRow>, RepoError> {
        let _ = (user_id, limit);
        Ok(Vec::new())
    }
}

#[async_trait]
pub trait ApiKeyRepo: Send + Sync + 'static {
    /// `NotFound` unless the user is active. `guard` is checked in the same transaction, at
    /// `new.created_at`: → `Conflict("session_revoked")`, `Conflict("key_limit")`. `Conflict("prefix")` →
    /// regenerate.
    async fn create(&self, new: NewApiKey, guard: ApiKeyGuard) -> Result<ApiKeyRow, RepoError>;
    /// Only for an active, non-deleted user, else `NotFound`. Revoked and expired keys are returned.
    async fn find_by_prefix(&self, prefix: &str) -> Result<ApiKeyRow, RepoError>;
    async fn list_for_user(
        &self,
        user_id: Uuid,
        page: PageReq,
    ) -> Result<Page<ApiKeyRow>, RepoError>;
    async fn count_active(&self, user_id: Uuid, now: UnixMillis) -> Result<u64, RepoError>;
    async fn revoke(
        &self,
        id: Uuid,
        user_id: Option<Uuid>,
        now: UnixMillis,
    ) -> Result<(), RepoError>; // Some(user) = must own it
    async fn touch_last_used(
        &self,
        batch: Vec<(Uuid, UnixMillis, String)>,
    ) -> Result<(), RepoError>;
}

#[async_trait]
pub trait InviteRepo: Send + Sync + 'static {
    async fn create(&self, new: NewInvite) -> Result<InviteRow, RepoError>;
    async fn find_by_hash(&self, code_hash: &str) -> Result<InviteRow, RepoError>;
    async fn get(&self, id: Uuid) -> Result<InviteRow, RepoError>;
    async fn list(&self, filter: InviteFilter, page: PageReq)
    -> Result<Page<InviteRow>, RepoError>;
    async fn count_active_by_creator(
        &self,
        user_id: Uuid,
        now: UnixMillis,
    ) -> Result<u64, RepoError>;
    /// `Some(user)` = must have created it, else `NotFound`. Idempotent.
    async fn revoke(&self, id: Uuid, by: Option<Uuid>, now: UnixMillis) -> Result<(), RepoError>;
    async fn redemptions(&self, id: Uuid) -> Result<Vec<RedemptionRow>, RepoError>;
    /// Counts one use without an account, for a sign-up that found the address taken and must
    /// not say so. `Conflict("invite")` once it is used up, revoked or expired.
    async fn spend(&self, id: Uuid, now: UnixMillis) -> Result<(), RepoError>;
}

#[async_trait]
pub trait WaitlistRepo: Send + Sync + 'static {
    /// Idempotent for an email that already has a pending entry (returns it).
    async fn join(&self, new: NewWaitlistEntry) -> Result<WaitlistRow, RepoError>;
    async fn list(
        &self,
        status: Option<WaitlistStatus>,
        page: PageReq,
    ) -> Result<Page<WaitlistRow>, RepoError>;
    /// Atomic: decide only if pending (else Conflict("decided")); on approve, insert the invite too.
    async fn decide(
        &self,
        id: Uuid,
        decision: WaitlistDecision,
        now: UnixMillis,
    ) -> Result<WaitlistRow, RepoError>;
}

#[async_trait]
pub trait PlanRepo: Send + Sync + 'static {
    async fn list(&self) -> Result<Vec<PlanRow>, RepoError>;
    async fn get(&self, id: Uuid) -> Result<PlanRow, RepoError>;
    async fn get_by_name(&self, name: &str) -> Result<PlanRow, RepoError>;
    async fn create(&self, new: NewPlan) -> Result<PlanRow, RepoError>;
    async fn update(
        &self,
        id: Uuid,
        patch: PlanPatch,
        now: UnixMillis,
    ) -> Result<PlanRow, RepoError>;
    /// Non-deleted users on the plan (`users_count`).
    async fn count_users(&self, id: Uuid) -> Result<u64, RepoError>;
    async fn soft_delete(&self, id: Uuid, now: UnixMillis) -> Result<(), RepoError>; // Conflict("in_use") / Conflict("builtin")
}

#[async_trait]
pub trait ModelRepo: Send + Sync + 'static {
    async fn list(&self, include_deleted: bool) -> Result<Vec<ModelRow>, RepoError>;
    async fn get(&self, id: Uuid) -> Result<ModelRow, RepoError>;
    /// Startup sync of [[models]]: upsert by name (source=config) and soft-delete config rows not in the list.
    /// The upsert targets the partial index: `ON CONFLICT (name) WHERE deleted_at IS NULL` (db-schema.md).
    /// The config wins over an admin-made alias: one that equals a config model or alias is removed,
    /// with a warning in the log. A config alias that equals an admin-made model is refused with
    /// [`RepoError::AliasIsModel`].
    async fn sync_config(
        &self,
        models: Vec<NewModel>,
        aliases: Vec<(String, String)>,
        now: UnixMillis,
    ) -> Result<(), RepoError>;
    /// Conflict("name") for a live model, Conflict("alias") for a name that is already an alias.
    async fn create(&self, new: NewModel) -> Result<ModelRow, RepoError>;
    async fn update(
        &self,
        id: Uuid,
        patch: ModelPatch,
        now: UnixMillis,
    ) -> Result<ModelRow, RepoError>;
    /// Also deletes the model's aliases, in the same transaction.
    async fn soft_delete(&self, id: Uuid, now: UnixMillis) -> Result<(), RepoError>;
    /// Only aliases of non-deleted models.
    async fn list_aliases(&self) -> Result<Vec<AliasRow>, RepoError>;
    /// Creates or repoints. Conflict("name") if a live model has this name.
    async fn set_alias(
        &self,
        alias: &str,
        model_id: Uuid,
        now: UnixMillis,
    ) -> Result<AliasRow, RepoError>;
    async fn delete_alias(&self, alias: &str) -> Result<(), RepoError>;
}

#[async_trait]
pub trait FlagRepo: Send + Sync + 'static {
    /// One row that does not decode never hides the others; it is reported in `skipped`.
    async fn overrides(&self) -> Result<FlagRows<FlagOverrideRow>, RepoError>;
    /// As [`Self::overrides`].
    async fn rules(&self) -> Result<FlagRows<FlagRuleRow>, RepoError>;
    /// Returns the previous value (for the audit old → new). A stored value or condition that does
    /// not decode can still be replaced and deleted here and below: the old one is then `null`, or
    /// an empty condition.
    async fn set_override(
        &self,
        key: &str,
        value: &Value,
        note: &str,
        by: Option<Uuid>,
        now: UnixMillis,
    ) -> Result<Option<Value>, RepoError>;
    async fn clear_override(&self, key: &str) -> Result<Option<Value>, RepoError>;
    async fn create_rule(&self, new: NewFlagRule) -> Result<FlagRuleRow, RepoError>;
    async fn update_rule(
        &self,
        id: Uuid,
        patch: FlagRulePatch,
        now: UnixMillis,
    ) -> Result<(FlagRuleRow, FlagRuleRow), RepoError>; // (old, new)
    async fn delete_rule(&self, id: Uuid) -> Result<FlagRuleRow, RepoError>;
}

#[async_trait]
pub trait UsageRepo: Send + Sync + 'static {
    async fn insert_batch(&self, events: Vec<NewUsageEvent>) -> Result<(), RepoError>;
    /// Adds each count to its bucket's `usage_rejections` row (created if missing), all or none.
    /// `aggregate` and `totals_since` count them as `rejected` requests; `delete_before` prunes
    /// them; `events` does not list them.
    async fn add_rejections(&self, counts: Vec<RejectionCount>) -> Result<(), RepoError>;
    async fn tokens_since(
        &self,
        user_id: Uuid,
        since: UnixMillis,
    ) -> Result<TokenTotals, RepoError>;
    async fn aggregate(&self, q: UsageQuery) -> Result<Vec<UsageBucket>, RepoError>;
    async fn events(&self, q: UsageQuery, page: PageReq) -> Result<Page<UsageEventRow>, RepoError>;
    /// `(requests, tokens)` over all users since `since`, for the dashboard.
    async fn totals_since(&self, since: UnixMillis) -> Result<(u64, u64), RepoError>;
    async fn delete_before(&self, before: UnixMillis) -> Result<u64, RepoError>;
}

#[async_trait]
pub trait AuditRepo: Send + Sync + 'static {
    async fn insert(&self, row: NewAuditRow) -> Result<(), RepoError>;
    async fn list(&self, q: AuditQuery, page: PageReq) -> Result<Page<AuditRow>, RepoError>;
    async fn delete_before(&self, before: UnixMillis) -> Result<u64, RepoError>;
}

#[async_trait]
pub trait EmailTokenRepo: Send + Sync + 'static {
    /// Marks older unused tokens of the same (user, purpose) used, then inserts.
    async fn issue(&self, new: NewEmailToken) -> Result<(), RepoError>;
    /// Atomic single use: sets used_at only if unused, unexpired and of an active
    /// user; else NotFound.
    async fn consume(
        &self,
        token_hash: &str,
        purpose: EmailTokenPurpose,
        now: UnixMillis,
    ) -> Result<EmailTokenRow, RepoError>;
}

#[async_trait]
pub trait DeviceCodeRepo: Send + Sync + 'static {
    async fn create(&self, new: NewDeviceCode) -> Result<DeviceCodeRow, RepoError>; // Conflict("user_code") → regenerate
    async fn find_by_device_hash(&self, hash: &str) -> Result<DeviceCodeRow, RepoError>;
    async fn find_pending_by_user_code(
        &self,
        user_code: &str,
        now: UnixMillis,
    ) -> Result<DeviceCodeRow, RepoError>;
    /// pending → approved|denied (else Conflict("decided")). `family_id` is the approving session
    /// family; it is stored only when `approve`.
    async fn decide(
        &self,
        id: Uuid,
        user_id: Uuid,
        approve: bool,
        family_id: Option<Uuid>,
        now: UnixMillis,
    ) -> Result<DeviceCodeRow, RepoError>;
    /// approved and unexpired → consumed exactly once (else Conflict("consumed")). Inactive user →
    /// NotFound. Approving family revoked, or a session of the user revoked at or after
    /// `decided_at` → Conflict("approval_revoked"), and the code stays approved.
    async fn consume(&self, id: Uuid, now: UnixMillis) -> Result<DeviceCodeRow, RepoError>;
    async fn record_poll(
        &self,
        id: Uuid,
        now: UnixMillis,
        new_interval_secs: Option<u32>,
    ) -> Result<(), RepoError>;
    /// Unexpired `pending` codes from one client IP (`auth.device_flow.max_pending_per_ip`).
    async fn count_pending_for_ip(&self, ip: &str, now: UnixMillis) -> Result<u64, RepoError>;
    /// Marks overdue `pending` codes `expired`.
    async fn expire_before(&self, now: UnixMillis) -> Result<u64, RepoError>;
}

/// Starts units of work.
#[async_trait]
pub trait AtomicRepo: Send + Sync + 'static {
    /// A write transaction. On SQLite it holds the write lock until it ends, so keep it short:
    /// validate first, then begin, write, audit and commit.
    async fn begin(&self) -> Result<Box<dyn UnitOfWork>, RepoError>;
}

/// Admin writes and their audit rows on one transaction: either all of them are stored or none.
/// Each method does what the method of the same name on the repository does, with the same
/// errors. Dropping the unit without [`Self::commit`] rolls it back. After an error, drop it:
/// on Postgres the transaction can take no more statements.
#[async_trait]
pub trait UnitOfWork: Send {
    /// [`PlanRepo::create`].
    async fn create_plan(&mut self, new: NewPlan) -> Result<PlanRow, RepoError>;
    /// [`PlanRepo::update`].
    async fn update_plan(
        &mut self,
        id: Uuid,
        patch: PlanPatch,
        now: UnixMillis,
    ) -> Result<PlanRow, RepoError>;
    /// [`PlanRepo::soft_delete`].
    async fn delete_plan(&mut self, id: Uuid, now: UnixMillis) -> Result<(), RepoError>;
    /// [`ModelRepo::create`].
    async fn create_model(&mut self, new: NewModel) -> Result<ModelRow, RepoError>;
    /// [`ModelRepo::update`].
    async fn update_model(
        &mut self,
        id: Uuid,
        patch: ModelPatch,
        now: UnixMillis,
    ) -> Result<ModelRow, RepoError>;
    /// [`ModelRepo::soft_delete`].
    async fn delete_model(&mut self, id: Uuid, now: UnixMillis) -> Result<(), RepoError>;
    /// [`ModelRepo::set_alias`].
    async fn set_alias(
        &mut self,
        alias: &str,
        model_id: Uuid,
        now: UnixMillis,
    ) -> Result<AliasRow, RepoError>;
    /// [`ModelRepo::delete_alias`].
    async fn delete_alias(&mut self, alias: &str) -> Result<(), RepoError>;
    /// [`FlagRepo::set_override`].
    async fn set_override(
        &mut self,
        key: &str,
        value: &Value,
        note: &str,
        by: Option<Uuid>,
        now: UnixMillis,
    ) -> Result<Option<Value>, RepoError>;
    /// [`FlagRepo::clear_override`].
    async fn clear_override(&mut self, key: &str) -> Result<Option<Value>, RepoError>;
    /// [`FlagRepo::create_rule`].
    async fn create_rule(&mut self, new: NewFlagRule) -> Result<FlagRuleRow, RepoError>;
    /// [`FlagRepo::update_rule`].
    async fn update_rule(
        &mut self,
        id: Uuid,
        patch: FlagRulePatch,
        now: UnixMillis,
    ) -> Result<(FlagRuleRow, FlagRuleRow), RepoError>;
    /// [`FlagRepo::delete_rule`].
    async fn delete_rule(&mut self, id: Uuid) -> Result<FlagRuleRow, RepoError>;
    /// [`UserRepo::anonymise`].
    async fn anonymise_user(&mut self, id: Uuid, now: UnixMillis) -> Result<(), RepoError>;
    /// [`AuditRepo::insert`].
    async fn audit(&mut self, row: NewAuditRow) -> Result<(), RepoError>;
    /// Makes every write of the unit visible at once.
    async fn commit(self: Box<Self>) -> Result<(), RepoError>;
}

/// Everything the gateway needs, so tests can plug in fakes.
#[derive(Clone)]
pub struct Repos {
    pub users: Arc<dyn UserRepo>,
    pub credentials: Arc<dyn CredentialRepo>,
    pub sessions: Arc<dyn SessionRepo>,
    pub api_keys: Arc<dyn ApiKeyRepo>,
    pub invites: Arc<dyn InviteRepo>,
    pub waitlist: Arc<dyn WaitlistRepo>,
    pub plans: Arc<dyn PlanRepo>,
    pub models: Arc<dyn ModelRepo>,
    pub flags: Arc<dyn FlagRepo>,
    pub usage: Arc<dyn UsageRepo>,
    pub audit: Arc<dyn AuditRepo>,
    pub email_tokens: Arc<dyn EmailTokenRepo>,
    pub device_codes: Arc<dyn DeviceCodeRepo>,
    pub health: Arc<dyn HealthRepo>,
    /// Catalog jobs.
    pub downloads: Arc<dyn DownloadRepo>,
    /// Sign-in methods beyond the password (`identity`).
    pub identity: Arc<dyn crate::identity::IdentityRepo>,
    /// Organisations, memberships, teams and SCIM tokens.
    pub orgs: Arc<dyn crate::tenancy::OrgRepo>,
    /// Uploaded files (metadata only; the bytes are in a `FileStore`).
    pub files: Arc<dyn crate::files::FileRepo>,
    /// Web chat: projects, conversations, messages, artifacts, shares, memory, chat settings.
    pub chat: Arc<dyn crate::chat::ConversationRepo>,
    /// Registered inference workers.
    pub workers: Arc<dyn crate::cluster::WorkerRepo>,
    /// Stored `/v1/responses` objects.
    pub responses: Arc<dyn crate::chat::ResponseRepo>,
    /// Abuse reports.
    pub reports: Arc<dyn crate::reports::ReportRepo>,
    /// MCP connectors of the web chat.
    pub connectors: Arc<dyn crate::connectors::ConnectorRepo>,
    /// Units of work: admin writes with their audit rows.
    pub atomic: Arc<dyn AtomicRepo>,
}

/// `model_downloads`: catalog download and import jobs.
#[async_trait]
pub trait DownloadRepo: Send + Sync + 'static {
    async fn create(&self, new: NewDownload) -> Result<DownloadRow, RepoError>;
    async fn get(&self, id: Uuid) -> Result<DownloadRow, RepoError>;
    /// Newest first.
    async fn list(
        &self,
        status: Option<DownloadStatus>,
        page: PageReq,
    ) -> Result<Page<DownloadRow>, RepoError>;
    /// Jobs a restart interrupted: not finished, oldest first.
    async fn unfinished(&self) -> Result<Vec<DownloadRow>, RepoError>;
    async fn progress(&self, id: Uuid, bytes_done: u64, now: UnixMillis) -> Result<(), RepoError>;
    /// Moves to `status`; a finished status also sets `finished_at`. A finished row is never
    /// moved again: `Conflict("finished")`.
    async fn set_status(
        &self,
        id: Uuid,
        status: DownloadStatus,
        error: Option<(String, String)>,
        model_id: Option<Uuid>,
        now: UnixMillis,
    ) -> Result<DownloadRow, RepoError>;
    /// Cancels a job that is `queued`, `running` or `verifying`, in one conditional update.
    /// `Conflict("registering")` once registration has started, `Conflict("finished")` after.
    async fn cancel(
        &self,
        id: Uuid,
        error: (String, String),
        now: UnixMillis,
    ) -> Result<DownloadRow, RepoError>;
    /// Takes the job for `runner` until `lease_until` when it is unfinished and its lease is
    /// free, expired or already `runner`'s. False when another runner holds it.
    async fn claim(
        &self,
        id: Uuid,
        runner: &str,
        lease_until: UnixMillis,
        now: UnixMillis,
    ) -> Result<bool, RepoError>;
    /// Extends `runner`'s lease. False when the job finished or another runner took it.
    async fn renew(
        &self,
        id: Uuid,
        runner: &str,
        lease_until: UnixMillis,
    ) -> Result<bool, RepoError>;
    /// Records the model a job registered, whatever its status.
    async fn set_model_id(&self, id: Uuid, model_id: Uuid) -> Result<(), RepoError>;
}
