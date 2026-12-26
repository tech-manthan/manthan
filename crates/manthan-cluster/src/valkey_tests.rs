//! Against a real `valkey-server` (feature `valkey-tests`).

use std::sync::Arc;
use std::time::Duration;

use manthan_auth::{
    AttemptDecision, AttemptKey, AttemptLimiter as _, AttemptPolicy, FamilyState,
    MemoryAttemptLimiter, RevocationPeer as _, SessionRegistry, TtlCredentialCache,
};
use manthan_config::{ClusterConfig, ClusterMode, FailMode, Secret};
use manthan_flags::{FlagChange, FlagChangeFeed as _};
use manthan_protocol::time::{Clock, SystemClock, UnixMillis};
use manthan_router::RateLimitStore as _;
use pretty_assertions::assert_eq;
use uuid::Uuid;

use crate::testing::ValkeyServer;
use crate::{
    AuthTargets, Cluster, SharedAttemptLimiter, Valkey, ValkeyRateLimitStore, listen_auth,
};

fn valkey(server: &ValkeyServer) -> Valkey {
    Valkey::new(&Secret::new(server.url()), "test:", Duration::from_secs(1)).unwrap()
}

fn config(server: &ValkeyServer) -> ClusterConfig {
    ClusterConfig {
        mode: ClusterMode::Cluster,
        valkey_url: Some(Secret::new(server.url())),
        key_prefix: "test:".into(),
        valkey_timeout: Duration::from_secs(1),
        ..ClusterConfig::default()
    }
}

#[tokio::test]
async fn buckets_are_shared_and_refill_like_the_memory_store() {
    let server = ValkeyServer::start(None).await;
    let a = ValkeyRateLimitStore::new(valkey(&server), FailMode::Closed);
    let b = ValkeyRateLimitStore::new(valkey(&server), FailMode::Closed);
    assert_eq!(a.take("k", 1, 2, 0.5).await, Ok(1));
    assert_eq!(
        b.take("k", 1, 2, 0.5).await,
        Ok(0),
        "the other replica sees it"
    );
    let wait = a.take("k", 1, 2, 0.5).await.unwrap_err();
    assert!(
        (Duration::from_millis(1900)..=Duration::from_secs(2)).contains(&wait),
        "{wait:?}"
    );
    assert_eq!(b.take("k", 0, 2, 0.5).await, Ok(0), "peeking is free");
    assert_eq!(a.take("big", 3, 2, 1.0).await, Err(Duration::MAX));
    assert_eq!(a.take("zero", 1, 0, 0.0).await, Err(Duration::MAX));
    // A little past the hint: the hint and Valkey's clock are only as exact as a millisecond, and
    // on a busy machine sleeping to the edge can land a few milliseconds early.
    tokio::time::sleep(wait + Duration::from_millis(50)).await;
    assert_eq!(b.take("k", 1, 2, 0.5).await, Ok(0), "refilled one");
    assert_eq!(a.check().await, Ok(()));
}

#[tokio::test]
async fn counters_and_slots_are_shared() {
    let server = ValkeyServer::start(None).await;
    let a = ValkeyRateLimitStore::new(valkey(&server), FailMode::Closed);
    let b = ValkeyRateLimitStore::new(valkey(&server), FailMode::Closed);
    assert_eq!(a.add_daily("d", 5).await, 5);
    assert_eq!(b.add_daily("d", 7).await, 12);
    assert_eq!((a.get_daily("d").await, a.get_daily("none").await), (12, 0));
    assert_eq!(a.add_daily("max", u64::MAX).await, i64::MAX as u64);
    assert_eq!(a.add_daily("max", 1).await, i64::MAX as u64, "saturates");
    let ttl = Duration::from_millis(300);
    assert_eq!(a.add_window("w", 2, ttl).await, 2);
    assert_eq!(b.add_window("w", 3, Duration::from_secs(60)).await, 5);
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(
        a.get_window("w").await,
        0,
        "lives for the first write's ttl"
    );

    let lease = Duration::from_millis(400);
    assert!(a.acquire_slot("s", "r1", 2, lease).await);
    assert!(b.acquire_slot("s", "r2", 2, lease).await);
    assert!(!a.acquire_slot("s", "r3", 2, lease).await);
    assert!(a.acquire_slot("s", "r1", 2, lease).await, "a holder renews");
    b.release_slot("s", "r2").await;
    assert!(a.acquire_slot("s", "r3", 2, lease).await);
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(
        b.acquire_slot("s", "r4", 1, lease).await,
        "dead holders' slots expire"
    );
}

#[tokio::test]
async fn an_outage_fails_closed_or_open_as_configured() {
    let mut server = ValkeyServer::start(None).await;
    let closed = ValkeyRateLimitStore::new(valkey(&server), FailMode::Closed);
    let open = ValkeyRateLimitStore::new(valkey(&server), FailMode::Open);
    assert_eq!(closed.take("k", 1, 5, 1.0).await, Ok(4));
    server.kill();
    assert_eq!(
        closed.take("k", 1, 5, 1.0).await,
        Err(Duration::from_secs(1))
    );
    assert_eq!(open.take("k", 1, 5, 1.0).await, Ok(4));
    assert_eq!(closed.get_daily("d").await, 0);
    assert!(
        !closed
            .acquire_slot("s", "h", 1, Duration::from_secs(1))
            .await
    );
    assert!(open.acquire_slot("s", "h", 1, Duration::from_secs(1)).await);
    assert!(closed.check().await.is_err());
    // It comes back on its own.
    let server = ValkeyServer::start_on(server.port(), None).await;
    assert_eq!(closed.check().await, Ok(()));
    assert_eq!(
        closed.take("k", 1, 5, 1.0).await,
        Ok(4),
        "a new server starts empty"
    );
    drop(server);
}

#[tokio::test]
async fn passwords_are_sent_and_wrong_ones_refused() {
    let server = ValkeyServer::start(Some("s3cret")).await;
    valkey(&server).ping().await.unwrap();
    let wrong = format!("redis://:nope@127.0.0.1:{}", server.port());
    let wrong = Valkey::new(&Secret::new(wrong), "t:", Duration::from_secs(1)).unwrap();
    let error = wrong.ping().await.unwrap_err().to_string();
    assert!(
        error.contains("authentication failed") && !error.contains("nope"),
        "{error}"
    );
}

fn targets(clock: &Arc<dyn Clock>) -> AuthTargets {
    AuthTargets {
        sessions: Arc::new(SessionRegistry::new()),
        cache: Arc::new(TtlCredentialCache::new(clock.clone())),
        attempts: Arc::new(MemoryAttemptLimiter::new(clock.clone())),
        clock: clock.clone(),
    }
}

async fn eventually(what: &str, mut check: impl FnMut() -> bool) {
    for _ in 0..100 {
        if check() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("{what} did not happen within a second");
}

#[tokio::test]
async fn revocations_throttles_and_flag_changes_reach_the_other_replica() {
    let mut server = ValkeyServer::start(None).await;
    let clock: Arc<dyn Clock> = Arc::new(SystemClock);
    let (a, b) = (
        Cluster::connect(&config(&server)).await.unwrap(),
        Cluster::connect(&config(&server)).await.unwrap(),
    );
    assert_ne!(a.node_id, b.node_id);
    let (ta, tb) = (targets(&clock), targets(&clock));
    listen_auth(
        &a.subscription,
        a.node_id.clone(),
        ta.clone(),
        a.stop_token(),
    );
    listen_auth(
        &b.subscription,
        b.node_id.clone(),
        tb.clone(),
        b.stop_token(),
    );

    let family = Uuid::now_v7();
    a.bus.family_revoked(family, clock.now());
    eventually("revocation", || {
        tb.sessions.state(family) == FamilyState::Revoked
    })
    .await;

    let limiter = SharedAttemptLimiter::new(ta.attempts.clone(), a.bus.clone());
    let key = AttemptKey {
        scope: "login_ip",
        subject: "198.51.100.9".into(),
    };
    let policy = AttemptPolicy::Window {
        max: 1,
        window: Duration::from_mins(1),
    };
    limiter.record_failure(&key, &policy);
    eventually("throttle", || {
        matches!(
            tb.attempts.check(&key, &policy),
            AttemptDecision::Blocked { .. }
        )
    })
    .await;

    let (fa, fb) = (Arc::new(a.flag_feed()), Arc::new(b.flag_feed()));
    let mut heard = fb.subscribe();
    let change = FlagChange {
        origin: a.node_id.clone(),
        keys: vec![],
    };
    fa.publish(change.clone()).await.unwrap();
    let got = tokio::time::timeout(Duration::from_secs(1), heard.recv()).await;
    assert_eq!(got.unwrap().unwrap(), change);

    // Valkey restarts: the subscriber comes back and reports a missed-message reload.
    let port = server.port();
    server.kill();
    let _server = ValkeyServer::start_on(port, None).await;
    let reload = tokio::time::timeout(Duration::from_secs(10), heard.recv()).await;
    assert_eq!(
        reload.unwrap().unwrap().origin,
        "",
        "reconnection means reload everything"
    );
    eventually("resubscribed", || b.subscription.is_connected()).await;
    let later = Uuid::now_v7();
    a.bus.family_revoked(later, UnixMillis(clock.now().0));
    eventually("revocation after the restart", || {
        tb.sessions.state(later) == FamilyState::Revoked
    })
    .await;

    a.announce(crate::NodeInfo {
        node_id: a.node_id.clone(),
        version: "1".into(),
        jwt_kid: "j".into(),
        sealing_key_id: "s".into(),
        started_at: 1,
        seen_at: 0,
        leads: vec![],
    });
    let mut nodes = Vec::new();
    for _ in 0..100 {
        nodes = a.nodes().await.unwrap();
        if !nodes.is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(nodes.len(), 1);
    assert_eq!(nodes[0].node_id, a.node_id);
}

/// The ACL the Valkey guide recommends is enough for everything the server does.
#[tokio::test]
async fn the_documented_acl_is_enough() {
    let server = ValkeyServer::start(None).await;
    let admin = valkey(&server);
    let acl: [&[u8]; 16] = [
        b"ACL",
        b"SETUSER",
        b"manthan",
        b"on",
        b">acl-test-pw",
        b"resetkeys",
        b"~test:*",
        b"resetchannels",
        b"&test:*",
        b"-@all",
        b"+@connection",
        b"+@read",
        b"+@write",
        b"+@pubsub",
        b"+@scripting",
        b"+@keyspace",
    ];
    admin.cmd(&acl).await.unwrap();
    admin
        .cmd(&[b"ACL", b"SETUSER", b"manthan", b"-@dangerous", b"+time"])
        .await
        .unwrap();
    let url = format!("redis://manthan:acl-test-pw@127.0.0.1:{}", server.port());
    let config = ClusterConfig {
        valkey_url: Some(Secret::new(url)),
        ..config(&server)
    };
    let cluster = Cluster::connect(&config).await.unwrap();
    let store = ValkeyRateLimitStore::new(cluster.valkey.clone(), FailMode::Closed);
    assert_eq!(store.take("k", 1, 2, 1.0).await, Ok(1));
    assert_eq!(store.add_daily("d", 3).await, 3);
    assert_eq!(store.add_window("w", 3, Duration::from_secs(5)).await, 3);
    assert!(
        store
            .acquire_slot("s", "h", 1, Duration::from_secs(5))
            .await
    );
    store.release_slot("s", "h").await;
    let stops = cluster.chat_stops();
    let conversation = Uuid::now_v7();
    stops
        .started(conversation, Duration::from_secs(5))
        .await
        .unwrap();
    assert!(!stops.stop(conversation).await.unwrap());
    stops.finished(conversation).await.unwrap();
    let feed = cluster.flag_feed();
    let mut heard = feed.subscribe();
    eventually("subscribed", || cluster.subscription.is_connected()).await;
    let change = FlagChange {
        origin: "x".into(),
        keys: vec!["a.b".into()],
    };
    feed.publish(change.clone()).await.unwrap();
    let got = tokio::time::timeout(Duration::from_secs(1), heard.recv()).await;
    assert_eq!(got.unwrap().unwrap(), change);
    cluster.announce(crate::NodeInfo {
        node_id: cluster.node_id.clone(),
        version: "1".into(),
        jwt_kid: "j".into(),
        sealing_key_id: "s".into(),
        started_at: 1,
        seen_at: 0,
        leads: vec![],
    });
    let mut found = 0;
    for _ in 0..100 {
        found = cluster.nodes().await.unwrap().len();
        if found == 1 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(found, 1);
}

/// "Stop" reaches the replica writing the answer, and a newer answer elsewhere stops the older.
#[tokio::test]
async fn a_chat_stop_reaches_the_replica_writing_the_answer() {
    let server = ValkeyServer::start(None).await;
    let node = |id: &str| ClusterConfig {
        node_id: id.into(),
        ..config(&server)
    };
    let (a, b) = (
        Cluster::connect(&node("a")).await.unwrap(),
        Cluster::connect(&node("b")).await.unwrap(),
    );
    let heard = |cluster: &Cluster| {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel::<Uuid>();
        crate::listen_chat_stops(
            &cluster.subscription,
            cluster.node_id.clone(),
            cluster.stop_token(),
            move |conversation| {
                let _ = tx.send(conversation);
            },
        );
        rx
    };
    let (mut on_a, mut on_b) = (heard(&a), heard(&b));
    eventually("subscribed", || {
        a.subscription.is_connected() && b.subscription.is_connected()
    })
    .await;
    let (sa, sb) = (a.chat_stops(), b.chat_stops());
    let conversation = Uuid::now_v7();
    let ttl = Duration::from_secs(60);

    assert!(!sb.stop(conversation).await.unwrap(), "nobody writes yet");
    sa.started(conversation, ttl).await.unwrap();
    assert!(
        !sa.stop(conversation).await.unwrap(),
        "A stops its own in process"
    );
    assert!(sb.stop(conversation).await.unwrap());
    assert_eq!(next(&mut on_a).await, Some(conversation));

    // A newer answer on B stops A's; A's end then leaves B's note alone.
    sb.started(conversation, ttl).await.unwrap();
    assert_eq!(next(&mut on_a).await, Some(conversation));
    sa.finished(conversation).await.unwrap();
    assert!(sa.stop(conversation).await.unwrap(), "B still writes");
    assert_eq!(next(&mut on_b).await, Some(conversation));
    sb.finished(conversation).await.unwrap();
    assert!(!sa.stop(conversation).await.unwrap(), "finished");
    assert!(on_a.try_recv().is_err() && on_b.try_recv().is_err());

    // The note expires with its time limit, so a dead writer is not asked forever.
    sa.started(conversation, Duration::from_millis(200))
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert!(!sb.stop(conversation).await.unwrap());
}

async fn next(rx: &mut tokio::sync::mpsc::UnboundedReceiver<Uuid>) -> Option<Uuid> {
    tokio::time::timeout(Duration::from_secs(2), rx.recv())
        .await
        .ok()
        .flatten()
}

/// Concurrency slots of the Valkey store last their lease unless renewed.
#[tokio::test]
async fn stream_slots_have_the_configured_lease() {
    let server = ValkeyServer::start(None).await;
    let store = ValkeyRateLimitStore::new(valkey(&server), FailMode::Closed)
        .with_slot_lease(Duration::from_secs(2));
    let lease = store.slot_lease().unwrap();
    assert_eq!(lease, Duration::from_secs(2));
    let other = ValkeyRateLimitStore::new(valkey(&server), FailMode::Closed);
    assert!(store.acquire_slot("streams:user:u", "r1", 1, lease).await);
    assert!(!other.acquire_slot("streams:user:u", "r2", 1, lease).await);
    // Renewed by its holder before the lease ends: still held after it.
    tokio::time::sleep(Duration::from_millis(1200)).await;
    assert!(store.acquire_slot("streams:user:u", "r1", 1, lease).await);
    tokio::time::sleep(Duration::from_millis(1200)).await;
    assert!(!other.acquire_slot("streams:user:u", "r2", 1, lease).await);
    // Not renewed (its replica died): free after the lease.
    tokio::time::sleep(Duration::from_millis(2100)).await;
    assert!(other.acquire_slot("streams:user:u", "r2", 1, lease).await);
}
