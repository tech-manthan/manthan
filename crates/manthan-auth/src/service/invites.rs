//! Invites and waitlist decisions (api.md `/v1/me/invites`, `/admin/invites`, `/admin/waitlist`).

use std::time::Duration;

use manthan_config::duration::parse_duration;
use manthan_db::{
    InviteRow, InviteSource, NewInvite, Outcome, PageReq, PlanRow, RepoError, WaitlistDecision,
    WaitlistRow,
};
use manthan_flags::{EvalContext, FlagsExt as _, WhoCanInvite};
use manthan_protocol::error::ErrorCode;
use manthan_protocol::ids::{InviteId, UserId, WaitlistId};
use manthan_protocol::manthan::Role;
use manthan_protocol::manthan::admin::{WaitlistDecisionRequest, WaitlistEntry};
use manthan_protocol::manthan::me::{CreateInviteRequest, CreatedInvite, Invite};
use manthan_protocol::time::UnixMillis;
use serde_json::json;
use uuid::Uuid;

use super::{Inner, optional, require_own_session, require_session};
use crate::secrets::{INVITE_PREFIX, new_invite_code, sha256_hex};
use crate::text::{Email, free_text};
use crate::{AuthError, Caller, Principal, RequestMeta};

const MAX_NOTE: usize = 500;
/// The column's CHECK.
const MAX_USES: u32 = i32::MAX.unsigned_abs();

/// The wire form of an invite. `plan` is the name of `row.plan_id`. The code is not in the row.
pub fn invite_view(row: &InviteRow, plan: &str, now: UnixMillis) -> Invite {
    Invite {
        id: InviteId::from_uuid(row.id),
        object: "invite".to_owned(),
        code_hint: row.code_hint.clone(),
        role: row.role,
        plan: plan.to_owned(),
        max_uses: row.max_uses,
        uses_count: row.uses_count,
        email: row.email_lock.clone(),
        note: row.note.clone(),
        source: row.source.as_str().to_owned(),
        created_by: row.created_by.map(UserId::from_uuid),
        created_at: row.created_at.as_secs(),
        expires_at: row.expires_at.as_secs(),
        revoked_at: row.revoked_at.map(UnixMillis::as_secs),
        status: row.status(now),
    }
}

/// The wire form of a waitlist entry.
pub fn waitlist_view(row: &WaitlistRow) -> WaitlistEntry {
    WaitlistEntry {
        id: WaitlistId::from_uuid(row.id),
        object: "waitlist_entry".to_owned(),
        email: row.email.clone(),
        display_name: row.display_name.clone(),
        message: row.message.clone(),
        status: row.status,
        created_at: row.created_at.as_secs(),
        decided_at: row.decided_at.map(UnixMillis::as_secs),
        decided_by: row.decided_by.map(UserId::from_uuid),
        decision_note: row.decision_note.clone(),
        invite_id: row.invite_id.map(InviteId::from_uuid),
    }
}

fn invalid(param: &'static str) -> AuthError {
    AuthError::new(ErrorCode::InvalidBody).param(param)
}

/// What an invite will grant, before it has a code.
struct Draft {
    role: Role,
    plan: PlanRow,
    max_uses: u32,
    email_lock: Option<String>,
    note: String,
    source: InviteSource,
    lifetime: Duration,
}

impl Inner {
    fn invites_enabled(&self) -> Result<(), AuthError> {
        if self.flags.auth_invites_enabled(&EvalContext::default()) {
            Ok(())
        } else {
            Err(ErrorCode::InvitesDisabled.into())
        }
    }

    /// The rule of `/v1/me/invites`: admins always, members by flag, and always a verified email.
    fn may_invite(&self, who: &Principal) -> Result<(), AuthError> {
        require_session(who)?;
        let allowed = self
            .flags
            .auth_invites_who_can_invite(&EvalContext::default());
        if who.user.role != Role::Admin {
            self.invites_enabled()?;
            if allowed != WhoCanInvite::Members {
                return Err(ErrorCode::InvitesDisabled.into());
            }
        }
        if !who.user.email_verified {
            return Err(ErrorCode::EmailNotVerified.into());
        }
        Ok(())
    }

    fn invite_lifetime(&self, requested: Option<&str>) -> Result<Duration, AuthError> {
        let cx = EvalContext::default();
        let max = self.flags.auth_invites_max_expiry(&cx);
        let Some(text) = requested else {
            return Ok(self.flags.auth_invites_default_expiry(&cx).min(max));
        };
        let lifetime = parse_duration(text).ok();
        lifetime
            .filter(|l| !l.is_zero() && *l <= max)
            .ok_or_else(|| invalid("expires_in"))
    }

    /// The plan that an admin named, or the one that a flag names.
    pub(super) async fn chosen_plan(&self, named: Option<&str>) -> Result<PlanRow, AuthError> {
        if let Some(name) = named {
            let plan = optional(self.repos.plans.get_by_name(name).await)?;
            return plan.ok_or_else(|| invalid("plan"));
        }
        let name = self.flags.plans_invited(&EvalContext::default());
        self.flagged_plan("plans.invited", &name).await
    }

    /// The row, the code and the link. The code exists nowhere else.
    fn new_invite(&self, draft: &Draft, by: Option<Uuid>) -> (NewInvite, String, String) {
        let code = new_invite_code().into_inner();
        let random = &code[INVITE_PREFIX.len()..];
        let now = self.now();
        let new = NewInvite {
            id: Uuid::now_v7(),
            code_hash: sha256_hex(&code),
            code_hint: random[..4].to_owned(),
            created_by: by,
            role: draft.role,
            plan_id: draft.plan.id,
            max_uses: draft.max_uses,
            email_lock: draft.email_lock.clone(),
            note: draft.note.clone(),
            source: draft.source,
            created_at: now,
            expires_at: now.saturating_add(draft.lifetime),
        };
        let url = self.link(&format!("/signup#invite={code}"));
        (new, code, url)
    }

    pub(super) async fn create_invite(
        &self,
        caller: &Caller,
        req: CreateInviteRequest,
        meta: &RequestMeta,
    ) -> Result<CreatedInvite, AuthError> {
        let mut member = None;
        let source = match caller {
            Caller::User(who) => {
                require_own_session(who)?;
                self.may_invite(who)?;
                if who.user.role == Role::Admin {
                    InviteSource::Admin
                } else {
                    member = Some(who);
                    InviteSource::Member
                }
            }
            Caller::Cli | Caller::System => InviteSource::Cli,
        };
        self.invites_enabled()?;
        // Whatever a member asks for, they cannot grant more than membership (T-SIGN-04).
        let (role, plan) = if member.is_some() {
            (Role::Member, self.chosen_plan(None).await?)
        } else {
            let plan = self.chosen_plan(req.plan.as_deref()).await?;
            (req.role.unwrap_or(Role::Member), plan)
        };
        let email = req.email.as_deref().map(Email::parse).transpose()?;
        let max_uses = req.max_uses.unwrap_or(1);
        if role == Role::Admin && email.is_none() {
            return Err(invalid("email"));
        }
        if !(1..=MAX_USES).contains(&max_uses) || (role == Role::Admin && max_uses != 1) {
            return Err(invalid("max_uses"));
        }
        let draft = Draft {
            role,
            plan,
            max_uses,
            email_lock: email.as_ref().map(|e| e.normalized.clone()),
            note: free_text(req.note.as_deref().unwrap_or_default(), MAX_NOTE, "note")?,
            source,
            lifetime: self.invite_lifetime(req.expires_in.as_deref())?,
        };

        let by = caller.actor().user_id();
        let _user = match by {
            Some(id) => Some(self.user_locks.lock(id).await),
            None => None,
        };
        if let Caller::User(who) = caller {
            let account = self.still_valid(who).await?;
            if account.row.role != who.user.role {
                return Err(ErrorCode::AdminRequired.into());
            }
            let limit = self.flags.auth_invites_max_per_user(&account.context());
            let invites = &self.repos.invites;
            if member.is_some()
                && invites
                    .count_active_by_creator(who.user.id, self.now())
                    .await?
                    >= u64::from(limit)
            {
                return Err(ErrorCode::InviteLimitReached.into());
            }
            // One member invite must not admit any number of people (request 45).
            let most = self.flags.auth_invites_member_max_uses(&account.context());
            if member.is_some() && draft.max_uses > most {
                return Err(invalid("max_uses"));
            }
        }
        let (new, code, url) = self.new_invite(&draft, by);
        let row = self.repos.invites.create(new).await?;
        self.invite_created(caller, &row, &draft.plan.name, meta)
            .await?;
        // Members pass the link on themselves: they cannot make the server write to strangers.
        if let Some(email) = email.filter(|_| member.is_none()) {
            self.outbox.send(self.letters().invite(&email.shown, &url));
        }
        Ok(CreatedInvite {
            invite: invite_view(&row, &draft.plan.name, row.created_at),
            code,
            url,
        })
    }

    async fn invite_created(
        &self,
        caller: &Caller,
        row: &InviteRow,
        plan: &str,
        meta: &RequestMeta,
    ) -> Result<(), AuthError> {
        self.record(
            meta,
            caller.actor(),
            "invite.create",
            ("invite", &InviteId::from_uuid(row.id)),
            Outcome::Success,
            json!({
                "role": row.role,
                "plan": plan,
                "max_uses": row.max_uses,
                "email_locked": row.email_lock.is_some(),
                "source": row.source,
            }),
        )
        .await
    }

    pub(super) async fn revoke_invite(
        &self,
        caller: &Caller,
        creator: Option<UserId>,
        id: InviteId,
        meta: &RequestMeta,
    ) -> Result<(), AuthError> {
        match (caller, creator) {
            (Caller::User(who), Some(creator)) if who.user.id == creator.uuid() => {
                self.may_invite(who)?;
            }
            _ => self.require_operator(caller)?,
        }
        let creator = creator.map(|c| c.uuid());
        let invites = &self.repos.invites;
        invites.revoke(id.uuid(), creator, self.now()).await?;
        self.record(
            meta,
            caller.actor(),
            "invite.revoke",
            ("invite", &id),
            Outcome::Success,
            json!({}),
        )
        .await
    }

    /// The repository lists but has no `get`. Pages start below a cursor, so the first row below
    /// `id + 1` is the entry, if it exists.
    async fn waitlist_entry(&self, id: WaitlistId) -> Result<WaitlistRow, AuthError> {
        let next = Uuid::from_u128(id.uuid().as_u128().saturating_add(1));
        let page = PageReq {
            limit: 1,
            after: Some(next),
        };
        let found = self.repos.waitlist.list(None, page).await?.items.pop();
        found
            .filter(|row| row.id == id.uuid())
            .ok_or_else(|| ErrorCode::NotFound.into())
    }

    pub(super) async fn approve_waitlist(
        &self,
        caller: &Caller,
        id: WaitlistId,
        req: WaitlistDecisionRequest,
        meta: &RequestMeta,
    ) -> Result<WaitlistEntry, AuthError> {
        self.require_operator(caller)?;
        self.invites_enabled()?;
        let entry = self.waitlist_entry(id).await?;
        let plan = if req.plan.is_some() {
            self.chosen_plan(req.plan.as_deref()).await?
        } else {
            let name = self.flags.plans_open_signup(&EvalContext::default());
            self.flagged_plan("plans.open_signup", &name).await?
        };
        let note = free_text(req.note.as_deref().unwrap_or_default(), MAX_NOTE, "note")?;
        let draft = Draft {
            role: req.role.unwrap_or(Role::Member),
            plan,
            max_uses: 1,
            email_lock: Some(entry.email_normalized),
            note: String::new(),
            source: InviteSource::Waitlist,
            lifetime: self.invite_lifetime(req.expires_in.as_deref())?,
        };
        let by = caller.actor().user_id();
        let (invite, _, url) = self.new_invite(&draft, by);
        let invite_id = InviteId::from_uuid(invite.id);
        let decision = WaitlistDecision::Approve { by, note, invite };
        let row = self.decide(id, decision).await?;
        self.outbox
            .send(self.letters().waitlist_approved(&row.email, &url));
        self.record(
            meta,
            caller.actor(),
            "waitlist.approve",
            ("waitlist", &id),
            Outcome::Success,
            json!({"invite_id": invite_id, "role": draft.role, "plan": draft.plan.name}),
        )
        .await?;
        Ok(waitlist_view(&row))
    }

    pub(super) async fn deny_waitlist(
        &self,
        caller: &Caller,
        id: WaitlistId,
        req: WaitlistDecisionRequest,
        meta: &RequestMeta,
    ) -> Result<WaitlistEntry, AuthError> {
        self.require_operator(caller)?;
        let note = free_text(req.note.as_deref().unwrap_or_default(), MAX_NOTE, "note")?;
        let by = caller.actor().user_id();
        let decision = WaitlistDecision::Deny { by, note };
        let row = self.decide(id, decision).await?;
        self.record(
            meta,
            caller.actor(),
            "waitlist.deny",
            ("waitlist", &id),
            Outcome::Success,
            json!({}),
        )
        .await?;
        Ok(waitlist_view(&row))
    }

    async fn decide(
        &self,
        id: WaitlistId,
        decision: WaitlistDecision,
    ) -> Result<WaitlistRow, AuthError> {
        let decided = self.repos.waitlist.decide(id.uuid(), decision, self.now());
        match decided.await {
            Err(RepoError::Conflict("decided")) => Err(ErrorCode::AlreadyDecided.into()),
            other => Ok(other?),
        }
    }
}
