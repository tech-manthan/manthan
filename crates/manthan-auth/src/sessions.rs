use std::collections::HashMap;
use std::sync::Mutex;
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

/// The session families behind live access tokens. Shared by [`crate::JwtService`], which refuses
/// revoked families, and [`crate::AuthService`], which keeps it up to date and reads the kind of
/// client from it.
#[derive(Debug, Default)]
pub struct SessionRegistry {
    families: Mutex<Table>,
    /// When every credential of a user was last revoked. Device codes approved before that are
    /// void.
    users: Mutex<HashMap<Uuid, UnixMillis>>,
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

    /// The family was revoked.
    pub(crate) fn revoke(&self, family: Uuid, now: UnixMillis) {
        self.update(family, now, |f| f.revoked = true);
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

    /// Every credential of the user was revoked.
    pub(crate) fn revoke_user(&self, user: Uuid, now: UnixMillis) {
        let mut users = lock(&self.users);
        users.retain(|_, at| at.saturating_add(KEEP) > now);
        users.insert(user, now);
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

    #[test]
    fn approvals_before_a_revocation_are_void() {
        let (registry, user) = (SessionRegistry::new(), Uuid::now_v7());
        registry.revoke_user(user, UnixMillis(10));
        assert!(registry.revoked_since(user, UnixMillis(10)));
        assert!(!registry.revoked_since(user, UnixMillis(11)));
    }
}
