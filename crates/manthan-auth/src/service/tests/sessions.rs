use manthan_protocol::manthan::UserStatus;
use pretty_assertions::assert_eq;

use super::*;
use crate::AuthMethod;
use crate::service::DAY;
use manthan_db::{ClientKind, RepoError};
use uuid::Uuid;

impl World {
    async fn refresh_from(
        &self,
        tokens: &IssuedTokens,
        meta: &RequestMeta,
    ) -> Result<IssuedTokens, AuthError> {
        let token = tokens.refresh_token.clone();
        self.svc.refresh(token, meta).await
    }
}

fn same_tokens(a: &IssuedTokens, b: &IssuedTokens) -> bool {
    a.refresh_token.expose() == b.refresh_token.expose()
        && a.access_token.expose() == b.access_token.expose()
}

/// T-SESS-01
#[tokio::test]
async fn jwt_rejected_after_session_revoked() {
    for w in worlds().await {
        let id = w.user("a@x.test", Role::Member).await;
        for by_admin in [false, true] {
            let tokens = w.login("a@x.test").await;
            w.who(&tokens).await;
            if by_admin {
                let revoked = w.svc.revoke_sessions(&Caller::Cli, id, meta());
                assert_eq!(revoked.await.unwrap(), 1);
            } else {
                let refresh = tokens.refresh_token.clone();
                w.svc.logout(refresh, meta()).await.unwrap();
            }
            let refused = w.bearer(tokens.access_token.expose()).await;
            assert_eq!(code(refused), ErrorCode::InvalidAccessToken);
            let refused = w.refresh(&tokens).await;
            assert_eq!(code(refused), ErrorCode::InvalidRefreshToken);
        }
        // Unknown tokens log out "successfully".
        let unknown = Secret::new("nothing".to_owned());
        w.svc.logout(unknown, meta()).await.unwrap();
    }
}

/// T-SESS-03
#[tokio::test]
async fn refresh_reuse_revokes_family() {
    for w in worlds().await {
        w.user("a@x.test", Role::Member).await;
        let first = w.login("a@x.test").await;
        let second = w.refresh(&first).await.unwrap();
        w.secs(11);
        let reused = w.refresh(&first).await;
        assert_eq!(code(reused), ErrorCode::InvalidRefreshToken);
        let successor = w.refresh(&second).await;
        assert_eq!(code(successor), ErrorCode::InvalidRefreshToken);
        for tokens in [&first, &second] {
            let access = w.bearer(tokens.access_token.expose()).await;
            assert_eq!(code(access), ErrorCode::InvalidAccessToken);
        }
        assert_eq!(w.audited("auth.refresh.reuse_detected").len(), 1);
    }
}

/// T-SESS-03
#[tokio::test]
async fn refresh_replay_returns_same_successor() {
    for w in worlds().await {
        w.user("a@x.test", Role::Member).await;
        let first = w.login("a@x.test").await;
        let second = w.refresh(&first).await.unwrap();
        w.secs(9);
        let replayed = w.refresh(&first).await.unwrap();
        assert!(same_tokens(&second, &replayed));
        let third = w.refresh(&second).await.unwrap();
        assert!(!same_tokens(&second, &third));
        w.who(&third).await;
        assert_eq!(w.audited("auth.refresh.reuse_detected").len(), 0);
    }
}

/// T-SESS-03: requests at the same time get one successor.
#[tokio::test(flavor = "multi_thread")]
async fn parallel_refreshes_share_one_successor() {
    for w in worlds().await {
        w.user("a@x.test", Role::Member).await;
        let first = w.login("a@x.test").await;
        let all = join_all((0..8).map(|_| w.refresh(&first))).await;
        let all: Vec<_> = all.into_iter().map(Result::unwrap).collect();
        assert!(all.iter().all(|t| same_tokens(t, &all[0])));
    }
}

/// T-SESS-03
#[tokio::test]
async fn refresh_replay_refused_for_other_client_or_used_successor() {
    for w in worlds().await {
        w.user("a@x.test", Role::Member).await;
        let mut other_agent = meta().clone();
        other_agent.user_agent = "another".to_owned();
        for other in [&other_agent, from_ip("192.0.2.2")] {
            let first = w.login("a@x.test").await;
            let second = w.refresh(&first).await.unwrap();
            let stolen = w.refresh_from(&first, other).await;
            assert_eq!(code(stolen), ErrorCode::InvalidRefreshToken);
            let ended = w.refresh(&second).await;
            assert_eq!(code(ended), ErrorCode::InvalidRefreshToken);
        }
        let first = w.login("a@x.test").await;
        let second = w.refresh(&first).await.unwrap();
        let third = w.refresh(&second).await.unwrap();
        let late = w.refresh(&first).await;
        assert_eq!(code(late), ErrorCode::InvalidRefreshToken);
        let ended = w.bearer(third.access_token.expose()).await;
        assert_eq!(code(ended), ErrorCode::InvalidAccessToken);

        // The same /64 is the same client: a phone may change its address within the prefix.
        let first = w.login("a@x.test").await;
        let second = w.refresh_from(&first, from_ip("2001:db8:1:2::1")).await;
        let retry = w.refresh_from(&first, from_ip("2001:db8:1:2::ffff")).await;
        assert!(same_tokens(&second.unwrap(), &retry.unwrap()));

        // After the 10 s window a retry is reuse.
        let first = w.login("a@x.test").await;
        let second = w.refresh(&first).await.unwrap();
        w.after(Duration::from_secs(11));
        let late = w.refresh(&first).await;
        assert_eq!(code(late), ErrorCode::InvalidRefreshToken);
        let ended = w.refresh(&second).await;
        assert_eq!(code(ended), ErrorCode::InvalidRefreshToken);
    }
}

/// T-SESS-03
#[tokio::test]
async fn refresh_expired_after_idle_ttl() {
    for w in worlds().await {
        w.user("a@x.test", Role::Member).await;
        let tokens = w.login("a@x.test").await;
        w.after(DAY * 30 + Duration::from_secs(1));
        let idle = w.refresh(&tokens).await;
        assert_eq!(code(idle), ErrorCode::InvalidRefreshToken);
    }
}

/// T-SESS-03
#[tokio::test]
async fn refresh_family_max_lifetime_enforced() {
    for w in worlds().await {
        w.user("a@x.test", Role::Member).await;
        let mut tokens = w.login("a@x.test").await;
        for _ in 1..90 {
            w.after(DAY);
            tokens = w.refresh(&tokens).await.unwrap();
        }
        w.after(DAY);
        let ended = w.refresh(&tokens).await;
        assert_eq!(code(ended), ErrorCode::InvalidRefreshToken);
    }
}

/// The registry of live families is in memory: after a restart, clients refresh once.
#[tokio::test]
async fn sessions_survive_a_restart() {
    for mut w in worlds().await {
        w.user("a@x.test", Role::Member).await;
        let tokens = w.login("a@x.test").await;
        let kept = w.login("a@x.test").await;
        let first = Arc::clone(&w.svc);
        // A restarted process, or another replica, reads the family from the database.
        w.restart();
        let who = w.who(&tokens).await;
        let AuthMethod::AccessToken { client_kind, .. } = who.via else {
            panic!("{:?}", who.via)
        };
        assert_eq!(client_kind, ClientKind::Cli, "body delivery is the CLI");
        let tokens = w.refresh(&tokens).await.unwrap();
        w.who(&tokens).await;
        // A family the other process revoked is refused at once, without waiting for a sync.
        first
            .logout(kept.refresh_token.clone(), meta())
            .await
            .unwrap();
        let access = w.bearer(kept.access_token.expose()).await;
        assert_eq!(code(access), ErrorCode::InvalidAccessToken);
    }
}

/// The CLI revokes in its own process; the server notices within 5 seconds.
#[tokio::test]
async fn revocations_by_another_process_are_picked_up() {
    for mut w in worlds().await {
        let id = w.user("a@x.test", Role::Member).await;
        let tokens = w.login("a@x.test").await;
        w.who(&tokens).await;
        let server = Arc::clone(&w.svc);
        w.restart();
        let revoked = w.svc.revoke_sessions(&Caller::Cli, id, meta());
        revoked.await.unwrap();
        w.secs(5);
        let access = tokens.access_token.expose();
        let refused = server.authenticate_bearer(access, meta()).await;
        assert_eq!(code(refused), ErrorCode::InvalidAccessToken);
    }
}

#[tokio::test]
async fn role_and_status_are_read_from_the_database() {
    for w in worlds().await {
        let id = w.user("a@x.test", Role::Admin).await;
        w.user("b@x.test", Role::Admin).await;
        let tokens = w.login("a@x.test").await;
        let demote = request(json!({"role": "member"}));
        let demoted = w.svc.update_user(&Caller::Cli, id, demote, meta());
        demoted.await.unwrap();
        let old = w.bearer(tokens.access_token.expose()).await;
        assert_eq!(code(old), ErrorCode::InvalidAccessToken);
        let who = w.session("a@x.test").await;
        assert_eq!(who.user.role, Role::Member);
        let key = w.api_key(&who).await;
        let disable = request(json!({"status": UserStatus::Disabled}));
        let disabled = w.svc.update_user(&Caller::Cli, id, disable, meta());
        disabled.await.unwrap();
        assert!(w.bearer(&key).await.is_err());
        assert_eq!(code(w.bearer("").await), ErrorCode::MissingCredentials);
    }
}

/// A browser gets a CSRF token, a client that asks for the tokens in the body does not.
#[tokio::test]
async fn csrf_token_only_for_cookies() {
    for w in worlds().await {
        w.user("a@x.test", Role::Member).await;
        assert!(w.login("a@x.test").await.csrf_token.is_none());
        let body = json!({"email": "a@x.test", "password": PASSWORD});
        let browser = w.svc.login(request(body), meta()).await.unwrap();
        assert!(browser.csrf_token.is_some());
        // No secret in `Debug`.
        let debug = format!("{browser:?}");
        for secret in [&browser.access_token, &browser.refresh_token] {
            assert!(!debug.contains(secret.expose()), "{debug}");
        }
    }
}

/// Fails `tokens_since` once, after it is armed.
struct FlakyUsage {
    inner: Arc<dyn manthan_db::UsageRepo>,
    armed: AtomicBool,
}

#[async_trait]
impl manthan_db::UsageRepo for FlakyUsage {
    async fn insert_batch(&self, e: Vec<manthan_db::NewUsageEvent>) -> Result<(), RepoError> {
        self.inner.insert_batch(e).await
    }
    async fn add_rejections(&self, c: Vec<manthan_db::RejectionCount>) -> Result<(), RepoError> {
        self.inner.add_rejections(c).await
    }
    async fn tokens_since(
        &self,
        user_id: Uuid,
        since: UnixMillis,
    ) -> Result<manthan_protocol::manthan::common::TokenTotals, RepoError> {
        if self.armed.swap(false, Ordering::SeqCst) {
            return Err(RepoError::Conflict("injected"));
        }
        self.inner.tokens_since(user_id, since).await
    }
    async fn aggregate(
        &self,
        q: manthan_db::UsageQuery,
    ) -> Result<Vec<manthan_protocol::manthan::admin::UsageBucket>, RepoError> {
        self.inner.aggregate(q).await
    }
    async fn events(
        &self,
        q: manthan_db::UsageQuery,
        page: manthan_db::PageReq,
    ) -> Result<manthan_db::Page<manthan_db::UsageEventRow>, RepoError> {
        self.inner.events(q, page).await
    }
    async fn totals_since(&self, since: UnixMillis) -> Result<(u64, u64), RepoError> {
        self.inner.totals_since(since).await
    }
    async fn delete_before(&self, before: UnixMillis) -> Result<u64, RepoError> {
        self.inner.delete_before(before).await
    }
}

/// A refresh that fails after its checks must not turn the client's retry into reuse.
#[tokio::test]
async fn refresh_failure_after_checks_lets_the_retry_succeed() {
    for mut w in worlds().await {
        let flaky = Arc::new(FlakyUsage {
            inner: w.repos.usage.clone(),
            armed: AtomicBool::new(false),
        });
        w.repos.usage = flaky.clone();
        w.restart();
        w.user("a@x.test", Role::Member).await;
        let first = w.login("a@x.test").await;
        flaky.armed.store(true, Ordering::SeqCst);
        let failed = w.refresh(&first).await;
        assert_eq!(code(failed), ErrorCode::InternalError);
        let retry = w.refresh(&first).await.unwrap();
        w.who(&retry).await;
        w.refresh(&retry).await.unwrap();
        assert_eq!(w.audited("auth.refresh.reuse_detected").len(), 0);
    }
}
