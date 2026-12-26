//! What every `OrgRepo` must do, and the org and team columns of usage events. Run by `suite!`
//! on the in-memory fakes, SQLite and Postgres.

use pretty_assertions::assert_eq;
use serde_json::json;
use uuid::Uuid;

use super::suite::{FIRST, NO_GUARD, T0, at, conflict, hash, new_key, new_usage, user};
use crate::repo::{RepoError, Repos};
use crate::rows::{UsageGroupBy, UsageQuery};
use crate::tenancy::*;

fn new_org(slug: &str) -> NewOrganization {
    NewOrganization {
        id: Uuid::now_v7(),
        slug: slug.to_owned(),
        display_name: slug.to_uppercase(),
        plan_id: None,
        created_by: None,
        created_at: T0,
    }
}

fn membership(org_id: Uuid, user_id: Uuid, role: OrgRole) -> NewMembership {
    NewMembership {
        id: Uuid::now_v7(),
        org_id,
        user_id,
        role,
        source: MembershipSource::Manual,
        created_at: T0,
    }
}

async fn org_with_owner(r: &Repos, slug: &str, owner: Uuid) -> OrganizationRow {
    let new = new_org(slug);
    let id = new.id;
    r.orgs
        .create(new, membership(id, owner, OrgRole::Owner))
        .await
        .unwrap()
}

fn new_team(org_id: Uuid, slug: &str) -> NewTeam {
    NewTeam {
        id: Uuid::now_v7(),
        org_id,
        slug: slug.to_owned(),
        display_name: slug.to_owned(),
        description: String::new(),
        external_id: None,
        created_at: T0,
    }
}

pub async fn orgs_are_created_found_listed_and_updated(r: Repos) {
    let alice = user(&r, "alice@x").await;
    let a = org_with_owner(&r, "acme", alice).await;
    assert_eq!(a.budget_alert_percent, 80);
    assert_eq!(a.settings, json!({}));
    assert_eq!(r.orgs.get(a.id).await.unwrap(), a);
    assert_eq!(r.orgs.get_by_slug("acme").await.unwrap().id, a.id);
    let dup = new_org("acme");
    let dup_id = dup.id;
    let second = r
        .orgs
        .create(dup, membership(dup_id, alice, OrgRole::Owner))
        .await;
    assert_eq!(second, conflict("slug"));
    assert_eq!(r.orgs.get(dup_id).await, Err(RepoError::NotFound));

    let b = org_with_owner(&r, "globex", alice).await;
    let mine = r.orgs.list_for_user(alice).await.unwrap();
    let roles: Vec<_> = mine
        .iter()
        .map(|(o, role)| (o.slug.clone(), *role))
        .collect();
    assert_eq!(
        roles,
        [
            ("acme".to_owned(), OrgRole::Owner),
            ("globex".to_owned(), OrgRole::Owner)
        ]
    );
    let all = r.orgs.list(FIRST).await.unwrap();
    assert_eq!(all.items.len(), 2);
    assert_eq!(all.items[0].id, b.id, "newest first");

    let patch = OrganizationPatch {
        slug: Some("acme-two".to_owned()),
        display_name: Some("Acme Two".to_owned()),
        budget_tokens_per_month: Some(Some(1000)),
        budget_alert_percent: Some(50),
        require_mfa: Some(true),
        settings: Some(json!({"k": 1})),
        ..OrganizationPatch::default()
    };
    let changed = r.orgs.update(a.id, patch, at(5)).await.unwrap();
    assert_eq!(changed.slug, "acme-two");
    assert_eq!(changed.budget_tokens_per_month, Some(1000));
    assert_eq!(changed.budget_alert_percent, 50);
    assert!(changed.require_mfa);
    assert_eq!(changed.updated_at, at(5));
    assert_eq!(changed.plan_id, None, "not named, not changed");
    let alerted = OrganizationPatch {
        budget_alerted_at: Some(Some(at(6))),
        ..OrganizationPatch::default()
    };
    let changed = r.orgs.update(a.id, alerted, at(6)).await.unwrap();
    assert_eq!(changed.budget_alerted_at, Some(at(6)));
    assert_eq!(changed.budget_tokens_per_month, Some(1000));
    let clear = OrganizationPatch {
        budget_tokens_per_month: Some(None),
        budget_alerted_at: Some(None),
        ..OrganizationPatch::default()
    };
    let changed = r.orgs.update(a.id, clear, at(7)).await.unwrap();
    assert_eq!(changed.budget_tokens_per_month, None);
    assert_eq!(changed.budget_alerted_at, None);
    let taken = OrganizationPatch {
        slug: Some("globex".to_owned()),
        ..OrganizationPatch::default()
    };
    assert_eq!(r.orgs.update(a.id, taken, at(8)).await, conflict("slug"));
}

pub async fn members_and_the_last_owner(r: Repos) {
    let alice = user(&r, "alice@x").await;
    let bob = user(&r, "bob@x").await;
    let org = org_with_owner(&r, "acme", alice).await;
    let added = r
        .orgs
        .add_member(membership(org.id, bob, OrgRole::Member))
        .await
        .unwrap();
    assert_eq!(added.role, OrgRole::Member);
    assert_eq!(added.external_id, None);
    assert_eq!(
        r.orgs
            .add_member(membership(org.id, bob, OrgRole::Viewer))
            .await,
        conflict("member")
    );
    let ghost = r
        .orgs
        .add_member(membership(org.id, Uuid::now_v7(), OrgRole::Member))
        .await;
    assert!(matches!(ghost, Err(RepoError::ForeignKey(_))), "{ghost:?}");
    assert_eq!(r.orgs.members(org.id, FIRST).await.unwrap().items.len(), 2);
    assert_eq!(r.orgs.count_owners(org.id).await, Ok(1));
    assert_eq!(r.orgs.count_members(org.id).await, Ok(2));

    assert_eq!(
        r.orgs.set_role(org.id, alice, OrgRole::Admin, at(1)).await,
        conflict("last_owner")
    );
    assert_eq!(
        r.orgs.remove_member(org.id, alice, at(1)).await,
        conflict("last_owner")
    );
    let bob_owner = r.orgs.set_role(org.id, bob, OrgRole::Owner, at(2)).await;
    assert_eq!(bob_owner.unwrap().role, OrgRole::Owner);
    r.orgs
        .set_role(org.id, alice, OrgRole::Viewer, at(3))
        .await
        .unwrap();
    assert_eq!(
        r.orgs.membership(org.id, alice).await.unwrap().role,
        OrgRole::Viewer
    );
    r.orgs.remove_member(org.id, alice, at(4)).await.unwrap();
    assert_eq!(
        r.orgs.membership(org.id, alice).await,
        Err(RepoError::NotFound)
    );
    assert_eq!(
        r.orgs.remove_member(org.id, alice, at(4)).await,
        Err(RepoError::NotFound)
    );
    assert_eq!(
        r.orgs.set_role(org.id, alice, OrgRole::Member, at(4)).await,
        Err(RepoError::NotFound)
    );
}

pub async fn external_ids_are_unique_in_an_org(r: Repos) {
    let alice = user(&r, "alice@x").await;
    let bob = user(&r, "bob@x").await;
    let a = org_with_owner(&r, "acme", alice).await;
    let b = org_with_owner(&r, "globex", bob).await;
    r.orgs
        .add_member(membership(a.id, bob, OrgRole::Member))
        .await
        .unwrap();
    let set = r
        .orgs
        .set_member_external_id(a.id, bob, Some("00u1".to_owned()), at(1))
        .await
        .unwrap();
    assert_eq!(set.external_id.as_deref(), Some("00u1"));
    assert_eq!(
        r.orgs
            .member_by_external_id(a.id, "00u1")
            .await
            .unwrap()
            .user_id,
        bob
    );
    assert_eq!(
        r.orgs
            .set_member_external_id(a.id, alice, Some("00u1".to_owned()), at(1))
            .await,
        conflict("external_id")
    );
    // Another org may use the same directory id.
    r.orgs
        .set_member_external_id(b.id, bob, Some("00u1".to_owned()), at(1))
        .await
        .unwrap();
    assert_eq!(
        r.orgs.member_by_external_id(b.id, "nope").await,
        Err(RepoError::NotFound)
    );
}

pub async fn teams_hold_only_members_of_their_org(r: Repos) {
    let alice = user(&r, "alice@x").await;
    let bob = user(&r, "bob@x").await;
    let a = org_with_owner(&r, "acme", alice).await;
    let b = org_with_owner(&r, "globex", bob).await;
    let team = r.orgs.create_team(new_team(a.id, "eng")).await.unwrap();
    assert_eq!(
        r.orgs.create_team(new_team(a.id, "eng")).await,
        conflict("slug")
    );
    r.orgs.create_team(new_team(b.id, "eng")).await.unwrap();
    assert_eq!(
        r.orgs.get_team(b.id, team.id).await,
        Err(RepoError::NotFound),
        "another org's id"
    );
    let member = |user_id| TeamMemberRow {
        team_id: team.id,
        org_id: a.id,
        user_id,
        source: TeamMembershipSource::Manual,
        created_at: T0,
    };
    assert_eq!(
        r.orgs.add_team_member(member(bob)).await,
        conflict("not_a_member")
    );
    r.orgs.add_team_member(member(alice)).await.unwrap();
    r.orgs.add_team_member(member(alice)).await.unwrap();
    assert_eq!(r.orgs.team_members(a.id, team.id).await.unwrap().len(), 1);
    assert_eq!(r.orgs.teams_of(a.id, alice).await.unwrap()[0].id, team.id);
    assert_eq!(r.orgs.teams_of(b.id, alice).await.unwrap().len(), 0);

    let patch = TeamPatch {
        slug: Some("platform".to_owned()),
        display_name: Some("Platform".to_owned()),
        external_id: Some(Some("grp-1".to_owned())),
        ..TeamPatch::default()
    };
    let changed = r.orgs.update_team(a.id, team.id, patch, at(1)).await;
    let changed = changed.unwrap();
    assert_eq!(
        (changed.slug.as_str(), changed.external_id.as_deref()),
        ("platform", Some("grp-1"))
    );
    assert_eq!(
        r.orgs
            .update_team(b.id, team.id, TeamPatch::default(), at(1))
            .await,
        Err(RepoError::NotFound)
    );

    // Leaving the org leaves its teams.
    r.orgs
        .add_member(membership(a.id, bob, OrgRole::Member))
        .await
        .unwrap();
    r.orgs.add_team_member(member(bob)).await.unwrap();
    r.orgs.remove_member(a.id, bob, at(2)).await.unwrap();
    assert_eq!(r.orgs.team_members(a.id, team.id).await.unwrap().len(), 1);
    assert_eq!(
        r.orgs.remove_team_member(a.id, team.id, bob).await,
        Err(RepoError::NotFound)
    );
    r.orgs
        .remove_team_member(a.id, team.id, alice)
        .await
        .unwrap();

    assert_eq!(
        r.orgs.delete_team(b.id, team.id, at(3)).await,
        Err(RepoError::NotFound)
    );
    r.orgs.delete_team(a.id, team.id, at(3)).await.unwrap();
    assert_eq!(
        r.orgs.get_team(a.id, team.id).await,
        Err(RepoError::NotFound)
    );
    assert_eq!(r.orgs.teams(a.id).await.unwrap().len(), 0);
    // The slug is free again.
    r.orgs
        .create_team(new_team(a.id, "platform"))
        .await
        .unwrap();
}

pub async fn removing_a_member_revokes_their_org_keys(r: Repos) {
    let alice = user(&r, "alice@x").await;
    let bob = user(&r, "bob@x").await;
    let org = org_with_owner(&r, "acme", alice).await;
    r.orgs
        .add_member(membership(org.id, bob, OrgRole::Member))
        .await
        .unwrap();
    let in_org = r
        .api_keys
        .create(
            crate::rows::NewApiKey {
                org_id: Some(org.id),
                ..new_key(bob, 1)
            },
            NO_GUARD,
        )
        .await
        .unwrap();
    assert_eq!(in_org.org_id, Some(org.id));
    let personal = r.api_keys.create(new_key(bob, 2), NO_GUARD).await.unwrap();
    let alices = r
        .api_keys
        .create(
            crate::rows::NewApiKey {
                org_id: Some(org.id),
                ..new_key(alice, 3)
            },
            NO_GUARD,
        )
        .await
        .unwrap();
    r.orgs.remove_member(org.id, bob, at(9)).await.unwrap();
    let key = |p: &str| {
        let r = r.clone();
        let p = p.to_owned();
        async move { r.api_keys.find_by_prefix(&p).await.unwrap() }
    };
    assert_eq!(key(&in_org.prefix).await.revoked_at, Some(at(9)));
    assert_eq!(key(&personal.prefix).await.revoked_at, None);
    assert_eq!(key(&alices.prefix).await.revoked_at, None);

    // Deleting the org revokes every key that acts in it, and its SCIM tokens.
    let token = r
        .orgs
        .create_scim_token(NewScimToken {
            id: Uuid::now_v7(),
            org_id: org.id,
            name: "okta".to_owned(),
            prefix: "mks_abcdefgh".to_owned(),
            token_hash: hash(77),
            created_by: Some(alice),
            created_at: T0,
        })
        .await
        .unwrap();
    r.orgs.soft_delete(org.id, at(10)).await.unwrap();
    assert_eq!(key(&alices.prefix).await.revoked_at, Some(at(10)));
    assert_eq!(key(&personal.prefix).await.revoked_at, None);
    assert_eq!(r.orgs.get(org.id).await, Err(RepoError::NotFound));
    assert_eq!(
        r.orgs.membership(org.id, alice).await,
        Err(RepoError::NotFound)
    );
    assert_eq!(r.orgs.list_for_user(alice).await.unwrap().len(), 0);
    assert_eq!(
        r.orgs.scim_token_by_prefix(&token.prefix).await,
        Err(RepoError::NotFound)
    );
    assert_eq!(
        r.orgs.soft_delete(org.id, at(11)).await,
        Err(RepoError::NotFound)
    );
    // The slug can be used again.
    org_with_owner(&r, "acme", alice).await;
}

pub async fn scim_tokens_are_found_by_prefix_until_revoked(r: Repos) {
    let alice = user(&r, "alice@x").await;
    let a = org_with_owner(&r, "acme", alice).await;
    let b = org_with_owner(&r, "globex", alice).await;
    let token = |org_id, n: u32| NewScimToken {
        id: Uuid::now_v7(),
        org_id,
        name: format!("t{n}"),
        prefix: format!("mks_{n:08}"),
        token_hash: hash(n),
        created_by: None,
        created_at: T0,
    };
    let t = r.orgs.create_scim_token(token(a.id, 1)).await.unwrap();
    assert_eq!(
        r.orgs.create_scim_token(token(b.id, 1)).await,
        conflict("token")
    );
    assert_eq!(
        r.orgs.scim_token_by_prefix(&t.prefix).await.unwrap().org_id,
        a.id
    );
    r.orgs.scim_token_used(t.id, at(3)).await.unwrap();
    assert_eq!(
        r.orgs.scim_tokens(a.id).await.unwrap()[0].last_used_at,
        Some(at(3))
    );
    assert_eq!(r.orgs.scim_tokens(b.id).await.unwrap().len(), 0);
    assert_eq!(
        r.orgs.revoke_scim_token(b.id, t.id, at(4)).await,
        Err(RepoError::NotFound),
        "another org's token"
    );
    r.orgs.revoke_scim_token(a.id, t.id, at(4)).await.unwrap();
    r.orgs.revoke_scim_token(a.id, t.id, at(5)).await.unwrap();
    assert_eq!(
        r.orgs.scim_tokens(a.id).await.unwrap()[0].revoked_at,
        Some(at(4))
    );
    assert_eq!(
        r.orgs.scim_token_by_prefix(&t.prefix).await,
        Err(RepoError::NotFound)
    );
}

pub async fn usage_events_carry_org_and_team(r: Repos) {
    let alice = user(&r, "alice@x").await;
    let org = org_with_owner(&r, "acme", alice).await;
    let team = r.orgs.create_team(new_team(org.id, "eng")).await.unwrap();
    let mut personal = new_usage(alice, at(1));
    personal.prompt_tokens = 10;
    let mut in_org = new_usage(alice, at(2));
    in_org.prompt_tokens = 20;
    in_org.org_id = Some(org.id);
    let mut in_team = new_usage(alice, at(3));
    in_team.prompt_tokens = 30;
    in_team.org_id = Some(org.id);
    in_team.team_id = Some(team.id);
    r.usage
        .insert_batch(vec![personal, in_org, in_team.clone()])
        .await
        .unwrap();
    let q = |group_by, org_id, team_id| UsageQuery {
        from: T0,
        to: at(100),
        group_by,
        user_id: None,
        model_name: None,
        status: None,
        org_id,
        team_id,
    };
    let by_org = r.usage.aggregate(q(UsageGroupBy::Org, None, None)).await;
    let by_org: Vec<_> = by_org
        .unwrap()
        .into_iter()
        .map(|b| (b.bucket, b.prompt_tokens))
        .collect();
    assert_eq!(by_org, [(String::new(), 10), (org.id.to_string(), 50)]);
    let teams = r
        .usage
        .aggregate(q(UsageGroupBy::Team, Some(org.id), None))
        .await
        .unwrap();
    let teams: Vec<_> = teams.into_iter().map(|b| (b.bucket, b.requests)).collect();
    assert_eq!(teams, [(String::new(), 1), (team.id.to_string(), 1)]);
    let events = r
        .usage
        .events(q(UsageGroupBy::Day, Some(org.id), Some(team.id)), FIRST)
        .await
        .unwrap();
    assert_eq!(events.items, [in_team]);
}

/// Refused requests counted per minute (`usage_rejections`) add to every usage total, next to the
/// `rejected` rows that older servers wrote one by one.
#[allow(clippy::too_many_lines)] // Every reader on one data set.
pub async fn counted_refusals_add_to_every_total(r: Repos) {
    use manthan_protocol::error::ErrorCode;
    use manthan_protocol::time::UnixMillis;

    use crate::rows::{DAY_MS, RejectionBucket, RejectionCount, UsageStatus};

    let alice = user(&r, "alice@x").await;
    let bob = user(&r, "bob@x").await;
    let key = r
        .api_keys
        .create(new_key(alice, 1), NO_GUARD)
        .await
        .unwrap()
        .id;
    let org = org_with_owner(&r, "acme", alice).await;
    let team = r.orgs.create_team(new_team(org.id, "eng")).await.unwrap();
    let ok = crate::NewUsageEvent {
        prompt_tokens: 10,
        completion_tokens: 2,
        ..new_usage(alice, T0)
    };
    let old_row = crate::NewUsageEvent {
        status: UsageStatus::Rejected,
        error_code: Some(ErrorCode::QueueFull),
        prompt_tokens: 0,
        completion_tokens: 0,
        ..new_usage(bob, at(1))
    };
    r.usage
        .insert_batch(vec![ok.clone(), old_row.clone()])
        .await
        .unwrap();
    let mine = RejectionBucket {
        minute: T0,
        user_id: Some(alice),
        api_key_id: Some(key),
        org_id: Some(org.id),
        team_id: Some(team.id),
        model_name: "m".to_owned(),
        error_code: Some(ErrorCode::QueueFull),
    };
    let next_day = RejectionBucket {
        minute: UnixMillis(T0.0 + DAY_MS),
        user_id: Some(bob),
        api_key_id: None,
        org_id: None,
        team_id: None,
        model_name: "m2".to_owned(),
        error_code: Some(ErrorCode::RateLimitExceeded),
    };
    let count = |bucket: &RejectionBucket, requests| RejectionCount {
        bucket: bucket.clone(),
        requests,
    };
    let first = vec![
        count(&mine, 3),
        count(&next_day, 4),
        count(&mine.other(), 6),
    ];
    r.usage.add_rejections(first).await.unwrap();
    // A second write adds to the same row.
    r.usage.add_rejections(vec![count(&mine, 2)]).await.unwrap();
    // A count of nothing, or a minute that is not one, is refused and changes nothing.
    let bad = vec![count(&mine, 1), count(&next_day, 0)];
    assert!(r.usage.add_rejections(bad).await.is_err());
    let odd = RejectionBucket {
        minute: at(1),
        ..mine.clone()
    };
    assert!(r.usage.add_rejections(vec![count(&odd, 1)]).await.is_err());

    let q = |group_by| UsageQuery {
        from: UnixMillis(0),
        to: UnixMillis(i64::MAX),
        group_by,
        user_id: None,
        model_name: None,
        status: None,
        org_id: None,
        team_id: None,
    };
    let totals = |buckets: Vec<manthan_protocol::manthan::admin::UsageBucket>| -> Vec<_> {
        buckets
            .into_iter()
            .map(|b| (b.bucket, b.requests, b.rejected, b.prompt_tokens))
            .collect()
    };
    let by_model = r.usage.aggregate(q(UsageGroupBy::Model)).await.unwrap();
    assert_eq!(
        totals(by_model),
        [("m".to_owned(), 13, 12, 10), ("m2".to_owned(), 4, 4, 0)]
    );
    let by_user = totals(r.usage.aggregate(q(UsageGroupBy::User)).await.unwrap());
    let mut expected = vec![
        (String::new(), 6, 6, 0),
        (alice.to_string(), 6, 5, 10),
        (bob.to_string(), 5, 5, 0),
    ];
    expected.sort();
    assert_eq!(by_user, expected);
    let by_day = totals(r.usage.aggregate(q(UsageGroupBy::Day)).await.unwrap());
    assert_eq!(
        by_day,
        [
            (crate::rows::utc_date(T0), 13, 12, 10),
            (crate::rows::utc_date(next_day.minute), 4, 4, 0)
        ]
    );
    let by_key = totals(r.usage.aggregate(q(UsageGroupBy::ApiKey)).await.unwrap());
    assert_eq!(
        by_key,
        [(String::new(), 12, 11, 10), (key.to_string(), 5, 5, 0)]
    );
    let teams = UsageQuery {
        org_id: Some(org.id),
        ..q(UsageGroupBy::Team)
    };
    let teams = totals(r.usage.aggregate(teams).await.unwrap());
    assert_eq!(teams, [(team.id.to_string(), 5, 5, 0)]);
    // The status filter: rejected counts them, any other status does not.
    let refused = UsageQuery {
        user_id: Some(alice),
        status: Some(UsageStatus::Rejected),
        ..q(UsageGroupBy::Model)
    };
    let refused = totals(r.usage.aggregate(refused).await.unwrap());
    assert_eq!(refused, [("m".to_owned(), 5, 5, 0)]);
    let only_ok = UsageQuery {
        status: Some(UsageStatus::Ok),
        ..q(UsageGroupBy::Model)
    };
    let only_ok = totals(r.usage.aggregate(only_ok).await.unwrap());
    assert_eq!(only_ok, [("m".to_owned(), 1, 0, 10)]);
    // The range: half-open, by the start of the minute.
    let later = UsageQuery {
        from: UnixMillis(T0.0 + 1),
        ..q(UsageGroupBy::Model)
    };
    let later = totals(r.usage.aggregate(later).await.unwrap());
    assert_eq!(
        later,
        [("m".to_owned(), 1, 1, 0), ("m2".to_owned(), 4, 4, 0)]
    );
    assert_eq!(r.usage.totals_since(T0).await, Ok((17, 12)));
    // Not listed as events.
    let events = r.usage.events(q(UsageGroupBy::Day), FIRST).await.unwrap();
    assert_eq!(events.items, [old_row, ok]);
    // Retention prunes them with the events: two events and two rows of the first day.
    let pruned = r.usage.delete_before(UnixMillis(T0.0 + DAY_MS)).await;
    assert_eq!(pruned, Ok(4));
    assert_eq!(r.usage.totals_since(UnixMillis(0)).await, Ok((4, 0)));
}
