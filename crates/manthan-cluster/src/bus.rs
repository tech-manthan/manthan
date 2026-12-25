//! What one replica tells the others through Valkey pub/sub: revoked sessions, credential-cache
//! invalidations, login-throttle counts and flag changes.
//!
//! The database stays the source of truth. These messages only make a change visible on every
//! replica at once instead of after a cache entry expires (5 s) or the next database sync
//! (sessions 5 s, flags `cluster.flags_poll_interval`). A lost message therefore delays a change
//! and never loses it; after a reconnection each replica drops its credential cache and reloads
//! its flags, because it may have missed messages.

use std::collections::HashSet;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use manthan_auth::{
    ApiKeyAuth, AttemptDecision, AttemptKey, AttemptLimiter, AttemptPolicy, CredentialCache,
    MemoryAttemptLimiter, RevocationPeer, SessionRegistry, TtlCredentialCache, UserAuth,
};
use manthan_flags::{FeedError, FlagChange, FlagChangeFeed};
use manthan_protocol::time::{Clock, UnixMillis};
use serde::{Deserialize, Serialize};
use tokio::sync::{broadcast, mpsc};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::valkey::{Subscription, Valkey};

/// Channel of auth events (after `cluster.key_prefix`).
pub const AUTH_CHANNEL: &str = "events:auth";
/// Channel of flag changes.
pub const FLAGS_CHANNEL: &str = "events:flags";

/// Messages waiting to be published; more are dropped (and caught up by the database).
const QUEUE: usize = 4096;

/// One auth event (fields as their names say; times in Unix milliseconds).
#[allow(missing_docs)]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AuthEvent {
    /// A session family was revoked.
    FamilyRevoked { family: Uuid, at: i64 },
    /// Every credential of a user was revoked.
    UserRevoked { user: Uuid, at: i64 },
    /// A user's role, status or plan changed.
    UserChanged { user: Uuid },
    /// One API key changed.
    KeyChanged { prefix: String },
    /// Every cached API key is stale.
    KeysCleared,
    /// A login-throttle failure was counted.
    AttemptFailed {
        scope: String,
        subject: String,
        policy: Policy,
    },
    /// A login-throttle counter was reset after a success.
    AttemptReset { scope: String, subject: String },
}

/// [`AttemptPolicy`] on the wire (durations in milliseconds).
#[allow(missing_docs)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Policy {
    /// `Window`.
    Window { max: u32, window_ms: u64 },
    /// `Backoff`.
    Backoff {
        free: u32,
        base_ms: u64,
        max_backoff_ms: u64,
    },
}

fn ms(d: Duration) -> u64 {
    u64::try_from(d.as_millis()).unwrap_or(u64::MAX)
}

impl From<&AttemptPolicy> for Policy {
    fn from(p: &AttemptPolicy) -> Self {
        match *p {
            AttemptPolicy::Window { max, window } => Self::Window {
                max,
                window_ms: ms(window),
            },
            AttemptPolicy::Backoff {
                free,
                base,
                max_backoff,
            } => Self::Backoff {
                free,
                base_ms: ms(base),
                max_backoff_ms: ms(max_backoff),
            },
        }
    }
}

impl From<Policy> for AttemptPolicy {
    fn from(p: Policy) -> Self {
        match p {
            Policy::Window { max, window_ms } => Self::Window {
                max,
                window: Duration::from_millis(window_ms),
            },
            Policy::Backoff {
                free,
                base_ms,
                max_backoff_ms,
            } => Self::Backoff {
                free,
                base: Duration::from_millis(base_ms),
                max_backoff: Duration::from_millis(max_backoff_ms),
            },
        }
    }
}

#[derive(Serialize, Deserialize)]
struct Envelope<T> {
    origin: String,
    #[serde(flatten)]
    body: T,
}

/// Throttle scopes are `&'static str` in the limiter; names from other replicas are interned,
/// at most this many.
const MAX_SCOPES: usize = 64;

fn intern(scope: &str) -> Option<&'static str> {
    static SCOPES: OnceLock<Mutex<HashSet<&'static str>>> = OnceLock::new();
    let mut scopes = SCOPES
        .get_or_init(Mutex::default)
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    if let Some(known) = scopes.get(scope) {
        return Some(known);
    }
    if scopes.len() >= MAX_SCOPES || scope.len() > 64 {
        return None;
    }
    // Bounded by MAX_SCOPES, so leaking is bounded.
    let leaked: &'static str = Box::leak(scope.to_owned().into_boxed_str());
    scopes.insert(leaked);
    Some(leaked)
}

/// Sends auth events to the other replicas, from code that cannot wait (the auth traits are
/// synchronous): messages are queued and published by a task.
#[derive(Clone)]
pub struct AuthBus {
    origin: String,
    queue: mpsc::Sender<AuthEvent>,
}

impl std::fmt::Debug for AuthBus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AuthBus")
            .field("origin", &self.origin)
            .finish_non_exhaustive()
    }
}

impl AuthBus {
    /// Starts the publisher task. `origin` is this replica's id.
    #[must_use]
    pub fn start(valkey: Valkey, origin: String, stop: CancellationToken) -> Self {
        let (queue, mut rx) = mpsc::channel::<AuthEvent>(QUEUE);
        let from = origin.clone();
        tokio::spawn(async move {
            loop {
                let event = tokio::select! {
                    () = stop.cancelled() => return,
                    event = rx.recv() => match event { Some(e) => e, None => return },
                };
                let envelope = Envelope {
                    origin: from.clone(),
                    body: event,
                };
                let Ok(bytes) = serde_json::to_vec(&envelope) else {
                    continue;
                };
                if let Err(error) = valkey.publish(AUTH_CHANNEL, &bytes).await {
                    tracing::warn!(%error, "auth event not published; other replicas catch up from the database");
                }
            }
        });
        Self { origin, queue }
    }

    /// Queues an event; drops it (with a warning) when the queue is full.
    pub fn send(&self, event: AuthEvent) {
        if self.queue.try_send(event).is_err() {
            tracing::warn!("auth event queue full; other replicas catch up from the database");
        }
    }
}

impl RevocationPeer for AuthBus {
    fn family_revoked(&self, family: Uuid, at: UnixMillis) {
        self.send(AuthEvent::FamilyRevoked { family, at: at.0 });
    }

    fn user_revoked(&self, user: Uuid, at: UnixMillis) {
        self.send(AuthEvent::UserRevoked { user, at: at.0 });
    }
}

/// [`CredentialCache`] of a cluster: the 5-second cache in this process, and every invalidation
/// also sent to the other replicas.
pub struct SharedCredentialCache {
    local: Arc<TtlCredentialCache>,
    bus: AuthBus,
}

impl SharedCredentialCache {
    /// Wraps `local`.
    #[must_use]
    pub fn new(local: Arc<TtlCredentialCache>, bus: AuthBus) -> Self {
        Self { local, bus }
    }
}

impl CredentialCache for SharedCredentialCache {
    fn get_api_key(&self, prefix: &str) -> Option<Arc<ApiKeyAuth>> {
        self.local.get_api_key(prefix)
    }
    fn put_api_key(&self, prefix: &str, value: Arc<ApiKeyAuth>) {
        self.local.put_api_key(prefix, value);
    }
    fn get_user(&self, id: Uuid) -> Option<Arc<UserAuth>> {
        self.local.get_user(id)
    }
    fn put_user(&self, id: Uuid, value: Arc<UserAuth>) {
        self.local.put_user(id, value);
    }
    fn invalidate_api_key(&self, prefix: &str) {
        self.local.invalidate_api_key(prefix);
        self.bus.send(AuthEvent::KeyChanged {
            prefix: prefix.to_owned(),
        });
    }
    fn invalidate_user(&self, id: Uuid) {
        self.local.invalidate_user(id);
        self.bus.send(AuthEvent::UserChanged { user: id });
    }
    fn clear_api_keys(&self) {
        self.local.clear_api_keys();
        self.bus.send(AuthEvent::KeysCleared);
    }
}

/// [`AttemptLimiter`] of a cluster: counts in this process, and every count and reset also
/// applied on the other replicas, so a guesser gets no more tries by spreading them.
pub struct SharedAttemptLimiter {
    local: Arc<MemoryAttemptLimiter>,
    bus: AuthBus,
}

impl SharedAttemptLimiter {
    /// Wraps `local`.
    #[must_use]
    pub fn new(local: Arc<MemoryAttemptLimiter>, bus: AuthBus) -> Self {
        Self { local, bus }
    }
}

impl AttemptLimiter for SharedAttemptLimiter {
    fn check(&self, key: &AttemptKey, policy: &AttemptPolicy) -> AttemptDecision {
        self.local.check(key, policy)
    }
    fn record_failure(&self, key: &AttemptKey, policy: &AttemptPolicy) {
        self.local.record_failure(key, policy);
        self.bus.send(AuthEvent::AttemptFailed {
            scope: key.scope.to_owned(),
            subject: key.subject.clone(),
            policy: policy.into(),
        });
    }
    fn reset(&self, key: &AttemptKey) {
        self.local.reset(key);
        self.bus.send(AuthEvent::AttemptReset {
            scope: key.scope.to_owned(),
            subject: key.subject.clone(),
        });
    }
}

/// Where received events are applied: this process's registry, cache and limiter.
#[derive(Clone)]
pub struct AuthTargets {
    /// Session families.
    pub sessions: Arc<SessionRegistry>,
    /// The local part of the credential cache.
    pub cache: Arc<TtlCredentialCache>,
    /// The local part of the attempt limiter.
    pub attempts: Arc<MemoryAttemptLimiter>,
    /// Wall-clock time.
    pub clock: Arc<dyn Clock>,
}

impl AuthTargets {
    /// Applies an event from another replica.
    pub fn apply(&self, event: AuthEvent) {
        let now = self.clock.now();
        match event {
            AuthEvent::FamilyRevoked { family, .. } => {
                self.sessions.apply_family_revoked(family, now);
            }
            AuthEvent::UserRevoked { user, at } => {
                self.sessions.apply_user_revoked(user, UnixMillis(at), now);
                self.cache.invalidate_user(user);
                self.cache.clear_api_keys();
            }
            AuthEvent::UserChanged { user } => self.cache.invalidate_user(user),
            AuthEvent::KeyChanged { prefix } => self.cache.invalidate_api_key(&prefix),
            AuthEvent::KeysCleared => self.cache.clear_api_keys(),
            AuthEvent::AttemptFailed {
                scope,
                subject,
                policy,
            } => {
                if let Some(scope) = intern(&scope) {
                    let key = AttemptKey { scope, subject };
                    self.attempts.record_failure(&key, &policy.into());
                }
            }
            AuthEvent::AttemptReset { scope, subject } => {
                if let Some(scope) = intern(&scope) {
                    self.attempts.reset(&AttemptKey { scope, subject });
                }
            }
        }
    }
}

/// Applies the auth events of the other replicas until `stop`. After a reconnection the cache is
/// dropped, since invalidations may have been missed.
pub fn listen_auth(
    subscription: &Subscription,
    origin: String,
    targets: AuthTargets,
    stop: CancellationToken,
) {
    let mut messages = subscription.messages();
    let mut reconnected = subscription.reconnected();
    tokio::spawn(async move {
        loop {
            tokio::select! {
                () = stop.cancelled() => return,
                _ = reconnected.recv() => targets.cache.clear(),
                message = messages.recv() => match message {
                    Ok((channel, payload)) if channel == AUTH_CHANNEL => {
                        match serde_json::from_slice::<Envelope<AuthEvent>>(&payload) {
                            Ok(e) if e.origin != origin => targets.apply(e.body),
                            Ok(_) => {}
                            Err(error) => tracing::warn!(%error, "unreadable auth event"),
                        }
                    }
                    Ok(_) => {}
                    Err(broadcast::error::RecvError::Lagged(_)) => targets.cache.clear(),
                    Err(broadcast::error::RecvError::Closed) => return,
                },
            }
        }
    });
}

/// [`FlagChangeFeed`] over Valkey pub/sub. A reconnection is delivered as a change with no keys
/// (reload everything), because changes may have been missed meanwhile.
pub struct ValkeyFlagChangeFeed {
    valkey: Valkey,
    sender: broadcast::Sender<FlagChange>,
}

impl ValkeyFlagChangeFeed {
    /// Forwards the flag messages of `subscription` until `stop`.
    #[must_use]
    pub fn start(valkey: Valkey, subscription: &Subscription, stop: CancellationToken) -> Self {
        let (sender, _) = broadcast::channel(256);
        let forward = sender.clone();
        let mut messages = subscription.messages();
        let mut reconnected = subscription.reconnected();
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    () = stop.cancelled() => return,
                    _ = reconnected.recv() => {
                        let _ = forward.send(FlagChange { origin: String::new(), keys: Vec::new() });
                    }
                    message = messages.recv() => match message {
                        Ok((channel, payload)) if channel == FLAGS_CHANNEL => {
                            match serde_json::from_slice::<FlagChange>(&payload) {
                                Ok(change) => { let _ = forward.send(change); }
                                Err(error) => tracing::warn!(%error, "unreadable flag change"),
                            }
                        }
                        Ok(_) => {}
                        Err(broadcast::error::RecvError::Lagged(_)) => {
                            let _ = forward.send(FlagChange { origin: String::new(), keys: Vec::new() });
                        }
                        Err(broadcast::error::RecvError::Closed) => return,
                    },
                }
            }
        });
        Self { valkey, sender }
    }
}

#[async_trait]
impl FlagChangeFeed for ValkeyFlagChangeFeed {
    async fn publish(&self, change: FlagChange) -> Result<(), FeedError> {
        let bytes = serde_json::to_vec(&change).map_err(|e| FeedError(e.to_string()))?;
        self.valkey
            .publish(FLAGS_CHANNEL, &bytes)
            .await
            .map(|_| ())
            .map_err(|e| FeedError(e.to_string()))
    }

    fn subscribe(&self) -> broadcast::Receiver<FlagChange> {
        self.sender.subscribe()
    }
}

#[cfg(test)]
mod tests {
    use manthan_protocol::time::FakeClock;

    use super::*;

    #[test]
    fn events_round_trip_and_are_applied() {
        let event = AuthEvent::AttemptFailed {
            scope: "login_ip".into(),
            subject: "198.51.100.7".into(),
            policy: Policy::Window {
                max: 1,
                window_ms: 60_000,
            },
        };
        let wire = serde_json::to_string(&Envelope {
            origin: "a".to_owned(),
            body: event.clone(),
        })
        .unwrap();
        let back: Envelope<AuthEvent> = serde_json::from_str(&wire).unwrap();
        assert_eq!((back.origin.as_str(), &back.body), ("a", &event));

        let clock: Arc<dyn Clock> = Arc::new(FakeClock::new(UnixMillis(1_000_000)));
        let targets = AuthTargets {
            sessions: Arc::new(SessionRegistry::new()),
            cache: Arc::new(TtlCredentialCache::new(clock.clone())),
            attempts: Arc::new(MemoryAttemptLimiter::new(clock.clone())),
            clock,
        };
        targets.apply(event);
        let key = AttemptKey {
            scope: "login_ip",
            subject: "198.51.100.7".into(),
        };
        let policy = AttemptPolicy::Window {
            max: 1,
            window: Duration::from_mins(1),
        };
        assert!(matches!(
            targets.attempts.check(&key, &policy),
            AttemptDecision::Blocked { .. }
        ));
        let family = Uuid::now_v7();
        targets.apply(AuthEvent::FamilyRevoked { family, at: 1 });
        assert_eq!(
            targets.sessions.state(family),
            manthan_auth::FamilyState::Revoked
        );
        assert_eq!(
            Policy::from(&AttemptPolicy::from(Policy::Backoff {
                free: 3,
                base_ms: 1000,
                max_backoff_ms: 60_000
            })),
            Policy::Backoff {
                free: 3,
                base_ms: 1000,
                max_backoff_ms: 60_000
            }
        );
    }
}
