//! Races. On SQLite they run on a real file with eight connections, except for `sqlite_memory`.

use futures::future::join_all;
use manthan_protocol::manthan::SignupSource;
use pretty_assertions::assert_eq;
use uuid::Uuid;

use super::suite::{
    FIRST, T0, at, hash, new_device, new_invite, new_key, new_model, new_session, new_user, redeem,
    user,
};
use crate::{
    EmailTokenPurpose, NewEmailToken, NewSession, NewUser, NewWaitlistEntry, RepoError, Repos,
    RevokeReason, UserFilter, WaitlistDecision,
};

const RACERS: u32 = 20;

/// Runs `f(0..RACERS)` in parallel tasks.
async fn race<T, F>(r: &Repos, f: impl Fn(Repos, u32) -> F) -> Vec<T>
where
    T: Send + 'static,
    F: Future<Output = T> + Send + 'static,
{
    let tasks: Vec<_> = (0..RACERS).map(|n| tokio::spawn(f(r.clone(), n))).collect();
    join_all(tasks)
        .await
        .into_iter()
        .map(Result::unwrap)
        .collect()
}

/// Splits results into winners and errors.
fn split<T>(results: Vec<Result<T, RepoError>>) -> (Vec<T>, Vec<RepoError>) {
    let mut out = (vec![], vec![]);
    for result in results {
        match result {
            Ok(v) => out.0.push(v),
            Err(e) => out.1.push(e),
        }
    }
    out
}

/// R2-4, T-SIGN-03.
pub async fn invite_concurrent_redemption_respects_max_uses(r: Repos) {
    for max_uses in [1, 3] {
        let invite = r
            .invites
            .create(new_invite(max_uses, max_uses))
            .await
            .unwrap();
        let id = invite.id;
        let results = race(&r, move |r, n| async move {
            let new = NewUser {
                signup_source: SignupSource::Invite,
                ..new_user(&format!("u{max_uses}-{n}@x"))
            };
            r.users
                .create(new, Some("phc".to_owned()), Some(redeem(id)))
                .await
        });
        let (created, refused) = split(results.await);
        assert_eq!(created.len(), max_uses as usize);
        assert_eq!(
            refused,
            vec![RepoError::Conflict("invite"); (RACERS - max_uses) as usize]
        );
        assert_eq!(r.invites.get(id).await.unwrap().uses_count, max_uses);
        assert_eq!(
            r.invites.redemptions(id).await.unwrap().len(),
            max_uses as usize
        );
    }
    let users = r.users.list(UserFilter::default(), FIRST).await.unwrap();
    assert_eq!(
        users.items.len(),
        4,
        "refused sign-ups leave no user behind"
    );
}

/// R2-5, T-DATA-07.
pub async fn refresh_rotation_creates_at_most_one_child(r: Repos) {
    let id = user(&r, "a@x").await;
    let root = r.sessions.create(new_session(id, 1000)).await.unwrap();
    let root_id = root.id;
    let results = race(&r, move |r, n| async move {
        let child = NewSession {
            family_id: root_id,
            ..new_session(id, n)
        };
        r.sessions.rotate(root_id, child, at(1)).await
    });
    let (children, refused) = split(results.await);
    assert_eq!(children.len(), 1);
    assert_eq!(
        refused,
        vec![RepoError::Conflict("reused"); RACERS as usize - 1]
    );
    let revoked = r
        .sessions
        .revoke_family(root_id, RevokeReason::ReuseDetected, at(2))
        .await;
    assert_eq!(revoked, Ok(2));
}

/// A refresh that overlaps "revoke everything" must not leave a live token.
pub async fn revocation_also_reaches_a_token_being_rotated(r: Repos) {
    for round in 0..15 {
        let id = user(&r, &format!("r{round}@x")).await;
        let root = r
            .sessions
            .create(new_session(id, round * 10))
            .await
            .unwrap();
        let child_hash = hash(round * 10 + 1);
        let child = NewSession {
            family_id: root.id,
            ..new_session(id, round * 10 + 1)
        };
        let (a, b) = (r.clone(), r.clone());
        let rotate = tokio::spawn(async move { a.sessions.rotate(root.id, child, at(1)).await });
        let revoke = tokio::spawn(async move {
            match round % 3 {
                0 => {
                    b.credentials
                        .change_password(id, "new", None, false, at(1))
                        .await
                }
                1 => b
                    .sessions
                    .revoke_family(root.id, RevokeReason::Logout, at(1))
                    .await
                    .map(drop),
                _ => b.users.soft_delete(id, at(1)).await,
            }
        });
        let _ = rotate.await.unwrap();
        revoke.await.unwrap().unwrap();
        match r.sessions.find_by_hash(&child_hash).await {
            Ok(child) => assert!(child.revoked_at.is_some(), "round {round}: token survived"),
            Err(e) => assert_eq!(e, RepoError::NotFound),
        }
        // Also when the user is deleted: nothing unrevoked is left to find later.
        let left = r
            .sessions
            .revoke_all_for_user(id, None, RevokeReason::Admin, at(2))
            .await;
        assert_eq!(left, Ok(0), "round {round}");
    }
}

pub async fn single_use_tokens_are_consumed_once(r: Repos) {
    let id = user(&r, "a@x").await;
    let purpose = EmailTokenPurpose::PasswordReset;
    let token = |n: u32| NewEmailToken {
        id: Uuid::now_v7(),
        user_id: id,
        purpose,
        token_hash: hash(n),
        email: "a@x".to_owned(),
        created_at: T0,
        expires_at: at(1000),
    };
    r.email_tokens.issue(token(1000)).await.unwrap();
    let results = race(&r, move |r, _| async move {
        r.email_tokens.consume(&hash(1000), purpose, at(1)).await
    });
    let (used, refused) = split(results.await);
    assert_eq!(used.len(), 1);
    assert_eq!(refused, vec![RepoError::NotFound; RACERS as usize - 1]);

    // Issued together, only the last one stays usable.
    let issued = race(&r, move |r, n| {
        let token = token(n);
        async move { r.email_tokens.issue(token).await }
    });
    assert_eq!(issued.await, vec![Ok(()); RACERS as usize]);
    let consume =
        |r: Repos, n| async move { r.email_tokens.consume(&hash(n), purpose, at(1)).await };
    assert_eq!(split(race(&r, consume).await).0.len(), 1);

    let code = r.device_codes.create(new_device(1)).await.unwrap().id;
    let decide = move |r: Repos, n: u32| async move {
        r.device_codes
            .decide(code, id, n.is_multiple_of(2), at(1))
            .await
    };
    let (decided, refused) = split(race(&r, decide).await);
    assert_eq!(decided.len(), 1);
    assert_eq!(
        refused,
        vec![RepoError::Conflict("decided"); RACERS as usize - 1]
    );

    let code = r.device_codes.create(new_device(2)).await.unwrap().id;
    r.device_codes.decide(code, id, true, at(1)).await.unwrap();
    let consume = move |r: Repos, _| async move { r.device_codes.consume(code, at(2)).await };
    let (consumed, refused) = split(race(&r, consume).await);
    assert_eq!(consumed.len(), 1);
    assert_eq!(
        refused,
        vec![RepoError::Conflict("consumed"); RACERS as usize - 1]
    );
}

pub async fn waitlist_join_and_decide_race_safely(r: Repos) {
    let joined = race(&r, |r, _| async move {
        let entry = NewWaitlistEntry {
            id: Uuid::now_v7(),
            email: "W@x".to_owned(),
            email_normalized: "w@x".to_owned(),
            display_name: String::new(),
            message: String::new(),
            ip: String::new(),
            created_at: T0,
        };
        r.waitlist.join(entry).await.unwrap().id
    });
    let joined = joined.await;
    assert_eq!(joined, vec![joined[0]; RACERS as usize]);
    let id = joined[0];
    let results = race(&r, move |r, n| async move {
        let approve = WaitlistDecision::Approve {
            by: None,
            note: String::new(),
            invite: new_invite(n, 1),
        };
        r.waitlist.decide(id, approve, at(1)).await
    });
    let (won, refused) = split(results.await);
    assert_eq!(won.len(), 1);
    assert_eq!(
        refused,
        vec![RepoError::Conflict("decided"); RACERS as usize - 1]
    );
    let filter = crate::InviteFilter {
        status: None,
        created_by: None,
        now: T0,
    };
    let invites = r.invites.list(filter, FIRST).await.unwrap().items;
    assert_eq!(invites.len(), 1, "the losers' invites are rolled back");
    assert_eq!(won[0].invite_id, Some(invites[0].id));
}

/// R2-8: no index can enforce this one.
pub async fn model_names_and_aliases_never_collide(r: Repos) {
    let base = r.models.create(new_model("base")).await.unwrap().id;
    let results = race(&r, move |r, n| async move {
        let name = format!("n{}", n / 2);
        if n % 2 == 0 {
            r.models.create(new_model(&name)).await.map(drop)
        } else {
            r.models.set_alias(&name, base, T0).await.map(drop)
        }
    });
    let (won, lost) = split(results.await);
    assert_eq!(
        (won.len(), lost.len()),
        (RACERS as usize / 2, RACERS as usize / 2)
    );
    assert!(
        lost.iter()
            .all(|e| matches!(e, RepoError::Conflict("name" | "alias")))
    );
    // Keys stay independent of all that.
    let id = user(&r, "k@x").await;
    let keys = race(&r, move |r, n| async move {
        r.api_keys.create(new_key(id, n)).await
    });
    assert_eq!(split(keys.await).0.len(), RACERS as usize);
}
