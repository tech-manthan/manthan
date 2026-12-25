//! `leader_leases` through [`crate::SqlLeader`], on every SQL target, with the semantics of the
//! in-memory fake: take a free or expired lease, keep your own, give it up on release.

use std::sync::Arc;
use std::time::Duration;

use manthan_protocol::time::{Clock, FakeClock, UnixMillis};

use super::Target;
use crate::{LeaderElection, Leadership};

const T: UnixMillis = UnixMillis(1_797_638_400_000);

async fn one_replica_leads(target: Target) {
    let clock = Arc::new(FakeClock::new(T));
    let a = target.db.leader("a", clock.clone() as Arc<dyn Clock>);
    let b = target.db.leader("b", clock.clone() as Arc<dyn Clock>);
    assert!(a.holder().starts_with("a-") && a.holder() != b.holder());
    let ttl = Duration::from_secs(30);
    let first = a.acquire("retention", ttl).await.unwrap();
    let Leadership::Leader { term, until } = first else {
        panic!("{first:?}")
    };
    assert_eq!((term, until), (1, T.saturating_add(ttl)));
    assert_eq!(
        b.acquire("retention", ttl).await.unwrap(),
        Leadership::Follower {
            holder: Some(a.holder().to_owned())
        }
    );
    assert!(!b.renew("retention", ttl).await.unwrap().is_leader());
    assert!(
        b.acquire("other", ttl).await.unwrap().is_leader(),
        "per job"
    );
    clock.advance(Duration::from_secs(20));
    assert!(matches!(
        a.renew("retention", ttl).await.unwrap(),
        Leadership::Leader { term: 1, .. }
    ));
    clock.advance(Duration::from_secs(31));
    assert!(
        !a.renew("retention", ttl).await.unwrap().is_leader(),
        "an expired lease is not renewed"
    );
    assert!(matches!(
        b.acquire("retention", ttl).await.unwrap(),
        Leadership::Leader { term: 2, .. }
    ));
    assert!(!a.acquire("retention", ttl).await.unwrap().is_leader());
    b.release("retention").await.unwrap();
    a.release("retention").await.unwrap(); // not the holder: changes nothing
    assert!(matches!(
        a.acquire("retention", ttl).await.unwrap(),
        Leadership::Leader { term: 3, .. }
    ));
    target.close().await;
}

/// Many replicas race for one lease at the same moment; exactly one wins.
async fn racing_replicas_get_one_leader(target: Target) {
    let clock: Arc<dyn Clock> = Arc::new(FakeClock::new(T));
    let leaders: Vec<_> = (0..8)
        .map(|n| Arc::new(target.db.leader(&format!("r{n}"), clock.clone())))
        .collect();
    let tasks = leaders.iter().map(|l| {
        let l = l.clone();
        tokio::spawn(async move { l.acquire("sweep", Duration::from_secs(30)).await })
    });
    let mut won = 0;
    for task in tasks {
        if task.await.unwrap().unwrap().is_leader() {
            won += 1;
        }
    }
    assert_eq!(won, 1);
    target.close().await;
}

macro_rules! on_targets {
    ($($target:ident),+) => {$(
        mod $target {
            #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
            async fn one_replica_leads_until_its_lease_expires() {
                super::one_replica_leads(super::Target::$target().await).await;
            }

            #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
            async fn racing_replicas_get_one_leader() {
                super::racing_replicas_get_one_leader(super::Target::$target().await).await;
            }
        }
    )+};
}

on_targets!(sqlite_file);
#[cfg(feature = "pg-tests")]
on_targets!(postgres);
