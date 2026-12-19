use manthan_protocol::manthan::admin::{BackendKind, LoadMode};
use manthan_protocol::manthan::{ApiKeyScope, SignupSource};
use pretty_assertions::assert_eq;

use super::*;

const T0: UnixMillis = UnixMillis(1_800_000_000_000);
const FIRST: PageReq = PageReq {
    limit: 10,
    after: None,
};

fn at(ms: i64) -> UnixMillis {
    UnixMillis(T0.0 + ms)
}

fn hash(n: u32) -> String {
    format!("{n:064x}")
}

fn conflict<T>(what: &'static str) -> Result<T> {
    Err(RepoError::Conflict(what))
}

fn new_user(email: &str) -> NewUser {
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

async fn user(r: &Repos, email: &str) -> Uuid {
    let row = r
        .users
        .create(new_user(email), Some("phc".to_owned()), None);
    row.await.unwrap().id
}

fn new_invite(n: u32, max_uses: u32) -> NewInvite {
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

fn redeem(invite_id: Uuid) -> RedeemInvite {
    RedeemInvite {
        invite_id,
        redemption_id: Uuid::now_v7(),
        ip: "192.0.2.1".to_owned(),
    }
}

fn new_session(user_id: Uuid, n: u32) -> NewSession {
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

fn new_key(user_id: Uuid, n: u32) -> NewApiKey {
    NewApiKey {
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

fn new_model(name: &str) -> NewModel {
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

fn new_device(n: u32) -> NewDeviceCode {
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

fn new_usage(user_id: Uuid, at: UnixMillis) -> NewUsageEvent {
    NewUsageEvent {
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

#[tokio::test]
async fn user_create_redeems_the_invite_or_changes_nothing() {
    let r = MemoryDb::repos();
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

#[tokio::test]
async fn email_is_unique_until_the_user_is_deleted() {
    let r = MemoryDb::repos();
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

#[tokio::test]
async fn credentials_of_deleted_or_disabled_user_do_not_resolve() {
    let r = MemoryDb::repos();
    let id = user(&r, "a@x").await;
    r.sessions.create(new_session(id, 1)).await.unwrap();
    r.api_keys.create(new_key(id, 1)).await.unwrap();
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
    let decided = r.device_codes.decide(device.id, id, true, at(1)).await;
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

#[tokio::test]
async fn rotate_allows_one_child_and_copies_the_family_facts() {
    let r = MemoryDb::repos();
    let id = user(&r, "a@x").await;
    let root = r.sessions.create(new_session(id, 1)).await.unwrap();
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
    assert!(matches!(foreign, Err(RepoError::Database(_))));
    let next = r.sessions.find_by_hash(&hash(2)).await.unwrap();
    assert_eq!(next.rotated_at, None);

    let reason = RevokeReason::ReuseDetected;
    let revoked = r.sessions.revoke_family(root.id, reason, at(7)).await;
    assert_eq!(revoked, Ok(2));
    let families = r.sessions.revoked_families_since(at(7)).await;
    assert_eq!(families, Ok(vec![root.id]));
}

#[tokio::test]
async fn change_password_keeps_one_family() {
    let r = MemoryDb::repos();
    let id = user(&r, "a@x").await;
    let keep = r.sessions.create(new_session(id, 1)).await.unwrap();
    r.sessions.create(new_session(id, 2)).await.unwrap();
    r.api_keys.create(new_key(id, 1)).await.unwrap();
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

#[tokio::test]
async fn anonymise_user_keeps_usage_history() {
    let r = MemoryDb::repos();
    let id = user(&r, "a@x").await;
    r.sessions.create(new_session(id, 1)).await.unwrap();
    let key = r.api_keys.create(new_key(id, 1)).await.unwrap();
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

#[tokio::test]
async fn waitlist_decides_once_and_inserts_the_invite() {
    let r = MemoryDb::repos();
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
    assert!(matches!(refused, Err(RepoError::Database(_))));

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

#[tokio::test]
async fn email_tokens_are_single_use_and_superseded() {
    let r = MemoryDb::repos();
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

#[tokio::test]
async fn device_codes_move_through_their_states() {
    let r = MemoryDb::repos();
    let id = user(&r, "a@x").await;
    let codes = &r.device_codes;
    let code = codes.create(new_device(1)).await.unwrap();
    assert_eq!(codes.create(new_device(2)).await, conflict("user_code"));
    assert_eq!(codes.count_pending_for_ip("192.0.2.1", T0).await, Ok(1));
    assert_eq!(codes.consume(code.id, at(1)).await, conflict("consumed"));
    codes.decide(code.id, id, false, at(1)).await.unwrap();
    let again = codes.decide(code.id, id, true, at(2)).await;
    assert_eq!(again, conflict("decided"));
    // The user code is free again once the first is decided.
    let second = codes.create(new_device(2)).await.unwrap();
    assert_eq!(codes.expire_before(at(1000)).await, Ok(1));
    let late = codes.decide(second.id, id, true, at(1000)).await;
    assert_eq!(late, conflict("decided"));
}

#[tokio::test]
async fn models_and_aliases_share_one_namespace() {
    let r = MemoryDb::repos();
    let m = r.models.create(new_model("big")).await.unwrap();
    r.models.set_alias("fast", m.id, T0).await.unwrap();
    assert_eq!(r.models.create(new_model("big")).await, conflict("name"));
    assert_eq!(r.models.create(new_model("fast")).await, conflict("alias"));
    assert_eq!(r.models.set_alias("big", m.id, T0).await, conflict("name"));
    r.models.soft_delete(m.id, at(1)).await.unwrap();
    assert_eq!(r.models.list_aliases().await, Ok(vec![]));
    r.models.create(new_model("fast")).await.unwrap();
}

#[tokio::test]
async fn sync_config_upserts_by_name_and_drops_missing_models() {
    let r = MemoryDb::repos();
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

#[tokio::test]
async fn plans_are_seeded_and_protected() {
    let r = MemoryDb::repos();
    assert_eq!(r.plans.get_by_name("admin").await.unwrap().id, PLAN_ADMIN);
    let builtin = r.plans.soft_delete(PLAN_FREE, T0).await;
    assert_eq!(builtin, conflict("builtin"));
    let new = NewPlan {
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

#[tokio::test]
async fn pages_are_newest_first_and_prefixes_unique() {
    let r = MemoryDb::repos();
    let id = user(&r, "a@x").await;
    let mut ids = vec![];
    for n in 1..=3 {
        ids.push(r.api_keys.create(new_key(id, n)).await.unwrap().id);
    }
    let dup = r.api_keys.create(new_key(id, 3)).await;
    assert_eq!(dup, conflict("prefix"));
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

#[tokio::test]
async fn usage_aggregates_by_utc_day() {
    let r = MemoryDb::repos();
    let id = user(&r, "a@x").await;
    let leap = UnixMillis(1_835_395_200_000); // 2028-02-29T00:00Z
    let events = vec![
        new_usage(id, UnixMillis(leap.0 - 1)),
        new_usage(id, leap),
        new_usage(id, UnixMillis(leap.0 + 86_400_000)),
    ];
    r.usage.insert_batch(events).await.unwrap();
    let q = UsageQuery {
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

#[tokio::test]
async fn flag_overrides_return_the_previous_value() {
    let r = MemoryDb::repos();
    let set = |v: Value| {
        let r = r.clone();
        async move { r.flags.set_override("k", &v, "", None, T0).await }
    };
    assert_eq!(set(1.into()).await, Ok(None));
    assert_eq!(set(2.into()).await, Ok(Some(1.into())));
    assert_eq!(r.flags.clear_override("k").await, Ok(Some(2.into())));
    assert_eq!(r.flags.clear_override("k").await, Ok(None));
}
