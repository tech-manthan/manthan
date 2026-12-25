use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use manthan_db::ClientKind;
use manthan_protocol::time::UnixMillis;
use uuid::Uuid;

use crate::bounded::lock;

/// How long a family is remembered after its last token: longer than any access token (15 minutes
/// plus leeway) and any device code (30 minutes) lives.
const KEEP: Duration = Duration::from_hours(1);

/// What this process knows about a session family.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FamilyState {
    /// Issued a token here and not revoked.
    Live(ClientKind),
    /// Revoked: its access tokens are refused at once.
    Revoked,
    /// No token was issued by this process (it restarted). The client has to refresh, which reads
    /// the session row.
    Unknown,
}

#[derive(Debug, Clone, Copy)]
struct Family {
    kind: Option<ClientKind>,
    revoked: bool,
    until: UnixMillis,
}

/// Tells the other replicas of a cluster what this one revoked, so their copies of the registry
/// refuse the same tokens at once (instead of at their next database sync). One server has none.
///
/// Called while a lock may be held: implementations queue the message and return.
pub trait RevocationPeer: Send + Sync + 'static {
    /// A session family was revoked here.
    fn family_revoked(&self, family: Uuid, at: UnixMillis);
    /// Every credential of a user was revoked here.
    fn user_revoked(&self, user: Uuid, at: UnixMillis);
}

/// The session families behind live access tokens. Shared by [`crate::JwtService`], which refuses
/// revoked families, and [`crate::AuthService`], which keeps it up to date and reads the kind of
/// client from it.
#[derive(Default)]
pub struct SessionRegistry {
    families: Mutex<Table>,
    /// When every credential of a user was last revoked. Device codes approved before that are
    /// void.
    users: Mutex<HashMap<Uuid, UnixMillis>>,
    /// The other replicas, in a cluster.
    peer: OnceLock<Arc<dyn RevocationPeer>>,
}

impl std::fmt::Debug for SessionRegistry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SessionRegistry")
            .field("peer", &self.peer.get().is_some())
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Default)]
struct Table {
    rows: HashMap<Uuid, Family>,
    next_prune: i64,
}

impl SessionRegistry {
    /// Knows no family.
    pub fn new() -> Self {
        Self::default()
    }

    /// State of a family.
    pub fn state(&self, family: Uuid) -> FamilyState {
        match lock(&self.families).rows.get(&family) {
            Some(f) if f.revoked => FamilyState::Revoked,
            Some(Family {
                kind: Some(kind), ..
            }) => FamilyState::Live(*kind),
            _ => FamilyState::Unknown,
        }
    }

    /// A token was issued. A revoked family stays revoked.
    pub(crate) fn issued(&self, family: Uuid, kind: ClientKind, now: UnixMillis) {
        self.update(family, now, |f| f.kind = Some(kind));
    }

    /// The family was revoked here: also tells the other replicas.
    pub(crate) fn revoke(&self, family: Uuid, now: UnixMillis) {
        self.mark_revoked(family, now);
        if let Some(peer) = self.peer.get() {
            peer.family_revoked(family, now);
        }
    }

    /// The family is revoked (found in the database, or told by another replica).
    pub(crate) fn mark_revoked(&self, family: Uuid, now: UnixMillis) {
        self.update(family, now, |f| f.revoked = true);
    }

    /// Connects the other replicas; once, at startup.
    pub fn set_peer(&self, peer: Arc<dyn RevocationPeer>) {
        if self.peer.set(peer).is_err() {
            tracing::warn!("the session registry already has a peer");
        }
    }

    /// Another replica revoked `family`.
    pub fn apply_family_revoked(&self, family: Uuid, now: UnixMillis) {
        self.mark_revoked(family, now);
    }

    /// Another replica revoked every credential of `user` at `at`.
    pub fn apply_user_revoked(&self, user: Uuid, at: UnixMillis, now: UnixMillis) {
        let mut users = lock(&self.users);
        users.retain(|_, t| t.saturating_add(KEEP) > now);
        let entry = users.entry(user).or_insert(at);
        *entry = (*entry).max(at);
    }

    fn update(&self, family: Uuid, now: UnixMillis, change: impl FnOnce(&mut Family)) {
        let mut table = lock(&self.families);
        if now.0 >= table.next_prune {
            table.rows.retain(|_, f| f.until > now);
            table.next_prune = now.saturating_add(Duration::from_mins(1)).0;
        }
        let until = now.saturating_add(KEEP);
        let row = table.rows.entry(family).or_insert(Family {
            kind: None,
            revoked: false,
            until,
        });
        row.until = until;
        change(row);
    }

    /// Every credential of the user was revoked here: also tells the other replicas.
    pub(crate) fn revoke_user(&self, user: Uuid, now: UnixMillis) {
        {
            let mut users = lock(&self.users);
            users.retain(|_, at| at.saturating_add(KEEP) > now);
            users.insert(user, now);
        }
        if let Some(peer) = self.peer.get() {
            peer.user_revoked(user, now);
        }
    }

    /// Whether something the user approved at `at` is void by now.
    pub(crate) fn revoked_since(&self, user: Uuid, at: UnixMillis) -> bool {
        lock(&self.users).get(&user).is_some_and(|t| *t >= at)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn revoked_families_stay_revoked_until_forgotten() {
        let (registry, family) = (SessionRegistry::new(), Uuid::now_v7());
        assert_eq!(registry.state(family), FamilyState::Unknown);
        registry.issued(family, ClientKind::Cli, UnixMillis(0));
        assert_eq!(registry.state(family), FamilyState::Live(ClientKind::Cli));
        registry.revoke(family, UnixMillis(1));
        registry.issued(family, ClientKind::Cli, UnixMillis(2));
        assert_eq!(registry.state(family), FamilyState::Revoked);
        let later = UnixMillis(0).saturating_add(KEEP * 2);
        registry.issued(Uuid::now_v7(), ClientKind::Cli, later);
        assert_eq!(registry.state(family), FamilyState::Unknown);
    }

    #[derive(Default)]
    struct Told(Mutex<Vec<(&'static str, Uuid)>>);

    impl RevocationPeer for Told {
        fn family_revoked(&self, family: Uuid, _: UnixMillis) {
            lock(&self.0).push(("family", family));
        }
        fn user_revoked(&self, user: Uuid, _: UnixMillis) {
            lock(&self.0).push(("user", user));
        }
    }

    #[test]
    fn own_revocations_are_told_to_the_peer_and_theirs_are_applied() {
        let (a, b) = (SessionRegistry::new(), SessionRegistry::new());
        let told = Arc::new(Told::default());
        a.set_peer(told.clone());
        let (family, user) = (Uuid::now_v7(), Uuid::now_v7());
        a.issued(family, ClientKind::Browser, UnixMillis(0));
        a.revoke(family, UnixMillis(1));
        a.mark_revoked(Uuid::now_v7(), UnixMillis(1));
        a.revoke_user(user, UnixMillis(2));
        assert_eq!(*lock(&told.0), [("family", family), ("user", user)]);
        b.apply_family_revoked(family, UnixMillis(3));
        b.apply_user_revoked(user, UnixMillis(2), UnixMillis(3));
        assert_eq!(b.state(family), FamilyState::Revoked);
        assert!(b.revoked_since(user, UnixMillis(2)));
    }

    #[test]
    fn approvals_before_a_revocation_are_void() {
        let (registry, user) = (SessionRegistry::new(), Uuid::now_v7());
        registry.revoke_user(user, UnixMillis(10));
        assert!(registry.revoked_since(user, UnixMillis(10)));
        assert!(!registry.revoked_since(user, UnixMillis(11)));
    }
}
