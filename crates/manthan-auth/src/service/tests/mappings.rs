//! Repository refusals that only a race reaches, and the API codes they map to. Fakes stand in
//! for the other side of the race where no real path gets there.

use std::sync::atomic::AtomicU64;

use manthan_db::{
    NewSession, NewUser, Page, PageReq, RedeemInvite, RepoError, RevokeReason, SessionRepo,
    SessionRow, UserFilter, UserPatch, UserRepo, UserRow,
};
use manthan_protocol::error::DeviceTokenErrorCode as E;
use manthan_protocol::manthan::auth::DEVICE_CODE_GRANT_TYPE;
use manthan_protocol::manthan::me::CreateApiKeyRequest;
use uuid::Uuid;

use super::*;

type Result<T> = std::result::Result<T, RepoError>;

/// Sessions that can be told to refuse the next `create`, as if the password changed meanwhile.
struct RefusingSessions {
    inner: Arc<dyn SessionRepo>,
    refuse: Arc<AtomicBool>,
}

#[async_trait]
impl SessionRepo for RefusingSessions {
    async fn create(&self, new: NewSession, verified_phc: Option<&str>) -> Result<SessionRow> {
        if self.refuse.swap(false, Ordering::SeqCst) {
            return Err(RepoError::Conflict("credentials_changed"));
        }
        self.inner.create(new, verified_phc).await
    }
    async fn find_by_hash(&self, token_hash: &str) -> Result<SessionRow> {
        self.inner.find_by_hash(token_hash).await
    }
    async fn rotate(&self, old_id: Uuid, new: NewSession, now: UnixMillis) -> Result<SessionRow> {
        self.inner.rotate(old_id, new, now).await
    }
    async fn revoke_family(&self, id: Uuid, reason: RevokeReason, now: UnixMillis) -> Result<u64> {
        self.inner.revoke_family(id, reason, now).await
    }
    async fn revoke_all_for_user(
        &self,
        user_id: Uuid,
        except_family: Option<Uuid>,
        reason: RevokeReason,
        now: UnixMillis,
    ) -> Result<u64> {
        let inner = &self.inner;
        inner
            .revoke_all_for_user(user_id, except_family, reason, now)
            .await
    }
    async fn revoked_families_since(&self, since: UnixMillis) -> Result<Vec<Uuid>> {
        self.inner.revoked_families_since(since).await
    }
}

/// Users whose admin count is overstated, as when another admin was demoted after the service's
/// own check: only the repository's guard is left to refuse.
struct StaleAdminCount {
    inner: Arc<dyn UserRepo>,
    extra: Arc<AtomicU64>,
}

#[async_trait]
impl UserRepo for StaleAdminCount {
    async fn get(&self, id: Uuid) -> Result<UserRow> {
        self.inner.get(id).await
    }
    async fn get_by_email(&self, email_normalized: &str) -> Result<UserRow> {
        self.inner.get_by_email(email_normalized).await
    }
    async fn list(&self, filter: UserFilter, page: PageReq) -> Result<Page<UserRow>> {
        self.inner.list(filter, page).await
    }
    async fn create(
        &self,
        new: NewUser,
        password_hash: Option<String>,
        invite: Option<RedeemInvite>,
    ) -> Result<UserRow> {
        self.inner.create(new, password_hash, invite).await
    }
    async fn update(&self, id: Uuid, patch: UserPatch, now: UnixMillis) -> Result<UserRow> {
        self.inner.update(id, patch, now).await
    }
    async fn anonymise(&self, id: Uuid, now: UnixMillis) -> Result<()> {
        self.inner.anonymise(id, now).await
    }
    async fn soft_delete(&self, id: Uuid, now: UnixMillis) -> Result<()> {
        self.inner.soft_delete(id, now).await
    }
    async fn count_active_admins(&self) -> Result<u64> {
        let real = self.inner.count_active_admins().await?;
        Ok(real + self.extra.load(Ordering::SeqCst))
    }
    async fn counts(&self, since: UnixMillis) -> Result<(u64, u64)> {
        self.inner.counts(since).await
    }
    async fn touch_login(&self, id: Uuid, now: UnixMillis) -> Result<()> {
        self.inner.touch_login(id, now).await
    }
    async fn theme(&self, id: Uuid) -> Result<Option<String>> {
        self.inner.theme(id).await
    }
    async fn set_theme(&self, id: Uuid, theme: &str) -> Result<()> {
        self.inner.set_theme(id, theme).await
    }
}

/// The in-memory repositories, with some replaced by wrappers around them.
fn memory_world_with(change: impl FnOnce(&mut Repos)) -> World {
    let mut repos = MemoryDb::repos();
    change(&mut repos);
    World::new(repos, Arc::new(tempfile::tempdir().unwrap()))
}

#[tokio::test]
async fn credentials_changed_during_login_is_invalid_credentials() {
    let refuse = Arc::new(AtomicBool::new(false));
    let w = memory_world_with(|repos| {
        let inner = Arc::clone(&repos.sessions);
        let refuse = Arc::clone(&refuse);
        repos.sessions = Arc::new(RefusingSessions { inner, refuse });
    });
    w.user("a@x.test", Role::Member).await;
    refuse.store(true, Ordering::SeqCst);
    let refused = w.try_login("a@x.test", PASSWORD, IP).await;
    assert_eq!(code(refused), ErrorCode::InvalidCredentials);
    assert_eq!(w.audited("auth.login.failure").len(), 1);
    w.login("a@x.test").await;
}

#[tokio::test]
async fn last_admin_refused_by_the_repository_is_invalid_state_change() {
    let extra = Arc::new(AtomicU64::new(0));
    let w = memory_world_with(|repos| {
        let inner = Arc::clone(&repos.users);
        let extra = Arc::clone(&extra);
        repos.users = Arc::new(StaleAdminCount { inner, extra });
    });
    let root = w.user("root@x.test", Role::Admin).await;
    extra.store(1, Ordering::SeqCst);
    let demoted = w.svc.update_user(
        &Caller::Cli,
        root,
        request(json!({"role": "member"})),
        meta(),
    );
    assert_eq!(code(demoted.await), ErrorCode::InvalidStateChange);
    let deleted = w.svc.delete_user(&Caller::Cli, root, meta()).await;
    assert_eq!(code(deleted), ErrorCode::InvalidStateChange);
    let row = w.repos.users.get(root.uuid()).await.unwrap();
    assert_eq!(row.role, Role::Admin);
}

/// The repository's guard, not a separate count, refuses the key over the limit.
#[tokio::test]
async fn key_limit_from_the_repository_is_api_key_limit_reached() {
    for w in worlds().await {
        let id = w.user("a@x.test", Role::Member).await;
        let who = w.session("a@x.test").await;
        w.flags.set("auth.api_keys.max_per_user", json!(1));
        let caller = Caller::User(who);
        let owner = id;
        let body = || request::<CreateApiKeyRequest>(json!({"name": "k"}));
        w.svc
            .create_api_key(&caller, owner, body(), meta())
            .await
            .unwrap();
        let refused = w.svc.create_api_key(&caller, owner, body(), meta()).await;
        assert_eq!(code(refused), ErrorCode::ApiKeyLimitReached);
    }
}

/// Another process revoked the session; this one has not synced yet, so only the repository's
/// guard sees it.
#[tokio::test]
async fn session_revoked_elsewhere_is_invalid_access_token() {
    for w in worlds().await {
        let id = w.user("a@x.test", Role::Member).await;
        let who = w.session("a@x.test").await;
        let family = match who.via {
            crate::AuthMethod::AccessToken { session_family, .. } => session_family,
            crate::AuthMethod::ApiKey(_) => unreachable!(),
        };
        let reason = RevokeReason::Logout;
        w.repos
            .sessions
            .revoke_family(family, reason, w.now())
            .await
            .unwrap();
        let caller = Caller::User(who);
        let body = request(json!({"name": "k"}));
        let refused = w.svc.create_api_key(&caller, id, body, meta()).await;
        assert_eq!(code(refused), ErrorCode::InvalidAccessToken);
    }
}

/// The code expired while the poll waited for the user's lock.
#[tokio::test]
async fn device_code_expired_at_consume_is_expired_token() {
    for w in worlds().await {
        let id = w.user("a@x.test", Role::Member).await;
        let who = w.session("a@x.test").await;
        let body = request(json!({"client_id": CLIENT}));
        let device = w.svc.device_start(body, meta()).await.unwrap();
        let body = request(json!({"user_code": device.user_code, "decision": "approve"}));
        w.svc.device_decide(&who, body, meta()).await.unwrap();

        let held = w.svc.0.user_locks.lock(id.uuid()).await;
        let svc = Arc::clone(&w.svc);
        let poll = tokio::spawn(async move {
            let body = json!({"grant_type": DEVICE_CODE_GRANT_TYPE,
                "device_code": device.device_code, "client_id": CLIENT});
            svc.device_token(request(body), meta()).await
        });
        // Let the poll get as far as the lock.
        for _ in 0..50 {
            tokio::task::yield_now().await;
        }
        w.after(Duration::from_hours(1));
        drop(held);
        let refused = poll.await.unwrap().unwrap_err();
        assert_eq!(refused.error, E::ExpiredToken);
        assert_eq!(w.audited("device.token_issued").len(), 0);
    }
}
