//! What every repository implementation must do. `super::suite!` runs each function on all targets.

#![allow(clippy::wildcard_imports)]

use manthan_protocol::manthan::admin::{BackendKind, LoadMode, WaitlistStatus};
use manthan_protocol::manthan::flags::RuleMatch;
use manthan_protocol::manthan::me::InviteStatus;
use manthan_protocol::manthan::{ApiKeyScope, Priority, Role, SignupSource, UserStatus};
use manthan_protocol::time::UnixMillis;
use pretty_assertions::assert_eq;
use serde_json::Value;
use uuid::Uuid;

use crate::testing::{PLAN_ADMIN, PLAN_FREE, PLAN_MEMBER};
use crate::{repo::*, rows::*};

type Result<T> = std::result::Result<T, RepoError>;

pub const T0: UnixMillis = UnixMillis(1_800_000_000_000);
pub const FIRST: PageReq = PageReq {
    limit: 10,
    after: None,
};

pub const NO_GUARD: ApiKeyGuard = ApiKeyGuard {
    session_family: None,
    max_active: None,
};

pub fn at(ms: i64) -> UnixMillis {
    UnixMillis(T0.0 + ms)
}

pub fn hash(n: u32) -> String {
    format!("{n:064x}")
}

pub fn conflict<T>(what: &'static str) -> Result<T> {
    Err(RepoError::Conflict(what))
}

pub fn new_user(email: &str) -> NewUser {
    NewUser {
        id: Uuid::now_v7(),
        email: email.to_owned(),
        email_normalized: email.to_owned(),
        display_name: "U".to_owned(),
        role: Role::Member,
        plan_id: PLAN_MEMBER,
        signup_source: SignupSource::Invite,
        invited_by: None,
        email_verified_at: None,
        created_at: T0,
    }
}

pub async fn user(r: &Repos, email: &str) -> Uuid {
    let row = r
        .users
        .create(new_user(email), Some("phc".to_owned()), None);
    row.await.unwrap().id
}

pub fn new_invite(n: u32, max_uses: u32) -> NewInvite {
    NewInvite {
        id: Uuid::now_v7(),
        code_hash: hash(n),
        code_hint: "abcd".to_owned(),
        created_by: None,
        role: Role::Member,
        plan_id: PLAN_MEMBER,
        max_uses,
        email_lock: None,
        note: String::new(),
        source: InviteSource::Admin,
        created_at: T0,
        expires_at: at(1000),
    }
}

pub fn redeem(invite_id: Uuid) -> RedeemInvite {
    RedeemInvite {
        invite_id,
        redemption_id: Uuid::now_v7(),
        ip: "192.0.2.1".to_owned(),
    }
}

pub fn new_session(user_id: Uuid, n: u32) -> NewSession {
    let id = Uuid::now_v7();
    NewSession {
        id,
        family_id: id,
        user_id,
        token_hash: hash(n),
        parent_id: None,
        client_kind: ClientKind::Device,
        user_agent: "ua".to_owned(),
        ip: "192.0.2.1".to_owned(),
        auth_time: T0,
        created_at: T0,
        expires_at: at(1000),
        family_expires_at: at(9000),
    }
}

pub fn new_key(user_id: Uuid, n: u32) -> NewApiKey {
    NewApiKey {
        org_id: None,
        id: Uuid::now_v7(),
        user_id,
        name: "k".to_owned(),
        prefix: format!("{n:012}"),
        key_hash: hash(n),
        scopes: vec![ApiKeyScope::Inference],
        priority: Priority::Interactive,
        created_at: T0,
        expires_at: None,
    }
}

pub fn new_model(name: &str) -> NewModel {
    NewModel {
        id: Uuid::now_v7(),
        name: name.to_owned(),
        display_name: name.to_owned(),
        source: ModelSource::Admin,
        backend: BackendKind::Mock,
        capabilities: vec!["chat".to_owned()],
        path: None,
        sha256: None,
        mmproj_path: None,
        mmproj_sha256: None,
        url: None,
        settings: ModelSettings::default(),
        ctx_size: 4096,
        max_context: 4096,
        max_output_tokens: 1024,
        load_mode: LoadMode::OnDemand,
        idle_unload_ms: 0,
        memory_estimate_mb: 0,
        allowed_plans: vec!["*".to_owned()],
        enabled: true,
        owned_by: "manthan".to_owned(),
        created_at: T0,
    }
}

pub fn new_device(n: u32) -> NewDeviceCode {
    NewDeviceCode {
        id: Uuid::now_v7(),
        device_code_hash: hash(n),
        user_code: "WDJBMJHT".to_owned(),
        client_id: "cli".to_owned(),
        scopes: vec![],
        interval_secs: 5,
        ip: "192.0.2.1".to_owned(),
        created_at: T0,
        expires_at: at(1000),
    }
}

pub fn new_usage(user_id: Uuid, at: UnixMillis) -> NewUsageEvent {
    NewUsageEvent {
        org_id: None,
        team_id: None,
        id: Uuid::now_v7(),
        request_id: manthan_protocol::ids::RequestId::new_v7(),
        user_id,
        api_key_id: None,
        model_id: None,
        model_name: "m".to_owned(),
        requested_model: "m".to_owned(),
        endpoint: UsageEndpoint::Chat,
        stream: false,
        priority: Priority::Interactive,
        status: UsageStatus::Ok,
        error_code: None,
        prompt_tokens: u32::MAX,
        completion_tokens: 1,
        cached_tokens: 0,
        queue_ms: 0,
        ttft_ms: None,
        duration_ms: 1,
        created_at: at,
    }
}

pub async fn user_create_redeems_the_invite_or_changes_nothing(r: Repos) {
    let invite = r.invites.create(new_invite(1, 1)).await.unwrap();
    let a = r
        .users
        .create(new_user("a@x"), None, Some(redeem(invite.id)));
    let a = a.await.unwrap();
    assert_eq!(r.invites.get(invite.id).await.unwrap().uses_count, 1);
    assert_eq!(
        r.invites.redemptions(invite.id).await.unwrap()[0].user_id,
        a.id
    );

    let second = r
        .users
        .create(new_user("b@x"), None, Some(redeem(invite.id)));
    assert_eq!(second.await, conflict("invite"));
    assert_eq!(r.users.get_by_email("b@x").await, Err(RepoError::NotFound));

    let expired = r.invites.create(new_invite(2, 5)).await.unwrap();
    let late = NewUser {
        created_at: at(1000),
        ..new_user("c@x")
    };
    let late = r.users.create(late, None, Some(redeem(expired.id)));
    assert_eq!(late.await, conflict("invite"));
}

pub async fn invite_spend_counts_a_use_without_a_redemption(r: Repos) {
    let invite = r.invites.create(new_invite(1, 1)).await.unwrap();
    r.invites.spend(invite.id, at(1)).await.unwrap();
    let row = r.invites.get(invite.id).await.unwrap();
    assert_eq!(row.uses_count, 1);
    assert_eq!(r.invites.redemptions(invite.id).await.unwrap().len(), 0);
    assert_eq!(r.invites.spend(invite.id, at(2)).await, conflict("invite"));

    let expired = r.invites.create(new_invite(2, 5)).await.unwrap();
    assert_eq!(
        r.invites.spend(expired.id, at(1000)).await,
        conflict("invite")
    );
    let revoked = r.invites.create(new_invite(3, 5)).await.unwrap();
    r.invites.revoke(revoked.id, None, at(1)).await.unwrap();
    assert_eq!(r.invites.spend(revoked.id, at(2)).await, conflict("invite"));
}

pub async fn email_is_unique_until_the_user_is_deleted(r: Repos) {
    let id = user(&r, "a@x").await;
    let again = r.users.create(new_user("a@x"), None, None).await;
    assert_eq!(again, conflict("email"));
    r.users.soft_delete(id, at(1)).await.unwrap();
    assert_eq!(
        r.users.soft_delete(id, at(2)).await,
        Err(RepoError::NotFound)
    );
    assert!(r.users.get(id).await.unwrap().deleted_at.is_some());
    assert_ne!(user(&r, "a@x").await, id);
}

pub async fn credentials_of_deleted_or_disabled_user_do_not_resolve(r: Repos) {
    let id = user(&r, "a@x").await;
    r.sessions.create(new_session(id, 1), None).await.unwrap();
    r.api_keys.create(new_key(id, 1), NO_GUARD).await.unwrap();
    let token = NewEmailToken {
        id: Uuid::now_v7(),
        user_id: id,
        purpose: EmailTokenPurpose::PasswordReset,
        token_hash: hash(1),
        email: "a@x".to_owned(),
        created_at: T0,
        expires_at: at(1000),
    };
    r.email_tokens.issue(token).await.unwrap();
    let device = r.device_codes.create(new_device(1)).await.unwrap();
    let decided = r
        .device_codes
        .decide(device.id, id, true, None, at(1))
        .await;
    assert_eq!(decided.unwrap().status, DeviceStatus::Approved);

    let set = |status| {
        let patch = UserPatch {
            status: Some(status),
            ..UserPatch::default()
        };
        r.users.update(id, patch, at(2))
    };
    set(UserStatus::Disabled).await.unwrap();
    let purpose = EmailTokenPurpose::PasswordReset;
    let gone = RepoError::NotFound;
    assert_eq!(r.sessions.find_by_hash(&hash(1)).await.unwrap_err(), gone);
    let key = r.api_keys.find_by_prefix("000000000001").await;
    assert_eq!(key.unwrap_err(), gone);
    let token = r.email_tokens.consume(&hash(1), purpose, at(3)).await;
    assert_eq!(token.unwrap_err(), gone);
    assert_eq!(
        r.device_codes.consume(device.id, at(3)).await.unwrap_err(),
        gone
    );

    // The refused attempts consumed nothing.
    set(UserStatus::Active).await.unwrap();
    assert!(r.sessions.find_by_hash(&hash(1)).await.is_ok());
    assert!(r.device_codes.consume(device.id, at(4)).await.is_ok());
    let again = r.device_codes.consume(device.id, at(5)).await;
    assert_eq!(again, conflict("consumed"));
    let used = r.email_tokens.consume(&hash(1), purpose, at(4)).await;
    assert_eq!(used.unwrap().used_at, Some(at(4)));
    let again = r.email_tokens.consume(&hash(1), purpose, at(5)).await;
    assert_eq!(again, Err(RepoError::NotFound));
}

pub async fn rotate_allows_one_child_and_copies_the_family_facts(r: Repos) {
    let id = user(&r, "a@x").await;
    let root = r.sessions.create(new_session(id, 1), None).await.unwrap();
    let child = |n| NewSession {
        family_id: root.id,
        client_kind: ClientKind::Browser,
        auth_time: at(500),
        family_expires_at: at(99_999),
        ..new_session(id, n)
    };
    let next = r.sessions.rotate(root.id, child(2), at(5)).await.unwrap();
    assert_eq!(next.parent_id, Some(root.id));
    assert_eq!(next.client_kind, root.client_kind);
    assert_eq!(next.auth_time, root.auth_time);
    assert_eq!(next.family_expires_at, root.family_expires_at);
    let replay = r.sessions.rotate(root.id, child(3), at(6)).await;
    assert_eq!(replay, conflict("reused"));
    // A child in another family breaks the composite foreign key, and nothing is rotated.
    let foreign = r.sessions.rotate(next.id, new_session(id, 4), at(6)).await;
    assert!(matches!(foreign, Err(RepoError::ForeignKey(_))));
    let next = r.sessions.find_by_hash(&hash(2)).await.unwrap();
    assert_eq!(next.rotated_at, None);

    let reason = RevokeReason::ReuseDetected;
    let revoked = r.sessions.revoke_family(root.id, reason, at(7)).await;
    assert_eq!(revoked, Ok(2));
    let families = r.sessions.revoked_families_since(at(7)).await;
    assert_eq!(families, Ok(vec![root.id]));
}

pub async fn change_password_keeps_one_family(r: Repos) {
    let id = user(&r, "a@x").await;
    let keep = r.sessions.create(new_session(id, 1), None).await.unwrap();
    r.sessions.create(new_session(id, 2), None).await.unwrap();
    r.api_keys.create(new_key(id, 1), NO_GUARD).await.unwrap();
    let change = |keys| {
        r.credentials
            .change_password(id, "new", Some(keep.id), keys, at(1))
    };
    change(false).await.unwrap();
    assert_eq!(r.api_keys.count_active(id, at(1)).await, Ok(1));
    change(true).await.unwrap();
    assert_eq!(r.api_keys.count_active(id, at(1)).await, Ok(0));
    let hash_now = r.credentials.get_password_hash(id).await.unwrap();
    assert_eq!(hash_now.as_deref(), Some("new"));
    let kept = r.sessions.find_by_hash(&hash(1)).await.unwrap();
    assert_eq!(kept.revoked_at, None);
    let other = r.sessions.find_by_hash(&hash(2)).await.unwrap();
    assert_eq!(other.revoked_reason, Some(RevokeReason::PasswordChanged));
}

pub async fn anonymise_user_keeps_usage_history(r: Repos) {
    let id = user(&r, "a@x").await;
    r.sessions.create(new_session(id, 1), None).await.unwrap();
    let key = r.api_keys.create(new_key(id, 1), NO_GUARD).await.unwrap();
    let event = NewUsageEvent {
        api_key_id: Some(key.id),
        ..new_usage(id, T0)
    };
    r.usage.insert_batch(vec![event]).await.unwrap();
    r.users.anonymise(id, at(1)).await.unwrap();
    let row = r.users.get(id).await.unwrap();
    assert_eq!(row.email, format!("deleted-{id}"));
    assert_eq!(row.deleted_at, Some(at(1)));
    assert_eq!(r.credentials.get_password_hash(id).await, Ok(None));
    assert_eq!(r.usage.totals_since(T0).await, Ok((1, 1 << 32)));
    let keys = r.api_keys.list_for_user(id, FIRST).await.unwrap();
    assert_eq!(keys.items, []);
}

pub async fn waitlist_decides_once_and_inserts_the_invite(r: Repos) {
    let entry = |email: &str| NewWaitlistEntry {
        id: Uuid::now_v7(),
        email: email.to_owned(),
        email_normalized: email.to_owned(),
        display_name: String::new(),
        message: String::new(),
        ip: String::new(),
        created_at: T0,
    };
    let row = r.waitlist.join(entry("a@x")).await.unwrap();
    assert_eq!(r.waitlist.join(entry("a@x")).await.unwrap().id, row.id);

    let approve = |invite| WaitlistDecision::Approve {
        by: None,
        note: "ok".to_owned(),
        invite,
    };
    // A refused invite leaves the entry pending.
    let admin = NewInvite {
        role: Role::Admin,
        ..new_invite(1, 1)
    };
    let refused = r.waitlist.decide(row.id, approve(admin), at(1)).await;
    assert!(matches!(refused, Err(RepoError::Constraint(_))));

    let invite = new_invite(1, 1);
    let invite_id = invite.id;
    let done = r.waitlist.decide(row.id, approve(invite), at(1)).await;
    assert_eq!(done.unwrap().invite_id, Some(invite_id));
    assert!(r.invites.get(invite_id).await.is_ok());
    let deny = WaitlistDecision::Deny {
        by: None,
        note: String::new(),
    };
    let again = r.waitlist.decide(row.id, deny, at(2)).await;
    assert_eq!(again, conflict("decided"));
    // Only pending entries are unique per email.
    assert_ne!(r.waitlist.join(entry("a@x")).await.unwrap().id, row.id);
}

pub async fn email_tokens_are_single_use_and_superseded(r: Repos) {
    let id = user(&r, "a@x").await;
    let purpose = EmailTokenPurpose::VerifyEmail;
    for n in 1..=2 {
        let token = NewEmailToken {
            id: Uuid::now_v7(),
            user_id: id,
            purpose,
            token_hash: hash(n),
            email: "a@x".to_owned(),
            created_at: T0,
            expires_at: at(1000),
        };
        r.email_tokens.issue(token).await.unwrap();
    }
    let consume = |n, now| {
        let r = r.clone();
        async move { r.email_tokens.consume(&hash(n), purpose, now).await }
    };
    assert_eq!(consume(1, at(1)).await, Err(RepoError::NotFound));
    assert_eq!(consume(2, at(1000)).await, Err(RepoError::NotFound));
    assert!(consume(2, at(1)).await.is_ok());
}

pub async fn device_codes_move_through_their_states(r: Repos) {
    let id = user(&r, "a@x").await;
    let codes = &r.device_codes;
    let code = codes.create(new_device(1)).await.unwrap();
    assert_eq!(codes.create(new_device(2)).await, conflict("user_code"));
    assert_eq!(codes.count_pending_for_ip("192.0.2.1", T0).await, Ok(1));
    assert_eq!(codes.consume(code.id, at(1)).await, conflict("consumed"));
    codes.decide(code.id, id, false, None, at(1)).await.unwrap();
    let again = codes.decide(code.id, id, true, None, at(2)).await;
    assert_eq!(again, conflict("decided"));
    // The user code is free again once the first is decided.
    let second = codes.create(new_device(2)).await.unwrap();
    assert_eq!(codes.expire_before(at(1000)).await, Ok(1));
    let late = codes.decide(second.id, id, true, None, at(1000)).await;
    assert_eq!(late, conflict("decided"));
}

pub async fn models_and_aliases_share_one_namespace(r: Repos) {
    let m = r.models.create(new_model("big")).await.unwrap();
    r.models.set_alias("fast", m.id, T0).await.unwrap();
    assert_eq!(r.models.create(new_model("big")).await, conflict("name"));
    assert_eq!(r.models.create(new_model("fast")).await, conflict("alias"));
    assert_eq!(r.models.set_alias("big", m.id, T0).await, conflict("name"));
    r.models.soft_delete(m.id, at(1)).await.unwrap();
    assert_eq!(r.models.list_aliases().await, Ok(vec![]));
    r.models.create(new_model("fast")).await.unwrap();
}

pub async fn sync_config_upserts_by_name_and_drops_missing_models(r: Repos) {
    let alias = |a: &str, m: &str| (a.to_owned(), m.to_owned());
    let admin = r.models.create(new_model("admin-made")).await.unwrap();
    let first = r.models.sync_config(
        vec![new_model("a"), new_model("b")],
        vec![alias("x", "a"), alias("y", "b")],
        at(1),
    );
    first.await.unwrap();
    let id_of = |rows: &[ModelRow], name: &str| rows.iter().find(|m| m.name == name).map(|m| m.id);
    let before = r.models.list(false).await.unwrap();
    let second = r
        .models
        .sync_config(vec![new_model("a")], vec![alias("z", "a")], at(2));
    second.await.unwrap();
    let after = r.models.list(false).await.unwrap();
    assert_eq!(after.len(), 2);
    assert_eq!(id_of(&after, "a"), id_of(&before, "a"));
    assert_eq!(id_of(&after, "admin-made"), Some(admin.id));
    let aliases = r.models.list_aliases().await.unwrap();
    assert_eq!(aliases.len(), 1);
    assert_eq!(aliases[0].alias, "z");
    let bad = r
        .models
        .sync_config(vec![], vec![alias("q", "nope")], at(3));
    assert_eq!(bad.await, Err(RepoError::NotFound));
    assert_eq!(r.models.list(false).await.unwrap().len(), 2);
}

pub async fn config_names_win_over_admin_aliases(r: Repos) {
    let alias = |a: &str, m: &str| (a.to_owned(), m.to_owned());
    let admin = r.models.create(new_model("made")).await.unwrap().id;
    for name in ["m", "a", "kept"] {
        r.models.set_alias(name, admin, T0).await.unwrap();
    }
    r.models
        .sync_config(vec![new_model("m")], vec![alias("a", "m")], at(1))
        .await
        .unwrap();
    let aliases = || async {
        let mut rows = r.models.list_aliases().await.unwrap();
        rows.sort_by(|a, b| a.alias.cmp(&b.alias));
        rows.into_iter()
            .map(|a| (a.alias, a.model_id == admin, a.source))
            .collect::<Vec<_>>()
    };
    let expected = [
        ("a".to_owned(), false, ModelSource::Config),
        ("kept".to_owned(), true, ModelSource::Admin),
    ];
    assert_eq!(aliases().await, expected);

    // The other way round nothing is taken away from the admin, and nothing else changes.
    let clash = r
        .models
        .sync_config(vec![new_model("n")], vec![alias("made", "n")], at(2))
        .await;
    assert_eq!(clash, Err(RepoError::AliasIsModel("made".to_owned())));
    assert!(clash.unwrap_err().to_string().contains("`made`"));
    assert_eq!(aliases().await, expected);
}

pub async fn plans_are_seeded_and_protected(r: Repos) {
    assert_eq!(r.plans.get_by_name("admin").await.unwrap().id, PLAN_ADMIN);
    let builtin = r.plans.soft_delete(PLAN_FREE, T0).await;
    assert_eq!(builtin, conflict("builtin"));
    let new = NewPlan {
        tokens_per_month: 0,
        id: Uuid::now_v7(),
        name: "pro".to_owned(),
        display_name: "Pro".to_owned(),
        description: String::new(),
        rpm: 1,
        tokens_per_day: 1,
        concurrent_streams: 1,
        max_context: 1,
        max_output_tokens: 1,
        allowed_models: vec![],
        priority_max: Priority::Batch,
        created_at: T0,
    };
    let plan = r.plans.create(new.clone()).await.unwrap();
    let twin = NewPlan {
        id: Uuid::now_v7(),
        ..new
    };
    assert_eq!(r.plans.create(twin).await, conflict("name"));
    let on_plan = NewUser {
        plan_id: plan.id,
        ..new_user("a@x")
    };
    let member = r.users.create(on_plan, None, None).await.unwrap();
    assert_eq!(r.plans.soft_delete(plan.id, T0).await, conflict("in_use"));
    r.users.soft_delete(member.id, T0).await.unwrap();
    r.plans.soft_delete(plan.id, T0).await.unwrap();
}

pub async fn pages_are_newest_first_and_prefixes_unique(r: Repos) {
    let id = user(&r, "a@x").await;
    let mut ids = vec![];
    for n in 1..=3 {
        ids.push(
            r.api_keys
                .create(new_key(id, n), NO_GUARD)
                .await
                .unwrap()
                .id,
        );
    }
    let dup = NewApiKey {
        key_hash: hash(4),
        ..new_key(id, 3)
    };
    assert_eq!(r.api_keys.create(dup, NO_GUARD).await, conflict("prefix"));
    ids.sort_unstable();
    let req = |after| PageReq { limit: 2, after };
    let first = r.api_keys.list_for_user(id, req(None)).await.unwrap();
    let got: Vec<Uuid> = first.items.iter().map(|k| k.id).collect();
    assert_eq!((got, first.has_more), (vec![ids[2], ids[1]], true));
    let rest = r.api_keys.list_for_user(id, req(Some(ids[1]))).await;
    let rest = rest.unwrap();
    assert_eq!((rest.items[0].id, rest.has_more), (ids[0], false));
    let foreign = r.api_keys.revoke(ids[0], Some(Uuid::nil()), T0).await;
    assert_eq!(foreign, Err(RepoError::NotFound));
}

pub async fn usage_aggregates_by_utc_day(r: Repos) {
    let id = user(&r, "a@x").await;
    let leap = UnixMillis(1_835_395_200_000); // 2028-02-29T00:00Z
    let events = vec![
        new_usage(id, UnixMillis(leap.0 - 1)),
        new_usage(id, leap),
        new_usage(id, UnixMillis(leap.0 + 86_400_000)),
    ];
    r.usage.insert_batch(events).await.unwrap();
    let q = UsageQuery {
        org_id: None,
        team_id: None,
        from: UnixMillis(0),
        to: UnixMillis(i64::MAX),
        group_by: UsageGroupBy::Day,
        user_id: None,
        model_name: None,
        status: None,
    };
    let days: Vec<String> = r
        .usage
        .aggregate(q)
        .await
        .unwrap()
        .into_iter()
        .map(|b| b.bucket)
        .collect();
    assert_eq!(days, ["2028-02-28", "2028-02-29", "2028-03-01"]);
    // One bad row fails the whole batch.
    let bad = vec![new_usage(id, T0), new_usage(Uuid::nil(), T0)];
    assert!(r.usage.insert_batch(bad).await.is_err());
    assert_eq!(r.usage.delete_before(leap).await, Ok(1));
}

pub async fn flag_overrides_return_the_previous_value(r: Repos) {
    let set = |v: Value| {
        let r = r.clone();
        async move { r.flags.set_override("k", &v, "", None, T0).await }
    };
    assert_eq!(set(1.into()).await, Ok(None));
    assert_eq!(set(2.into()).await, Ok(Some(1.into())));
    assert_eq!(r.flags.clear_override("k").await, Ok(Some(2.into())));
    assert_eq!(r.flags.clear_override("k").await, Ok(None));
}

fn join(email: &str) -> NewWaitlistEntry {
    NewWaitlistEntry {
        id: Uuid::now_v7(),
        email: email.to_uppercase(),
        email_normalized: email.to_owned(),
        display_name: "Asha".to_owned(),
        message: "hi, Asha here".to_owned(),
        ip: "192.0.2.1".to_owned(),
        created_at: T0,
    }
}

pub fn new_audit(actor: Actor, action: &str, at: UnixMillis) -> NewAuditRow {
    NewAuditRow {
        id: Uuid::now_v7(),
        occurred_at: at,
        actor,
        action: action.to_owned(),
        target_kind: "flag".to_owned(),
        target_id: "k".to_owned(),
        outcome: Outcome::Success,
        ip: "192.0.2.1".to_owned(),
        user_agent: "ua".to_owned(),
        request_id: "req_x".to_owned(),
        details: serde_json::json!({"old": 1, "new": [2]}),
    }
}

/// Erasure also covers the tables that know the person only by address.
pub async fn anonymise_leaves_no_address_anywhere(r: Repos) {
    let id = user(&r, "a@x").await;
    let other = user(&r, "b@x").await;
    let decided = r.waitlist.join(join("a@x")).await.unwrap().id;
    let invite = NewInvite {
        email_lock: Some("a@x".to_owned()),
        note: "for Asha".to_owned(),
        ..new_invite(1, 1)
    };
    let approve = WaitlistDecision::Approve {
        by: None,
        note: "Asha is fine".to_owned(),
        invite: invite.clone(),
    };
    r.waitlist.decide(decided, approve, at(1)).await.unwrap();
    let pending = r.waitlist.join(join("a@x")).await.unwrap().id;
    let kept = r.waitlist.join(join("b@x")).await.unwrap();
    let admin_invite = NewInvite {
        role: Role::Admin,
        ..NewInvite {
            email_lock: invite.email_lock.clone(),
            ..new_invite(2, 1)
        }
    };
    let admin_invite = r.invites.create(admin_invite).await.unwrap().id;
    let other_invite = NewInvite {
        email_lock: Some("b@x".to_owned()),
        ..new_invite(3, 1)
    };
    let other_invite = r.invites.create(other_invite).await.unwrap();
    for actor in [Actor::User(id), Actor::User(other)] {
        r.audit.insert(new_audit(actor, "x", T0)).await.unwrap();
    }

    r.users.anonymise(id, at(5)).await.unwrap();
    r.users.anonymise(id, at(6)).await.unwrap(); // again is harmless

    let entries = r.waitlist.list(None, FIRST).await.unwrap().items;
    assert_eq!(entries.len(), 3);
    for entry in &entries {
        if entry.id == kept.id {
            assert_eq!(*entry, kept);
            continue;
        }
        let alias = format!("deleted-{}", entry.id);
        assert_eq!((&entry.email, &entry.email_normalized), (&alias, &alias));
        let free_text = [
            &entry.display_name,
            &entry.message,
            &entry.ip,
            &entry.decision_note,
        ];
        assert_eq!(free_text, [""; 4]);
        let (status, decided_at) = if entry.id == pending {
            (WaitlistStatus::Denied, at(5))
        } else {
            (WaitlistStatus::Approved, at(1))
        };
        assert_eq!((entry.status, entry.decided_at), (status, Some(decided_at)));
    }
    for id in [invite.id, admin_invite] {
        let row = r.invites.get(id).await.unwrap();
        assert_eq!(row.email_lock, Some(format!("deleted-{id}")));
        assert_eq!((row.note.as_str(), row.revoked_at), ("", Some(at(5))));
    }
    assert_eq!(r.invites.get(other_invite.id).await, Ok(other_invite));
    let audit = r
        .audit
        .list(AuditQuery::default(), FIRST)
        .await
        .unwrap()
        .items;
    assert_eq!(audit.len(), 2);
    for row in audit {
        let mine = row.actor == Actor::User(id);
        let expected = if mine { ("", "") } else { ("192.0.2.1", "ua") };
        assert_eq!((row.ip.as_str(), row.user_agent.as_str()), expected);
    }
    // The address can be used again.
    user(&r, "a@x").await;
}

/// T-DATA-06.
pub async fn admin_user_search_with_sql_metacharacters_is_literal(r: Repos) {
    let mut new = new_user("odd@x");
    new.display_name = r"100%_\ 'Quote'".to_owned();
    r.users.create(new, None, None).await.unwrap();
    let mut new = new_user("plain@x");
    new.display_name = "Ünal Plain".to_owned();
    r.users.create(new, None, None).await.unwrap();
    for (q, hits) in [
        ("' OR 1=1 --", 0),
        ("%", 1),
        ("_", 1),
        (r"\", 1),
        ("'quote'", 1),
        ("PLAIN@", 1),
        ("plain", 1),
        ("Ünal", 1),
        ("@x", 2),
        ("", 2),
    ] {
        let filter = UserFilter {
            q: Some(q.to_owned()),
            ..UserFilter::default()
        };
        let found = r.users.list(filter, FIRST).await.unwrap();
        assert_eq!(found.items.len(), hits, "{q:?}");
    }
}

/// T-DATA-04.
pub async fn audit_retention_deletes_only_expired_entries(r: Repos) {
    const DAY: i64 = 86_400_000;
    for age in [29, 31, 400] {
        let row = new_audit(Actor::System, &format!("age.{age}"), at(-age * DAY));
        r.audit.insert(row).await.unwrap();
    }
    assert_eq!(r.audit.delete_before(at(-365 * DAY)).await, Ok(1));
    let left = r
        .audit
        .list(AuditQuery::default(), FIRST)
        .await
        .unwrap()
        .items;
    let left: Vec<&str> = left.iter().map(|a| a.action.as_str()).collect();
    assert_eq!(left, ["age.31", "age.29"]);
}

pub async fn audit_rows_round_trip_and_filter(r: Repos) {
    let (user, api_key_id) = (Uuid::now_v7(), Uuid::now_v7());
    let key = Actor::ApiKey {
        user_id: user,
        api_key_id,
    };
    let mut rows = vec![];
    for (n, actor) in [
        Actor::User(user),
        key,
        Actor::System,
        Actor::Cli,
        Actor::Anonymous,
    ]
    .into_iter()
    .enumerate()
    {
        let action = ["flag.a", "flag.b", "Flag.c", "flagged", "user.x"][n];
        let row = NewAuditRow {
            target_id: format!("t{n}"),
            ..new_audit(actor, action, at(i64::try_from(n).unwrap()))
        };
        r.audit.insert(row.clone()).await.unwrap();
        rows.insert(0, row);
    }
    let list = |q| {
        let r = r.clone();
        async move { r.audit.list(q, FIRST).await.unwrap().items }
    };
    assert_eq!(list(AuditQuery::default()).await, rows);
    let by_user = AuditQuery {
        actor_user_id: Some(user),
        ..AuditQuery::default()
    };
    assert_eq!(list(by_user).await, rows[3..]);
    let by_prefix = AuditQuery {
        action_prefix: Some("flag.".to_owned()),
        ..AuditQuery::default()
    };
    assert_eq!(list(by_prefix).await, rows[3..]);
    let by_target = AuditQuery {
        target_kind: Some("flag".to_owned()),
        target_id: Some("t2".to_owned()),
        from: Some(at(2)),
        to: Some(at(3)),
        ..AuditQuery::default()
    };
    assert_eq!(list(by_target).await, rows[2..3]);
    let bad = NewAuditRow {
        details: Value::Null,
        ..new_audit(Actor::System, "x", T0)
    };
    assert!(matches!(
        r.audit.insert(bad).await,
        Err(RepoError::Constraint(_))
    ));
}

/// Token and duration counters up to `u32::MAX` fit the columns on both engines.
pub async fn usage_batch_accepts_u32_max(r: Repos) {
    let id = user(&r, "a@x").await;
    let max = NewUsageEvent {
        completion_tokens: u32::MAX,
        cached_tokens: u32::MAX,
        queue_ms: u32::MAX,
        ttft_ms: Some(u32::MAX),
        duration_ms: u32::MAX,
        ..new_usage(id, T0)
    };
    let batch = vec![max.clone(), new_usage(id, at(-1))];
    r.usage.insert_batch(batch).await.unwrap();
    let totals = r.usage.tokens_since(id, T0).await.unwrap();
    assert_eq!(totals.total_tokens, 2 * u64::from(u32::MAX));
    let none = r.usage.tokens_since(Uuid::nil(), T0).await.unwrap();
    assert_eq!(none.total_tokens, 0);
    let events = r.usage.events(all_usage(), FIRST).await.unwrap();
    assert!(events.items.contains(&max));
}

fn all_usage() -> UsageQuery {
    UsageQuery {
        org_id: None,
        team_id: None,
        from: UnixMillis(0),
        to: UnixMillis(i64::MAX),
        group_by: UsageGroupBy::Model,
        user_id: None,
        model_name: None,
        status: None,
    }
}

pub async fn usage_events_round_trip_filter_and_group(r: Repos) {
    let (a, b) = (user(&r, "a@x").await, user(&r, "b@x").await);
    let key = r.api_keys.create(new_key(a, 1), NO_GUARD).await.unwrap().id;
    let model = r.models.create(new_model("m1")).await.unwrap().id;
    let full = NewUsageEvent {
        api_key_id: Some(key),
        model_id: Some(model),
        model_name: "m1".to_owned(),
        requested_model: "alias".to_owned(),
        endpoint: UsageEndpoint::Embeddings,
        stream: true,
        priority: Priority::Batch,
        status: UsageStatus::Rejected,
        error_code: Some(manthan_protocol::error::ErrorCode::InvalidBody),
        prompt_tokens: 3,
        ttft_ms: Some(9),
        ..new_usage(a, at(1))
    };
    let with_status = |status| NewUsageEvent {
        status,
        prompt_tokens: 10,
        ..new_usage(b, at(2))
    };
    let events = vec![
        full.clone(),
        with_status(UsageStatus::Error),
        with_status(UsageStatus::Cancelled),
    ];
    r.usage.insert_batch(events.clone()).await.unwrap();
    let one = PageReq {
        limit: 2,
        after: Some(events[1].id),
    };
    let page = r.usage.events(all_usage(), one).await.unwrap();
    assert_eq!((page.items, page.has_more), (vec![full.clone()], false));
    let only_rejected = UsageQuery {
        user_id: Some(a),
        model_name: Some("m1".to_owned()),
        status: Some(UsageStatus::Rejected),
        ..all_usage()
    };
    let page = r.usage.events(only_rejected, FIRST).await.unwrap();
    assert_eq!(page.items, [full]);

    let group = |group_by| {
        let r = r.clone();
        async move {
            let q = UsageQuery {
                group_by,
                ..all_usage()
            };
            r.usage.aggregate(q).await.unwrap()
        }
    };
    let names = |buckets: &[manthan_protocol::manthan::admin::UsageBucket]| -> Vec<String> {
        buckets.iter().map(|b| b.bucket.clone()).collect()
    };
    let models = group(UsageGroupBy::Model).await;
    assert_eq!(names(&models), ["m", "m1"]);
    let first = &models[0];
    assert_eq!(
        (first.requests, first.prompt_tokens, first.completion_tokens),
        (2, 20, 2)
    );
    assert_eq!((first.errors, first.cancelled, first.rejected), (1, 1, 0));
    assert_eq!(models[1].rejected, 1);
    let users = group(UsageGroupBy::User).await;
    assert_eq!(names(&users), [a.to_string(), b.to_string()]);
    let keys = group(UsageGroupBy::ApiKey).await;
    assert_eq!(names(&keys), [String::new(), key.to_string()]);
    // Day buckets keep to the half-open range.
    let q = UsageQuery {
        to: at(2),
        group_by: UsageGroupBy::Day,
        ..all_usage()
    };
    let days = r.usage.aggregate(q).await.unwrap();
    assert_eq!((days.len(), days[0].requests), (1, 1));
    assert_eq!(r.usage.totals_since(at(2)).await, Ok((2, 22)));
}

/// Soft-deleting a model removes its aliases, so no alias points to a deleted model.
pub async fn model_soft_delete_removes_aliases(r: Repos) {
    let model = r.models.create(new_model("m")).await.unwrap().id;
    let other = r.models.create(new_model("o")).await.unwrap().id;
    r.models.set_alias("x", model, T0).await.unwrap();
    let moved = r.models.set_alias("x", other, at(1)).await.unwrap();
    assert_eq!(
        (moved.model_id, moved.created_at, moved.updated_at),
        (other, T0, at(1))
    );
    r.models.set_alias("y", model, T0).await.unwrap();
    r.models.soft_delete(other, at(2)).await.unwrap();
    let left = r.models.list_aliases().await.unwrap();
    assert_eq!(
        left.iter().map(|a| a.alias.as_str()).collect::<Vec<_>>(),
        ["y"]
    );
    assert_eq!(
        r.models.set_alias("z", other, T0).await,
        Err(RepoError::NotFound)
    );
    assert_eq!(
        r.models.soft_delete(other, T0).await,
        Err(RepoError::NotFound)
    );
    assert_eq!(r.models.delete_alias("x").await, Err(RepoError::NotFound));
    r.models.delete_alias("y").await.unwrap();
    assert_eq!(r.models.list(false).await.unwrap().len(), 1);
    assert_eq!(r.models.list(true).await.unwrap().len(), 2);
}

pub async fn model_and_plan_patches_change_only_what_they_name(r: Repos) {
    let new = NewModel {
        path: Some("a.gguf".to_owned()),
        sha256: Some(hash(1)),
        mmproj_path: Some("p.gguf".to_owned()),
        mmproj_sha256: Some(hash(2)),
        url: Some("http://u".to_owned()),
        enabled: false,
        settings: ModelSettings {
            extra_args: vec!["--x".to_owned()],
            ..ModelSettings::default()
        },
        ..new_model("m")
    };
    let before = r.models.create(new.clone()).await.unwrap();
    assert_eq!(
        (&before.path, &before.url, before.enabled, &before.settings),
        (&new.path, &new.url, false, &new.settings)
    );
    let patch = ModelPatch {
        path: Some(Some("b.gguf".to_owned())),
        mmproj_path: Some(None),
        ctx_size: Some(99),
        ..ModelPatch::default()
    };
    let after = r.models.update(before.id, patch, at(1)).await.unwrap();
    let expected = ModelRow {
        path: Some("b.gguf".to_owned()),
        mmproj_path: None,
        ctx_size: 99,
        updated_at: at(1),
        ..before
    };
    assert_eq!(after, expected);
    assert_eq!(r.models.get(after.id).await, Ok(after));

    let before = r.plans.get(PLAN_FREE).await.unwrap();
    let patch = PlanPatch {
        rpm: Some(7),
        allowed_models: Some(vec!["m".to_owned()]),
        priority_max: Some(Priority::Batch),
        ..PlanPatch::default()
    };
    let after = r.plans.update(PLAN_FREE, patch, at(1)).await.unwrap();
    let expected = PlanRow {
        rpm: 7,
        allowed_models: vec!["m".to_owned()],
        priority_max: Priority::Batch,
        updated_at: at(1),
        ..before
    };
    assert_eq!(after, expected);
    let none = r.plans.update(Uuid::nil(), PlanPatch::default(), T0).await;
    assert_eq!(none, Err(RepoError::NotFound));
}

/// Rust normalizes; the database only compares bytes.
pub async fn email_normalization_is_engine_independent(r: Repos) {
    let new = NewUser {
        email: "ÅSA@x".to_owned(),
        ..new_user("åsa@x")
    };
    let id = r.users.create(new.clone(), None, None).await.unwrap().id;
    assert_eq!(r.users.get_by_email("åsa@x").await.unwrap().id, id);
    for other in ["ÅSA@x", "ÅSA@X", "asa@x", "a%@x", " åsa@x"] {
        let found = r.users.get_by_email(other).await;
        assert_eq!(found, Err(RepoError::NotFound), "{other:?}");
    }
    let twin = NewUser {
        id: Uuid::now_v7(),
        ..new
    };
    assert_eq!(r.users.create(twin, None, None).await, conflict("email"));
    let upper = r.users.create(new_user("B@x"), None, None).await;
    assert!(matches!(upper, Err(RepoError::Constraint(_))));
}

pub async fn user_counts_and_filters(r: Repos) {
    let (a, b) = (user(&r, "a@x").await, user(&r, "b@x").await);
    let c = user(&r, "c@x").await;
    r.users.touch_login(a, at(10)).await.unwrap();
    r.usage
        .insert_batch(vec![new_usage(b, at(10))])
        .await
        .unwrap();
    assert_eq!(r.users.counts(at(10)).await, Ok((3, 2)));
    assert_eq!(r.users.counts(at(11)).await, Ok((3, 0)));
    let patch = UserPatch {
        role: Some(Role::Admin),
        plan_id: Some(PLAN_ADMIN),
        email_verified_at: Some(Some(at(3))),
        ..UserPatch::default()
    };
    let admin = r.users.update(a, patch, at(4)).await.unwrap();
    assert_eq!(
        (admin.role, admin.email_verified_at, admin.updated_at),
        (Role::Admin, Some(at(3)), at(4))
    );
    assert_eq!(admin.display_name, "U");
    let unverify = UserPatch {
        email_verified_at: Some(None),
        ..UserPatch::default()
    };
    assert_eq!(
        r.users
            .update(a, unverify, at(5))
            .await
            .unwrap()
            .email_verified_at,
        None
    );
    assert_eq!(r.users.count_active_admins().await, Ok(1));
    assert_eq!(r.plans.count_users(PLAN_MEMBER).await, Ok(2));
    r.users.soft_delete(c, at(5)).await.unwrap();
    let list = |f| {
        let r = r.clone();
        async move {
            let page = r.users.list(f, FIRST).await.unwrap();
            page.items.iter().map(|u| u.id).collect::<Vec<_>>()
        }
    };
    let base = UserFilter::default;
    assert_eq!(list(base()).await, [b, a]);
    let deleted = UserFilter {
        include_deleted: true,
        ..base()
    };
    assert_eq!(list(deleted).await, [c, b, a]);
    let admins = UserFilter {
        role: Some(Role::Admin),
        status: Some(UserStatus::Active),
        plan_id: Some(PLAN_ADMIN),
        ..base()
    };
    assert_eq!(list(admins).await, [a]);
    let nobody = r.users.update(c, UserPatch::default(), T0).await;
    assert_eq!(nobody, Err(RepoError::NotFound));
    assert_eq!(
        r.users.touch_login(Uuid::nil(), T0).await,
        Err(RepoError::NotFound)
    );
    assert_eq!(
        r.users.anonymise(Uuid::nil(), T0).await,
        Err(RepoError::NotFound)
    );
    r.health.ping().await.unwrap();
}

pub async fn invites_list_by_derived_status(r: Repos) {
    let creator = user(&r, "a@x").await;
    let new = |n, max_uses, expires_at| NewInvite {
        created_by: Some(creator),
        expires_at,
        ..new_invite(n, max_uses)
    };
    let active = r.invites.create(new(1, 2, at(1000))).await.unwrap().id;
    let expired = r.invites.create(new(2, 2, at(5))).await.unwrap().id;
    let used = r.invites.create(new(3, 1, at(1000))).await.unwrap().id;
    let revoked = r.invites.create(new(4, 1, at(1000))).await.unwrap().id;
    let signup = r.users.create(new_user("b@x"), None, Some(redeem(used)));
    signup.await.unwrap();
    let foreign = r.invites.revoke(revoked, Some(Uuid::nil()), at(1)).await;
    assert_eq!(foreign, Err(RepoError::NotFound));
    r.invites
        .revoke(revoked, Some(creator), at(1))
        .await
        .unwrap();
    r.invites.revoke(revoked, None, at(2)).await.unwrap();
    assert_eq!(
        r.invites.get(revoked).await.unwrap().revoked_at,
        Some(at(1))
    );
    for (status, id) in [
        (InviteStatus::Active, active),
        (InviteStatus::Expired, expired),
        (InviteStatus::UsedUp, used),
        (InviteStatus::Revoked, revoked),
    ] {
        let filter = InviteFilter {
            status: Some(status),
            created_by: Some(creator),
            now: at(5),
        };
        let found = r.invites.list(filter, FIRST).await.unwrap().items;
        assert_eq!(
            found.iter().map(|i| i.id).collect::<Vec<_>>(),
            [id],
            "{status:?}"
        );
        assert_eq!(found[0].status(at(5)), status);
    }
    assert_eq!(
        r.invites.count_active_by_creator(creator, at(5)).await,
        Ok(1)
    );
    assert_eq!(r.invites.find_by_hash(&hash(1)).await.unwrap().id, active);
}

pub async fn key_use_is_recorded(r: Repos) {
    let id = user(&r, "a@x").await;
    let key = r
        .api_keys
        .create(new_key(id, 1), NO_GUARD)
        .await
        .unwrap()
        .id;
    let gone = Uuid::now_v7(); // deleted meanwhile: skipped, not an error
    let batch = vec![
        (key, at(1), "192.0.2.7".to_owned()),
        (gone, at(1), String::new()),
    ];
    r.api_keys.touch_last_used(batch).await.unwrap();
    let row = r.api_keys.find_by_prefix("000000000001").await.unwrap();
    assert_eq!(row.last_used_at, Some(at(1)));
    assert_eq!(row.last_used_ip.as_deref(), Some("192.0.2.7"));
    r.api_keys.revoke(key, Some(id), at(2)).await.unwrap();
    r.api_keys.revoke(key, None, at(3)).await.unwrap();
    let row = r.api_keys.find_by_prefix("000000000001").await.unwrap();
    assert_eq!(row.revoked_at, Some(at(2)));

    let code = r.device_codes.create(new_device(1)).await.unwrap();
    r.device_codes
        .record_poll(code.id, at(1), None)
        .await
        .unwrap();
    r.device_codes
        .record_poll(code.id, at(2), Some(10))
        .await
        .unwrap();
    let polled = r.device_codes.find_by_device_hash(&hash(1)).await.unwrap();
    assert_eq!(
        (polled.last_polled_at, polled.interval_secs),
        (Some(at(2)), 10)
    );
    let found = r
        .device_codes
        .find_pending_by_user_code("WDJBMJHT", at(999))
        .await;
    assert_eq!(found.unwrap().id, code.id);
    let late = r
        .device_codes
        .find_pending_by_user_code("WDJBMJHT", at(1000))
        .await;
    assert_eq!(late, Err(RepoError::NotFound));
}

pub async fn flag_rules_round_trip(r: Repos) {
    let condition: manthan_protocol::manthan::flags::RuleMatch =
        serde_json::from_value(serde_json::json!({"roles": ["admin"]})).unwrap();
    let rule = |priority| NewFlagRule {
        id: Uuid::now_v7(),
        flag_key: "k".to_owned(),
        priority,
        condition: condition.clone(),
        value: serde_json::json!({"a": [1, null]}),
        enabled: true,
        description: "d".to_owned(),
        created_by: None,
        created_at: T0,
    };
    let last = r.flags.create_rule(rule(5)).await.unwrap();
    let first = r.flags.create_rule(rule(-5)).await.unwrap();
    assert_eq!(
        r.flags.rules().await.unwrap().rows,
        [first.clone(), last.clone()]
    );
    let patch = FlagRulePatch {
        enabled: Some(false),
        value: Some(Value::Null),
        ..FlagRulePatch::default()
    };
    let (old, new) = r.flags.update_rule(last.id, patch, at(1)).await.unwrap();
    assert_eq!(old, last);
    let expected = FlagRuleRow {
        enabled: false,
        value: Value::Null,
        updated_at: at(1),
        ..last
    };
    assert_eq!(new, expected);
    assert_eq!(r.flags.delete_rule(first.id).await, Ok(first.clone()));
    assert_eq!(
        r.flags.delete_rule(first.id).await,
        Err(RepoError::NotFound)
    );
    let by = user(&r, "a@x").await;
    r.flags
        .set_override("k", &Value::Null, "why", Some(by), at(2))
        .await
        .unwrap();
    let row = r.flags.overrides().await.unwrap().rows.remove(0);
    assert_eq!(
        (row.value, row.note.as_str(), row.updated_by),
        (Value::Null, "why", Some(by))
    );
}

pub fn set_status(status: UserStatus) -> UserPatch {
    UserPatch {
        status: Some(status),
        ..UserPatch::default()
    }
}

pub fn set_role(role: Role) -> UserPatch {
    UserPatch {
        role: Some(role),
        ..UserPatch::default()
    }
}

pub async fn password_rehash_is_a_compare_and_set(r: Repos) {
    let id = user(&r, "a@x").await; // with the hash "phc"
    let c = &r.credentials;
    let stored = || async { c.get_password_hash(id).await.unwrap().unwrap() };
    let replaced = c.replace_password_hash(id, "stale", "new", at(1)).await;
    assert_eq!(replaced, Ok(false));
    assert_eq!(stored().await, "phc");
    let replaced = c.replace_password_hash(id, "phc", "new", at(1)).await;
    assert_eq!(replaced, Ok(true));
    assert_eq!(stored().await, "new");

    let bare = r
        .users
        .create(new_user("b@x"), None, None)
        .await
        .unwrap()
        .id;
    for nobody in [bare, Uuid::nil()] {
        let replaced = c.replace_password_hash(nobody, "new", "x", at(1)).await;
        assert_eq!(replaced, Ok(false));
    }
    assert_eq!(c.get_password_hash(bare).await, Ok(None));

    // A disabled user may still be given a password, a deleted one may not.
    r.users
        .update(id, set_status(UserStatus::Disabled), at(2))
        .await
        .unwrap();
    c.set_password_hash(id, "set", at(2)).await.unwrap();
    r.users.soft_delete(id, at(3)).await.unwrap();
    for gone in [id, Uuid::nil()] {
        let set = c.set_password_hash(gone, "late", at(4)).await;
        assert_eq!(set, Err(RepoError::NotFound));
    }
    let replaced = c.replace_password_hash(id, "set", "late", at(4)).await;
    assert_eq!(replaced, Ok(false));
    assert_eq!(stored().await, "set");
}

pub async fn session_create_checks_the_user_and_the_verified_hash(r: Repos) {
    let id = user(&r, "a@x").await;
    let create = |n, phc: Option<&'static str>| {
        let r = r.clone();
        async move { r.sessions.create(new_session(id, n), phc).await }
    };
    create(1, Some("phc")).await.unwrap();
    create(2, None).await.unwrap();
    assert_eq!(
        create(3, Some("old")).await,
        conflict("credentials_changed")
    );
    let bare = r
        .users
        .create(new_user("b@x"), None, None)
        .await
        .unwrap()
        .id;
    let none_stored = r.sessions.create(new_session(bare, 4), Some("phc")).await;
    assert_eq!(none_stored, conflict("credentials_changed"));
    for n in [3, 4] {
        let refused = r.sessions.find_by_hash(&hash(n)).await;
        assert_eq!(refused, Err(RepoError::NotFound));
    }

    r.users
        .update(id, set_status(UserStatus::Disabled), at(1))
        .await
        .unwrap();
    assert_eq!(create(5, Some("phc")).await, Err(RepoError::NotFound));
    r.users
        .update(id, set_status(UserStatus::Active), at(2))
        .await
        .unwrap();
    // Nothing was stored while the user was disabled.
    let stored = r.sessions.find_by_hash(&hash(5)).await;
    assert_eq!(stored, Err(RepoError::NotFound));
    r.users.soft_delete(id, at(3)).await.unwrap();
    assert_eq!(create(6, None).await, Err(RepoError::NotFound));
    let unknown = r.sessions.create(new_session(Uuid::nil(), 7), None).await;
    assert_eq!(unknown, Err(RepoError::NotFound));
}

pub async fn rotate_refuses_an_inactive_user(r: Repos) {
    let id = user(&r, "a@x").await;
    let root = r.sessions.create(new_session(id, 1), None).await.unwrap();
    let rotate = |n| {
        let child = NewSession {
            family_id: root.id,
            ..new_session(id, n)
        };
        r.sessions.rotate(root.id, child, at(2))
    };
    r.users
        .update(id, set_status(UserStatus::Disabled), at(1))
        .await
        .unwrap();
    assert_eq!(rotate(2).await, Err(RepoError::NotFound));
    // The refused attempt did not use up the token.
    r.users
        .update(id, set_status(UserStatus::Active), at(1))
        .await
        .unwrap();
    rotate(3).await.unwrap();
}

pub async fn api_key_guard_is_checked_with_the_insert(r: Repos) {
    let id = user(&r, "a@x").await;
    let other = user(&r, "b@x").await;
    let create = |n, guard| {
        let r = r.clone();
        async move { r.api_keys.create(new_key(id, n), guard).await }
    };
    let limit = |max_active| ApiKeyGuard {
        max_active: Some(max_active),
        ..NO_GUARD
    };
    assert_eq!(create(1, limit(0)).await, conflict("key_limit"));
    let first = create(1, limit(1)).await.unwrap();
    assert_eq!(create(2, limit(1)).await, conflict("key_limit"));
    // Expired and revoked keys, and other users' keys, do not count.
    let expired = NewApiKey {
        created_at: at(-10),
        expires_at: Some(T0),
        ..new_key(id, 3)
    };
    r.api_keys.create(expired, NO_GUARD).await.unwrap();
    r.api_keys
        .create(new_key(other, 4), limit(1))
        .await
        .unwrap();
    r.api_keys.revoke(first.id, None, T0).await.unwrap();
    create(2, limit(1)).await.unwrap();

    let in_family = |family| ApiKeyGuard {
        session_family: Some(family),
        ..NO_GUARD
    };
    let revoked = || conflict("session_revoked");
    assert_eq!(create(5, in_family(Uuid::now_v7())).await, revoked());
    let root = r.sessions.create(new_session(id, 1), None).await.unwrap();
    create(5, in_family(root.id)).await.unwrap();
    let child = NewSession {
        family_id: root.id,
        ..new_session(id, 2)
    };
    r.sessions.rotate(root.id, child, T0).await.unwrap();
    create(6, in_family(root.id)).await.unwrap();
    let late = NewApiKey {
        created_at: at(1000), // both tokens have expired
        ..new_key(id, 7)
    };
    assert_eq!(r.api_keys.create(late, in_family(root.id)).await, revoked());
    let foreign = r.api_keys.create(new_key(other, 7), in_family(root.id));
    assert_eq!(foreign.await, revoked());
    let reason = RevokeReason::Logout;
    r.sessions
        .revoke_family(root.id, reason, at(1))
        .await
        .unwrap();
    assert_eq!(create(7, in_family(root.id)).await, revoked());

    r.users
        .update(id, set_status(UserStatus::Disabled), at(1))
        .await
        .unwrap();
    assert_eq!(create(8, NO_GUARD).await, Err(RepoError::NotFound));
    r.users.soft_delete(other, at(1)).await.unwrap();
    for gone in [other, Uuid::nil()] {
        let refused = r.api_keys.create(new_key(gone, 8), NO_GUARD).await;
        assert_eq!(refused, Err(RepoError::NotFound));
    }
}

/// T-ADM-05.
pub async fn the_last_active_admin_stays(r: Repos) {
    let a = user(&r, "a@x").await;
    let b = user(&r, "b@x").await;
    let last = || conflict("last_admin");
    let update = |id, patch| r.users.update(id, patch, at(1));
    update(a, set_role(Role::Admin)).await.unwrap();
    let before = r.users.get(a).await.unwrap();
    let key = r.api_keys.create(new_key(a, 1), NO_GUARD).await.unwrap();
    assert_eq!(update(a, set_role(Role::Member)).await, last());
    assert_eq!(update(a, set_status(UserStatus::Disabled)).await, last());
    assert_eq!(r.users.soft_delete(a, at(2)).await, conflict("last_admin"));
    assert_eq!(r.users.anonymise(a, at(2)).await, conflict("last_admin"));
    // Nothing changed, and nothing else is refused.
    assert_eq!(r.users.get(a).await.unwrap(), before);
    let keys = r.api_keys.list_for_user(a, FIRST).await.unwrap().items;
    assert_eq!(keys, [key]);
    update(a, set_role(Role::Admin)).await.unwrap();
    update(a, set_status(UserStatus::Active)).await.unwrap();
    update(b, set_status(UserStatus::Disabled)).await.unwrap();

    // A disabled or deleted admin does not count as another one.
    update(b, set_role(Role::Admin)).await.unwrap();
    assert_eq!(update(a, set_role(Role::Member)).await, last());
    update(b, set_status(UserStatus::Active)).await.unwrap();
    update(a, set_role(Role::Member)).await.unwrap();
    assert_eq!(r.users.soft_delete(b, at(2)).await, conflict("last_admin"));
    update(a, set_role(Role::Admin)).await.unwrap();
    r.users.soft_delete(b, at(2)).await.unwrap();
    assert_eq!(update(a, set_role(Role::Member)).await, last());
    // Erasing an admin who is already deleted takes nothing away.
    r.users.anonymise(b, at(3)).await.unwrap();
    assert_eq!(
        update(Uuid::nil(), set_role(Role::Member)).await,
        Err(RepoError::NotFound)
    );
    assert_eq!(r.users.count_active_admins().await, Ok(1));
}

pub async fn an_expired_device_code_is_not_consumed(r: Repos) {
    let id = user(&r, "a@x").await;
    let code = r.device_codes.create(new_device(1)).await.unwrap().id;
    r.device_codes
        .decide(code, id, true, None, at(1))
        .await
        .unwrap();
    let late = r.device_codes.consume(code, at(1000)).await;
    assert_eq!(late, conflict("consumed"));
    assert!(r.device_codes.consume(code, at(999)).await.is_ok());
}

/// The usage writer repairs or drops an event only on the first two.
pub async fn refused_rows_are_told_apart(r: Repos) {
    let id = user(&r, "a@x").await;
    let insert = |event: NewUsageEvent| r.usage.insert_batch(vec![event]);
    let stranger = insert(new_usage(Uuid::now_v7(), T0)).await;
    assert!(matches!(stranger, Err(RepoError::ForeignKey(_))));
    let no_model = NewUsageEvent {
        model_id: Some(Uuid::now_v7()),
        ..new_usage(id, T0)
    };
    let no_model = insert(no_model).await;
    assert!(matches!(no_model, Err(RepoError::ForeignKey(_))));
    let event = new_usage(id, T0);
    insert(event.clone()).await.unwrap();
    let twice = insert(event).await;
    assert!(matches!(twice, Err(RepoError::Constraint(_))), "{twice:?}");
}

/// L4: the address may belong to somebody else by now.
pub async fn anonymise_leaves_rows_of_a_later_owner_alone(r: Repos) {
    let locked = |n, created_at| NewInvite {
        email_lock: Some("a@x".to_owned()),
        created_at,
        ..new_invite(n, 1)
    };
    let a = user(&r, "a@x").await;
    let old = r.invites.create(locked(1, T0)).await.unwrap().id;
    let used_later = r.invites.create(locked(2, T0)).await.unwrap().id;
    let w_old = r.waitlist.join(join("a@x")).await.unwrap().id;
    let deny = WaitlistDecision::Deny {
        by: None,
        note: "no".to_owned(),
    };
    r.waitlist.decide(w_old, deny, at(1)).await.unwrap();
    r.users.soft_delete(a, at(10)).await.unwrap();

    let new = r.invites.create(locked(3, at(20))).await.unwrap();
    let b = NewUser {
        created_at: at(21),
        ..new_user("a@x")
    };
    r.users
        .create(b, None, Some(redeem(used_later)))
        .await
        .unwrap();
    let used_later = r.invites.get(used_later).await.unwrap();
    let w_new = NewWaitlistEntry {
        created_at: at(30),
        ..join("a@x")
    };
    let w_new = r.waitlist.join(w_new).await.unwrap();

    r.users.anonymise(a, at(40)).await.unwrap();
    let row = r.invites.get(old).await.unwrap();
    assert_eq!(row.email_lock, Some(format!("deleted-{old}")));
    assert_eq!(r.invites.get(new.id).await, Ok(new));
    assert_eq!(r.invites.get(used_later.id).await, Ok(used_later));
    let entries = r.waitlist.list(None, FIRST).await.unwrap().items;
    for entry in entries {
        if entry.id == w_new.id {
            assert_eq!(entry, w_new);
        } else {
            assert_eq!(entry.email, format!("deleted-{w_old}"));
        }
    }
}

/// The fakes check these like the foreign keys of the schema.
pub async fn actor_references_must_exist(r: Repos) {
    let nobody = Some(Uuid::now_v7());
    let fk = |what: &str, result: std::result::Result<(), RepoError>| {
        assert!(
            matches!(result, Err(RepoError::ForeignKey(_))),
            "{what}: {result:?}"
        );
    };
    let invited = NewUser {
        invited_by: nobody,
        ..new_user("a@x")
    };
    fk(
        "users.invited_by",
        r.users.create(invited, None, None).await.map(drop),
    );
    let invite = NewInvite {
        created_by: nobody,
        ..new_invite(1, 1)
    };
    fk(
        "invites.created_by",
        r.invites.create(invite).await.map(drop),
    );
    let entry = r.waitlist.join(join("a@x")).await.unwrap().id;
    let deny = WaitlistDecision::Deny {
        by: nobody,
        note: String::new(),
    };
    fk(
        "waitlist.decided_by",
        r.waitlist.decide(entry, deny, at(1)).await.map(drop),
    );
    let value = Value::from(1);
    let set = r.flags.set_override("k", &value, "", nobody, T0).await;
    fk("flag_overrides.updated_by", set.map(drop));
    let rule = NewFlagRule {
        id: Uuid::now_v7(),
        flag_key: "k".to_owned(),
        priority: 1,
        condition: RuleMatch::default(),
        value,
        enabled: true,
        description: String::new(),
        created_by: nobody,
        created_at: T0,
    };
    fk(
        "flag_rules.created_by",
        r.flags.create_rule(rule).await.map(drop),
    );
}

/// An approval is void once the approving family is revoked, or any session of the user is
/// revoked at or after the approval.
pub async fn device_consume_refuses_a_revoked_approval(r: Repos) {
    let id = user(&r, "a@x").await;
    let (codes, sessions) = (&r.device_codes, &r.sessions);
    let reason = RevokeReason::Logout;
    let approve = |n, family| async move {
        let code = codes.create(new_device(n)).await.unwrap().id;
        let decided = codes.decide(code, id, true, family, at(5)).await.unwrap();
        assert_eq!(decided.approved_family_id, family);
        code
    };
    // Revoked before the approval, and not the approving family: no effect.
    let older = sessions.create(new_session(id, 1), None).await.unwrap();
    sessions
        .revoke_family(older.family_id, reason, at(4))
        .await
        .unwrap();
    let approver = sessions.create(new_session(id, 2), None).await.unwrap();
    let family = Some(approver.family_id);
    let fine = approve(1, family).await;
    assert!(codes.consume(fine, at(6)).await.is_ok());

    // Another session of the user, revoked at the approval time.
    let code = approve(2, family).await;
    let other = sessions.create(new_session(id, 3), None).await.unwrap();
    sessions
        .revoke_family(other.family_id, reason, at(5))
        .await
        .unwrap();
    assert_eq!(
        codes.consume(code, at(6)).await,
        conflict("approval_revoked")
    );

    // The approving family, even when revoked before the approval was written.
    let user2 = user(&r, "b@x").await;
    let approver = sessions.create(new_session(user2, 4), None).await.unwrap();
    sessions
        .revoke_family(approver.family_id, reason, at(1))
        .await
        .unwrap();
    let code = codes.create(new_device(3)).await.unwrap().id;
    let family = Some(approver.family_id);
    codes
        .decide(code, user2, true, family, at(5))
        .await
        .unwrap();
    assert_eq!(
        codes.consume(code, at(6)).await,
        conflict("approval_revoked")
    );
    let row = codes.find_by_device_hash(&hash(3)).await.unwrap();
    assert_eq!(row.status, DeviceStatus::Approved);
}

/// `model_downloads`: progress, status moves, `unfinished`, and no move after the end.
#[allow(clippy::too_many_lines)] // One state machine, checked end to end.
pub async fn downloads_move_once_to_a_finished_state(r: Repos) {
    let by = user(&r, "dl@example.com").await;
    let new = |name: &str| NewDownload {
        id: Uuid::now_v7(),
        source: DownloadSource::HuggingFace,
        repo: "o/r".to_owned(),
        revision: "a".repeat(40),
        files: vec![DownloadFile {
            path: "m.gguf".to_owned(),
            size: 10,
            sha256: "b".repeat(64),
            target: "hf/o/r/m.gguf".to_owned(),
            kind: "model".to_owned(),
        }],
        model_name: name.to_owned(),
        request: serde_json::json!({"load": false}),
        bytes_total: 10,
        license: Some("apache-2.0".to_owned()),
        created_by: Some(by),
        created_at: T0,
    };
    let a = r.downloads.create(new("a")).await.unwrap();
    let b = r.downloads.create(new("b")).await.unwrap();
    assert_eq!(
        (a.status, a.bytes_done, a.license_accepted),
        (DownloadStatus::Queued, 0, true)
    );
    assert_eq!(a.files[0].target, "hf/o/r/m.gguf");
    r.downloads.progress(a.id, 7, at(5)).await.unwrap();
    let running = r
        .downloads
        .set_status(a.id, DownloadStatus::Running, None, None, at(6))
        .await
        .unwrap();
    assert_eq!((running.bytes_done, running.finished_at), (7, None));
    let unfinished = r.downloads.unfinished().await.unwrap();
    assert_eq!(
        unfinished.iter().map(|d| d.id).collect::<Vec<_>>(),
        [a.id, b.id]
    );
    let err = Some(("checksum_mismatch".to_owned(), "no".to_owned()));
    let failed = r
        .downloads
        .set_status(a.id, DownloadStatus::Failed, err, None, at(7))
        .await
        .unwrap();
    assert_eq!(failed.finished_at, Some(at(7)));
    assert_eq!(failed.error_code.as_deref(), Some("checksum_mismatch"));
    let again = r
        .downloads
        .set_status(a.id, DownloadStatus::Running, None, None, at(8));
    assert_eq!(again.await, Err(RepoError::Conflict("finished")));
    r.downloads.progress(a.id, 9, at(9)).await.unwrap();
    assert_eq!(r.downloads.get(a.id).await.unwrap().bytes_done, 7);
    let page = PageReq {
        limit: 10,
        after: None,
    };
    let all = r.downloads.list(None, page).await.unwrap();
    assert_eq!(
        all.items.iter().map(|d| d.id).collect::<Vec<_>>(),
        [b.id, a.id]
    );
    let failed_only = r
        .downloads
        .list(Some(DownloadStatus::Failed), page)
        .await
        .unwrap();
    assert_eq!(failed_only.items.len(), 1);
    assert_eq!(r.downloads.unfinished().await.unwrap().len(), 1);
    assert_eq!(
        r.downloads.get(Uuid::now_v7()).await,
        Err(RepoError::NotFound)
    );

    // One live job per model name (L4); a finished one frees the name.
    assert_eq!(
        r.downloads.create(new("b")).await,
        Err(RepoError::Conflict("model_name"))
    );
    r.downloads.create(new("a")).await.unwrap();

    // Leases: one runner at a time; another takes over only after expiry.
    assert!(
        r.downloads
            .claim(b.id, "server", at(100), at(10))
            .await
            .unwrap()
    );
    assert!(
        !r.downloads
            .claim(b.id, "cli", at(100), at(50))
            .await
            .unwrap()
    );
    assert!(r.downloads.renew(b.id, "server", at(200)).await.unwrap());
    assert!(!r.downloads.renew(b.id, "cli", at(300)).await.unwrap());
    assert!(
        !r.downloads
            .claim(b.id, "cli", at(300), at(150))
            .await
            .unwrap()
    );
    assert!(
        r.downloads
            .claim(b.id, "cli", at(400), at(201))
            .await
            .unwrap()
    );
    assert!(!r.downloads.renew(b.id, "server", at(500)).await.unwrap());
    let held = r.downloads.get(b.id).await.unwrap();
    assert_eq!(
        (held.runner_id.as_deref(), held.lease_until),
        (Some("cli"), Some(at(400)))
    );

    // Cancel is refused once registration started, and after the end.
    r.downloads
        .set_status(b.id, DownloadStatus::Registering, None, None, at(11))
        .await
        .unwrap();
    let why = ("cancelled".to_owned(), "by an admin".to_owned());
    assert_eq!(
        r.downloads.cancel(b.id, why.clone(), at(12)).await,
        Err(RepoError::Conflict("registering"))
    );
    let model = r.models.create(new_model("dl-made")).await.unwrap().id;
    r.downloads.set_model_id(b.id, model).await.unwrap();
    assert_eq!(r.downloads.get(b.id).await.unwrap().model_id, Some(model));
    assert_eq!(
        r.downloads.cancel(a.id, why.clone(), at(12)).await,
        Err(RepoError::Conflict("finished"))
    );
    assert!(!r.downloads.renew(a.id, "server", at(500)).await.unwrap());
    let c = r.downloads.create(new("c")).await.unwrap();
    let cancelled = r.downloads.cancel(c.id, why, at(13)).await.unwrap();
    assert_eq!(
        (cancelled.status, cancelled.finished_at),
        (DownloadStatus::Cancelled, Some(at(13)))
    );
}

/// The writes of a unit of work and its audit rows are stored together on commit.
pub async fn unit_of_work_commits_writes_with_their_audit_rows(r: Repos) {
    let mut work = r.atomic.begin().await.unwrap();
    assert_eq!(
        work.set_override("k", &1.into(), "", None, T0).await,
        Ok(None)
    );
    assert_eq!(
        work.set_override("k", &2.into(), "", None, T0).await,
        Ok(Some(1.into()))
    );
    let model = work.create_model(new_model("m")).await.unwrap();
    work.set_alias("a", model.id, T0).await.unwrap();
    let rule = work
        .create_rule(NewFlagRule {
            id: Uuid::now_v7(),
            flag_key: "k".to_owned(),
            priority: 1,
            condition: RuleMatch::default(),
            value: 3.into(),
            enabled: true,
            description: String::new(),
            created_by: None,
            created_at: T0,
        })
        .await
        .unwrap();
    let audit = new_audit(Actor::Cli, "flag.override.set", T0);
    work.audit(audit.clone()).await.unwrap();
    work.commit().await.unwrap();

    let overrides = r.flags.overrides().await.unwrap().rows;
    assert_eq!(
        overrides.iter().map(|o| &o.value).collect::<Vec<_>>(),
        [&Value::from(2)]
    );
    assert_eq!(r.flags.rules().await.unwrap().rows[0].id, rule.id);
    assert_eq!(r.models.list_aliases().await.unwrap()[0].model_id, model.id);
    let rows = r
        .audit
        .list(AuditQuery::default(), FIRST)
        .await
        .unwrap()
        .items;
    assert_eq!(rows.iter().map(|a| a.id).collect::<Vec<_>>(), [audit.id]);

    // Every write of the repositories is there, with the same results.
    let mut work = r.atomic.begin().await.unwrap();
    work.delete_alias("a").await.unwrap();
    assert_eq!(work.delete_alias("a").await, Err(RepoError::NotFound));
    drop(work);
    let mut work = r.atomic.begin().await.unwrap();
    work.delete_alias("a").await.unwrap();
    work.delete_rule(rule.id).await.unwrap();
    assert_eq!(work.clear_override("k").await, Ok(Some(2.into())));
    work.delete_model(model.id, T0).await.unwrap();
    let plan = work
        .create_plan(NewPlan {
            tokens_per_month: 0,
            id: Uuid::now_v7(),
            name: "p".to_owned(),
            display_name: "P".to_owned(),
            description: String::new(),
            rpm: 1,
            tokens_per_day: 1,
            concurrent_streams: 1,
            max_context: 1,
            max_output_tokens: 1,
            allowed_models: vec![],
            priority_max: Priority::Interactive,
            created_at: T0,
        })
        .await
        .unwrap();
    let patch = PlanPatch {
        rpm: Some(5),
        ..PlanPatch::default()
    };
    assert_eq!(work.update_plan(plan.id, patch, T0).await.unwrap().rpm, 5);
    work.delete_plan(plan.id, T0).await.unwrap();
    work.commit().await.unwrap();
    assert_eq!(r.flags.overrides().await.unwrap().rows.len(), 0);
    assert_eq!(r.flags.rules().await.unwrap().rows.len(), 0);
    assert_eq!(r.models.list(false).await.unwrap().len(), 0);
    assert_eq!(r.plans.get(plan.id).await.unwrap().deleted_at, Some(T0));
}

/// A unit that is dropped, or fails half-way, leaves no write and no audit row.
pub async fn unit_of_work_without_commit_changes_nothing(r: Repos) {
    r.models.create(new_model("taken")).await.unwrap();
    let mut work = r.atomic.begin().await.unwrap();
    work.set_override("k", &1.into(), "", None, T0)
        .await
        .unwrap();
    work.audit(new_audit(Actor::Cli, "flag.override.set", T0))
        .await
        .unwrap();
    drop(work);

    let mut work = r.atomic.begin().await.unwrap();
    work.set_override("k", &1.into(), "", None, T0)
        .await
        .unwrap();
    work.audit(new_audit(Actor::Cli, "model.create", T0))
        .await
        .unwrap();
    let error = work.create_model(new_model("taken")).await;
    assert_eq!(error.map(drop), conflict("name"));
    drop(work);

    let id = user(&r, "a@x").await;
    let mut work = r.atomic.begin().await.unwrap();
    work.anonymise_user(id, T0).await.unwrap();
    drop(work);

    assert_eq!(r.flags.overrides().await.unwrap().rows.len(), 0);
    let audit = r.audit.list(AuditQuery::default(), FIRST).await.unwrap();
    assert_eq!(audit.items, []);
    assert_eq!(r.users.get(id).await.unwrap().email, "a@x");

    let mut work = r.atomic.begin().await.unwrap();
    work.anonymise_user(id, T0).await.unwrap();
    work.update_model(Uuid::now_v7(), ModelPatch::default(), T0)
        .await
        .unwrap_err();
    drop(work);
    assert_eq!(r.users.get(id).await.unwrap().email, "a@x");
}

/// `revoke_all_for_user` counts sessions (families); a rotated session counts once.
pub async fn revoke_all_counts_sessions_not_rotated_tokens(r: Repos) {
    let id = user(&r, "a@x").await;
    let first = r.sessions.create(new_session(id, 1), None).await.unwrap();
    let child = NewSession {
        family_id: first.id,
        parent_id: Some(first.id),
        ..new_session(id, 2)
    };
    let child = r.sessions.rotate(first.id, child, at(1)).await.unwrap();
    let grandchild = NewSession {
        family_id: first.id,
        parent_id: Some(child.id),
        ..new_session(id, 3)
    };
    r.sessions
        .rotate(child.id, grandchild, at(2))
        .await
        .unwrap();
    let kept = r.sessions.create(new_session(id, 4), None).await.unwrap();
    r.sessions.create(new_session(id, 5), None).await.unwrap();
    let revoked = r
        .sessions
        .revoke_all_for_user(id, Some(kept.id), RevokeReason::Admin, at(3))
        .await;
    assert_eq!(revoked, Ok(2), "the rotated family and the other session");
    let again = r
        .sessions
        .revoke_all_for_user(id, None, RevokeReason::Admin, at(4))
        .await;
    assert_eq!(again, Ok(1), "only the kept session was left");
}

/// One row per session family, the first, newest first; other users' sessions stay out.
pub async fn families_of_lists_one_row_per_session(r: Repos) {
    let id = user(&r, "a@x").await;
    let other = user(&r, "b@x").await;
    let first = r.sessions.create(new_session(id, 1), None).await.unwrap();
    let child = NewSession {
        family_id: first.id,
        parent_id: Some(first.id),
        ..new_session(id, 2)
    };
    r.sessions.rotate(first.id, child, at(1)).await.unwrap();
    let second = NewSession {
        created_at: at(5),
        ..new_session(id, 3)
    };
    let second = r.sessions.create(second, None).await.unwrap();
    r.sessions
        .create(new_session(other, 4), None)
        .await
        .unwrap();
    let rows = r.sessions.families_of(id, 10).await.unwrap();
    let ids: Vec<Uuid> = rows.iter().map(|s| s.id).collect();
    assert_eq!(ids, vec![second.id, first.id]);
    assert_eq!(r.sessions.families_of(id, 1).await.unwrap().len(), 1);
    r.sessions
        .revoke_family(first.id, RevokeReason::Admin, at(6))
        .await
        .unwrap();
    let rows = r.sessions.families_of(id, 10).await.unwrap();
    assert!(rows[1].revoked_at.is_some());
}

// --- sign-in methods -----------------------------------------------------------------------------

fn idp(slug: &str, source: crate::IdpSource) -> crate::NewIdentityProvider {
    crate::NewIdentityProvider {
        id: Uuid::now_v7(),
        slug: slug.to_owned(),
        kind: crate::IdpKind::Oidc,
        preset: Some(crate::IdpPreset::Google),
        display_name: slug.to_owned(),
        org_id: None,
        source,
        enabled: false,
        settings: serde_json::json!({"issuer": "https://issuer.test", "client_id": "c"}),
        secret_sealed: (source == crate::IdpSource::Admin).then(|| "v1:k:sealed".to_owned()),
        jit_provisioning: false,
        created_at: T0,
    }
}

fn identity_row(user_id: Uuid, provider_id: Uuid, subject: &str) -> crate::UserIdentityRow {
    crate::UserIdentityRow {
        id: Uuid::now_v7(),
        user_id,
        provider_id,
        subject: subject.to_owned(),
        email: "a@x.test".to_owned(),
        email_verified: true,
        groups: vec!["devs".to_owned()],
        created_at: T0,
        last_login_at: None,
    }
}

fn passkey_row(user_id: Uuid, credential: &str) -> crate::PasskeyRow {
    crate::PasskeyRow {
        id: Uuid::now_v7(),
        user_id,
        credential_id: credential.to_owned(),
        public_key: "cose".to_owned(),
        sign_count: 0,
        rp_id: "example.test".to_owned(),
        name: "laptop".to_owned(),
        aaguid: String::new(),
        transports: vec!["internal".to_owned()],
        backup_eligible: true,
        created_at: T0,
        last_used_at: None,
    }
}

async fn passwordless_user(r: &Repos, email: &str) -> Uuid {
    let row = r.users.create(new_user(email), None, None).await.unwrap();
    row.id
}

pub async fn identity_providers_keep_slugs_and_config_rows(r: Repos) {
    use crate::{IdentityProviderPatch, IdpSource};
    let admin = r
        .identity
        .create_provider(idp("google", IdpSource::Admin))
        .await
        .unwrap();
    assert_eq!(admin.settings["client_id"], "c");
    assert_eq!(
        r.identity
            .create_provider(idp("google", IdpSource::Admin))
            .await,
        conflict("slug")
    );
    let patch = IdentityProviderPatch {
        enabled: Some(true),
        secret_sealed: Some(None),
        ..IdentityProviderPatch::default()
    };
    let changed = r
        .identity
        .update_provider(admin.id, patch, at(1))
        .await
        .unwrap();
    assert!(changed.enabled && changed.secret_sealed.is_none());
    assert_eq!(changed.display_name, "google");

    // Config rows: upserted by slug, `enabled` kept, read-only otherwise, dropped when gone.
    let synced = r
        .identity
        .sync_config_providers(vec![idp("corp", IdpSource::Config)], at(2))
        .await
        .unwrap();
    let corp = synced[0].clone();
    let on = IdentityProviderPatch {
        enabled: Some(true),
        ..IdentityProviderPatch::default()
    };
    r.identity
        .update_provider(corp.id, on, at(3))
        .await
        .unwrap();
    let rename = IdentityProviderPatch {
        display_name: Some("x".to_owned()),
        ..IdentityProviderPatch::default()
    };
    assert_eq!(
        r.identity.update_provider(corp.id, rename, at(3)).await,
        conflict("read_only")
    );
    assert_eq!(
        r.identity.delete_provider(corp.id, at(3)).await,
        conflict("read_only")
    );
    let mut again = idp("corp", IdpSource::Config);
    again.display_name = "Corp SSO".to_owned();
    let synced = r
        .identity
        .sync_config_providers(vec![again], at(4))
        .await
        .unwrap();
    assert_eq!(synced[0].id, corp.id);
    assert!(synced[0].enabled);
    assert_eq!(synced[0].display_name, "Corp SSO");
    assert_eq!(
        r.identity
            .sync_config_providers(vec![idp("google", IdpSource::Config)], at(5))
            .await,
        conflict("slug")
    );
    r.identity
        .sync_config_providers(vec![], at(5))
        .await
        .unwrap();
    assert_eq!(r.identity.provider(corp.id).await, Err(RepoError::NotFound));
    let slugs: Vec<String> = r
        .identity
        .providers(None)
        .await
        .unwrap()
        .into_iter()
        .map(|p| p.slug)
        .collect();
    assert_eq!(slugs, ["google"]);

    // A deleted slug can be used again.
    r.identity.delete_provider(admin.id, at(6)).await.unwrap();
    r.identity
        .create_provider(idp("google", IdpSource::Admin))
        .await
        .unwrap();
}

pub async fn identities_link_by_subject_and_keep_a_way_in(r: Repos) {
    use crate::IdpSource;
    let p = r
        .identity
        .create_provider(idp("gitlab", IdpSource::Admin))
        .await
        .unwrap();
    let ada = passwordless_user(&r, "ada@x.test").await;
    let bob = user(&r, "bob@x.test").await;
    let linked = r
        .identity
        .link_identity(identity_row(ada, p.id, "sub-1"))
        .await
        .unwrap();
    assert_eq!(linked.groups, ["devs"]);
    assert_eq!(
        r.identity
            .link_identity(identity_row(bob, p.id, "sub-1"))
            .await,
        conflict("identity")
    );
    let unknown = identity_row(bob, Uuid::now_v7(), "sub-2");
    assert!(matches!(
        r.identity.link_identity(unknown).await,
        Err(RepoError::ForeignKey(_))
    ));
    assert_eq!(
        r.identity.identity(p.id, "sub-1").await.unwrap().id,
        linked.id
    );
    r.identity
        .touch_identity(linked.id, "new@x.test", false, vec![], at(1))
        .await
        .unwrap();
    let seen = r.identity.identity(p.id, "sub-1").await.unwrap();
    assert_eq!(
        (seen.email.as_str(), seen.email_verified, seen.last_login_at),
        ("new@x.test", false, Some(at(1)))
    );

    // Ada has nothing else: the identity stays. Bob's password is another way in.
    assert_eq!(
        r.identity.unlink_identity(ada, linked.id).await,
        conflict("last_method")
    );
    assert_eq!(
        r.identity.unlink_identity(bob, linked.id).await,
        Err(RepoError::NotFound)
    );
    let bobs = r
        .identity
        .link_identity(identity_row(bob, p.id, "sub-3"))
        .await
        .unwrap();
    r.identity.unlink_identity(bob, bobs.id).await.unwrap();
    assert_eq!(r.identity.identities_of(bob).await.unwrap().len(), 0);

    // A passkey is another way in too.
    r.identity
        .add_passkey(passkey_row(ada, "cred-a"))
        .await
        .unwrap();
    r.identity.unlink_identity(ada, linked.id).await.unwrap();

    // Disabled users' identities do not resolve.
    let again = r
        .identity
        .link_identity(identity_row(ada, p.id, "sub-4"))
        .await
        .unwrap();
    r.users
        .update(ada, set_status(UserStatus::Disabled), at(2))
        .await
        .unwrap();
    assert_eq!(
        r.identity.identity(p.id, "sub-4").await,
        Err(RepoError::NotFound)
    );
    assert_eq!(r.identity.identities_of(ada).await.unwrap()[0].id, again.id);
}

pub async fn passkeys_count_up_and_keep_a_way_in(r: Repos) {
    let ada = passwordless_user(&r, "ada@x.test").await;
    let key = r
        .identity
        .add_passkey(passkey_row(ada, "cred-1"))
        .await
        .unwrap();
    assert_eq!(key.transports, ["internal"]);
    assert_eq!(
        r.identity.add_passkey(passkey_row(ada, "cred-1")).await,
        conflict("credential")
    );
    // Authenticators that do not count stay at 0.
    r.identity.use_passkey(key.id, 0, at(1)).await.unwrap();
    r.identity.use_passkey(key.id, 5, at(2)).await.unwrap();
    assert_eq!(
        r.identity.use_passkey(key.id, 5, at(3)).await,
        conflict("sign_count")
    );
    assert_eq!(
        r.identity.use_passkey(key.id, 0, at(3)).await,
        conflict("sign_count")
    );
    let found = r.identity.passkey_by_credential("cred-1").await.unwrap();
    assert_eq!((found.sign_count, found.last_used_at), (5, Some(at(2))));
    r.identity
        .rename_passkey(ada, key.id, "phone")
        .await
        .unwrap();
    let other = Uuid::now_v7();
    assert_eq!(
        r.identity.rename_passkey(other, key.id, "x").await,
        Err(RepoError::NotFound)
    );
    assert_eq!(
        r.identity.delete_passkey(ada, key.id).await,
        conflict("last_method")
    );
    let second = r
        .identity
        .add_passkey(passkey_row(ada, "cred-2"))
        .await
        .unwrap();
    r.identity.delete_passkey(ada, key.id).await.unwrap();
    let left = r.identity.passkeys_of(ada).await.unwrap();
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].id, second.id);
    assert_eq!(left[0].name, "laptop");
}

pub async fn totp_enrols_once_and_steps_only_forward(r: Repos) {
    let ada = user(&r, "ada@x.test").await;
    assert_eq!(r.identity.totp(ada).await, Err(RepoError::NotFound));
    r.identity
        .put_pending_totp(ada, "v1:k:one", T0)
        .await
        .unwrap();
    r.identity
        .put_pending_totp(ada, "v1:k:two", at(1))
        .await
        .unwrap();
    assert_eq!(
        r.identity.totp(ada).await.unwrap().secret_sealed,
        "v1:k:two"
    );
    let codes = vec![hash(1), hash(2)];
    r.identity
        .confirm_totp(ada, 100, codes, at(2))
        .await
        .unwrap();
    assert_eq!(
        r.identity.confirm_totp(ada, 101, vec![], at(2)).await,
        conflict("confirmed")
    );
    assert_eq!(
        r.identity.put_pending_totp(ada, "v1:k:three", at(3)).await,
        conflict("confirmed")
    );
    let row = r.identity.totp(ada).await.unwrap();
    assert_eq!((row.confirmed_at, row.last_step), (Some(at(2)), 100));
    assert!(!r.identity.advance_totp_step(ada, 100, at(3)).await.unwrap());
    assert!(r.identity.advance_totp_step(ada, 101, at(3)).await.unwrap());
    assert!(!r.identity.advance_totp_step(ada, 99, at(3)).await.unwrap());

    assert_eq!(r.identity.unused_recovery_codes(ada).await.unwrap(), 2);
    assert!(
        r.identity
            .use_recovery_code(ada, &hash(1), at(4))
            .await
            .unwrap()
    );
    assert!(
        !r.identity
            .use_recovery_code(ada, &hash(1), at(4))
            .await
            .unwrap()
    );
    let bob = user(&r, "bob@x.test").await;
    assert!(
        !r.identity
            .use_recovery_code(bob, &hash(2), at(4))
            .await
            .unwrap()
    );
    assert_eq!(r.identity.unused_recovery_codes(ada).await.unwrap(), 1);
    r.identity
        .replace_recovery_codes(ada, vec![hash(3), hash(4), hash(5)], at(5))
        .await
        .unwrap();
    assert!(
        !r.identity
            .use_recovery_code(ada, &hash(2), at(6))
            .await
            .unwrap()
    );
    assert_eq!(r.identity.unused_recovery_codes(ada).await.unwrap(), 3);
    r.identity.delete_totp(ada).await.unwrap();
    assert_eq!(r.identity.totp(ada).await, Err(RepoError::NotFound));
    assert_eq!(r.identity.unused_recovery_codes(ada).await.unwrap(), 0);
}

pub async fn sign_in_challenges_are_single_use_and_count_attempts(r: Repos) {
    use crate::{ChallengePurpose, NewAuthChallenge};
    let ada = user(&r, "ada@x.test").await;
    let new = |n: u32, purpose| NewAuthChallenge {
        id: Uuid::now_v7(),
        purpose,
        token_hash: hash(n),
        user_id: Some(ada),
        email_normalized: Some("ada@x.test".to_owned()),
        data: serde_json::json!({"k": n}),
        ip: "192.0.2.1".to_owned(),
        created_at: T0,
        expires_at: at(1000),
    };
    let link = r
        .identity
        .create_challenge(new(1, ChallengePurpose::MagicLink))
        .await
        .unwrap();
    assert_eq!(link.data["k"], 1);
    assert_eq!(
        r.identity
            .create_challenge(new(1, ChallengePurpose::EmailCode))
            .await,
        conflict("token_hash")
    );
    let code = r
        .identity
        .create_challenge(new(2, ChallengePurpose::EmailCode))
        .await
        .unwrap();
    let live = |p| r.identity.count_live_challenges(p, "ada@x.test", at(1));
    assert_eq!(live(ChallengePurpose::MagicLink).await.unwrap(), 1);

    // Wrong purpose, then the right one once.
    let consume = |p, n: u32, t| {
        let id = r.identity.clone();
        async move { id.consume_challenge(p, &hash(n), t).await }
    };
    assert_eq!(
        consume(ChallengePurpose::EmailCode, 1, at(1)).await,
        Err(RepoError::NotFound)
    );
    let used = consume(ChallengePurpose::MagicLink, 1, at(1))
        .await
        .unwrap();
    assert_eq!(used.used_at, Some(at(1)));
    assert_eq!(
        consume(ChallengePurpose::MagicLink, 1, at(2)).await,
        Err(RepoError::NotFound)
    );
    assert_eq!(live(ChallengePurpose::MagicLink).await.unwrap(), 0);

    // Reading and updating does not use it up; attempts do, at the limit.
    let read = r.identity.challenge(code.id, at(2)).await.unwrap();
    assert_eq!(read.attempts, 0);
    r.identity
        .set_challenge_data(code.id, serde_json::json!({"done": true}), at(2))
        .await
        .unwrap();
    assert_eq!(
        r.identity.challenge(code.id, at(2)).await.unwrap().data["done"],
        true
    );
    assert_eq!(
        r.identity.fail_challenge(code.id, 2, at(3)).await.unwrap(),
        1
    );
    assert!(r.identity.challenge(code.id, at(3)).await.is_ok());
    assert_eq!(
        r.identity.fail_challenge(code.id, 2, at(4)).await.unwrap(),
        2
    );
    assert_eq!(
        r.identity.challenge(code.id, at(4)).await,
        Err(RepoError::NotFound)
    );
    assert_eq!(
        consume(ChallengePurpose::EmailCode, 2, at(5)).await,
        Err(RepoError::NotFound)
    );

    // Expired ones do not count and are purged.
    let late = r
        .identity
        .create_challenge(new(3, ChallengePurpose::Mfa))
        .await
        .unwrap();
    assert_eq!(
        r.identity.challenge(late.id, at(1000)).await,
        Err(RepoError::NotFound)
    );
    assert_eq!(
        consume(ChallengePurpose::Mfa, 3, at(1000)).await,
        Err(RepoError::NotFound)
    );
    assert_eq!(r.identity.purge_challenges(at(1001)).await.unwrap(), 3);
    assert_eq!(r.identity.purge_challenges(at(1001)).await.unwrap(), 0);
}

/// Another replica reads a family's kind and revocation from its first row.
pub async fn a_family_is_found_by_its_first_row(r: Repos) {
    let id = user(&r, "fam@x").await;
    let first = r.sessions.create(new_session(id, 1), None).await.unwrap();
    assert_eq!(
        r.sessions.family(first.family_id).await,
        Ok((first.client_kind, false))
    );
    assert_eq!(
        r.sessions.family(Uuid::now_v7()).await,
        Err(RepoError::NotFound)
    );
    r.sessions
        .revoke_family(first.family_id, RevokeReason::Logout, at(5))
        .await
        .unwrap();
    assert_eq!(
        r.sessions.family(first.family_id).await,
        Ok((first.client_kind, true))
    );
    r.users
        .update(id, set_status(UserStatus::Disabled), at(6))
        .await
        .unwrap();
    assert_eq!(
        r.sessions.family(first.family_id).await,
        Err(RepoError::NotFound)
    );
}

/// The person's light, dark or system choice is kept with the account until it is erased.
pub async fn the_account_theme_is_saved_and_erased_with_the_account(r: Repos) {
    let id = user(&r, "a@x").await;
    let other = user(&r, "b@x").await;
    assert_eq!(r.users.theme(id).await, Ok(None));
    for choice in ["dark", "system", "light"] {
        r.users.set_theme(id, choice).await.unwrap();
        assert_eq!(r.users.theme(id).await, Ok(Some(choice.to_owned())));
    }
    assert_eq!(r.users.theme(other).await, Ok(None));
    assert!(matches!(
        r.users.set_theme(id, "purple").await,
        Err(RepoError::Constraint(_))
    ));
    assert_eq!(r.users.theme(id).await, Ok(Some("light".to_owned())));
    let nobody = Uuid::now_v7();
    assert_eq!(r.users.theme(nobody).await, Err(RepoError::NotFound));
    assert_eq!(
        r.users.set_theme(nobody, "dark").await,
        Err(RepoError::NotFound)
    );
    r.users.anonymise(id, at(1)).await.unwrap();
    assert_eq!(r.users.theme(id).await, Err(RepoError::NotFound));
    assert_eq!(
        r.users.set_theme(id, "dark").await,
        Err(RepoError::NotFound)
    );
}

/// Erasure also removes the other sign-in methods and what the chat remembered; another
/// person's rows stay.
pub async fn erasure_removes_sign_in_methods_and_chat_memory(r: Repos) {
    use crate::IdpSource;
    let p = r
        .identity
        .create_provider(idp("gitlab", IdpSource::Admin))
        .await
        .unwrap();
    let ada = user(&r, "ada@x.test").await;
    let bob = user(&r, "bob@x.test").await;
    for (who, n) in [(ada, 1), (bob, 2)] {
        r.identity
            .link_identity(identity_row(who, p.id, &format!("sub-{n}")))
            .await
            .unwrap();
        r.identity
            .add_passkey(passkey_row(who, &format!("cred-{n}")))
            .await
            .unwrap();
        let item = crate::MemoryItemRow {
            id: Uuid::now_v7(),
            user_id: who,
            content: "likes tea".to_owned(),
            source: crate::MemorySource::User,
            conversation_id: None,
            created_at: T0,
            updated_at: T0,
        };
        r.chat.add_memory(item).await.unwrap();
    }
    r.users.anonymise(ada, at(1)).await.unwrap();
    assert_eq!(r.identity.identities_of(ada).await.unwrap(), vec![]);
    assert_eq!(r.identity.passkeys_of(ada).await.unwrap(), vec![]);
    assert_eq!(r.chat.memory(ada).await.unwrap(), vec![]);
    assert_eq!(r.identity.identities_of(bob).await.unwrap().len(), 1);
    assert_eq!(r.identity.passkeys_of(bob).await.unwrap().len(), 1);
    assert_eq!(r.chat.memory(bob).await.unwrap().len(), 1);
}
