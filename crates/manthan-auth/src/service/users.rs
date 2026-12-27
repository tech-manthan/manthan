//! User administration (api.md `/admin/users`) and the admin alert.

use std::sync::Arc;

use manthan_config::Secret;
use manthan_db::{
    Actor, EmailTokenPurpose, NewUser, Outcome, PageReq, RepoError, RevokeReason, UserFilter,
    UserPatch, UserRow,
};
use manthan_protocol::error::ErrorCode;
use manthan_protocol::ids::UserId;
use manthan_protocol::manthan::admin::{AdminUser, CreateUserRequest, UpdateUserRequest};
use manthan_protocol::manthan::{Role, SignupSource, UserStatus};
use manthan_protocol::time::UnixMillis;
use serde_json::{Map, Value, json};
use uuid::Uuid;

use super::{Account, Inner, MAX_DISPLAY_NAME, optional, require_admin};
use crate::text::{Email, free_text, utc};
use crate::{AuthError, Caller, Principal, RequestMeta};

const ADMIN_PAGE: u32 = 200;

fn invalid_change(param: &'static str) -> AuthError {
    AuthError::new(ErrorCode::InvalidStateChange).param(param)
}

/// The repo's last-admin guard runs inside the write, so it also catches a race the pre-check
/// misses.
fn last_admin(error: RepoError) -> AuthError {
    match error {
        RepoError::Conflict("last_admin") => invalid_change("role"),
        other => other.into(),
    }
}

impl Inner {
    /// Admins over HTTP (the rule of `/admin/*`), or the operator on the command line.
    pub(super) fn require_operator(&self, caller: &Caller) -> Result<(), AuthError> {
        match caller {
            Caller::User(who) => require_admin(who, &*self.flags),
            Caller::Cli | Caller::System => Ok(()),
        }
    }

    /// Under the admin lock: the caller may have been demoted while waiting for it.
    async fn still_operator(&self, caller: &Caller) -> Result<(), AuthError> {
        if let Caller::User(who) = caller
            && self.still_valid(who).await?.row.role != Role::Admin
        {
            return Err(ErrorCode::AdminRequired.into());
        }
        Ok(())
    }

    /// There must always be an active admin, and nobody locks themselves out.
    async fn may_lose_admin(
        &self,
        caller: &Caller,
        target: &UserRow,
        param: &'static str,
    ) -> Result<(), AuthError> {
        let own = matches!(caller, Caller::User(who) if who.user.id == target.id);
        let active_admin = target.role == Role::Admin && target.status == UserStatus::Active;
        if own || (active_admin && self.repos.users.count_active_admins().await? <= 1) {
            return Err(invalid_change(param));
        }
        Ok(())
    }

    pub(super) async fn admin_view_of(&self, account: &Account) -> Result<AdminUser, AuthError> {
        let row = &account.row;
        let keys = &self.repos.api_keys;
        let active = keys.count_active(row.id, self.now()).await?;
        Ok(AdminUser {
            user: self.user_view_of(account).await?,
            signup_source: row.signup_source,
            invited_by: row.invited_by.map(UserId::from_uuid),
            deleted_at: row.deleted_at.map(UnixMillis::as_secs),
            updated_at: row.updated_at.as_secs(),
            active_api_keys: u32::try_from(active).unwrap_or(u32::MAX),
        })
    }

    /// The alert of api.md § Audit actions: somebody became admin.
    pub(super) async fn admin_created(
        self: &Arc<Self>,
        actor: Actor,
        admin: &UserRow,
        by: &'static str,
        meta: &RequestMeta,
    ) -> Result<(), AuthError> {
        let user = UserId::from_uuid(admin.id);
        tracing::warn!(%user, by, "a user became admin");
        let (inner, new_admin, when) = (Arc::clone(self), admin.clone(), utc(self.now()));
        self.outbox.spawn(async move {
            if let Err(error) = inner.alert_admins(&new_admin, &when).await {
                tracing::warn!(%error, "could not tell the other admins about a new admin");
            }
        });
        self.record(
            meta,
            actor,
            "user.admin_created",
            ("user", &user),
            Outcome::Success,
            json!({"by": by}),
        )
        .await
    }

    async fn alert_admins(&self, new_admin: &UserRow, when: &str) -> Result<(), AuthError> {
        let filter = UserFilter {
            role: Some(Role::Admin),
            status: Some(UserStatus::Active),
            ..UserFilter::default()
        };
        let mut after = None;
        loop {
            let page = PageReq {
                limit: ADMIN_PAGE,
                after,
            };
            let page = self.repos.users.list(filter.clone(), page).await?;
            let others = page.items.iter().filter(|a| a.id != new_admin.id);
            for admin in others.filter(|a| a.email_verified_at.is_some()) {
                let mail = self
                    .letters()
                    .admin_created(&admin.email, &new_admin.email, when);
                self.outbox.deliver(mail).await;
            }
            after = page.items.last().map(|a| a.id);
            if !page.has_more {
                return Ok(());
            }
        }
    }

    pub(super) async fn create_user(
        self: &Arc<Self>,
        caller: &Caller,
        req: CreateUserRequest,
        meta: &RequestMeta,
    ) -> Result<AdminUser, AuthError> {
        self.require_operator(caller)?;
        let email = Email::parse(&req.email)?;
        let display_name = req.display_name.as_deref().unwrap_or_default();
        let display_name = free_text(display_name, MAX_DISPLAY_NAME, "display_name")?;
        let plan = self.chosen_plan(req.plan.as_deref()).await?;
        let phc = match req.password {
            Some(password) => {
                self.check_new_password(&password, "password")?;
                Some(self.hasher.hash(Secret::new(password)).await?)
            }
            None => None,
        };
        let now = self.now();
        let verified = req.email_verified.unwrap_or(false);
        let (source, by) = match caller {
            Caller::User(_) => (SignupSource::Admin, "admin"),
            Caller::Cli | Caller::System => (SignupSource::Cli, "cli"),
        };
        let new = NewUser {
            id: Uuid::now_v7(),
            email: email.shown,
            email_normalized: email.normalized,
            display_name,
            role: req.role,
            plan_id: plan.id,
            signup_source: source,
            invited_by: None,
            email_verified_at: verified.then_some(now),
            created_at: now,
        };
        let row = {
            let _changes = self.admin_changes.lock().await;
            self.still_operator(caller).await?;
            match self.repos.users.create(new, phc, None).await {
                Err(RepoError::Conflict("email")) => {
                    return Err(AuthError::new(ErrorCode::EmailTaken).param("email"));
                }
                other => other?,
            }
        };
        crate::counters::signup(crate::counters::SignupMethod::Source(source));
        self.record(
            meta,
            caller.actor(),
            "user.create",
            ("user", &UserId::from_uuid(row.id)),
            Outcome::Success,
            json!({"role": row.role, "plan": plan.name, "email_verified": verified}),
        )
        .await?;
        if row.role == Role::Admin {
            self.admin_created(caller.actor(), &row, by, meta).await?;
        }
        if req.send_reset_link.unwrap_or(false) {
            self.mail_reset_to(&row).await?;
        }
        self.admin_view_of(&Account { row, plan }).await
    }

    async fn mail_reset_to(&self, row: &UserRow) -> Result<(), AuthError> {
        let link = self
            .email_link(row, EmailTokenPurpose::PasswordReset)
            .await?;
        self.outbox.send(self.letters().reset(&row.email, &link));
        Ok(())
    }

    pub(super) async fn update_user(
        self: &Arc<Self>,
        caller: &Caller,
        id: UserId,
        req: UpdateUserRequest,
        meta: &RequestMeta,
    ) -> Result<AdminUser, AuthError> {
        self.require_operator(caller)?;
        let display_name = req
            .display_name
            .map(|n| free_text(&n, MAX_DISPLAY_NAME, "display_name"));
        let display_name = display_name.transpose()?;
        let plan = match &req.plan {
            Some(name) => Some(self.chosen_plan(Some(name)).await?),
            None => None,
        };

        let _changes = self.admin_changes.lock().await;
        let _user = self.user_locks.lock(id.uuid()).await;
        self.still_operator(caller).await?;
        let old = self.live_account(id.uuid()).await?;
        // Naming the present value changes nothing.
        let role = req.role.filter(|r| *r != old.row.role);
        let status = req.status.filter(|s| *s != old.row.status);
        let plan = plan.filter(|p| p.id != old.row.plan_id);
        let was_verified = old.row.email_verified_at.is_some();
        let verified = req.email_verified.filter(|v| *v != was_verified);
        let display_name = display_name.filter(|n| *n != old.row.display_name);
        if role.is_some() || status.is_some() {
            let param = if role.is_some() { "role" } else { "status" };
            let demoted = role == Some(Role::Member) || status == Some(UserStatus::Disabled);
            let own = matches!(caller, Caller::User(who) if who.user.id == id.uuid());
            if demoted || own {
                self.may_lose_admin(caller, &old.row, param).await?;
            }
        }

        let mut changed = Map::new();
        let mut note = |field: &str, from: Value, to: Value| {
            changed.insert(field.to_owned(), json!({"old": from, "new": to}));
        };
        if let Some(role) = role {
            note("role", json!(old.row.role), json!(role));
        }
        if let Some(status) = status {
            note("status", json!(old.row.status), json!(status));
        }
        if let Some(plan) = &plan {
            note("plan", json!(old.plan.name), json!(plan.name));
        }
        if let Some(verified) = verified {
            note("email_verified", json!(was_verified), json!(verified));
        }
        if display_name.is_some() {
            // Personal data: erasing a user does not reach into the audit details.
            changed.insert("display_name".to_owned(), json!("changed"));
        }
        if changed.is_empty() {
            return self.admin_view_of(&old).await;
        }

        let now = self.now();
        let patch = UserPatch {
            display_name,
            role,
            plan_id: plan.map(|p| p.id),
            status,
            email_verified_at: verified.map(|v| v.then_some(now)),
        };
        let row = self
            .repos
            .users
            .update(id.uuid(), patch, now)
            .await
            .map_err(last_admin)?;
        if role.is_some() || status.is_some() {
            let reason = match status {
                Some(UserStatus::Disabled) => RevokeReason::UserDisabled,
                _ => RevokeReason::Admin,
            };
            let sessions = &self.repos.sessions;
            sessions
                .revoke_all_for_user(id.uuid(), None, reason, now)
                .await?;
            self.credentials_revoked(id.uuid(), now).await?;
        } else {
            self.forget_credentials(id.uuid());
        }
        self.record(
            meta,
            caller.actor(),
            "user.update",
            ("user", &id),
            Outcome::Success,
            Value::Object(changed),
        )
        .await?;
        if role == Some(Role::Admin) {
            self.admin_created(caller.actor(), &row, "promotion", meta)
                .await?;
        }
        self.admin_view_of(&self.account(id.uuid()).await?).await
    }

    pub(super) async fn delete_user(
        &self,
        caller: &Caller,
        id: UserId,
        meta: &RequestMeta,
    ) -> Result<(), AuthError> {
        self.require_operator(caller)?;
        let _changes = self.admin_changes.lock().await;
        let _user = self.user_locks.lock(id.uuid()).await;
        self.still_operator(caller).await?;
        let row = self.live_account(id.uuid()).await?.row;
        self.may_lose_admin(caller, &row, "user_id").await?;
        let now = self.now();
        self.repos
            .users
            .soft_delete(id.uuid(), now)
            .await
            .map_err(last_admin)?;
        self.credentials_revoked(id.uuid(), now).await?;
        self.record(
            meta,
            caller.actor(),
            "user.delete",
            ("user", &id),
            Outcome::Success,
            json!({}),
        )
        .await
    }

    /// [`crate::Accounts::delete_own_account`].
    pub(super) async fn delete_own_account(
        &self,
        who: &Principal,
        meta: &RequestMeta,
    ) -> Result<(), AuthError> {
        super::require_own_session(who)?;
        let id = who.user.id;
        let _changes = self.admin_changes.lock().await;
        let _user = self.user_locks.lock(id).await;
        let row = self.live_account(id).await?.row;
        let active_admin = row.role == Role::Admin && row.status == UserStatus::Active;
        if active_admin && self.repos.users.count_active_admins().await? <= 1 {
            return Err(invalid_change("user_id")
                .message("The last active admin cannot delete their account."));
        }
        let now = self.now();
        self.repos
            .users
            .soft_delete(id, now)
            .await
            .map_err(|e| match e {
                RepoError::Conflict("last_admin") => invalid_change("user_id")
                    .message("The last active admin cannot delete their account."),
                other => other.into(),
            })?;
        self.credentials_revoked(id, now).await?;
        self.record(
            meta,
            Actor::User(id),
            "user.delete",
            ("user", &UserId::from_uuid(id)),
            Outcome::Success,
            json!({"self_service": true}),
        )
        .await
    }

    pub(super) async fn revoke_sessions(
        &self,
        caller: &Caller,
        id: UserId,
        meta: &RequestMeta,
    ) -> Result<u64, AuthError> {
        self.require_operator(caller)?;
        let _user = self.user_locks.lock(id.uuid()).await;
        self.account(id.uuid()).await?;
        let now = self.now();
        let sessions = &self.repos.sessions;
        let revoked = sessions
            .revoke_all_for_user(id.uuid(), None, RevokeReason::Admin, now)
            .await?;
        self.credentials_revoked(id.uuid(), now).await?;
        self.record(
            meta,
            caller.actor(),
            "user.sessions_revoked",
            ("user", &id),
            Outcome::Success,
            json!({"revoked": revoked}),
        )
        .await?;
        Ok(revoked)
    }

    pub(super) async fn send_password_reset(
        &self,
        caller: &Caller,
        id: UserId,
        meta: &RequestMeta,
    ) -> Result<(), AuthError> {
        self.require_operator(caller)?;
        let row = optional(self.repos.users.get(id.uuid()).await)?;
        let row = row
            .filter(|r| r.deleted_at.is_none())
            .ok_or(ErrorCode::NotFound)?;
        if row.status != UserStatus::Active {
            // The link would not work.
            return Err(invalid_change("user_id"));
        }
        self.mail_reset_to(&row).await?;
        self.record(
            meta,
            caller.actor(),
            "user.password_reset",
            ("user", &id),
            Outcome::Success,
            json!({"step": "link_sent"}),
        )
        .await
    }
}
