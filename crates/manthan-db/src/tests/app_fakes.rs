//! The in-memory fakes of the organisation, sign-in, chat, file and cluster traits keep the
//! contract that other crates test against: isolation by owner and org, single use, last owner,
//! branches and leases.

use std::sync::Arc;
use std::time::Duration;

use futures::StreamExt as _;
use manthan_protocol::time::{FakeClock, UnixMillis};
use pretty_assertions::assert_eq;
use serde_json::json;
use uuid::Uuid;

use crate::testing::{MemoryAppDb, MemoryFileStore, MemoryLeader, MemoryLeases};
use crate::{
    ChallengePurpose, ConversationFilter, ConversationRepo, ConversationRow, FileStore,
    FileStoreError, IdentityRepo, LeaderElection, MembershipSource, MessageRole, MessageRow,
    MessageStatus, NewAuthChallenge, NewMembership, NewOrganization, NewTeam, OrgRepo, OrgRole,
    PageReq, Reader, RepoError, ShareLinkRow, ShareVisibility, TeamMemberRow, TeamMembershipSource,
};

const T: UnixMillis = UnixMillis(1_800_000_000_000);
const PAGE: PageReq = PageReq {
    limit: 50,
    after: None,
};

fn org(slug: &str) -> NewOrganization {
    NewOrganization {
        id: Uuid::now_v7(),
        slug: slug.to_owned(),
        display_name: slug.to_owned(),
        plan_id: None,
        created_by: None,
        created_at: T,
    }
}

fn member(org_id: Uuid, user_id: Uuid, role: OrgRole) -> NewMembership {
    NewMembership {
        id: Uuid::now_v7(),
        org_id,
        user_id,
        role,
        source: MembershipSource::Manual,
        created_at: T,
    }
}

#[tokio::test]
async fn orgs_are_isolated_and_keep_an_owner() {
    let db = MemoryAppDb::new();
    let (alice, bob) = (Uuid::now_v7(), Uuid::now_v7());
    let a = org("acme");
    let a = db
        .create(a.clone(), member(a.id, alice, OrgRole::Owner))
        .await
        .unwrap();
    let b = org("beta");
    let b = db
        .create(b.clone(), member(b.id, bob, OrgRole::Owner))
        .await
        .unwrap();
    assert_eq!(
        db.create(org("acme"), member(Uuid::now_v7(), alice, OrgRole::Owner))
            .await,
        Err(RepoError::Conflict("slug"))
    );

    // A team of one org is not reachable through the other.
    let team = NewTeam {
        id: Uuid::now_v7(),
        org_id: a.id,
        slug: "core".into(),
        display_name: "Core".into(),
        description: String::new(),
        external_id: None,
        created_at: T,
    };
    let team = db.create_team(team).await.unwrap();
    assert_eq!(db.get_team(b.id, team.id).await, Err(RepoError::NotFound));
    let join = |org_id, user_id| TeamMemberRow {
        team_id: team.id,
        org_id,
        user_id,
        source: TeamMembershipSource::Manual,
        created_at: T,
    };
    assert_eq!(
        db.add_team_member(join(b.id, bob)).await,
        Err(RepoError::NotFound)
    );
    assert_eq!(
        db.add_team_member(join(a.id, bob)).await,
        Err(RepoError::Conflict("not_a_member"))
    );
    db.add_team_member(join(a.id, alice)).await.unwrap();

    // The last owner cannot leave or be demoted; with a second owner it can.
    assert_eq!(
        db.set_role(a.id, alice, OrgRole::Admin, T).await,
        Err(RepoError::Conflict("last_owner"))
    );
    assert_eq!(
        db.remove_member(a.id, alice, UnixMillis(5)).await,
        Err(RepoError::Conflict("last_owner"))
    );
    db.add_member(member(a.id, bob, OrgRole::Owner))
        .await
        .unwrap();
    db.remove_member(a.id, alice, UnixMillis(5)).await.unwrap();
    assert_eq!(db.team_members(a.id, team.id).await.unwrap(), []);
    let orgs: Vec<_> = db
        .list_for_user(bob)
        .await
        .unwrap()
        .into_iter()
        .map(|(o, _)| o.slug)
        .collect();
    assert_eq!(orgs, ["acme", "beta"]);
}

fn conversation(user_id: Uuid) -> ConversationRow {
    ConversationRow {
        id: Uuid::now_v7(),
        user_id,
        org_id: None,
        project_id: None,
        title: "Plans".into(),
        model: String::new(),
        instructions: String::new(),
        pinned: false,
        archived_at: None,
        current_leaf_id: None,
        created_at: T,
        updated_at: T,
    }
}

fn message(conversation_id: Uuid, parent_id: Option<Uuid>, text: &str) -> MessageRow {
    MessageRow {
        id: Uuid::now_v7(),
        conversation_id,
        parent_id,
        role: MessageRole::User,
        content: json!([{"type": "text", "text": text}]),
        model: None,
        status: MessageStatus::Complete,
        error_code: None,
        prompt_tokens: 0,
        completion_tokens: 0,
        finish_reason: None,
        created_at: T,
    }
}

#[tokio::test]
async fn conversations_belong_to_their_owner_and_branch() {
    let db = MemoryAppDb::new();
    let (alice, mallory) = (Uuid::now_v7(), Uuid::now_v7());
    let c = db.create_conversation(conversation(alice)).await.unwrap();
    assert_eq!(
        db.conversation(Reader::Owner(mallory), c.id).await,
        Err(RepoError::NotFound)
    );
    let root = db
        .append_message(alice, message(c.id, None, "hi"))
        .await
        .unwrap();
    assert_eq!(
        db.append_message(mallory, message(c.id, None, "x")).await,
        Err(RepoError::NotFound)
    );
    let first = db
        .append_message(alice, message(c.id, Some(root.id), "one"))
        .await
        .unwrap();
    let second = db
        .append_message(alice, message(c.id, Some(root.id), "two"))
        .await
        .unwrap();
    assert_eq!(
        db.conversation(Reader::Owner(alice), c.id)
            .await
            .unwrap()
            .current_leaf_id,
        Some(second.id)
    );

    let other = db.create_conversation(conversation(alice)).await.unwrap();
    let cross = message(other.id, Some(root.id), "cross");
    assert!(matches!(
        db.append_message(alice, cross).await,
        Err(RepoError::ForeignKey(_))
    ));

    // A share shows the path to its message only, and dies with a revoke.
    let share = ShareLinkRow {
        id: Uuid::now_v7(),
        conversation_id: c.id,
        created_by: alice,
        visibility: ShareVisibility::Public,
        org_id: None,
        token_hash: "ab".repeat(32),
        upto_message_id: first.id,
        show_name: false,
        created_at: T,
        expires_at: None,
        revoked_at: None,
    };
    let share = db.create_share(share).await.unwrap();
    let (_, _, path) = db.shared(&share.token_hash, T).await.unwrap();
    let ids: Vec<_> = path.iter().map(|m| m.id).collect();
    assert_eq!(ids, [root.id, first.id]);
    db.revoke_share(alice, share.id, T).await.unwrap();
    assert!(db.shared(&share.token_hash, T).await.is_err());

    let filter = ConversationFilter {
        q: Some("TWO".into()),
        ..ConversationFilter::default()
    };
    let found = ConversationRepo::list(&*db, Reader::Owner(alice), filter, PAGE)
        .await
        .unwrap();
    assert_eq!(found.items.len(), 1);
    assert_eq!(
        ConversationRepo::list(
            &*db,
            Reader::Owner(mallory),
            ConversationFilter::default(),
            PAGE
        )
        .await
        .unwrap()
        .items,
        []
    );
    db.delete_conversation(alice, c.id).await.unwrap();
    assert_eq!(
        db.messages(Reader::Owner(alice), c.id).await,
        Err(RepoError::NotFound)
    );
}

#[tokio::test]
async fn challenges_totp_steps_and_recovery_codes_are_single_use() {
    let db = MemoryAppDb::new();
    let user = Uuid::now_v7();
    let new = NewAuthChallenge {
        id: Uuid::now_v7(),
        purpose: ChallengePurpose::MagicLink,
        token_hash: "cd".repeat(32),
        user_id: Some(user),
        email_normalized: Some("a@x".into()),
        data: json!({}),
        ip: String::new(),
        created_at: T,
        expires_at: T.saturating_add(Duration::from_mins(10)),
    };
    db.create_challenge(new.clone()).await.unwrap();
    let wrong = db
        .consume_challenge(ChallengePurpose::EmailCode, &new.token_hash, T)
        .await;
    assert_eq!(wrong, Err(RepoError::NotFound));
    db.consume_challenge(new.purpose, &new.token_hash, T)
        .await
        .unwrap();
    let again = db.consume_challenge(new.purpose, &new.token_hash, T).await;
    assert_eq!(again, Err(RepoError::NotFound));

    db.put_pending_totp(user, "sealed", T).await.unwrap();
    db.confirm_totp(user, 100, vec!["ef".repeat(32)], T)
        .await
        .unwrap();
    assert_eq!(
        db.put_pending_totp(user, "x", T).await,
        Err(RepoError::Conflict("confirmed"))
    );
    assert!(!db.advance_totp_step(user, 100, T).await.unwrap());
    assert!(db.advance_totp_step(user, 101, T).await.unwrap());
    assert!(
        db.use_recovery_code(user, &"ef".repeat(32), T)
            .await
            .unwrap()
    );
    assert!(
        !db.use_recovery_code(user, &"ef".repeat(32), T)
            .await
            .unwrap()
    );
    assert_eq!(db.unused_recovery_codes(user).await.unwrap(), 0);
}

#[tokio::test]
async fn file_store_refuses_too_much_and_keeps_nothing() {
    let store = MemoryFileStore::default();
    let body = || -> crate::ByteStream {
        Box::pin(futures::stream::iter([Ok(bytes::Bytes::from_static(
            b"hello",
        ))]))
    };
    let stored = store.put("k1", body(), 5).await.unwrap();
    assert_eq!(stored.bytes, 5);
    assert_eq!(stored.sha256.len(), 64);
    assert_eq!(
        store.put("k2", body(), 4).await,
        Err(FileStoreError::TooLarge { limit: 4 })
    );
    assert_eq!(store.keys(), ["k1"]);
    let mut back = store.get("k1").await.unwrap();
    assert_eq!(back.next().await.unwrap().unwrap(), "hello");
}

#[tokio::test]
async fn one_replica_leads_until_its_lease_expires() {
    let clock = Arc::new(FakeClock::new(T));
    let leases = Arc::new(MemoryLeases::default());
    let a = MemoryLeader::new("a", leases.clone(), clock.clone());
    let b = MemoryLeader::new("b", leases, clock.clone());
    let ttl = Duration::from_secs(30);
    assert!(a.acquire("retention", ttl).await.unwrap().is_leader());
    assert!(!b.acquire("retention", ttl).await.unwrap().is_leader());
    assert!(a.renew("retention", ttl).await.unwrap().is_leader());
    clock.advance(Duration::from_secs(31));
    assert!(b.acquire("retention", ttl).await.unwrap().is_leader());
    assert!(!a.renew("retention", ttl).await.unwrap().is_leader());
    b.release("retention").await.unwrap();
    assert!(a.acquire("retention", ttl).await.unwrap().is_leader());
}

#[tokio::test]
async fn a_leader_job_runs_on_one_replica_and_moves_on_release() {
    use std::sync::atomic::{AtomicU32, Ordering};

    let clock: Arc<dyn manthan_protocol::time::Clock> =
        Arc::new(manthan_protocol::time::SystemClock);
    let leases = Arc::new(MemoryLeases::default());
    let counts = [Arc::new(AtomicU32::new(0)), Arc::new(AtomicU32::new(0))];
    let stops = [
        tokio_util::sync::CancellationToken::new(),
        tokio_util::sync::CancellationToken::new(),
    ];
    let mut tasks = Vec::new();
    for (n, name) in ["a", "b"].into_iter().enumerate() {
        let leader: Arc<dyn LeaderElection> =
            Arc::new(MemoryLeader::new(name, leases.clone(), clock.clone()));
        let count = counts[n].clone();
        tasks.push(tokio::spawn(crate::run_leader_job(
            leader,
            "sweep",
            Duration::from_millis(600),
            Duration::from_millis(50),
            stops[n].clone(),
            move |_term| {
                let count = count.clone();
                async move {
                    count.fetch_add(1, Ordering::SeqCst);
                }
            },
        )));
        // `a` asks first.
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    tokio::time::sleep(Duration::from_millis(500)).await;
    let (a, b) = (
        counts[0].load(Ordering::SeqCst),
        counts[1].load(Ordering::SeqCst),
    );
    assert!(a > 3 && b == 0, "a {a}, b {b}");
    stops[0].cancel();
    tasks.remove(0).await.unwrap();
    // Released: `b` takes over at its next renewal (a third of the lease).
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(counts[1].load(Ordering::SeqCst) > 0);
    stops[1].cancel();
    tasks.remove(0).await.unwrap();
}
